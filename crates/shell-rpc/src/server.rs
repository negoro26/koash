use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::ops::ControlFlow;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use shell_builtins::walk::{Node, walk_items};
use shell_builtins::{
    Chunk, InputMode, NETWORK_COMMANDS, Signature, Sink, catalog, expand_words_without_effects,
    flag_spellings, run_program, writes_file,
};
use shell_kernel::{KillSwitch, Session};
use shell_syntax::Program;
use shell_syntax::ast::{Redirection, SimpleCommand};
use shell_value::{
    Code, RecordBatch, Records, Status, StructuredDiagnostic, TaintLevel, batch_to_compact_sigil,
    redact_secrets,
};

use crate::protocol::{
    ExecParams, ForkParams, PolicyConfig, RestoreParams, RpcEvent, RpcRequest, RpcResponse,
    SessionIdParams, StreamRule,
};

const STACK: usize = 256 * 1024 * 1024;
const CHUNK_CAP: usize = 256;
const KILL_GRACE: Duration = Duration::from_millis(500);
const REAPER_INTERVAL: Duration = Duration::from_secs(30);

enum Slot {
    Ready(Box<Session>),
    Busy(Arc<WatchFlags>),
}

struct Registry {
    slots: Mutex<HashMap<String, Slot>>,
    freed: Condvar,
}

type Sessions = Arc<Registry>;
type Writer = Arc<Mutex<Box<dyn Write + Send>>>;
type Parsed = Result<RpcRequest, StructuredDiagnostic>;

fn diag(code: Code, message: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new(code, message, None, None)
}

fn busy(id: &str) -> StructuredDiagnostic {
    diag(
        Code::SessionBusy,
        format!("session `{id}` is still running a previous command"),
    )
}

fn ready<'a>(
    slots: &'a mut HashMap<String, Slot>,
    id: &str,
) -> Result<&'a mut Session, StructuredDiagnostic> {
    match slots.get_mut(id) {
        Some(Slot::Ready(session)) => Ok(session),
        Some(Slot::Busy(_)) => Err(busy(id)),
        None => Err(diag(
            Code::SessionNotFound,
            format!("session `{id}` not found"),
        )),
    }
}

fn lock(sessions: &Sessions) -> MutexGuard<'_, HashMap<String, Slot>> {
    sessions
        .slots
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn lock_ready<'a>(sessions: &'a Sessions, key: &str) -> MutexGuard<'a, HashMap<String, Slot>> {
    let mut slots = lock(sessions);
    while matches!(
        slots.get(key),
        Some(Slot::Busy(watch)) if !watch.abandoned.load(Ordering::Relaxed)
    ) {
        slots = sessions
            .freed
            .wait(slots)
            .unwrap_or_else(PoisonError::into_inner);
    }
    slots
}

fn io_err(code: Code) -> impl FnOnce(std::io::Error) -> StructuredDiagnostic {
    move |e| StructuredDiagnostic::from_io(code, &e, None)
}

fn parse_params<T: serde::de::DeserializeOwned>(
    params: serde_json::Value,
) -> Result<T, StructuredDiagnostic> {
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

fn send(writer: &Writer, msg: &impl serde::Serialize) -> Result<(), StructuredDiagnostic> {
    let mut line = serde_json::to_string(msg).map_err(|e| diag(Code::RpcSer, e.to_string()))?;
    line.push('\n');
    let mut guard = writer
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .write_all(line.as_bytes())
        .map_err(io_err(Code::RpcWrite))
}

fn respond(
    writer: &Writer,
    id: Option<serde_json::Value>,
    result: Result<serde_json::Value, StructuredDiagnostic>,
) -> Result<(), StructuredDiagnostic> {
    let (result, error) = match result {
        Ok(value) => (Some(value), None),
        Err(diag) => (None, Some(diag)),
    };
    send(writer, &RpcResponse { id, result, error })
}

fn restore(sessions: &Sessions, key: &str, session: Box<Session>) {
    lock(sessions).insert(key.to_string(), Slot::Ready(session));
    sessions.freed.notify_all();
}

fn completed_event(
    id: Option<serde_json::Value>,
    exit_code: Status,
    started: Instant,
    mutated_files_manifest: Vec<String>,
    truncated: bool,
    spill_uri: Option<String>,
) -> RpcEvent<'static> {
    RpcEvent::Completed {
        id,
        exit_code,
        duration_ms: started.elapsed().as_millis() as u64,
        mutated_files_manifest,
        truncated,
        spill_uri,
    }
}

