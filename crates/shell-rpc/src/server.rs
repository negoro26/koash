use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet, btree_map};
use std::io::{BufRead, BufReader, Write};
use std::ops::ControlFlow;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use shell_builtins::walk::{Node, walk_items};
use shell_builtins::{
    Base, Chunk, InputMode, NETWORK_COMMANDS, Signature, catalog, dry_run_read_refusal,
    expand_words_without_effects, flag_spellings, lookup, run_program, runs_system_program_on_text,
    would_defer, writes_file,
};
use shell_kernel::{KillSwitch, LandlockStatus, SandboxPolicy, Session, probe_landlock_abi};
use shell_syntax::ast::{Command, Name, Redirection, SimpleCommand, Word, WordPart};
use shell_syntax::{Program, SyntaxError};
use shell_value::{
    Code, RecordBatch, Records, Redactor, SeenSecrets, Status, StructuredDiagnostic, TaintLevel,
    Value, batch_to_compact_sigil,
};

use crate::protocol::{
    CreateParams, ExecParams, ForkParams, OutputFormat, RestoreParams, RpcEvent, RpcRequest,
    RpcResponse, SessionIdParams, StreamRule,
};
use crate::socket;

const MAX_FRAME: usize = 16 * 1024 * 1024;
const RETAINED_FRAME: usize = 1024 * 1024;
const STACK: usize = 256 * 1024 * 1024;
const FLUSH_AT: usize = 64 * 1024;
const TRICKLE: Duration = Duration::from_millis(2);
const KILL_GRACE: Duration = Duration::from_millis(500);
const REAPER_INTERVAL: Duration = if cfg!(test) {
    Duration::from_millis(50)
} else {
    Duration::from_secs(30)
};
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);
const MAX_CONNECTIONS: usize = 64;
const SPILL_MAX_AGE: Duration = Duration::from_secs(3600);
const CAPTURE_MAX: usize = shell_kernel::spill::MAX_BYTES - shell_kernel::spill::TRUNCATED.len();

enum Slot {
    Ready(Box<Session>),
    Running(Run),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Running,
    Killing,
    Abandoned,
}

#[derive(Clone, Copy)]
struct Run {
    number: u64,
    phase: Phase,
}

struct Entry {
    slot: Slot,
    pending: u32,
    runs: u64,
}

impl Entry {
    fn ready(session: Session) -> Self {
        Self {
            slot: Slot::Ready(Box::new(session)),
            pending: 0,
            runs: 0,
        }
    }
}

#[derive(Default)]
struct Table {
    entries: BTreeMap<String, Entry>,
    waiting: u32,
}

struct Registry {
    slots: Mutex<Table>,
    freed: Condvar,
}

impl Registry {
    fn wake(&self, table: &Table) {
        if table.waiting > 0 {
            self.freed.notify_all();
        }
    }
}

type Sessions = Arc<Registry>;

struct Ticket {
    sessions: Sessions,
    key: String,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut table = lock(&self.sessions);
        if let Some(entry) = table.entries.get_mut(&self.key) {
            entry.pending = entry.pending.saturating_sub(1);
            if entry.pending == 0 {
                self.sessions.wake(&table);
            }
        }
    }
}

struct Queued {
    job: Job,
    ticket: Ticket,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wire {
    Idle,
    Armed,
    Closed,
}

struct Out {
    sink: Box<dyn Write + Send>,
    buf: Vec<u8>,
    wire: Wire,
}

struct Port {
    out: Mutex<Out>,
    armed: Condvar,
}

type Writer = Arc<Port>;
struct Job {
    id: Option<serde_json::Value>,
    params: ExecParams,
    program: Result<Program, SyntaxError>,
}

type Rejected = (Option<serde_json::Value>, StructuredDiagnostic);

enum Incoming {
    Exec(Result<Box<Job>, Rejected>),
    Other(RpcRequest),
}

#[derive(Clone, Copy)]
struct Call<'a> {
    writer: &'a Writer,
    id: Option<&'a serde_json::Value>,
}

impl<'a> Call<'a> {
    fn send(self, event: &RpcEvent) -> Result<(), StructuredDiagnostic> {
        send(self.writer, event)
    }

    fn send_now(self, event: &RpcEvent) -> Result<(), StructuredDiagnostic> {
        send_now(self.writer, event)
    }

    fn chunk(self, payload: Payload<'a>) -> RpcEvent<'a> {
        let (mut records, mut compact, mut stdout, mut stderr) = (None, None, None, None);
        match payload {
            Payload::Records(rows) => records = Some(rows),
            Payload::Compact(text) => compact = Some(text),
            Payload::Stdout(text) => stdout = Some(text),
            Payload::Stderr(text) => stderr = Some(text),
        }
        RpcEvent::StreamChunk {
            id: self.id,
            records,
            compact,
            stdout,
            stderr,
        }
    }
}

enum Payload<'a> {
    Records(Records<'a>),
    Compact(String),
    Stdout(String),
    Stderr(String),
}

type Parsed = Result<Incoming, StructuredDiagnostic>;

fn diag(code: Code, message: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new(code, message, None, None)
}

fn busy(id: &str) -> StructuredDiagnostic {
    diag(
        Code::SessionBusy,
        format!("session `{id}` is still running a previous command"),
    )
}

fn not_found(id: &str) -> StructuredDiagnostic {
    diag(Code::SessionNotFound, format!("session `{id}` not found"))
}

fn ready<'a>(table: &'a mut Table, id: &str) -> Result<&'a mut Session, StructuredDiagnostic> {
    match table.entries.get_mut(id) {
        Some(Entry {
            slot: Slot::Ready(session),
            ..
        }) => Ok(session),
        Some(_) => Err(busy(id)),
        None => Err(not_found(id)),
    }
}

fn lock(sessions: &Registry) -> MutexGuard<'_, Table> {
    sessions
        .slots
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn lock_ready<'a>(sessions: &'a Sessions, key: &str) -> MutexGuard<'a, Table> {
    let mut table = lock(sessions);
    while table.entries.get(key).is_some_and(|entry| {
        entry.pending > 0
            || matches!(&entry.slot, Slot::Running(run) if run.phase != Phase::Abandoned)
    }) {
        table.waiting += 1;
        table = sessions
            .freed
            .wait(table)
            .unwrap_or_else(PoisonError::into_inner);
        table.waiting -= 1;
    }
    table
}

fn io_err(code: Code) -> impl FnOnce(std::io::Error) -> StructuredDiagnostic {
    move |e| StructuredDiagnostic::from_io(code, &e, None)
}

fn parse_params<T: serde::de::DeserializeOwned>(
    params: serde_json::Value,
) -> Result<T, StructuredDiagnostic> {
    let params = if params.is_null() {
        serde_json::json!({})
    } else {
        params
    };
    serde_json::from_value(params).map_err(|e| diag(Code::RpcParams, e.to_string()))
}

