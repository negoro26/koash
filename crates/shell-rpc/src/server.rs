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

use shell_core::exec::{
    Base, InputMode, Registry as BuiltinRegistry, Signature, catalog, flag_spellings, run_program,
};
use shell_core::value::{
    Code, Records, Redactor, SeenSecrets, Status, StructuredDiagnostic, TaintLevel,
};
use shell_core::{
    Chunk, Confinement, KillSwitch, LandlockStatus, SandboxPolicy, Session, probe_landlock_abi,
};
use shell_syntax::ast::Name;
use shell_syntax::{Program, SyntaxError};

use crate::frame;
use crate::handoff::{self, Handoffs, MAX_FORK_IMAGE};
use crate::protocol::{
    CeilingText, CreateParams, ExecParams, ForkOrder, RestoreParams, RpcEvent, RpcRequest,
    SessionIdParams, StreamRule, answer_line, diag, io_err, not_found, parse_params, salvage_id,
};

mod output;
mod policy;

use output::{RunOutput, collect_chunks, send_output};
use policy::check_policy;

pub const STACK: usize = 256 * 1024 * 1024;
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
    id: String,
    slot: Slot,
    kill: KillSwitch,
    pending: u32,
    runs: u64,
}

impl Entry {
    fn ready(id: String, session: Session) -> Self {
        Self {
            id,
            kill: session.kill.clone(),
            slot: Slot::Ready(Box::new(session)),
            pending: 0,
            runs: 0,
        }
    }
}

#[derive(Default)]
struct Table {
    entry: Option<Entry>,
    waiting: u32,
    closing: bool,
}

impl Table {
    fn get_mut(&mut self, id: &str) -> Option<&mut Entry> {
        self.entry.as_mut().filter(|entry| entry.id == id)
    }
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
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut table = lock(&self.sessions);
        if let Some(entry) = &mut table.entry {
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
    match table.get_mut(id) {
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

fn lock_ready(sessions: &Sessions) -> MutexGuard<'_, Table> {
    let mut table = lock(sessions);
    while table.entry.as_ref().is_some_and(|entry| {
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
    run: u64,
}

impl Lease {
    fn advance(&self, from: Phase, to: Phase, effect: impl FnOnce()) -> bool {
        let mut table = lock(&self.sessions);
        let moved = match &mut table.entry {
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
        let Some(entry) = &mut table.entry else {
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
        lock(&self.sessions).entry = Some(Entry::ready(sid.to_string(), session));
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
        let mut slots = lock_ready(&self.sessions);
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
        let entry = match table.get_mut(key) {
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
        })
    }

    pub(crate) fn shutdown(&self, sweep_children: impl Fn()) {
        {
            let mut table = lock(&self.sessions);
            table.closing = true;
            if let Some(entry) = &table.entry
                && matches!(entry.slot, Slot::Running(_))
            {
                entry.kill.kill();
            }
        }
        sweep_children();
        let end = Instant::now() + KILL_GRACE;
        let mut table = lock(&self.sessions);
        while matches!(
            &table.entry,
            Some(Entry {
                slot: Slot::Running(_),
                ..
            })
        ) {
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
        let session = table.entry.take();
        drop(table);
        sweep_children();
        drop(session);
    }

    pub(crate) fn orphan(&self) {
        self.orphaned.store(true, Ordering::Relaxed);
    }

    pub(crate) fn reap(&self) -> bool {
        let orphaned = self.orphaned.load(Ordering::Relaxed);
        let mut table = lock(&self.sessions);
        let expired = table.entry.as_ref().is_some_and(|entry| {
            entry.pending == 0
                && matches!(&entry.slot, Slot::Ready(session)
                    if session.is_expired() || (orphaned && session.protected_root.is_some()))
        });
        if expired {
            table.entry = None;
        }
        table.entry.is_none()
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
            let program = shell_syntax::close_heredocs(&params.command, shell_syntax::parse);
            Ok(Box::new(Job {
                id: req.id,
                params,
                program,
            }))
        }
        Err(diag) => Err((req.id, diag)),
    }
}

fn format_ceiling_text(ceiling: &Confinement) -> Option<CeilingText> {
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
) -> Result<Confinement, StructuredDiagnostic> {
    match floor {
        Some(token) => {
            let floor: SandboxPolicy = serde_json::from_str(&token.0)
                .map_err(|e| diag(Code::Policy, format!("invalid stored ceiling: {e}")))?;
            Confinement::pin_under(&floor, request, origin)
        }
        None => match request {
            Some(policy) => Confinement::pin(policy, origin),
            None => Ok(Confinement::unbounded()),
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
    let entry = table.get_mut(key).ok_or_else(|| not_found(key))?;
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
        session.parse_whole(&params.command)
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
    let landlock = session.sandbox().landlock_status();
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

#[cfg(test)]
#[path = "../tests/unit/server.rs"]
mod tests;
