use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::ops::ControlFlow;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use shell_builtins::walk::{Node, walk_items};
use shell_builtins::{
    Chunk, InputMode, NETWORK_COMMANDS, Signature, Sink, catalog, expand_words_without_effects,
    flag_spellings, run_program, writes_file,
};
use shell_kernel::{CowWorkspace, KillSwitch, Session};
use shell_syntax::Program;
use shell_syntax::ast::{Redirection, SimpleCommand};
use shell_value::{
    RecordBatch, Records, StructuredDiagnostic, TaintLevel, batch_to_compact_sigil, redact_secrets,
};

use crate::protocol::{
    ExecParams, ForkParams, PolicyConfig, RestoreParams, RpcEvent, RpcRequest, RpcResponse,
    SessionIdParams, StreamRule,
};

const STACK: usize = 256 * 1024 * 1024;
const TIMEOUT_EXIT_CODE: i32 = 124;
const CHUNK_CAP: usize = 256;
const KILL_GRACE: Duration = Duration::from_millis(500);
const REAPER_INTERVAL: Duration = Duration::from_secs(30);

enum Slot {
    Ready(Box<Session>),
    Busy,
}

type Sessions = Arc<Mutex<HashMap<String, Slot>>>;
type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

fn diag(code: &str, message: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new(code, message, None, None)
}

fn not_found(id: &str) -> StructuredDiagnostic {
    diag("E_SESSION_NOT_FOUND", format!("session `{id}` not found"))
}

fn busy(id: &str) -> StructuredDiagnostic {
    diag(
        "E_SESSION_BUSY",
        format!("session `{id}` is still running a previous command"),
    )
}

fn ready<'a>(
    slots: &'a mut HashMap<String, Slot>,
    id: &str,
) -> Result<&'a mut Session, StructuredDiagnostic> {
    match slots.get_mut(id) {
        Some(Slot::Ready(session)) => Ok(session),
        Some(Slot::Busy) => Err(busy(id)),
        None => Err(not_found(id)),
    }
}

fn lock(sessions: &Sessions) -> std::sync::MutexGuard<'_, HashMap<String, Slot>> {
    sessions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn parse_params<T: serde::de::DeserializeOwned>(
    params: serde_json::Value,
) -> Result<T, StructuredDiagnostic> {
    serde_json::from_value(params).map_err(|e| diag("E_RPC_PARAMS", e.to_string()))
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
    let mut line = serde_json::to_string(msg).map_err(|e| diag("E_RPC_SER", e.to_string()))?;
    line.push('\n');
    let mut guard = writer
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .write_all(line.as_bytes())
        .map_err(|e| StructuredDiagnostic::from_io("E_RPC_WRITE", &e, None))
}

fn respond(
    writer: &Writer,
    id: Option<serde_json::Value>,
    result: Result<serde_json::Value, StructuredDiagnostic>,
) -> Result<(), StructuredDiagnostic> {
    let resp = match result {
        Ok(value) => RpcResponse {
            id,
            result: Some(value),
            error: None,
        },
        Err(diag) => RpcResponse {
            id,
            result: None,
            error: Some(diag),
        },
    };
    send(writer, &resp)
}

fn restore(sessions: &Sessions, key: String, session: Box<Session>) {
    lock(sessions).insert(key, Slot::Ready(session));
}

pub struct RpcServer {
    sessions: Sessions,
    next_id: Arc<AtomicU64>,
}