fn schema_json(sig: &Signature) -> serde_json::Value {
    serde_json::json!({
        "name": sig.name,
        "description": sig.description,
        "flags": flag_spellings(sig.flags),
        "columns": sig.column_names().collect::<Vec<_>>(),
        "reads_input": sig.input != InputMode::None,
    })
}

fn lock_out(writer: &Writer) -> MutexGuard<'_, Out> {
    writer.out.lock().unwrap_or_else(PoisonError::into_inner)
}

fn arm(writer: &Writer) {
    let mut out = lock_out(writer);
    if out.wire == Wire::Idle {
        out.wire = Wire::Armed;
        writer.armed.notify_one();
    }
}

fn close(writer: &Writer) {
    lock_out(writer).wire = Wire::Closed;
    writer.armed.notify_one();
}

fn is_closed(writer: &Writer) -> bool {
    lock_out(writer).wire == Wire::Closed
}

fn trickle(writer: &Writer) {
    let mut out = lock_out(writer);
    loop {
        while out.wire == Wire::Idle {
            out = writer
                .armed
                .wait(out)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if out.wire == Wire::Closed {
            return;
        }
        out.wire = Wire::Idle;
        drop(out);
        thread::sleep(TRICKLE);
        out = lock_out(writer);
        if !out.buf.is_empty() {
            let _ = drain(&mut out);
        }
    }
}

fn drain(out: &mut Out) -> Result<(), StructuredDiagnostic> {
    let written = out.sink.write_all(&out.buf);
    out.buf.clear();
    written.map_err(|e| {
        out.wire = Wire::Closed;
        io_err(Code::RpcWrite)(e)
    })
}

fn flush(writer: &Writer) -> Result<(), StructuredDiagnostic> {
    let mut out = lock_out(writer);
    if out.buf.is_empty() {
        return Ok(());
    }
    drain(&mut out)
}

fn send(writer: &Writer, msg: &impl serde::Serialize) -> Result<(), StructuredDiagnostic> {
    let mut out = lock_out(writer);
    if out.wire == Wire::Closed {
        return Err(diag(Code::RpcWrite, "connection closed"));
    }
    let start = out.buf.len();
    if let Err(e) = serde_json::to_writer(&mut out.buf, msg) {
        out.buf.truncate(start);
        return Err(diag(Code::RpcSer, e.to_string()));
    }
    out.buf.push(b'\n');
    if out.buf.len() >= FLUSH_AT {
        return drain(&mut out);
    }
    Ok(())
}

fn send_now(writer: &Writer, msg: &impl serde::Serialize) -> Result<(), StructuredDiagnostic> {
    send(writer, msg)?;
    flush(writer)
}

fn respond(
    writer: &Writer,
    id: Option<&serde_json::Value>,
    result: Result<serde_json::Value, StructuredDiagnostic>,
) -> Result<(), StructuredDiagnostic> {
    let response = match result {
        Ok(result) => RpcResponse::Ok { id, result },
        Err(error) => RpcResponse::Err { id, error },
    };
    send_now(writer, &response)
}

#[derive(Clone)]
struct Lease {
    sessions: Sessions,
    key: String,
    run: u64,
}

impl Lease {
    fn advance(&self, from: Phase, to: Phase, effect: impl FnOnce()) -> bool {
        let mut table = lock(&self.sessions);
        let moved = match table.entries.get_mut(&self.key) {
            Some(Entry {
                slot: Slot::Running(run),
                ..
            }) if run.number == self.run && run.phase == from => {
                run.phase = to;
                true
            }
            _ => false,
        };
        if moved {
            effect();
            self.sessions.wake(&table);
        }
        moved
    }

    fn finish(&self, mut session: Box<Session>) -> Phase {
        session.release_sandbox();
        let mut table = lock(&self.sessions);
        let Some(entry) = table.entries.get_mut(&self.key) else {
            return Phase::Abandoned;
        };
        let Slot::Running(run) = entry.slot else {
            return Phase::Abandoned;
        };
        if run.number != self.run {
            return Phase::Abandoned;
        }
        entry.slot = Slot::Ready(session);
        self.sessions.wake(&table);
        run.phase
    }
}

#[derive(Default)]
struct Touched {
    mutated: Vec<String>,
    read: Vec<String>,
    landlock: LandlockStatus,
}

impl Touched {
    fn take(session: &mut Session) -> Self {
        Self {
            mutated: std::mem::take(&mut session.mutated_files),
            read: std::mem::take(&mut session.read_files),
            landlock: session.sandbox.landlock_status(),
        }
    }

    fn redact(&mut self, redactor: &Redactor) {
        for path in self.mutated.iter_mut().chain(&mut self.read) {
            if let Cow::Owned(clean) = redactor.text(path) {
                *path = clean;
            }
        }
    }
}

fn completed_event(
    id: Option<&serde_json::Value>,
    exit_code: Status,
    started: Instant,
    touched: Touched,
    truncated: bool,
    spill_uri: Option<String>,
) -> RpcEvent<'_> {
    RpcEvent::Completed {
        id,
        exit_code,
        duration_ms: started.elapsed().as_millis() as u64,
        mutated_files_manifest: touched.mutated,
        read_files_manifest: touched.read,
        landlock_status: touched.landlock,
        truncated,
        spill_uri,
    }
}

fn fire_rule(call: Call, rules: &[StreamRule], text: &str) -> Result<bool, StructuredDiagnostic> {
    let Some(rule) = rules.iter().find(|rule| text.contains(&rule.pattern)) else {
        return Ok(false);
    };
    call.send(&RpcEvent::RuleTriggered {
        id: call.id,
        rule: rule.name.clone(),
        matched_line: text.to_string(),
    })?;
    Ok(rule.abort_on_match)
}

static PROCESS_SECRETS: LazyLock<Vec<Box<[u8]>>> = LazyLock::new(|| {
    std::env::vars_os()
        .filter(|(name, value)| Redactor::is_secret(name.as_bytes(), value.as_bytes()))
        .map(|(_, value)| value.into_vec().into_boxed_slice())
        .collect()
});

struct HeldSecrets {
    seen: Arc<SeenSecrets>,
    env: BTreeMap<String, String>,
}

impl HeldSecrets {
    fn redactor(&self) -> Redactor {
        redactor_over(&self.seen, &self.env, std::iter::empty())
    }
}

fn held_secrets(session: &Session) -> Option<HeldSecrets> {
    match session.taint {
        TaintLevel::UntrustedExternal => Some(HeldSecrets {
            seen: Arc::clone(&session.seen_secrets),
            env: session.vars.environment(),
        }),
        TaintLevel::TrustedLocal => None,
    }
}

