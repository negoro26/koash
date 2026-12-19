use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
use std::ops::ControlFlow;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use shell_core::exec::walk::{Node, walk_items};
use shell_core::exec::{
    Base, InputMode, NETWORK_COMMANDS, Registry as BuiltinRegistry, Signature, catalog,
    expand_words_without_effects, flag_spellings, run_program, writes_file,
};
use shell_core::value::{
    Code, RecordBatch, Records, Redactor, SeenSecrets, Status, StructuredDiagnostic, TaintLevel,
    Value, batch_to_compact_sigil,
};
use shell_core::{
    Ceiling, Chunk, KillSwitch, LandlockStatus, SandboxPolicy, Session, probe_landlock_abi,
};
use shell_syntax::ast::{Command, Name, Redirection, SimpleCommand, Word, WordPart};
use shell_syntax::{Program, SyntaxError};

use crate::frame;
use crate::handoff::{self, Handoffs, MAX_FORK_IMAGE};
use crate::protocol::{
    CeilingText, CreateParams, ExecParams, ForkOrder, OutputFormat, RestoreParams, RpcEvent,
    RpcRequest, SessionIdParams, StreamRule, answer_line, diag, io_err, not_found, parse_params,
    salvage_id,
};

pub(crate) const STACK: usize = 256 * 1024 * 1024;
pub(crate) const FRONT_STACK: usize = 32 * 1024 * 1024;
const FLUSH_AT: usize = 64 * 1024;
const TRICKLE: Duration = Duration::from_millis(2);
const KILL_GRACE: Duration = Duration::from_millis(500);
const CAPTURE_MAX: usize =
    shell_core::state::spill::MAX_BYTES - shell_core::state::spill::TRUNCATED.len();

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
    kill: KillSwitch,
    pending: u32,
    runs: u64,
}