fn fire_rule(
    writer: &Writer,
    id: &Option<serde_json::Value>,
    rules: &[StreamRule],
    text: &str,
) -> Result<bool, StructuredDiagnostic> {
    let Some(rule) = rules.iter().find(|rule| text.contains(&rule.pattern)) else {
        return Ok(false);
    };
    let event = RpcEvent::RuleTriggered {
        id: id.clone(),
        rule: rule.name.clone(),
        matched_line: text.to_string(),
    };
    send(writer, &event)?;
    Ok(rule.abort_on_match)
}

fn stream_chunk<'a>(
    id: &Option<serde_json::Value>,
    records: Option<Records<'a>>,
    compact: Option<String>,
    stdout: Option<String>,
    stderr: Option<String>,
) -> RpcEvent<'a> {
    RpcEvent::StreamChunk {
        id: id.clone(),
        records,
        compact,
        stdout,
        stderr,
    }
}

fn redact(text: String, env: Option<&BTreeMap<String, String>>) -> String {
    match env {
        Some(env) => redact_secrets(&text, env),
        None => text,
    }
}

fn write_spill_file(bytes: &[u8], ext: &str) -> Option<String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!("koa-spill-{}-{ts}.{ext}", std::process::id()));
    std::fs::write(&path, bytes).ok()?;
    Some(format!("spill://{}", path.display()))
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
        Self {
            sessions: Arc::new(Registry {
                slots: Mutex::new(HashMap::new()),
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
        let _ = std::fs::remove_file(socket_path);
        let listener = UnixListener::bind(socket_path).map_err(io_err(Code::SocketBind))?;
        for stream in listener.incoming() {
            let stream = stream.map_err(io_err(Code::SocketAccept))?;
            let server = self.clone();
            thread::Builder::new()
                .stack_size(STACK)
                .spawn(move || {
                    if let Ok(peer) = stream.try_clone() {
                        let _ = server.serve_stream(BufReader::new(peer), stream);
                    }
                })
                .map_err(io_err(Code::SocketThread))?;
        }
        Ok(())
    }

    fn serve_stream<R, W>(&self, reader: R, writer: W) -> Result<(), StructuredDiagnostic>
    where
        R: BufRead,
        W: Write + Send + 'static,
    {
        let writer: Writer = Arc::new(Mutex::new(Box::new(writer)));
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
        let (tx, jobs) = mpsc::channel::<Job>();
        let closed = Arc::new(AtomicBool::new(false));
        let worker = {
            let sessions = Arc::clone(&self.sessions);
            let writer = Arc::clone(writer);
            let closed = Arc::clone(&closed);
            thread::Builder::new()
                .stack_size(STACK)
                .spawn(move || run_jobs(jobs, &sessions, &writer, &closed))
                .map_err(io_err(Code::RpcThread))?
        };
        let served = rx
            .iter()
            .take_while(|_| !closed.load(Ordering::Relaxed))
            .try_for_each(|parsed| match parsed {
                Ok(req) => self.handle_request(req, writer, &tx),
                Err(diag) => respond(writer, None, Err(diag)),
            });
        drop(tx);
        let _ = worker.join();
        served
    }

    fn handle_request(
        &self,
        req: RpcRequest,
        writer: &Writer,
        tx: &Sender<Job>,
    ) -> Result<(), StructuredDiagnostic> {
        match req.method.as_str() {
            "session.create" => respond(writer, req.id, self.create()),
            "session.fork" => self.params_call(req, writer, Self::fork),
            "session.snapshot" => self.params_call(req, writer, Self::snapshot),
            "session.restore" => self.params_call(req, writer, Self::restore),
            "session.schemas" => {
                let schemas = catalog().map(schema_json).collect::<Vec<_>>();
                respond(
                    writer,
                    req.id,
                    Ok(serde_json::json!({ "schemas": schemas })),
                )
            }
            "exec" => match parse_params::<ExecParams>(req.params) {
                Ok(params) => self.handle_exec(req.id, params, writer, tx),
                Err(diag) => respond(writer, req.id, Err(diag)),
            },
            other => respond(
                writer,
                req.id,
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
        match parse_params::<T>(req.params) {
            Ok(params) => respond(writer, req.id, f(self, params)),
            Err(diag) => respond(writer, req.id, Err(diag)),
        }
    }

    fn register(&self, session: Session) -> serde_json::Value {
        let sid = format!("sess-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        lock(&self.sessions).insert(sid.clone(), Slot::Ready(Box::new(session)));
        serde_json::json!({ "session_id": sid })
    }

    fn create(&self) -> Result<serde_json::Value, StructuredDiagnostic> {
        Ok(self.register(Session::new(false)?))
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
        let snapshot = self.with_session(&params.session_id, |session| Ok(session.snapshot()))?;
        let json =
            serde_json::to_string(&snapshot).map_err(|e| diag(Code::Snapshot, e.to_string()))?;
        Ok(serde_json::json!({ "snapshot": json }))
    }

    fn restore(&self, params: RestoreParams) -> Result<serde_json::Value, StructuredDiagnostic> {
        let snapshot = serde_json::from_str(&params.snapshot)
            .map_err(|e| diag(Code::Restore, e.to_string()))?;
        Ok(self.register(Session::restore(snapshot)))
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
        id: Option<serde_json::Value>,
        params: ExecParams,
        writer: &Writer,
        tx: &Sender<Job>,
    ) -> Result<(), StructuredDiagnostic> {
        let watch = Arc::new(WatchFlags::default());
        let admission = admit(&self.sessions, &params, &watch);
        let started = Instant::now();
        let (session, program, kill) = match admission {
            Admission::Run(session, program, kill) => (session, program, kill),
            Admission::Reject(diag) => return respond(writer, id, Err(diag)),
            Admission::Blocked(reason) => return blocked(writer, &id, &params, started, reason),
        };
        let spawned = params
            .timeout_ms
            .map(|ms| {
                spawn_watchdog(
                    Arc::clone(writer),
                    Arc::clone(&self.sessions),
                    id.clone(),
                    ms,
                    started,
                    kill,
                    Arc::clone(&watch),
                )
            })
            .transpose();
        let done = match spawned {
            Ok(done) => done,
            Err(e) => {
                restore(&self.sessions, &params.session_id, session);
                return Err(io_err(Code::RpcThread)(e));
            }
        };
        let job = Job {
            id,
            session,
            program,
            params,
            started,
            done,
            watch,
        };
        tx.send(job).map_err(|mpsc::SendError(job)| {
            restore(&self.sessions, &job.params.session_id, job.session);
            diag(Code::RpcWrite, "exec worker is gone")
        })
    }

    fn sweep(&self) {
        if let Ok(cwd) = std::env::current_dir() {
            let _ = shell_kernel::sweep_orphans(&cwd);
        }
        let _ = shell_kernel::sweep_stale_spills(Duration::from_secs(3600));
        let sessions = Arc::clone(&self.sessions);
        let _ = thread::Builder::new().spawn(move || {
            loop {
                thread::sleep(REAPER_INTERVAL);
                let mut slots = lock(&sessions);
                slots.retain(
                    |_, slot| !matches!(slot, Slot::Ready(session) if session.is_expired()),
                );
                loop {
                    let before = slots.len();
                    let active: HashSet<String> = slots.keys().cloned().collect();
                    slots.retain(|_, slot| {
                        !matches!(slot, Slot::Ready(session)
                            if session.parent_id.as_ref().is_some_and(|pid| !active.contains(pid)))
                    });
                    if slots.len() == before {
                        break;
                    }
                }
            }
        });
    }
}

enum Admission {
    Run(Box<Session>, Program, KillSwitch),
    Reject(StructuredDiagnostic),
    Blocked(String),
}

fn read_requests<R: BufRead>(reader: R, tx: &Sender<Parsed>) -> Result<(), StructuredDiagnostic> {
    for line in reader.lines() {
        let line = line.map_err(io_err(Code::RpcRead))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = serde_json::from_str(trimmed).map_err(|e| diag(Code::RpcParse, e.to_string()));
        if tx.send(parsed).is_err() {
            break;
        }
    }
    Ok(())
}

fn admit(sessions: &Sessions, params: &ExecParams, watch: &Arc<WatchFlags>) -> Admission {
    let key = &params.session_id;
    let mut slots = lock_ready(sessions, key);
    let session = match ready(&mut slots, key) {
        Ok(session) => session,
        Err(diag) => return Admission::Reject(diag),
    };
    session.touch();
    session.mutated_files.clear();
    session.taint = TaintLevel::TrustedLocal;
    session.clear_exit();
    session.kill.reset();
    let program = match session.parse(&params.command) {
        Ok(program) => program,
        Err(err) => return Admission::Reject(err.into()),
    };
    if let Some(reason) = check_policy(session, &program, &params.policy) {
        return Admission::Blocked(reason);
    }
    let kill = session.kill.clone();
    match slots.insert(key.clone(), Slot::Busy(Arc::clone(watch))) {
        Some(Slot::Ready(session)) => Admission::Run(session, program, kill),
        _ => Admission::Reject(busy(key)),
    }
}

fn blocked(
    writer: &Writer,
    id: &Option<serde_json::Value>,
    params: &ExecParams,
    started: Instant,
    reason: String,
) -> Result<(), StructuredDiagnostic> {
    send(
        writer,
        &RpcEvent::PolicyBlocked {
            id: id.clone(),
            reason,
            command: params.command.clone(),
        },
    )?;
    send(
        writer,
        &completed_event(
            id.clone(),
            Status::FAILURE,
            started,
            Vec::new(),
            false,
            None,
        ),
    )
}

fn spawn_watchdog(
    writer: Writer,
    sessions: Sessions,
    id: Option<serde_json::Value>,
    ms: u64,
    started: Instant,
    kill: KillSwitch,
    watch: Arc<WatchFlags>,
) -> Result<Sender<()>, std::io::Error> {
    let (done_tx, done_rx) = mpsc::channel();
    thread::Builder::new()
        .spawn(move || {
            if done_rx.recv_timeout(Duration::from_millis(ms)).is_ok() {
                return;
            }
            kill.kill();
            watch.killed.store(true, Ordering::Relaxed);
            if done_rx.recv_timeout(KILL_GRACE).is_ok() {
                return;
            }
            if watch.claimed.swap(true, Ordering::Relaxed) {
                return;
            }
            {
                let _slots = lock(&sessions);
                watch.abandoned.store(true, Ordering::Relaxed);
            }
            sessions.freed.notify_all();
            let event = completed_event(id, Status::KILLED, started, Vec::new(), false, None);
            let _ = send(&writer, &event);
        })
        .map(|_| done_tx)
}

#[derive(Default)]
struct WatchFlags {
    killed: AtomicBool,
    claimed: AtomicBool,
    abandoned: AtomicBool,
}

struct Job {
    id: Option<serde_json::Value>,
    session: Box<Session>,
    program: Program,
    params: ExecParams,
    started: Instant,
    done: Option<Sender<()>>,
    watch: Arc<WatchFlags>,
}

fn run_jobs(rx: Receiver<Job>, sessions: &Sessions, writer: &Writer, closed: &AtomicBool) {
    for job in rx {
        if closed.load(Ordering::Relaxed) {
            if let Some(done) = job.done {
                let _ = done.send(());
            }
            restore(sessions, &job.params.session_id, job.session);
        } else if run_job(job, sessions, writer).is_err() {
            closed.store(true, Ordering::Relaxed);
        }
    }
}

fn run_job(job: Job, sessions: &Sessions, writer: &Writer) -> Result<(), StructuredDiagnostic> {
    let Job {
        id,
        mut session,
        program,
        params,
        started,
        done,
        watch,
    } = job;
    let ran = run_captured(&mut session, &program, &params, &id, writer);
    if let Some(done) = done {
        let _ = done.send(());
    }
    let (code, out) = match ran {
        Ok(ran) => ran,
        Err(err) => {
            restore(sessions, &params.session_id, session);
            return Err(err);
        }
    };
    if watch.claimed.swap(true, Ordering::Relaxed) {
        restore(sessions, &params.session_id, session);
        return Ok(());
    }
    let timed_out = watch.killed.load(Ordering::Relaxed);
    let mutated_files = std::mem::take(&mut session.mutated_files);
    let redact_env =
        (session.taint == TaintLevel::UntrustedExternal).then(|| session.vars.environment());
    restore(sessions, &params.session_id, session);
    let exit_code = if timed_out { Status::KILLED } else { code };
    let summary = send_output(writer, &id, &params, out, redact_env.as_ref(), exit_code)?;
    send(
        writer,
        &completed_event(
            id,
            summary.exit_code,
            started,
            mutated_files,
            summary.truncated,
            summary.spill_uri,
        ),
    )
}

fn run_captured(
    session: &mut Session,
    program: &Program,
    params: &ExecParams,
    id: &Option<serde_json::Value>,
    writer: &Writer,
) -> Result<(Status, RunOutput), StructuredDiagnostic> {
    let spawned = RpcEvent::ProcessSpawned {
        id: id.clone(),
        pid: std::process::id(),
        argv: vec![params.command.clone()],
        cwd: session.cwd.to_string_lossy().to_string(),
    };
    send(writer, &spawned)?;
    let (chunks_tx, chunks_rx) = sync_channel::<Chunk>(CHUNK_CAP);
    thread::scope(|scope| {
        let drain = thread::Builder::new()
            .spawn_scoped(scope, move || collect_chunks(chunks_rx))
            .map_err(io_err(Code::RpcThread))?;
        let code = {
            let sink = Sink::capture(chunks_tx);
            run_program(session, program, &sink)
        };
        Ok((code, drain.join().unwrap_or_default()))
    })
}

fn collect_chunks(rx: Receiver<Chunk>) -> RunOutput {
    let mut out = RunOutput::default();
    for chunk in rx {
        match chunk {
            Chunk::Stdout(bytes) => out.stdout.extend_from_slice(&bytes),
            Chunk::Stderr(bytes) => out.stderr.push_str(&String::from_utf8_lossy(&bytes)),
            Chunk::Batch(batch) => out.batches.push(batch),
            Chunk::Diag(diag) => {
                out.stderr.push_str(&diag.to_string());
                out.stderr.push('\n');
            }
        }
    }
    out
}

const MUTATING_COMMANDS: [&str; 8] = [
    "rm", "mv", "cp", "mkdir", "touch", "chmod", "chown", "patch",
];
const DYNAMIC_COMMANDS: [&str; 3] = ["eval", "source", "."];

fn check_policy(session: &mut Session, program: &Program, policy: &PolicyConfig) -> Option<String> {
    let restricted = policy.dry_run || !policy.allow_network || !policy.writable_paths.is_empty();
    walk_items(&program.items, &mut |node| match node {
        Node::Command(simple) => check_command(session, simple, policy, restricted),
        Node::Redirections(redirs) => check_redirections(session, redirs, policy),
    })
    .break_value()
}

fn check_redirections(
    session: &mut Session,
    redirs: &[Redirection],
    policy: &PolicyConfig,
) -> ControlFlow<String> {
    for redir in redirs.iter().filter(|r| writes_file(r)) {
        if policy.dry_run {
            return ControlFlow::Break("file redirection blocked in dry_run mode".to_string());
        }
        if !policy.writable_paths.is_empty() {
            let target =
                expand_words_without_effects(session, std::slice::from_ref(&redir.target)).concat();
            check_path(session, &target, "write to", policy)?;
        }
    }
    ControlFlow::Continue(())
}

fn check_command(
    session: &mut Session,
    simple: &SimpleCommand,
    policy: &PolicyConfig,
    restricted: bool,
) -> ControlFlow<String> {
    let args = expand_words_without_effects(session, &simple.words);
    let mut rest = args.as_slice();
    while let Some((first, tail)) = rest.split_first()
        && (first == "command" || first == "builtin" || first == "exec")
    {
        rest = tail.strip_prefix(&["-p".to_string()]).unwrap_or(tail);
    }
    let prog = rest.first().map(String::as_str).unwrap_or("");

    if restricted && DYNAMIC_COMMANDS.contains(&prog) {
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

fn check_path(
    session: &Session,
    raw: &str,
    verb: &str,
    policy: &PolicyConfig,
) -> ControlFlow<String> {
    let target = session.cwd.join(raw);
    if policy
        .writable_paths
        .iter()
        .any(|prefix| target.starts_with(prefix))
    {
        ControlFlow::Continue(())
    } else {
        ControlFlow::Break(format!(
            "{verb} `{}` outside writable_paths",
            target.display()
        ))
    }
}

#[derive(Default)]
struct RunOutput {
    batches: Vec<RecordBatch>,
    stdout: Vec<u8>,
    stderr: String,
}

struct OutputSummary {
    exit_code: Status,
    truncated: bool,
    spill_uri: Option<String>,
}

fn send_output(
    writer: &Writer,
    id: &Option<serde_json::Value>,
    params: &ExecParams,
    out: RunOutput,
    redact_env: Option<&BTreeMap<String, String>>,
    mut exit_code: Status,
) -> Result<OutputSummary, StructuredDiagnostic> {
    let mut truncated = false;
    let mut spill_uri: Option<String> = None;
    let max_bytes = params.max_output_bytes.unwrap_or(usize::MAX);

    let records = Records::of(&out.batches);
    if !records.is_empty() {
        let (mut total_bytes, mut kept, mut spill_buf) = (0usize, 0usize, String::new());
        for serialized in records.json_lines() {
            if fire_rule(writer, id, &params.stream_rules, &serialized)? {
                exit_code = Status::FAILURE;
                break;
            }
            if !truncated && total_bytes + serialized.len() + 1 > max_bytes {
                truncated = true;
                for existing in records.json_lines().take(kept) {
                    spill_buf.push_str(&existing);
                    spill_buf.push('\n');
                }
            }
            if truncated {
                spill_buf.push_str(&serialized);
                spill_buf.push('\n');
            } else {
                total_bytes += serialized.len() + 1;
                kept += 1;
            }
        }
        if truncated {
            spill_uri = write_spill_file(spill_buf.as_bytes(), "ndjson");
        }
        if kept > 0 {
            let event = if params.format.as_deref() == Some("compact") {
                let sigil = batch_to_compact_sigil(&RecordBatch::merged(&out.batches, kept));
                stream_chunk(id, None, Some(redact(sigil, redact_env)), None, None)
            } else {
                stream_chunk(id, Some(records.take(kept)), None, None, None)
            };
            send(writer, &event)?;
        }
    }

    // Chunks are merged per kind, so notices like "running the real ls" must be sent before the output they announce.
    if !out.stderr.is_empty() {
        let text = redact(out.stderr, redact_env);
        send(writer, &stream_chunk(id, None, None, None, Some(text)))?;
    }

    if !out.stdout.is_empty() {
        let bytes = out.stdout;
        let mut aborted = false;
        for line in String::from_utf8_lossy(&bytes).lines() {
            aborted = fire_rule(writer, id, &params.stream_rules, line)?;
            if aborted {
                exit_code = Status::FAILURE;
                break;
            }
        }
        if !aborted {
            let slice = if bytes.len() > max_bytes {
                truncated = true;
                spill_uri = spill_uri.or_else(|| write_spill_file(&bytes, "log"));
                &bytes[..max_bytes]
            } else {
                &bytes[..]
            };
            if !slice.is_empty() {
                let text = redact(String::from_utf8_lossy(slice).to_string(), redact_env);
                send(writer, &stream_chunk(id, None, None, Some(text), None))?;
            }
        }
    }

    Ok(OutputSummary {
        exit_code,
        truncated,
        spill_uri,
    })
}