fn redactor_over<'a>(
    seen: &'a SeenSecrets,
    env: &'a BTreeMap<String, String>,
    extra: impl Iterator<Item = &'a [u8]>,
) -> Redactor {
    Redactor::from_values(
        PROCESS_SECRETS
            .iter()
            .map(|secret| &**secret)
            .chain(Redactor::secrets_in(env))
            .chain(seen.iter().rev())
            .chain(extra),
    )
}

fn remember_secrets(
    session: &mut Session,
    env_before: &BTreeMap<String, String>,
    before: Redactor,
) -> Redactor {
    match session.taint {
        TaintLevel::UntrustedExternal => {
            let env = session.vars.environment();
            let known: HashSet<&[u8]> = PROCESS_SECRETS
                .iter()
                .map(|secret| &**secret)
                .chain(session.seen_secrets.iter())
                .chain(Redactor::secrets_in(env_before))
                .collect();
            let unchanged = Redactor::secrets_in(&env).all(|secret| known.contains(secret));
            let kept: HashSet<&[u8]> = Redactor::secrets_in(&env).collect();
            let departed: Vec<&[u8]> = Redactor::secrets_in(env_before)
                .filter(|secret| !kept.contains(secret))
                .collect();
            Arc::make_mut(&mut session.seen_secrets).remember(departed);
            if unchanged {
                return before;
            }
            redactor_over(
                &session.seen_secrets,
                &env,
                Redactor::secrets_in(env_before),
            )
        }
        TaintLevel::TrustedLocal => Redactor::default(),
    }
}

fn write_spill_file(bytes: &[u8], ext: &str) -> Option<String> {
    let path = shell_kernel::spill::write(bytes, ext).ok()?;
    Some(format!("spill://{}", path.display()))
}

struct Seat(Arc<AtomicUsize>);

impl Seat {
    fn take(open: &Arc<AtomicUsize>) -> Option<Self> {
        open.try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < MAX_CONNECTIONS).then_some(n + 1)
        })
        .ok()
        .map(|_| Self(Arc::clone(open)))
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn transient_accept(error: &std::io::Error) -> bool {
    use nix::errno::Errno;
    matches!(
        error.raw_os_error().map(Errno::from_raw),
        Some(
            Errno::EMFILE
                | Errno::ENFILE
                | Errno::ENOMEM
                | Errno::ENOBUFS
                | Errno::ECONNABORTED
                | Errno::EINTR
                | Errno::EPROTO
        )
    )
}

#[derive(Clone)]
pub struct RpcServer {
    sessions: Sessions,
    next_id: Arc<AtomicU64>,
}

impl Default for RpcServer {
    fn default() -> Self {
        Self::new()
    }
}