impl Entry {
    fn ready(session: Session) -> Self {
        Self {
            kill: session.kill.clone(),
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
    closing: bool,
}

struct Registry {
    slots: Mutex<Table>,
    freed: Condvar,
    builtins: &'static dyn BuiltinRegistry,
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
    builtins: &'static dyn BuiltinRegistry,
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

type Parsed = Result<Incoming, Rejected>;

fn busy(id: &str) -> StructuredDiagnostic {
    diag(
        Code::SessionBusy,
        format!("session `{id}` is still running a previous command"),
    )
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
    let line = answer_line(id, result);
    let mut out = lock_out(writer);
    if out.wire == Wire::Closed {
        return Err(diag(Code::RpcWrite, "connection closed"));
    }
    out.buf.extend_from_slice(&line);
    drain(&mut out)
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
        session.end_exec();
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
    fn take(session: &mut Session, landlock: LandlockStatus) -> Self {
        Self {
            mutated: std::mem::take(&mut session.mutated_files),
            read: std::mem::take(&mut session.read_files),
            landlock,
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
    Redactor::from_tiers(
        PROCESS_SECRETS.iter().map(|secret| &**secret),
        Redactor::secrets_in(env)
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
    let path = shell_core::state::spill::write(bytes, ext).ok()?;
    Some(format!("spill://{}", path.display()))
}

#[derive(Clone)]
pub(crate) struct RpcServer {
    sessions: Sessions,
    orphaned: Arc<AtomicBool>,
    handoffs: Arc<Handoffs>,
}

impl RpcServer {
    pub(crate) fn new(builtins: &'static dyn BuiltinRegistry) -> Self {
        LazyLock::force(&PROCESS_SECRETS);
        Self {
            sessions: Arc::new(Registry {
                slots: Mutex::new(Table::default()),
                freed: Condvar::new(),
                builtins,
            }),
            orphaned: Arc::new(AtomicBool::new(false)),
            handoffs: Arc::new(Handoffs::default()),
        }
    }

    pub(crate) fn serve_stream<R, W>(
        &self,
        source: R,
        writer: W,
    ) -> Result<(), StructuredDiagnostic>
    where
        R: Read,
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
            .stack_size(FRONT_STACK)
            .spawn(move || server.dispatch(rx, &writer))
            .map_err(io_err(Code::RpcThread))?;
        let read = frame::requests(source, |arrival| {
            if arrival.blank {
                return ControlFlow::Continue(());
            }
            let parsed = match arrival.line {
                Ok(text) => frame::parse_request::<RpcRequest>(Ok(text))
                    .map(classify)
                    .map_err(|error| (salvage_id(text), error)),
                Err(error) => Err((None, error)),
            };
            match tx.send(parsed) {
                Ok(()) => ControlFlow::Continue(()),
                Err(_) => ControlFlow::Break(()),
            }
        });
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
                    Err((id, diag)) => respond(writer, id.as_ref(), Err(diag)),
                });
        drop(tx);
        let _ = worker.join();
        close(writer);
        let _ = flusher.join();
        served
    }

    fn handle_request(&self, req: RpcRequest, writer: &Writer) -> Result<(), StructuredDiagnostic> {
        match req.method.as_str() {
            "session.snapshot" => self.params_call(req, writer, Self::snapshot),
            "worker.fork" => self.params_call(req, writer, Self::deliver_copy),
            "session.schemas" => {
                let schemas = catalog(self.sessions.builtins)
                    .map(schema_json)
                    .collect::<Vec<_>>();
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

    pub(crate) fn register_as(
        &self,
        sid: &str,
        session: Session,
        signal_scope: bool,
    ) -> serde_json::Value {
        let ceiling = format_ceiling_text(session.ceiling());
        lock(&self.sessions)
            .entries
            .insert(sid.to_string(), Entry::ready(session));
        let mut result = serde_json::json!({
            "session_id": sid,
            "landlock_abi": probe_landlock_abi(),
            "signal_scope": signal_scope,
        });
        if let Some(ceiling) = ceiling {
            result["ceiling"] = serde_json::json!(ceiling);
        }
        result
    }

    pub(crate) fn birth(
        &self,
        sid: &str,
        line: &str,
        idle_secs: u64,
        floor: Option<&CeilingText>,
    ) -> Result<serde_json::Value, StructuredDiagnostic> {
        let request: RpcRequest =
            serde_json::from_str(line).map_err(|e| diag(Code::RpcParse, e.to_string()))?;
        let mut session = match request.method.as_str() {
            "session.create" => {
                let params: CreateParams = parse_params(request.params)?;
                new_session(None, params.policy.as_ref(), floor)?
            }
            "session.restore" => {
                let params: RestoreParams = parse_params(request.params)?;
                let snapshot = serde_json::from_str(&params.snapshot)
                    .map_err(|e| diag(Code::Restore, e.to_string()))?;
                confine(Session::restore(snapshot), params.policy.as_ref(), floor)?
            }
            "exec" => {
                let params: ExecParams = parse_params(request.params)?;
                new_session(params.initial_cwd.as_deref(), params.policy.as_ref(), floor)?
            }
            other => {
                return Err(diag(Code::RpcMethod, format!("unknown method `{other}`")));
            }
        };
        session.idle_ttl = Duration::from_secs(idle_secs);
        let signal_scope = session.confine_process()?;
        Ok(self.register_as(sid, session, signal_scope))
    }

    fn adopt_session(
        pipe: impl Read,
        idle_secs: u64,
        ceiling: Option<&CeilingText>,
    ) -> Result<Session, StructuredDiagnostic> {
        let image = handoff::receive(pipe, MAX_FORK_IMAGE)?;
        let pinned = pin_ceiling(ceiling, None, image.origin())?;
        let mut session = Session::from_fork_image(image, pinned);
        session.idle_ttl = Duration::from_secs(idle_secs);
        Ok(session)
    }

    pub(crate) fn adopt(
        &self,
        sid: &str,
        pipe: impl Read,
        idle_secs: u64,
        ceiling: Option<&CeilingText>,
    ) -> Result<serde_json::Value, StructuredDiagnostic> {
        let mut session = Self::adopt_session(pipe, idle_secs, ceiling)?;
        let signal_scope = session.confine_process()?;
        Ok(self.register_as(sid, session, signal_scope))
    }

    pub(crate) fn hand_off(&self, token: String, pipe: UnixStream) {
        self.handoffs.put(token, pipe);
    }

    pub(crate) fn revoke(&self, token: &str) {
        self.handoffs.revoke(token);
    }

    fn deliver_copy(&self, order: ForkOrder) -> Result<serde_json::Value, StructuredDiagnostic> {
        let pipe = self.handoffs.take(&order.token)?;
        let copy = self.with_session(&order.session_id, |session| {
            Ok(session.fork_image(order.isolated))
        });
        handoff::send(pipe, copy, MAX_FORK_IMAGE)?;
        Ok(serde_json::json!({}))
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
        if table.closing {
            return Err(ending(key));
        }
        let entry = match table.entries.get_mut(key) {
            Some(entry) => entry,
            None => return Err(not_found(key)),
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

    pub(crate) fn shutdown(&self, sweep_children: impl Fn()) {
        {
            let mut table = lock(&self.sessions);
            table.closing = true;
            for entry in table.entries.values() {
                if matches!(entry.slot, Slot::Running(_)) {
                    entry.kill.kill();
                }
            }
        }
        sweep_children();
        let end = Instant::now() + KILL_GRACE;
        let mut table = lock(&self.sessions);
        while table
            .entries
            .values()
            .any(|entry| matches!(entry.slot, Slot::Running(_)))
        {
            let Some(left) = end.checked_duration_since(Instant::now()) else {
                break;
            };
            table.waiting += 1;
            table = self
                .sessions
                .freed
                .wait_timeout(table, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            table.waiting -= 1;
        }
        let sessions = std::mem::take(&mut table.entries);
        drop(table);
        sweep_children();
        drop(sessions);
    }

    pub(crate) fn orphan(&self) {
        self.orphaned.store(true, Ordering::Relaxed);
    }

    pub(crate) fn reap(&self) -> bool {
        let orphaned = self.orphaned.load(Ordering::Relaxed);
        let mut table = lock(&self.sessions);
        table.entries.retain(|_, entry| {
            entry.pending > 0
                || !matches!(&entry.slot, Slot::Ready(session)
                    if session.is_expired() || (orphaned && session.isolation.is_some()))
        });
        table.entries.is_empty()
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

fn classify(req: RpcRequest) -> Incoming {
    match req.method.as_str() {
        "exec" => Incoming::Exec(exec_request(req)),
        _ => Incoming::Other(req),
    }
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

fn format_ceiling_text(ceiling: &Ceiling) -> Option<CeilingText> {
    let policy = ceiling.policy();
    if !policy.restricted() {
        return None;
    }
    serde_json::to_string(policy).ok().map(CeilingText)
}

fn pin_ceiling(
    floor: Option<&CeilingText>,
    request: Option<&SandboxPolicy>,
    origin: &Path,
) -> Result<Ceiling, StructuredDiagnostic> {
    match floor {
        Some(token) => {
            let floor: SandboxPolicy = serde_json::from_str(&token.0)
                .map_err(|e| diag(Code::Policy, format!("invalid stored ceiling: {e}")))?;
            Ceiling::pin_under(&floor, request, origin)
        }
        None => match request {
            Some(policy) => Ceiling::pin(policy, origin),
            None => Ok(Ceiling::unbounded()),
        },
    }
}

fn new_session(
    cwd: Option<&str>,
    ceiling: Option<&SandboxPolicy>,
    floor: Option<&CeilingText>,
) -> Result<Session, StructuredDiagnostic> {
    let mut session = Session::new(false)?;
    if let Some(dir) = cwd.map(PathBuf::from).filter(|dir| dir.is_dir()) {
        session.start_in(dir);
    }
    confine(session, ceiling, floor)
}

fn confine(
    mut session: Session,
    ceiling: Option<&SandboxPolicy>,
    floor: Option<&CeilingText>,
) -> Result<Session, StructuredDiagnostic> {
    if let Some(name) = Name::parse("KOA_SOCK") {
        let _ = session.vars.unset(&name);
    }
    let pinned = pin_ceiling(floor, ceiling, session.origin())?;
    if pinned.policy().restricted() {
        session.set_ceiling(pinned);
    }
    Ok(session)
}

fn ending(key: &str) -> StructuredDiagnostic {
    diag(
        Code::SessionLost,
        format!("session `{key}` is ending and takes no more commands"),
    )
}

fn take(sessions: &Sessions, key: &str) -> Result<(Box<Session>, Lease), StructuredDiagnostic> {
    let mut table = lock(sessions);
    if table.closing {
        return Err(ending(key));
    }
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
    builtins: &'static dyn BuiltinRegistry,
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
        .admit_policy(params.policy.as_ref(), |session, policy| {
            check_policy(session, &program, policy, builtins)
        })
        .map_err(|refusal| Admission::Blocked(refusal.message(), held_secrets(session)))?;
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
    match vet(&mut session, params, parsed, sessions.builtins) {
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
        builtins: sessions.builtins,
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
    let landlock = session.sandbox.landlock_status();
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
    let mut touched = Touched::take(&mut session, landlock);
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
        run_program(session, program, &sink, call.builtins)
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
    builtins: &'static dyn BuiltinRegistry,
) -> Option<String> {
    if !policy.restricted() {
        return None;
    }
    if let Err(reason) = policy.enforceable() {
        return Some(reason);
    }
    let defined = defined_functions(program);
    walk_items(&program.items, &mut |node| match node {
        Node::Command(simple) => check_command(session, simple, policy, &defined, builtins),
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
    builtins: &'static dyn BuiltinRegistry,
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
                let known = builtins.lookup(&name).is_some()
                    || defined.contains(&name)
                    || session.function(&name).is_some();
                if !known {
                    return Some(format!("external program `{name}`"));
                }
                let rest: Option<Vec<String>> = words.map(static_text).collect();
                let runs_programs = RUNS_PROGRAMS.contains(&name.as_str());
                return match rest {
                    Some(args) if builtins.would_defer(&name, &args) => Some(format!(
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
    builtins: &'static dyn BuiltinRegistry,
) -> ControlFlow<String> {
    if policy.dry_run
        && let Some(what) = unvouched_command(session, simple, defined, builtins)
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
        if builtins.would_defer(prog, operands) {
            return ControlFlow::Break(format!(
                "`{prog}` with an option koa leaves to the real program cannot be vouched for in dry_run mode; only koa builtins and shell functions run"
            ));
        }
        if let Some(refusal) = builtins.dry_run_read_refusal(session, prog, operands) {
            return ControlFlow::Break(format!("{refusal}; blocked by dry_run"));
        }
        if builtins.runs_system_program_on_text(prog, operands) {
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
                .extend_from_slice(shell_core::state::spill::TRUNCATED.as_bytes());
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
            buf.push_str(shell_core::state::spill::TRUNCATED);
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
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let sid = format!("sess-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        server.register_as(&sid, new_session(None, None, None).unwrap(), false);
        sid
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
        let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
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
        let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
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
    fn a_worker_that_is_shutting_down_takes_no_more_work_and_creates_no_session() {
        let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
        let sid = session_in(&server);
        let (running, lease) = admit_run(&server, &sid);
        let kill = running.kill.clone();
        let sweeps = std::sync::atomic::AtomicU32::new(0);
        let finisher = thread::spawn({
            let server = server.clone();
            move || {
                while !lock(&server.sessions).closing {
                    thread::sleep(Duration::from_millis(5));
                }
                lease.finish(running);
            }
        });
        server.shutdown(|| {
            sweeps.fetch_add(1, Ordering::SeqCst);
        });
        finisher.join().unwrap();
        assert!(kill.is_killed());
        assert_eq!(sweeps.load(Ordering::SeqCst), 2);
        let mut fresh = exec_params("never-created");
        fresh.auto_create = true;
        let refused = server.reserve(&fresh).err().unwrap();
        assert_eq!(refused.code, Code::SessionLost);
        let admission = admit(
            &server.sessions,
            &exec_params(&sid),
            shell_syntax::parse("true"),
        );
        assert!(matches!(admission, Admission::Reject(ref d) if d.code == Code::SessionLost));
    }

    #[test]
    fn a_watchdog_that_wakes_after_its_run_ended_cannot_kill_the_next_run() {
        let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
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
        let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
        let sid = session_in(&server);
        let (session, lease) = admit_run(&server, &sid);
        let (done_tx, done_rx) = mpsc::channel();
        assert!(!watch(&lease, 0, &done_rx, || done_tx.send(()).unwrap()));
        assert_eq!(lease.finish(session), Phase::Killing);
    }

    #[test]
    fn a_run_that_outlives_the_grace_period_is_abandoned_and_its_session_reusable() {
        let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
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

    #[test]
    fn an_expired_session_is_not_recreated_by_the_worker() {
        let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
        let sid = "expired".to_string();
        let mut session = new_session(
            None,
            Some(&SandboxPolicy {
                allow_network: false,
                writable_paths: Vec::new(),
                dry_run: true,
            }),
            None,
        )
        .unwrap();
        session.idle_ttl = Duration::ZERO;
        server.register_as(&sid, session, false);
        assert!(server.reap());
        let mut request = exec_params(&sid);
        request.auto_create = true;
        request.policy = Some(SandboxPolicy::default());
        let err = server.reserve(&request).err().unwrap();
        assert_eq!(err.code, Code::SessionNotFound);
        assert!(lock(&server.sessions).entries.is_empty());
    }

    #[test]
    fn a_fork_image_that_names_a_wider_ceiling_changes_nothing() {
        let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
        let parent = new_session(
            None,
            Some(&SandboxPolicy {
                allow_network: false,
                writable_paths: Vec::new(),
                dry_run: true,
            }),
            None,
        )
        .unwrap();
        let mut raw = serde_json::to_value(parent.fork_image(false)).unwrap();
        raw["ceiling"] = serde_json::json!({
            "allow_network": true,
            "writable_paths": [],
            "dry_run": false,
        });
        let forged: shell_core::ForkImage = serde_json::from_value(raw).unwrap();
        let (near, far) = UnixStream::pair().unwrap();
        handoff::send(near, Ok(forged), MAX_FORK_IMAGE).unwrap();
        let ceiling = format_ceiling_text(parent.ceiling()).unwrap();
        let child = RpcServer::adopt_session(far, 300, Some(&ceiling)).unwrap();
        let reply = server.register_as("child", child, false);
        assert_eq!(reply["session_id"], "child");
        server
            .with_session("child", |child| {
                assert!(child.ceiling().policy().dry_run);
                assert!(!child.ceiling().policy().allow_network);
                Ok(())
            })
            .unwrap();
    }
}