impl RpcServer {
    pub fn new() -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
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
        if socket_path.exists() {
            let _ = std::fs::remove_file(socket_path);
        }
        let listener = UnixListener::bind(socket_path)
            .map_err(|e| StructuredDiagnostic::from_io("E_SOCKET_BIND", &e, None))?;
        for stream in listener.incoming() {
            let stream =
                stream.map_err(|e| StructuredDiagnostic::from_io("E_SOCKET_ACCEPT", &e, None))?;
            let server = Self {
                sessions: Arc::clone(&self.sessions),
                next_id: Arc::clone(&self.next_id),
            };
            thread::Builder::new()
                .stack_size(STACK)
                .spawn(move || {
                    if let Ok(peer) = stream.try_clone() {
                        let _ = server.serve_stream(BufReader::new(peer), stream);
                    }
                })
                .map_err(|e| StructuredDiagnostic::from_io("E_SOCKET_THREAD", &e, None))?;
        }
        Ok(())
    }

    fn serve_stream<R, W>(&self, reader: R, writer: W) -> Result<(), StructuredDiagnostic>
    where
        R: BufRead,
        W: Write + Send + 'static,
    {
        let writer: Writer = Arc::new(Mutex::new(Box::new(writer)));
        let sessions = Arc::clone(&self.sessions);
        let (tx, rx) = mpsc::channel::<Job>();
        let (drain_tx, drain_rx) = mpsc::channel::<DrainJob>();
        thread::Builder::new()
            .spawn(move || run_drains(drain_rx))
            .map_err(|e| StructuredDiagnostic::from_io("E_RPC_THREAD", &e, None))?;
        let worker_writer = Arc::clone(&writer);
        thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || run_jobs(rx, drain_tx, sessions, worker_writer))
            .map_err(|e| StructuredDiagnostic::from_io("E_RPC_THREAD", &e, None))?;
        let mut lines = reader.lines();
        while let Some(line) = lines.next() {
            let line = line.map_err(|e| StructuredDiagnostic::from_io("E_RPC_READ", &e, None))?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let req: RpcRequest = match serde_json::from_str(trimmed) {
                Ok(req) => req,
                Err(e) => {
                    let resp = RpcResponse {
                        id: None,
                        result: None,
                        error: Some(diag("E_RPC_PARSE", e.to_string())),
                    };
                    send(&writer, &resp)?;
                    continue;
                }
            };
            self.handle_request(req, &writer, &tx)?;
        }
        Ok(())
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
            "session.diff" => self.params_call(req, writer, Self::diff),
            "session.merge" => self.params_call(req, writer, Self::merge),
            "session.snapshot" => self.params_call(req, writer, Self::snapshot),
            "session.restore" => self.params_call(req, writer, Self::restore),
            "session.schemas" => respond(
                writer,
                req.id,
                Ok(
                    serde_json::json!({ "schemas": catalog().map(schema_json).collect::<Vec<_>>() }),
                ),
            ),
            "exec" => match parse_params::<ExecParams>(req.params) {
                Ok(params) => self.handle_exec(req.id, params, writer, tx),
                Err(diag) => respond(writer, req.id, Err(diag)),
            },
            other => respond(
                writer,
                req.id,
                Err(diag("E_RPC_METHOD", format!("unknown method `{other}`"))),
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

    fn create(&self) -> Result<serde_json::Value, StructuredDiagnostic> {
        let session = Session::new(false)?;
        let sid = self.alloc_session_id();
        lock(&self.sessions).insert(sid.clone(), Slot::Ready(Box::new(session)));
        Ok(serde_json::json!({ "session_id": sid }))
    }

    fn fork(&self, params: ForkParams) -> Result<serde_json::Value, StructuredDiagnostic> {
        let new_sid = self.alloc_session_id();
        let forked = {
            let mut slots = lock(&self.sessions);
            let session = ready(&mut slots, &params.session_id)?;
            if params.isolated {
                session.fork_isolated(Some(params.session_id.clone()), &new_sid)?
            } else {
                session.fork_detached()
            }
        };
        lock(&self.sessions).insert(new_sid.clone(), Slot::Ready(Box::new(forked)));
        Ok(serde_json::json!({ "session_id": new_sid }))
    }

    fn diff(&self, params: SessionIdParams) -> Result<serde_json::Value, StructuredDiagnostic> {
        let mut slots = lock(&self.sessions);
        ready(&mut slots, &params.session_id).map(|session| {
            let changes = session
                .cow
                .as_ref()
                .map(|cow| {
                    cow.diff()
                        .into_iter()
                        .map(|(path, state)| serde_json::json!({ "path": path, "state": state }))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            serde_json::json!({ "changes": changes })
        })
    }

    fn merge(&self, params: SessionIdParams) -> Result<serde_json::Value, StructuredDiagnostic> {
        let mut slots = lock(&self.sessions);
        ready(&mut slots, &params.session_id).and_then(|session| {
            let files = match session.cow.as_mut() {
                Some(cow) => cow.merge()?,
                None => Vec::new(),
            };
            Ok(serde_json::json!({ "merged": files }))
        })
    }

    fn snapshot(&self, params: SessionIdParams) -> Result<serde_json::Value, StructuredDiagnostic> {
        let mut slots = lock(&self.sessions);
        ready(&mut slots, &params.session_id)
            .and_then(|session| session.snapshot())
            .map(|snapshot| serde_json::json!({ "snapshot": snapshot }))
    }

    fn restore(&self, params: RestoreParams) -> Result<serde_json::Value, StructuredDiagnostic> {
        let session = Session::restore(&params.snapshot)?;
        let sid = self.alloc_session_id();
        lock(&self.sessions).insert(sid.clone(), Slot::Ready(Box::new(session)));
        Ok(serde_json::json!({ "session_id": sid }))
    }

    fn alloc_session_id(&self) -> String {
        format!("sess-{}", self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    fn handle_exec(
        &self,
        id: Option<serde_json::Value>,
        params: ExecParams,
        writer: &Writer,
        tx: &Sender<Job>,
    ) -> Result<(), StructuredDiagnostic> {
        let started = Instant::now();
        let key = params.session_id.clone();
        let admission = {
            let mut slots = lock(&self.sessions);
            admit(&mut slots, &key, &params)
        };
        let (session, program, kill) = match admission {
            Admission::Run {
                session,
                program,
                kill,
            } => (session, program, kill),
            Admission::Reject(diag) => return respond(writer, id, Err(diag)),
            Admission::Blocked(reason) => return blocked(writer, &id, &params, started, reason),
        };
        let watch = Arc::new(WatchFlags::default());
        let done = match params.timeout_ms {
            None => None,
            Some(ms) => {
                let (done_tx, done_rx) = mpsc::channel();
                let watchdog_writer = Arc::clone(writer);
                let watchdog_watch = Arc::clone(&watch);
                let watchdog_id = id.clone();
                let watchdog = thread::Builder::new().spawn(move || {
                    if done_rx.recv_timeout(Duration::from_millis(ms)).is_ok() {
                        return;
                    }
                    kill.kill();
                    watchdog_watch.killed.store(true, Ordering::Relaxed);
                    if done_rx.recv_timeout(KILL_GRACE).is_ok() {
                        return;
                    }
                    if watchdog_watch.claimed.swap(true, Ordering::Relaxed) {
                        return;
                    }
                    let completed = RpcEvent::Completed {
                        id: watchdog_id,
                        exit_code: TIMEOUT_EXIT_CODE,
                        duration_ms: started.elapsed().as_millis() as u64,
                        mutated_files_manifest: Vec::new(),
                        truncated: false,
                        spill_uri: None,
                    };
                    let _ = send(&watchdog_writer, &completed);
                });
                match watchdog {
                    Ok(_) => Some(done_tx),
                    Err(e) => {
                        restore(&self.sessions, key.clone(), session);
                        return Err(StructuredDiagnostic::from_io("E_RPC_THREAD", &e, None));
                    }
                }
            }
        };
        let job = Job {
            id: id.clone(),
            key: key.clone(),
            session,
            program,
            params,
            started,
            done,
            watch,
        };
        match tx.send(job) {
            Ok(()) => Ok(()),
            Err(mpsc::SendError(job)) => {
                restore(&self.sessions, job.key, job.session);
                Err(diag("E_RPC_WRITE", "exec worker is gone"))
            }
        }
    }

    fn sweep(&self) {
        if let Ok(cwd) = std::env::current_dir() {
            let _ = CowWorkspace::sweep_orphans(&cwd);
        }
        let _ = CowWorkspace::sweep_stale_spills(Duration::from_secs(3600));
        let sessions = Arc::clone(&self.sessions);
        let _ = thread::Builder::new().spawn(move || {
            loop {
                thread::sleep(REAPER_INTERVAL);
                let mut slots = lock(&sessions);
                slots.retain(
                    |_, slot| !matches!(slot, Slot::Ready(session) if session.is_expired()),
                );
                loop {
                    let active: HashSet<String> = slots.keys().cloned().collect();
                    let orphans: Vec<String> = slots
                        .iter()
                        .filter(|(_, slot)| {
                            matches!(slot, Slot::Ready(session) if session.ephemeral
                            && session.parent_id.as_ref().is_some_and(|pid| !active.contains(pid)))
                        })
                        .map(|(id, _)| id.clone())
                        .collect();
                    if orphans.is_empty() {
                        break;
                    }
                    for id in orphans {
                        slots.remove(&id);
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
    },
    Reject(StructuredDiagnostic),
    Blocked(String),
}

fn admit(slots: &mut HashMap<String, Slot>, key: &str, params: &ExecParams) -> Admission {
    let session = match ready(slots, key) {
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
    match slots.insert(key.to_string(), Slot::Busy) {
        Some(Slot::Ready(session)) => Admission::Run {
            session,
            program,
            kill,
        },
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
    let completed = RpcEvent::Completed {
        id: id.clone(),
        exit_code: 1,
        duration_ms: started.elapsed().as_millis() as u64,
        mutated_files_manifest: Vec::new(),
        truncated: false,
        spill_uri: None,
    };
    send(writer, &completed)
}

#[derive(Default)]
struct WatchFlags {
    killed: AtomicBool,
    claimed: AtomicBool,
}

struct Job {
    id: Option<serde_json::Value>,
    key: String,
    session: Box<Session>,
    program: Program,
    params: ExecParams,
    started: Instant,
    done: Option<Sender<()>>,
    watch: Arc<WatchFlags>,
}

struct DrainJob {
    rx: Receiver<Chunk>,
    out_tx: Sender<RunOutput>,
}

fn run_jobs(rx: Receiver<Job>, drains: Sender<DrainJob>, sessions: Sessions, writer: Writer) {
    while let Ok(job) = rx.recv() {
        if run_job(job, &sessions, &writer, &drains).is_err() {
            break;
        }
    }
}

fn run_job(
    job: Job,
    sessions: &Sessions,
    writer: &Writer,
    drains: &Sender<DrainJob>,
) -> Result<(), StructuredDiagnostic> {
    let Job {
        id,
        key,
        mut session,
        program,
        params,
        started,
        done,
        watch,
    } = job;
    let spawned = RpcEvent::ProcessSpawned {
        id: id.clone(),
        pid: std::process::id(),
        argv: vec![params.command.clone()],
        cwd: session.cwd.to_string_lossy().to_string(),
    };
    if let Err(e) = send(writer, &spawned) {
        if let Some(done) = done {
            let _ = done.send(());
        }
        restore(sessions, key, session);
        return Err(e);
    }
    let (chunks_tx, chunks_rx) = sync_channel::<Chunk>(CHUNK_CAP);
    let (out_tx, out_rx) = mpsc::channel();
    if drains
        .send(DrainJob {
            rx: chunks_rx,
            out_tx,
        })
        .is_err()
    {
        if let Some(done) = done {
            let _ = done.send(());
        }
        restore(sessions, key, session);
        return Err(diag("E_RPC_DRAIN", "output collector is gone"));
    }
    let code = {
        let sink = Sink::capture(chunks_tx);
        run_program(&mut session, &program, &sink)
    };
    if let Some(done) = done {
        let _ = done.send(());
    }
    let out = out_rx.recv().unwrap_or_else(|_| RunOutput::empty());
    if watch.claimed.swap(true, Ordering::Relaxed) {
        restore(sessions, key, session);
        return Ok(());
    }
    let timed_out = watch.killed.load(Ordering::Relaxed);
    let mutated_files = std::mem::take(&mut session.mutated_files);
    let redact_env =
        (session.taint == TaintLevel::UntrustedExternal).then(|| session.vars.environment());
    restore(sessions, key, session);
    let exit_code = if timed_out { TIMEOUT_EXIT_CODE } else { code };
    let summary = send_output(writer, &id, &params, out, redact_env.as_ref(), exit_code)?;
    let completed = RpcEvent::Completed {
        id,
        exit_code: summary.exit_code,
        duration_ms: started.elapsed().as_millis() as u64,
        mutated_files_manifest: mutated_files,
        truncated: summary.truncated,
        spill_uri: summary.spill_uri,
    };
    send(writer, &completed)
}

fn run_drains(rx: Receiver<DrainJob>) {
    while let Ok(job) = rx.recv() {
        let DrainJob { rx, out_tx } = job;
        let mut out = RunOutput::empty();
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
        let _ = out_tx.send(out);
    }
}

fn match_stream_rule<'a>(rules: &'a [StreamRule], text: &str) -> Option<(&'a StreamRule, String)> {
    for rule in rules {
        if text.contains(&rule.pattern) {
            return Some((rule, text.to_string()));
        }
    }
    None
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

const MUTATING_COMMANDS: [&str; 8] = [
    "rm", "mv", "cp", "mkdir", "touch", "chmod", "chown", "patch",
];
const DYNAMIC_COMMANDS: [&str; 3] = ["eval", "source", "."];

fn check_policy(session: &mut Session, program: &Program, policy: &PolicyConfig) -> Option<String> {
    let restricted = policy.dry_run || !policy.allow_network || !policy.writable_paths.is_empty();
    let verdict = walk_items(&program.items, &mut |node| match node {
        Node::Command(simple) => check_command(session, simple, policy, restricted),
        Node::Redirections(redirs) => check_redirections(session, redirs, policy),
    });
    match verdict {
        ControlFlow::Break(reason) => Some(reason),
        ControlFlow::Continue(()) => None,
    }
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
            let p = resolve_abs(session, &target);
            if !is_path_allowed(&p, &policy.writable_paths) {
                return ControlFlow::Break(format!(
                    "write to `{}` outside writable_paths",
                    p.display()
                ));
            }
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
            let p = resolve_abs(session, arg);
            if !is_path_allowed(&p, &policy.writable_paths) {
                return ControlFlow::Break(format!(
                    "mutation of `{}` outside writable_paths",
                    p.display()
                ));
            }
        }
    }
    ControlFlow::Continue(())
}

fn resolve_abs(session: &Session, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        session.cwd.join(p)
    }
}

fn is_path_allowed(target: &Path, allowed: &[String]) -> bool {
    allowed
        .iter()
        .any(|prefix| target.starts_with(Path::new(prefix)))
}

struct RunOutput {
    batches: Vec<RecordBatch>,
    stdout: Vec<u8>,
    stderr: String,
}

impl RunOutput {
    fn empty() -> Self {
        Self {
            batches: Vec::new(),
            stdout: Vec::new(),
            stderr: String::new(),
        }
    }
}

struct OutputSummary {
    exit_code: i32,
    truncated: bool,
    spill_uri: Option<String>,
}

fn send_output(
    writer: &Writer,
    id: &Option<serde_json::Value>,
    params: &ExecParams,
    out: RunOutput,
    redact_env: Option<&BTreeMap<String, String>>,
    mut exit_code: i32,
) -> Result<OutputSummary, StructuredDiagnostic> {
    let mut truncated = false;
    let mut spill_uri: Option<String> = None;
    let max_bytes = params.max_output_bytes.unwrap_or(usize::MAX);

    let records = Records::of(&out.batches);
    if !records.is_empty() {
        let mut total_bytes = 0usize;
        let mut kept = 0usize;
        let mut spill_buf = String::new();
        let mut record_truncated = false;
        for serialized in records.json_lines() {
            if let Some((rule, line)) = match_stream_rule(&params.stream_rules, &serialized) {
                let ev = RpcEvent::RuleTriggered {
                    id: id.clone(),
                    rule: rule.name.clone(),
                    matched_line: line,
                };
                send(writer, &ev)?;
                if rule.abort_on_match {
                    exit_code = 1;
                    break;
                }
            }
            if record_truncated {
                spill_buf.push_str(&serialized);
                spill_buf.push('\n');
                continue;
            }
            let rec_size = serialized.len() + 1;
            if total_bytes + rec_size > max_bytes {
                record_truncated = true;
                for existing in records.json_lines().take(kept) {
                    spill_buf.push_str(&existing);
                    spill_buf.push('\n');
                }
                spill_buf.push_str(&serialized);
                spill_buf.push('\n');
                continue;
            }
            total_bytes += rec_size;
            kept += 1;
        }
        if record_truncated {
            truncated = true;
            if !spill_buf.is_empty() {
                spill_uri = write_spill_file(spill_buf.as_bytes(), "ndjson");
            }
        }
        if kept > 0 {
            let chunk = if params.format.as_deref() == Some("compact") {
                let sigil = batch_to_compact_sigil(&RecordBatch::merged(&out.batches, kept));
                let safe = match redact_env {
                    Some(env) => redact_secrets(&sigil, env),
                    None => sigil,
                };
                RpcEvent::StreamChunk {
                    id: id.clone(),
                    records: None,
                    compact: Some(safe),
                    stdout: None,
                    stderr: None,
                }
            } else {
                RpcEvent::StreamChunk {
                    id: id.clone(),
                    records: Some(records.take(kept)),
                    compact: None,
                    stdout: None,
                    stderr: None,
                }
            };
            send(writer, &chunk)?;
        }
    }

    // Chunks are merged per kind, so notices like "running the real ls" must be sent before the output they announce.
    if !out.stderr.is_empty() {
        let text = match redact_env {
            Some(env) => redact_secrets(&out.stderr, env),
            None => out.stderr,
        };
        let chunk = RpcEvent::StreamChunk {
            id: id.clone(),
            records: None,
            compact: None,
            stdout: None,
            stderr: Some(text),
        };
        send(writer, &chunk)?;
    }

    if !out.stdout.is_empty() {
        let bytes = out.stdout;
        let text_full = String::from_utf8_lossy(&bytes);
        let mut aborted = false;
        for line in text_full.lines() {
            if let Some((rule, matched)) = match_stream_rule(&params.stream_rules, line) {
                let ev = RpcEvent::RuleTriggered {
                    id: id.clone(),
                    rule: rule.name.clone(),
                    matched_line: matched,
                };
                send(writer, &ev)?;
                if rule.abort_on_match {
                    exit_code = 1;
                    aborted = true;
                    break;
                }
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
                let raw_text = String::from_utf8_lossy(slice).to_string();
                let text = match redact_env {
                    Some(env) => redact_secrets(&raw_text, env),
                    None => raw_text,
                };
                let chunk = RpcEvent::StreamChunk {
                    id: id.clone(),
                    records: None,
                    compact: None,
                    stdout: Some(text),
                    stderr: None,
                };
                send(writer, &chunk)?;
            }
        }
    }

    Ok(OutputSummary {
        exit_code,
        truncated,
        spill_uri,
    })
}