impl RpcServer {
    pub fn new() -> Self {
        LazyLock::force(&PROCESS_SECRETS);
        Self {
            sessions: Arc::new(Registry {
                slots: Mutex::new(Table::default()),
                freed: Condvar::new(),
            }),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn serve_stdio(&self) -> Result<(), StructuredDiagnostic> {
        self.sweep();
        let stdin = std::io::stdin();
        self.serve_stream(stdin.lock(), std::io::stdout())
    }

    pub fn serve_socket(&self, socket_path: &Path) -> Result<(), StructuredDiagnostic> {
        self.sweep();
        let bound = socket::bind_private(socket_path)?;
        let open = Arc::new(AtomicUsize::new(0));
        for stream in bound.listener.incoming() {
            let stream = match stream {
                Ok(stream) => stream,
                Err(e) if transient_accept(&e) => {
                    eprintln!("koa: accept failed, continuing: {e}");
                    thread::sleep(ACCEPT_BACKOFF);
                    continue;
                }
                Err(e) => return Err(io_err(Code::SocketAccept)(e)),
            };
            if !socket::same_user(&stream) {
                continue;
            }
            let Some(seat) = Seat::take(&open) else {
                continue;
            };
            let server = self.clone();
            let spawned = thread::Builder::new().stack_size(STACK).spawn(move || {
                let _seat = seat;
                if let Ok(peer) = stream.try_clone() {
                    let _ = server.serve_stream(BufReader::new(peer), stream);
                }
            });
            if let Err(e) = spawned {
                eprintln!("koa: cannot start a connection thread, dropping the connection: {e}");
                thread::sleep(ACCEPT_BACKOFF);
            }
        }
        Ok(())
    }

    fn serve_stream<R, W>(&self, reader: R, writer: W) -> Result<(), StructuredDiagnostic>
    where
        R: BufRead,
        W: Write + Send + 'static,
    {
        let writer: Writer = Arc::new(Port {
            out: Mutex::new(Out {
                sink: Box::new(writer),
                buf: Vec::with_capacity(FLUSH_AT + 4096),
                wire: Wire::Idle,
            }),
            armed: Condvar::new(),
        });
        let (tx, rx) = mpsc::channel::<Parsed>();
        let server = self.clone();
        let dispatcher = thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || server.dispatch(rx, &writer))
            .map_err(io_err(Code::RpcThread))?;
        let read = read_requests(reader, &tx);
        drop(tx);
        let served = dispatcher
            .join()
            .unwrap_or_else(|_| Err(diag(Code::RpcThread, "request dispatcher panicked")));
        served.and(read)
    }

    fn dispatch(&self, rx: Receiver<Parsed>, writer: &Writer) -> Result<(), StructuredDiagnostic> {
        let (tx, jobs) = mpsc::channel::<Queued>();
        let worker = {
            let sessions = Arc::clone(&self.sessions);
            let writer = Arc::clone(writer);
            thread::Builder::new()
                .stack_size(STACK)
                .spawn(move || run_jobs(jobs, &sessions, &writer))
                .map_err(io_err(Code::RpcThread))?
        };
        let flusher = {
            let writer = Arc::clone(writer);
            thread::Builder::new().spawn(move || trickle(&writer))
        };
        let flusher = match flusher {
            Ok(flusher) => flusher,
            Err(e) => {
                drop(tx);
                let _ = worker.join();
                return Err(io_err(Code::RpcThread)(e));
            }
        };
        let served =
            rx.iter()
                .take_while(|_| !is_closed(writer))
                .try_for_each(|parsed| match parsed {
                    Ok(Incoming::Exec(Ok(job))) => self.handle_exec(*job, writer, &tx),
                    Ok(Incoming::Exec(Err((id, diag)))) => respond(writer, id.as_ref(), Err(diag)),
                    Ok(Incoming::Other(req)) => self.handle_request(req, writer),
                    Err(diag) => respond(writer, None, Err(diag)),
                });
        drop(tx);
        let _ = worker.join();
        close(writer);
        let _ = flusher.join();
        served
    }

    fn handle_request(&self, req: RpcRequest, writer: &Writer) -> Result<(), StructuredDiagnostic> {
        match req.method.as_str() {
            "session.create" => self.params_call(req, writer, Self::create),
            "session.fork" => self.params_call(req, writer, Self::fork),
            "session.snapshot" => self.params_call(req, writer, Self::snapshot),
            "session.restore" => self.params_call(req, writer, Self::restore),
            "session.schemas" => {
                let schemas = catalog().map(schema_json).collect::<Vec<_>>();
                respond(
                    writer,
                    req.id.as_ref(),
                    Ok(serde_json::json!({ "schemas": schemas })),
                )
            }
            other => respond(
                writer,
                req.id.as_ref(),
                Err(diag(Code::RpcMethod, format!("unknown method `{other}`"))),
            ),
        }
    }

    fn params_call<T, F>(
        &self,
        req: RpcRequest,
        writer: &Writer,
        f: F,
    ) -> Result<(), StructuredDiagnostic>
    where
        T: serde::de::DeserializeOwned,
        F: FnOnce(&Self, T) -> Result<serde_json::Value, StructuredDiagnostic>,
    {
        let result = parse_params::<T>(req.params).and_then(|params| f(self, params));
        respond(writer, req.id.as_ref(), result)
    }

    fn register(&self, session: Session) -> serde_json::Value {
        let mut table = lock(&self.sessions);
        let sid = loop {
            let sid = format!("sess-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
            if let btree_map::Entry::Vacant(vacant) = table.entries.entry(sid.clone()) {
                vacant.insert(Entry::ready(session));
                break sid;
            }
        };
        drop(table);
        serde_json::json!({ "session_id": sid, "landlock_abi": probe_landlock_abi() })
    }

    fn create(&self, params: CreateParams) -> Result<serde_json::Value, StructuredDiagnostic> {
        Ok(self.register(new_session(None, params.policy.as_ref())?))
    }

    fn fork(&self, params: ForkParams) -> Result<serde_json::Value, StructuredDiagnostic> {
        let forked = self.with_session(&params.session_id, |session| {
            Ok(if params.isolated {
                session.fork_isolated(params.session_id.clone())
            } else {
                session.fork_detached()
            })
        })?;
        Ok(self.register(forked))
    }

    fn snapshot(&self, params: SessionIdParams) -> Result<serde_json::Value, StructuredDiagnostic> {
        let (snapshot, held) = self.with_session(&params.session_id, |session| {
            Ok((session.snapshot(), held_secrets(session)))
        })?;
        let mut value =
            serde_json::to_value(&snapshot).map_err(|e| diag(Code::Snapshot, e.to_string()))?;
        if let Some(held) = held {
            held.redactor().json(&mut value);
        }
        Ok(serde_json::json!({ "snapshot": value.to_string() }))
    }

    fn restore(&self, params: RestoreParams) -> Result<serde_json::Value, StructuredDiagnostic> {
        let snapshot = serde_json::from_str(&params.snapshot)
            .map_err(|e| diag(Code::Restore, e.to_string()))?;
        let session = confine(Session::restore(snapshot), params.policy.as_ref())?;
        Ok(self.register(session))
    }

    fn with_session<T>(
        &self,
        id: &str,
        f: impl FnOnce(&mut Session) -> Result<T, StructuredDiagnostic>,
    ) -> Result<T, StructuredDiagnostic> {
        let mut slots = lock_ready(&self.sessions, id);
        f(ready(&mut slots, id)?)
    }

    fn handle_exec(
        &self,
        job: Job,
        writer: &Writer,
        tx: &Sender<Queued>,
    ) -> Result<(), StructuredDiagnostic> {
        let ticket = match self.reserve(&job.params) {
            Ok(ticket) => ticket,
            Err(diag) => return respond(writer, job.id.as_ref(), Err(diag)),
        };
        tx.send(Queued { job, ticket })
            .map_err(|_| diag(Code::RpcWrite, "exec worker is gone"))
    }

    fn reserve(&self, params: &ExecParams) -> Result<Ticket, StructuredDiagnostic> {
        let key = &params.session_id;
        let mut table = lock(&self.sessions);
        let entry = match table.entries.entry(key.clone()) {
            btree_map::Entry::Occupied(occupied) => occupied.into_mut(),
            btree_map::Entry::Vacant(vacant) if params.auto_create => {
                let session = new_session(params.initial_cwd.as_deref(), params.policy.as_ref())?;
                vacant.insert(Entry::ready(session))
            }
            btree_map::Entry::Vacant(_) => return Err(not_found(key)),
        };
        if entry.pending == 0
            && matches!(&entry.slot, Slot::Running(run) if run.phase == Phase::Abandoned)
        {
            return Err(busy(key));
        }
        entry.pending += 1;
        Ok(Ticket {
            sessions: Arc::clone(&self.sessions),
            key: key.clone(),
        })
    }

    fn sweep(&self) {
        if let Ok(cwd) = std::env::current_dir() {
            let _ = shell_kernel::sweep_orphans(&cwd);
        }
        let _ = shell_kernel::spill::sweep_stale(SPILL_MAX_AGE);
        let sessions = Arc::clone(&self.sessions);
        let _ = thread::Builder::new().spawn(move || {
            loop {
                thread::sleep(REAPER_INTERVAL);
                let _ = shell_kernel::spill::sweep_stale(SPILL_MAX_AGE);
                let mut table = lock(&sessions);
                table.entries.retain(|_, entry| {
                    entry.pending > 0
                        || !matches!(&entry.slot, Slot::Ready(session) if session.is_expired())
                });
                loop {
                    let before = table.entries.len();
                    let active: HashSet<String> = table.entries.keys().cloned().collect();
                    table.entries.retain(|_, entry| {
                        entry.pending > 0
                            || !matches!(&entry.slot, Slot::Ready(session)
                                if session.isolation.as_ref().is_some_and(|i| !active.contains(&i.parent_id)))
                    });
                    if table.entries.len() == before {
                        break;
                    }
                }
            }
        });
    }
}

enum Admission {
    Run {
        session: Box<Session>,
        program: Program,
        kill: KillSwitch,
        lease: Lease,
    },
    Reject(StructuredDiagnostic),
    Blocked(String, Option<HeldSecrets>),
}

fn exec_request(req: RpcRequest) -> Result<Box<Job>, Rejected> {
    match parse_params::<ExecParams>(req.params) {
        Ok(params) => {
            let program = shell_syntax::parse(&params.command);
            Ok(Box::new(Job {
                id: req.id,
                params,
                program,
            }))
        }
        Err(diag) => Err((req.id, diag)),
    }
}

enum Frame {
    Request,
    Oversize,
    End,
}

fn read_frame<R: BufRead>(reader: &mut R, frame: &mut Vec<u8>) -> std::io::Result<Frame> {
    frame.clear();
    let mut oversize = false;
    let mut seen = false;
    loop {
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            return Ok(match (seen, oversize) {
                (false, _) => Frame::End,
                (true, true) => Frame::Oversize,
                (true, false) => Frame::Request,
            });
        }
        seen = true;
        let end = chunk.iter().position(|&b| b == b'\n');
        let take = end.unwrap_or(chunk.len());
        if !oversize {
            if frame.len() + take > MAX_FRAME {
                oversize = true;
                *frame = Vec::new();
            } else {
                frame.extend_from_slice(&chunk[..take]);
            }
        }
        reader.consume(end.map_or(take, |at| at + 1));
        if end.is_some() {
            return Ok(if oversize {
                Frame::Oversize
            } else {
                Frame::Request
            });
        }
    }
}

fn parse_frame(frame: &[u8]) -> Option<Parsed> {
    let parsed = match std::str::from_utf8(frame) {
        Ok(text) => text.trim(),
        Err(e) => {
            return Some(Err(diag(
                Code::RpcParse,
                format!("request is not valid UTF-8: {e}"),
            )));
        }
    };
    if parsed.is_empty() {
        return None;
    }
    Some(
        serde_json::from_str::<RpcRequest>(parsed)
            .map(|req| match req.method.as_str() {
                "exec" => Incoming::Exec(exec_request(req)),
                _ => Incoming::Other(req),
            })
            .map_err(|e| diag(Code::RpcParse, e.to_string())),
    )
}

fn read_requests<R: BufRead>(
    mut reader: R,
    tx: &Sender<Parsed>,
) -> Result<(), StructuredDiagnostic> {
    let mut frame = Vec::new();
    loop {
        let parsed = match read_frame(&mut reader, &mut frame).map_err(io_err(Code::RpcRead))? {
            Frame::End => return Ok(()),
            Frame::Oversize => Some(Err(diag(
                Code::RpcFrame,
                format!("request frame exceeds {MAX_FRAME} bytes"),
            ))),
            Frame::Request => parse_frame(&frame),
        };
        if frame.capacity() > RETAINED_FRAME {
            frame = Vec::new();
        }
        if let Some(parsed) = parsed
            && tx.send(parsed).is_err()
        {
            return Ok(());
        }
    }
}

fn new_session(
    cwd: Option<&str>,
    ceiling: Option<&SandboxPolicy>,
) -> Result<Session, StructuredDiagnostic> {
    let mut session = Session::new(false)?;
    if let Some(dir) = cwd.map(PathBuf::from).filter(|dir| dir.is_dir()) {
        session.start_in(dir);
    }
    confine(session, ceiling)
}

fn confine(
    mut session: Session,
    ceiling: Option<&SandboxPolicy>,
) -> Result<Session, StructuredDiagnostic> {
    if let Some(name) = Name::parse("KOA_SOCK") {
        let _ = session.vars.unset(&name);
    }
    if let Some(ceiling) = ceiling {
        session.pin_ceiling(ceiling)?;
    }
    Ok(session)
}

fn take(sessions: &Sessions, key: &str) -> Result<(Box<Session>, Lease), StructuredDiagnostic> {
    let mut table = lock(sessions);
    let entry = table.entries.get_mut(key).ok_or_else(|| not_found(key))?;
    if !matches!(entry.slot, Slot::Ready(_)) {
        return Err(busy(key));
    }
    entry.runs += 1;
    let run = Run {
        number: entry.runs,
        phase: Phase::Running,
    };
    let Slot::Ready(session) = std::mem::replace(&mut entry.slot, Slot::Running(run)) else {
        return Err(busy(key));
    };
    let lease = Lease {
        sessions: Arc::clone(sessions),
        key: key.to_string(),
        run: run.number,
    };
    Ok((session, lease))
}

fn vet(
    session: &mut Session,
    params: &ExecParams,
    parsed: Result<Program, SyntaxError>,
) -> Result<Program, Admission> {
    session.touch();
    session.mutated_files.clear();
    session.read_files.clear();
    session.clear_exit();
    session.kill.reset();
    let parsed = if session.aliases.is_empty() {
        parsed
    } else {
        session.parse(&params.command)
    };
    let program = parsed.map_err(|err| Admission::Reject(err.into()))?;
    session
        .narrow_sandbox(params.policy.as_ref())
        .map_err(|diag| Admission::Blocked(diag.message, held_secrets(session)))?;
    let sandbox = session.sandbox.clone();
    session.reconcile_descriptors(&sandbox);
    if let Some(reason) = check_policy(session, &program, &sandbox) {
        return Err(Admission::Blocked(reason, held_secrets(session)));
    }
    session
        .install_policy(sandbox)
        .map_err(|diag| Admission::Blocked(diag.message, held_secrets(session)))?;
    Ok(program)
}

fn admit(
    sessions: &Sessions,
    params: &ExecParams,
    parsed: Result<Program, SyntaxError>,
) -> Admission {
    let (mut session, lease) = match take(sessions, &params.session_id) {
        Ok(taken) => taken,
        Err(diag) => return Admission::Reject(diag),
    };
    match vet(&mut session, params, parsed) {
        Ok(program) => Admission::Run {
            kill: session.kill.clone(),
            session,
            program,
            lease,
        },
        Err(refused) => {
            lease.finish(session);
            refused
        }
    }
}

fn blocked(
    call: Call,
    params: &ExecParams,
    started: Instant,
    reason: String,
) -> Result<(), StructuredDiagnostic> {
    call.send(&RpcEvent::PolicyBlocked {
        id: call.id,
        reason,
        command: params.command.clone(),
    })?;
    call.send_now(&completed_event(
        call.id,
        Status::FAILURE,
        started,
        Touched::default(),
        false,
        None,
    ))
}

fn watch(lease: &Lease, ms: u64, done: &Receiver<()>, kill: impl FnOnce()) -> bool {
    let expired = |wait| matches!(done.recv_timeout(wait), Err(RecvTimeoutError::Timeout));
    expired(Duration::from_millis(ms))
        && lease.advance(Phase::Running, Phase::Killing, kill)
        && expired(KILL_GRACE)
        && lease.advance(Phase::Killing, Phase::Abandoned, || ())
}

fn spawn_watchdog(
    writer: Writer,
    lease: Lease,
    id: Option<serde_json::Value>,
    ms: u64,
    started: Instant,
    kill: KillSwitch,
) -> Result<Sender<()>, std::io::Error> {
    let (done_tx, done_rx) = mpsc::channel();
    thread::Builder::new()
        .spawn(move || {
            if watch(&lease, ms, &done_rx, || kill.kill()) {
                let event = completed_event(
                    id.as_ref(),
                    Status::KILLED,
                    started,
                    Touched::default(),
                    false,
                    None,
                );
                let _ = send_now(&writer, &event);
            }
        })
        .map(|_| done_tx)
}

fn run_jobs(rx: Receiver<Queued>, sessions: &Sessions, writer: &Writer) {
    let pid = std::process::id();
    let mut next = rx.recv().ok();
    while let Some(queued) = next {
        next = rx.try_recv().ok();
        if is_closed(writer) {
            drop(queued);
        } else if run_job(queued, sessions, writer, pid, next.is_some()).is_err() {
            close(writer);
        }
        if next.is_none() {
            let _ = flush(writer);
            next = rx.recv().ok();
        }
    }
}

fn run_job(
    queued: Queued,
    sessions: &Sessions,
    writer: &Writer,
    pid: u32,
    backlog: bool,
) -> Result<(), StructuredDiagnostic> {
    let Queued {
        job: Job {
            id,
            params,
            program,
        },
        ticket,
    } = queued;
    let admission = admit(sessions, &params, program);
    drop(ticket);
    let started = Instant::now();
    let call = Call {
        writer,
        id: id.as_ref(),
    };
    let (mut session, program, kill, lease) = match admission {
        Admission::Run {
            session,
            program,
            kill,
            lease,
        } => (session, program, kill, lease),
        Admission::Reject(diag) => return respond(writer, id.as_ref(), Err(diag)),
        Admission::Blocked(reason, held) => {
            let reason = match held {
                Some(held) => held.redactor().text(&reason).into_owned(),
                None => reason,
            };
            return blocked(call, &params, started, reason);
        }
    };
    let done = match params
        .timeout_ms
        .map(|ms| {
            spawn_watchdog(
                Arc::clone(writer),
                lease.clone(),
                id.clone(),
                ms,
                started,
                kill,
            )
        })
        .transpose()
    {
        Ok(done) => done,
        Err(e) => {
            lease.finish(session);
            return Err(io_err(Code::RpcThread)(e));
        }
    };
    let env_before = session.vars.environment();
    let secrets_before = redactor_over(&session.seen_secrets, &env_before, std::iter::empty());
    let ran = run_captured(
        &mut session,
        &program,
        &params,
        call,
        pid,
        backlog,
        &secrets_before,
    );
    if let Some(done) = done {
        let _ = done.send(());
    }
    let redactor = remember_secrets(&mut session, &env_before, secrets_before);
    let (code, out) = match ran {
        Ok(ran) => ran,
        Err(err) => {
            lease.finish(session);
            return Err(err);
        }
    };
    let mut touched = Touched::take(&mut session);
    touched.redact(&redactor);
    let exit_code = match lease.finish(session) {
        Phase::Abandoned => return Ok(()),
        Phase::Killing => Status::KILLED,
        Phase::Running => code,
    };
    let summary = send_output(call, &params, out, &redactor, exit_code)?;
    call.send(&completed_event(
        call.id,
        summary.exit_code,
        started,
        touched,
        summary.truncated,
        summary.spill_uri,
    ))
}

fn run_captured(
    session: &mut Session,
    program: &Program,
    params: &ExecParams,
    call: Call,
    pid: u32,
    backlog: bool,
    secrets_before: &Redactor,
) -> Result<(Status, RunOutput), StructuredDiagnostic> {
    let cwd = session.cwd.to_string_lossy();
    let cwd = match session.taint {
        TaintLevel::UntrustedExternal => secrets_before.text(&cwd).into_owned(),
        TaintLevel::TrustedLocal => cwd.into_owned(),
    };
    call.send(&RpcEvent::ProcessSpawned {
        id: call.id,
        pid,
        argv: vec![params.command.clone()],
        cwd,
    })?;
    if backlog {
        arm(call.writer);
    } else {
        flush(call.writer)?;
    }
    let (chunks_tx, chunks_rx) = mpsc::channel::<Chunk>();
    let code = {
        let sink = Base::capture(chunks_tx);
        run_program(session, program, &sink)
    };
    Ok((code, collect_chunks(chunks_rx)))
}

fn collect_chunks(rx: Receiver<Chunk>) -> RunOutput {
    let mut out = RunOutput::default();
    for chunk in rx {
        match chunk {
            Chunk::Stdout(bytes) => out.stdout.push(&bytes),
            Chunk::Stderr(bytes) => out.stderr.push(&bytes),
            Chunk::Batch(batch) => out.batches.push(batch),
            Chunk::Diag(diag) => out.stderr.push(format!("{diag}\n").as_bytes()),
        }
    }
    out
}

const MUTATING_COMMANDS: [&str; 8] = [
    "rm", "mv", "cp", "mkdir", "touch", "chmod", "chown", "patch",
];
const RUNS_PROGRAMS: [&str; 2] = ["find", "env"];
const DYNAMIC_COMMANDS: [&str; 3] = ["eval", "source", "."];

fn check_policy(
    session: &mut Session,
    program: &Program,
    policy: &SandboxPolicy,
) -> Option<String> {
    if !policy.restricted() {
        return None;
    }
    if let Err(reason) = policy.enforceable() {
        return Some(reason);
    }
    let defined = defined_functions(program);
    walk_items(&program.items, &mut |node| match node {
        Node::Command(simple) => check_command(session, simple, policy, &defined),
        Node::Redirections(redirs) => check_redirections(session, redirs, policy),
    })
    .break_value()
}

fn check_redirections(
    session: &mut Session,
    redirs: &[Redirection],
    policy: &SandboxPolicy,
) -> ControlFlow<String> {
    for redir in redirs.iter().filter(|r| writes_file(r)) {
        if policy.dry_run {
            return ControlFlow::Break("file redirection blocked in dry_run mode".to_string());
        }
        if !policy.writable_paths.is_empty() {
            let target =
                match expand_words_without_effects(session, std::slice::from_ref(&redir.target)) {
                    Ok(words) => words.concat(),
                    Err(reason) => return unexpandable(reason),
                };
            check_path(session, &target, "write to", policy)?;
        }
    }
    ControlFlow::Continue(())
}

fn defined_functions(program: &Program) -> HashSet<String> {
    program
        .items
        .iter()
        .flat_map(|item| &item.pipeline.commands)
        .filter_map(|command| match command {
            Command::Function(def) => Some(def.name.to_string()),
            _ => None,
        })
        .collect()
}

fn static_text(word: &Word) -> Option<String> {
    fn part(piece: &WordPart, out: &mut String) -> bool {
        match piece {
            WordPart::Literal { text, .. } | WordPart::SingleQuoted { text, .. } => {
                out.push_str(text);
                true
            }
            WordPart::Escaped { ch, .. } => {
                out.push(*ch);
                true
            }
            WordPart::DoubleQuoted { parts, .. } => parts.iter().all(|p| part(p, out)),
            _ => false,
        }
    }
    let mut text = String::new();
    word.parts
        .iter()
        .all(|p| part(p, &mut text))
        .then_some(text)
}

fn unvouched_command(
    session: &Session,
    simple: &SimpleCommand,
    defined: &HashSet<String>,
) -> Option<String> {
    let mut words = simple.words.iter();
    loop {
        let word = words.next()?;
        let Some(name) = static_text(word) else {
            return Some("a command whose name is only known at run time".to_string());
        };
        match name.as_str() {
            "command" | "builtin" | "exec" | "-p" => continue,
            _ => {
                let known = lookup(&name).is_some()
                    || defined.contains(&name)
                    || session.function(&name).is_some();
                if !known {
                    return Some(format!("external program `{name}`"));
                }
                let rest: Option<Vec<String>> = words.map(static_text).collect();
                let runs_programs = RUNS_PROGRAMS.contains(&name.as_str());
                return match rest {
                    Some(args) if would_defer(&name, &args) => Some(format!(
                        "`{name}` with an option koa leaves to the real program"
                    )),
                    None if runs_programs => {
                        Some(format!("`{name}` with arguments only known at run time"))
                    }
                    _ => None,
                };
            }
        }
    }
}

fn check_command(
    session: &mut Session,
    simple: &SimpleCommand,
    policy: &SandboxPolicy,
    defined: &HashSet<String>,
) -> ControlFlow<String> {
    if policy.dry_run
        && let Some(what) = unvouched_command(session, simple, defined)
    {
        return ControlFlow::Break(format!(
            "{what} cannot be vouched for in dry_run mode; only koa builtins and shell functions run"
        ));
    }
    let args = match expand_words_without_effects(session, &simple.words) {
        Ok(args) => args,
        Err(reason) => return unexpandable(reason),
    };
    let mut rest = args.as_slice();
    while let Some((first, tail)) = rest.split_first()
        && (first == "command" || first == "builtin" || first == "exec")
    {
        rest = tail.strip_prefix(&["-p".to_string()]).unwrap_or(tail);
    }
    let prog = rest.first().map(String::as_str).unwrap_or("");

    if policy.dry_run {
        let operands = rest.get(1..).unwrap_or_default();
        if would_defer(prog, operands) {
            return ControlFlow::Break(format!(
                "`{prog}` with an option koa leaves to the real program cannot be vouched for in dry_run mode; only koa builtins and shell functions run"
            ));
        }
        if let Some(refusal) = dry_run_read_refusal(session, prog, operands) {
            return ControlFlow::Break(format!("{refusal}; blocked by dry_run"));
        }
        if runs_system_program_on_text(prog, operands) {
            return ControlFlow::Break(format!(
                "`{prog}` runs the real program on text input and cannot be vouched for in dry_run mode; only koa builtins and shell functions run"
            ));
        }
    }
    if DYNAMIC_COMMANDS.contains(&prog) {
        return ControlFlow::Break(format!(
            "`{prog}` runs code that policy cannot check; blocked by dry_run/allow_network/writable_paths"
        ));
    }
    if !policy.allow_network && NETWORK_COMMANDS.contains(&prog) {
        return ControlFlow::Break(format!("network command `{prog}` blocked by policy"));
    }
    let mutating = MUTATING_COMMANDS.contains(&prog);
    if policy.dry_run && mutating {
        return ControlFlow::Break(format!(
            "mutating operation `{prog}` blocked in dry_run mode"
        ));
    }
    check_redirections(session, &simple.redirections, policy)?;
    if mutating && !policy.writable_paths.is_empty() {
        for arg in rest.iter().skip(1).filter(|a| !a.starts_with('-')) {
            check_path(session, arg, "mutation of", policy)?;
        }
    }
    ControlFlow::Continue(())
}

fn unexpandable(reason: String) -> ControlFlow<String> {
    ControlFlow::Break(format!("{reason}; policy cannot check the command"))
}

fn check_path(
    session: &Session,
    raw: &str,
    verb: &str,
    policy: &SandboxPolicy,
) -> ControlFlow<String> {
    let target = session.cwd.join(raw);
    if policy.permits_write(&target) {
        ControlFlow::Continue(())
    } else {
        ControlFlow::Break(format!(
            "{verb} `{}` outside writable_paths",
            target.display()
        ))
    }
}

#[derive(Default)]
struct Captured {
    bytes: Vec<u8>,
    clipped: bool,
}

impl Captured {
    fn push(&mut self, bytes: &[u8]) {
        let room = CAPTURE_MAX.saturating_sub(self.bytes.len());
        self.bytes
            .extend_from_slice(&bytes[..bytes.len().min(room)]);
        self.clipped |= bytes.len() > room;
    }

    fn redact(&mut self, redactor: &Redactor) {
        if !redactor.is_empty() {
            self.bytes = redactor.bytes(std::mem::take(&mut self.bytes));
        }
        if self.clipped {
            let kept = self.bytes.len().saturating_sub(redactor.overhang());
            self.bytes.truncate(kept);
            self.bytes
                .extend_from_slice(shell_kernel::spill::TRUNCATED.as_bytes());
        }
    }
}

#[derive(Default)]
struct RunOutput {
    batches: Vec<RecordBatch>,
    stdout: Captured,
    stderr: Captured,
}

impl RunOutput {
    fn redact(&mut self, redactor: &Redactor) {
        if !redactor.is_empty() {
            self.batches.iter_mut().for_each(|b| b.redact(redactor));
        }
        self.stdout.redact(redactor);
        self.stderr.redact(redactor);
    }
}

struct OutputSummary {
    exit_code: Status,
    truncated: bool,
    spill_uri: Option<String>,
}

impl OutputSummary {
    fn spill(&mut self, write: impl FnOnce() -> Option<String>) {
        self.truncated = true;
        if self.spill_uri.is_none() {
            self.spill_uri = write();
        }
    }
}

enum Budget {
    Within {
        used: usize,
        kept: usize,
    },
    Spilling {
        kept: usize,
        buf: String,
        full: bool,
    },
}

impl Budget {
    fn kept(&self) -> usize {
        match self {
            Self::Within { kept, .. } | Self::Spilling { kept, .. } => *kept,
        }
    }

    fn admit(&mut self, records: &Records, line: &str, max: usize) {
        if let Self::Within { used, kept } = *self
            && used + line.len() + 1 > max
        {
            let mut spilling = Self::Spilling {
                kept,
                buf: String::new(),
                full: false,
            };
            for earlier in records.json_lines().take(kept) {
                spilling.spill_line(&earlier);
            }
            *self = spilling;
        }
        match self {
            Self::Within { used, kept } => {
                *used += line.len() + 1;
                *kept += 1;
            }
            Self::Spilling { .. } => self.spill_line(line),
        }
    }

    fn spill_line(&mut self, line: &str) {
        let Self::Spilling { buf, full, .. } = self else {
            return;
        };
        if *full {
            return;
        }
        if buf.len() + line.len() + 1 > CAPTURE_MAX {
            *full = true;
            buf.push_str(shell_kernel::spill::TRUNCATED);
            return;
        }
        buf.push_str(line);
        buf.push('\n');
    }
}

fn send_output(
    call: Call,
    params: &ExecParams,
    mut out: RunOutput,
    redactor: &Redactor,
    exit_code: Status,
) -> Result<OutputSummary, StructuredDiagnostic> {
    out.redact(redactor);
    let mut summary = OutputSummary {
        exit_code,
        truncated: out.stdout.clipped || out.stderr.clipped,
        spill_uri: None,
    };
    let max = params.max_output_bytes.unwrap_or(usize::MAX);
    send_records(call, params, &out.batches, max, redactor, &mut summary)?;
    // Chunks are merged per kind, so notices like "running the real ls" must be sent before the output they announce.
    if !out.stderr.bytes.is_empty() {
        let text = String::from_utf8_lossy(&out.stderr.bytes).into_owned();
        call.send(&call.chunk(Payload::Stderr(text)))?;
    }
    send_stdout(call, params, &out.stdout.bytes, max, &mut summary)?;
    Ok(summary)
}

fn send_records(
    call: Call,
    params: &ExecParams,
    batches: &[RecordBatch],
    max: usize,
    redactor: &Redactor,
    summary: &mut OutputSummary,
) -> Result<(), StructuredDiagnostic> {
    let records = Records::of(batches);
    if records.is_empty() {
        return Ok(());
    }
    let mut budget = Budget::Within { used: 0, kept: 0 };
    for line in records.json_lines() {
        if fire_rule(call, &params.stream_rules, &line)? {
            summary.exit_code = Status::FAILURE;
            break;
        }
        budget.admit(&records, &line, max);
    }
    let kept = budget.kept();
    if let Budget::Spilling { buf, .. } = &budget {
        summary.spill(|| write_spill_file(buf.as_bytes(), "ndjson"));
    }
    if kept == 0 {
        return Ok(());
    }
    let payload = match params.format {
        OutputFormat::Compact => {
            let sigil = batch_to_compact_sigil(&RecordBatch::merged(batches, kept));
            Payload::Compact(redactor.joined_rows(sigil))
        }
        OutputFormat::Text => {
            let mut text = Vec::new();
            let mut left = kept;
            for batch in batches {
                if left == 0 {
                    break;
                }
                let mut batch = batch.clone();
                batch.truncate_rows(left);
                left -= batch.nrows();
                Value::from_batch(batch).render_tty(&mut text, false, None);
            }
            Payload::Stdout(redactor.joined_rows(String::from_utf8_lossy(&text).into_owned()))
        }
        OutputFormat::Json => Payload::Records(records.take(kept)),
    };
    call.send(&call.chunk(payload))
}

fn send_stdout(
    call: Call,
    params: &ExecParams,
    bytes: &[u8],
    max: usize,
    summary: &mut OutputSummary,
) -> Result<(), StructuredDiagnostic> {
    if bytes.is_empty() {
        return Ok(());
    }
    for line in String::from_utf8_lossy(bytes).lines() {
        if fire_rule(call, &params.stream_rules, line)? {
            summary.exit_code = Status::FAILURE;
            return Ok(());
        }
    }
    let kept = if bytes.len() > max {
        summary.spill(|| write_spill_file(bytes, "log"));
        &bytes[..max]
    } else {
        bytes
    };
    if kept.is_empty() {
        return Ok(());
    }
    call.send(&call.chunk(Payload::Stdout(String::from_utf8_lossy(kept).into_owned())))
}

#[cfg(test)]
mod output_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn exec_params(session_id: &str) -> ExecParams {
        serde_json::from_value(serde_json::json!({"session_id": session_id, "command": "true"}))
            .unwrap()
    }

    fn session_in(server: &RpcServer) -> String {
        let registered = server.register(new_session(None, None).unwrap());
        registered["session_id"].as_str().unwrap().to_string()
    }

    fn reaches_ready_within(server: &RpcServer, sid: &str, wait: Duration) -> bool {
        let (done_tx, done_rx) = mpsc::channel();
        let (server, sid) = (server.clone(), sid.to_string());
        thread::spawn(move || {
            let _ = done_tx.send(server.with_session(&sid, |_| Ok(())).is_ok());
        });
        done_rx.recv_timeout(wait).unwrap_or(false)
    }

    #[test]
    fn dropping_a_queued_job_releases_its_session() {
        let server = RpcServer::new();
        let sid = session_in(&server);
        let ticket = server.reserve(&exec_params(&sid)).unwrap();
        assert!(!reaches_ready_within(
            &server,
            &sid,
            Duration::from_millis(100)
        ));
        drop(ticket);
        assert!(reaches_ready_within(&server, &sid, Duration::from_secs(5)));
    }

    #[test]
    fn a_queued_job_only_holds_its_own_session() {
        let server = RpcServer::new();
        let (queued, other) = (session_in(&server), session_in(&server));
        let _ticket = server.reserve(&exec_params(&queued)).unwrap();
        assert!(reaches_ready_within(
            &server,
            &other,
            Duration::from_secs(5)
        ));
    }

    fn admit_run(server: &RpcServer, sid: &str) -> (Box<Session>, Lease) {
        let params = exec_params(sid);
        let admission = admit(&server.sessions, &params, shell_syntax::parse("true"));
        match admission {
            Admission::Run { session, lease, .. } => (session, lease),
            _ => panic!("the session was not admitted"),
        }
    }

    #[test]
    fn a_watchdog_that_wakes_after_its_run_ended_cannot_kill_the_next_run() {
        let server = RpcServer::new();
        let sid = session_in(&server);
        let (first, stale) = admit_run(&server, &sid);
        assert_eq!(stale.finish(first), Phase::Running);
        let (_second, next) = admit_run(&server, &sid);
        let (_done_tx, done_rx) = mpsc::channel();
        let mut killed = false;
        assert!(!watch(&stale, 0, &done_rx, || killed = true));
        assert!(!killed);
        assert!(!next.advance(Phase::Killing, Phase::Abandoned, || ()));
        assert!(next.advance(Phase::Running, Phase::Killing, || ()));
    }

    #[test]
    fn a_run_that_ends_in_the_grace_period_finishes_as_killed_and_is_not_abandoned() {
        let server = RpcServer::new();
        let sid = session_in(&server);
        let (session, lease) = admit_run(&server, &sid);
        let (done_tx, done_rx) = mpsc::channel();
        assert!(!watch(&lease, 0, &done_rx, || done_tx.send(()).unwrap()));
        assert_eq!(lease.finish(session), Phase::Killing);
    }

    #[test]
    fn a_run_that_outlives_the_grace_period_is_abandoned_and_its_session_reusable() {
        let server = RpcServer::new();
        let sid = session_in(&server);
        let (session, lease) = admit_run(&server, &sid);
        let (_done_tx, done_rx) = mpsc::channel();
        assert!(watch(&lease, 0, &done_rx, || ()));
        assert!(matches!(
            server.reserve(&exec_params(&sid)),
            Err(diag) if diag.code == Code::SessionBusy
        ));
        assert_eq!(lease.finish(session), Phase::Abandoned);
        assert!(reaches_ready_within(&server, &sid, Duration::from_secs(5)));
    }
}
