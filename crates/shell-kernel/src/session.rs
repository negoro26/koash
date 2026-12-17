use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use nix::sys::resource::Resource;
use nix::sys::signal::{SigHandler, Signal, signal};
use nix::sys::stat::{Mode, umask};
use nix::sys::termios::{SetArg, Termios, tcgetattr, tcsetattr};
use nix::unistd::{Pid, getpgrp, isatty, setpgid, tcgetpgrp, tcsetpgrp};
use shell_syntax::ast::{FunctionDef, FunctionName, Name};
use shell_value::{Code, Status, StructuredDiagnostic, TaintLevel};

use crate::fs_util::reflink_or_copy;
use crate::io::Fds;
use crate::kill::KillSwitch;
use crate::landlock::SandboxPolicy;
use crate::options::Options;
use crate::postimage::Postimages;
use crate::undo_store::{Snapshot, SnapshotError, UndoStore};
use crate::vars::Vars;

fn same_directory(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

fn startup_cwd() -> Result<(PathBuf, bool), StructuredDiagnostic> {
    let logical = std::env::var_os("PWD").map(PathBuf::from).filter(|pwd| {
        pwd.is_absolute()
            && pwd
                .components()
                .all(|c| !matches!(c, Component::CurDir | Component::ParentDir))
            && same_directory(pwd, Path::new("."))
    });
    match logical {
        Some(pwd) => Ok((pwd, true)),
        None => std::env::current_dir()
            .map(|cwd| (cwd, false))
            .map_err(|e| StructuredDiagnostic::from_io(Code::Getcwd, &e, None)),
    }
}

struct Masks {
    inherited: u32,
    process: u32,
}

static MASKS: Mutex<Option<Masks>> = Mutex::new(None);

fn with_masks<R>(f: impl FnOnce(&mut Masks) -> R) -> R {
    let mut slot = MASKS.lock().unwrap_or_else(PoisonError::into_inner);
    f(slot.get_or_insert_with(|| {
        let current = umask(Mode::empty());
        umask(current);
        Masks {
            inherited: current.bits(),
            process: current.bits(),
        }
    }))
}

fn rollback_error(e: std::io::Error) -> StructuredDiagnostic {
    StructuredDiagnostic::from_io(Code::Rollback, &e, None)
}

fn tx_error(code: Code, message: String) -> StructuredDiagnostic {
    StructuredDiagnostic::new(code, message, None, None)
}

fn push_capped<T>(log: &mut Vec<T>, item: T) {
    if log.len() >= LEDGER_MAX_RECORDS {
        log.remove(0);
    }
    log.push(item);
}

const CAPTURE_LIMIT: &str = "capture limit exceeded";

fn stat_for_capture(path: &Path) -> Result<Option<std::fs::Metadata>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot stat {}: {e}", path.display())),
    }
}

fn save_state(
    store: &mut UndoStore,
    path: &Path,
    meta: Option<&std::fs::Metadata>,
    copy_budget: u64,
) -> Result<Preimage, String> {
    let Some(meta) = meta else {
        return Ok(Preimage::Absent);
    };
    let mode = meta.mode() & 0o7777;
    if meta.is_dir() {
        return Ok(Preimage::Dir { mode });
    }
    if !meta.is_file() {
        return Err(format!(
            "{} is not a regular file or directory",
            path.display()
        ));
    }
    match store.snapshot(path, meta.len(), copy_budget) {
        Ok(snapshot) => Ok(Preimage::File { snapshot, mode }),
        Err(SnapshotError::OverBudget) => Err(CAPTURE_LIMIT.to_string()),
        Err(SnapshotError::Io(e)) => Err(format!("cannot snapshot {}: {e}", path.display())),
    }
}

fn restore_state(path: &Path, state: &Preimage) -> Result<(), StructuredDiagnostic> {
    let mode = match state {
        Preimage::File { snapshot, mode } => {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            reflink_or_copy(snapshot.path(), path).map_err(rollback_error)?;
            *mode
        }
        Preimage::Dir { mode } => {
            std::fs::create_dir_all(path).map_err(rollback_error)?;
            *mode
        }
        Preimage::Absent => {
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                let _ = if meta.is_dir() {
                    std::fs::remove_dir_all(path)
                } else {
                    std::fs::remove_file(path)
                };
            }
            return Ok(());
        }
    };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(rollback_error)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Flow {
    #[default]
    Next,
    Break(u32),
    Continue(u32),
    Return,
    Exit,
    Abort,
}

#[derive(Debug, Clone)]
pub struct Function {
    pub def: Arc<FunctionDef>,
    pub source: Arc<str>,
}

impl Function {
    pub fn text(&self) -> &str {
        self.def.span.slice(&self.source)
    }
}

#[derive(Debug, Default)]
pub struct Reports {
    pub diags: Vec<StructuredDiagnostic>,
    pub status: Status,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Running,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Last {
    None,
    Live(Pid),
    Exited(Pid, Status),
}

impl Last {
    pub fn new(pid: Option<Pid>, status: Option<Status>) -> Self {
        match (pid, status) {
            (Some(pid), Some(status)) => Self::Exited(pid, status),
            (Some(pid), None) => Self::Live(pid),
            (None, _) => Self::None,
        }
    }

    pub fn pid(self) -> Option<Pid> {
        match self {
            Self::None => None,
            Self::Live(pid) | Self::Exited(pid, _) => Some(pid),
        }
    }

    pub fn status(self) -> Option<Status> {
        match self {
            Self::Exited(_, status) => Some(status),
            Self::None | Self::Live(_) => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: usize,
    pub pgid: Pid,
    pub pids: Vec<Pid>,
    pub last: Last,
    pub command: String,
    pub state: JobState,
}

impl Job {
    pub fn exited(&mut self, pid: Pid, code: Status) -> Option<Status> {
        self.pids.retain(|&p| p != pid);
        if self.last == Last::Live(pid) {
            self.last = Last::Exited(pid, code);
        }
        self.pids
            .is_empty()
            .then(|| self.last.status().unwrap_or(code))
    }
}

#[derive(Debug)]
pub enum Preimage {
    Absent,
    File { snapshot: Snapshot, mode: u32 },
    Dir { mode: u32 },
}

impl Preimage {
    fn copied_bytes(&self) -> u64 {
        match self {
            Self::File { snapshot, .. } => snapshot.copied_bytes(),
            Self::Absent | Self::Dir { .. } => 0,
        }
    }
}

pub(crate) const TX_CAPTURE_MAX_COPY_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const TX_CAPTURE_MAX_ENTRIES: usize = 10_000;
const LEDGER_MAX_RECORDS: usize = 50;

#[derive(Debug, Default)]
pub struct TxRecord {
    pub id: String,
    pub command: String,
    pub preimages: Vec<(PathBuf, Preimage)>,
    pub opaque_after: Option<String>,
    postimages: Postimages,
    index: HashMap<PathBuf, usize>,
    copied_bytes: u64,
}

struct CaptureOutcome {
    fresh: bool,
    descend: bool,
}

impl TxRecord {
    fn new(id: String, command: String) -> Self {
        Self {
            id,
            command,
            ..Self::default()
        }
    }

    fn capture(&mut self, store: &mut UndoStore, path: &Path) -> Result<CaptureOutcome, String> {
        let meta = stat_for_capture(path)?;
        if let Some(&idx) = self.index.get(path) {
            let was_dir = matches!(self.preimages[idx].1, Preimage::Dir { .. });
            return Ok(CaptureOutcome {
                fresh: false,
                descend: was_dir && meta.is_some_and(|m| m.is_dir()),
            });
        }
        if self.preimages.len() >= TX_CAPTURE_MAX_ENTRIES {
            return Err(CAPTURE_LIMIT.to_string());
        }
        let budget = TX_CAPTURE_MAX_COPY_BYTES.saturating_sub(self.copied_bytes);
        let pre = save_state(store, path, meta.as_ref(), budget)?;
        let is_dir = matches!(pre, Preimage::Dir { .. });
        self.copied_bytes += pre.copied_bytes();
        self.index.insert(path.to_path_buf(), self.preimages.len());
        self.preimages.push((path.to_path_buf(), pre));
        self.postimages = Postimages::Pending;
        Ok(CaptureOutcome {
            fresh: true,
            descend: is_dir,
        })
    }
}

fn walk(
    roots: Vec<PathBuf>,
    mut visit: impl FnMut(&Path) -> Result<bool, String>,
) -> Result<(), String> {
    let mut pending = roots;
    while let Some(path) = pending.pop() {
        if visit(&path)? {
            let unreadable = |e: std::io::Error| format!("cannot read {}: {e}", path.display());
            for entry in std::fs::read_dir(&path).map_err(unreadable)? {
                pending.push(entry.map_err(unreadable)?.path());
            }
        }
    }
    Ok(())
}

#[derive(Debug)]
struct RedoRecord {
    txs: Vec<TxRecord>,
    replaced: Vec<(PathBuf, Preimage)>,
}

pub(crate) struct Terminal {
    pub(crate) fd: OwnedFd,
    saved: Option<Termios>,
}

pub struct Session {
    pub cwd: PathBuf,
    origin: PathBuf,
    pub vars: Vars,
    pub fds: Fds,
    pub procsubst: Vec<u32>,
    pub functions: Arc<BTreeMap<FunctionName, Function>>,
    pub traps: BTreeMap<String, String>,
    pub last_status: Status,
    pub shell_pgid: Pid,
    pub(crate) terminal: Option<Terminal>,
    pub jobs: Vec<Job>,
    pub finished_jobs: Vec<(usize, Pid, Status)>,
    pub next_job_id: usize,
    pub(crate) exit_request: Option<Status>,
    pub(crate) flow: Flow,
    pub(crate) condition_depth: u32,
    pub(crate) calls: u32,
    pub(crate) loops: u32,
    pub owns_process: bool,
    pub mutated_files: Vec<String>,
    pub read_files: Vec<String>,
    pub sandbox: SandboxPolicy,
    pub tx_log: Vec<TxRecord>,
    redo_log: Vec<RedoRecord>,
    opaque_floor: Option<String>,
    undo_store: UndoStore,
    pub next_tx_id: usize,
    tx_open: bool,
    tx_scope: u32,
    tx_command: String,
    tx_pending_opaque: Option<String>,
    pub taint: TaintLevel,
    pub protected_root: Option<PathBuf>,
    pub last_active_at: Instant,
    pub idle_ttl: Duration,
    pub parent_id: Option<String>,
    pub kill: KillSwitch,
    reports: Reports,
    fallback_noticed: HashSet<String>,
    pub aliases: BTreeMap<String, String>,
    pub dir_stack: Vec<PathBuf>,
    pub options: Options,
    pub umask: u32,
    pub(crate) soft_limits: BTreeMap<i32, u64>,
}

impl Session {
    pub(crate) fn blank(cwd: PathBuf, vars: Vars) -> Self {
        static NEXT_UID: AtomicU64 = AtomicU64::new(1);
        let uid = NEXT_UID.fetch_add(1, Ordering::Relaxed);
        Self {
            undo_store: UndoStore::new(cwd.clone(), format!("{}-{uid}", std::process::id())),
            origin: cwd.clone(),
            cwd,
            vars,
            fds: Fds::default(),
            procsubst: Vec::new(),
            functions: Arc::default(),
            traps: BTreeMap::new(),
            last_status: Status::OK,
            shell_pgid: getpgrp(),
            terminal: None,
            jobs: Vec::new(),
            finished_jobs: Vec::new(),
            next_job_id: 1,
            exit_request: None,
            flow: Flow::Next,
            condition_depth: 0,
            calls: 0,
            loops: 0,
            owns_process: false,
            mutated_files: Vec::new(),
            read_files: Vec::new(),
            sandbox: SandboxPolicy::default(),
            tx_log: Vec::new(),
            redo_log: Vec::new(),
            opaque_floor: None,
            next_tx_id: 1,
            tx_open: false,
            tx_scope: 0,
            tx_command: String::new(),
            tx_pending_opaque: None,
            taint: TaintLevel::TrustedLocal,
            protected_root: None,
            last_active_at: Instant::now(),
            idle_ttl: Duration::from_secs(900),
            parent_id: None,
            kill: KillSwitch::default(),
            reports: Reports::default(),
            fallback_noticed: HashSet::new(),
            aliases: BTreeMap::new(),
            dir_stack: Vec::new(),
            options: Options::default(),
            umask: with_masks(|masks| masks.inherited),
            soft_limits: BTreeMap::new(),
        }
    }

    pub fn set_cwd(&mut self, dir: PathBuf) {
        self.cwd = dir;
        self.publish_pwd();
    }

    pub fn start_in(&mut self, dir: PathBuf) {
        self.origin.clone_from(&dir);
        self.set_cwd(dir);
    }

    pub fn origin(&self) -> &Path {
        &self.origin
    }

    fn publish_pwd(&mut self) {
        if let Some(name) = Name::parse("PWD") {
            let _ = self
                .vars
                .set_scalar(&name, self.cwd.to_string_lossy().into_owned());
            self.vars.set_exported(&name, true);
        }
    }

    pub fn flag_string(&self) -> String {
        let o = &self.options;
        [
            (o.errexit, 'e'),
            (o.noglob, 'f'),
            (true, 'h'),
            (self.interactive(), 'i'),
            (o.nounset, 'u'),
            (true, 'B'),
            (o.command, 'c'),
        ]
        .into_iter()
        .filter_map(|(on, flag)| on.then_some(flag))
        .collect()
    }

    pub fn new(interactive: bool) -> Result<Self, StructuredDiagnostic> {
        let (cwd, inherited) = startup_cwd()?;
        let mut session = Self::blank(cwd, Vars::from_process_env());
        let shlvl = session
            .vars
            .get_scalar("SHLVL")
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0)
            + 1;
        if let Some(name) = Name::parse("SHLVL") {
            let _ = session.vars.set_scalar(&name, shlvl.to_string());
            session.vars.set_exported(&name, true);
        }
        if !inherited {
            session.publish_pwd();
        }
        if session.vars.get("OPTIND").is_none()
            && let Some(name) = Name::parse("OPTIND")
        {
            let _ = session.vars.set_scalar(&name, "1".to_string());
        }
        if interactive && isatty(0).unwrap_or(false) {
            session.claim_terminal()?;
        }
        Ok(session)
    }

    fn claim_terminal(&mut self) -> Result<(), StructuredDiagnostic> {
        let stdin = std::io::stdin();
        let tty = stdin
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| StructuredDiagnostic::from_io(Code::Tty, &e, None))?;
        while tcgetpgrp(&stdin).unwrap_or(self.shell_pgid) != self.shell_pgid {
            let _ = nix::sys::signal::killpg(self.shell_pgid, Some(Signal::SIGTTIN));
        }
        for sig in [
            Signal::SIGINT,
            Signal::SIGQUIT,
            Signal::SIGTSTP,
            Signal::SIGTTIN,
            Signal::SIGTTOU,
        ] {
            let _ = unsafe { signal(sig, SigHandler::SigIgn) };
        }
        let my_pid = nix::unistd::getpid();
        if self.shell_pgid != my_pid {
            let _ = setpgid(my_pid, my_pid);
            self.shell_pgid = my_pid;
        }
        let _ = tcsetpgrp(&stdin, self.shell_pgid);
        self.terminal = Some(Terminal {
            fd: tty,
            saved: tcgetattr(&stdin).ok(),
        });
        Ok(())
    }

    pub fn interactive(&self) -> bool {
        self.terminal.is_some()
    }

    pub fn set_umask(&mut self, mask: u32) {
        self.umask = mask & 0o777;
        with_masks(|masks| {
            let lowered = masks.process & self.umask;
            if lowered != masks.process {
                umask(Mode::from_bits_truncate(lowered));
                masks.process = lowered;
            }
        });
    }

    pub fn creation_mode(&self, requested: u32) -> u32 {
        requested & !self.umask
    }

    pub fn child_umask(&self) -> Option<u32> {
        with_masks(|masks| (masks.process != self.umask).then_some(self.umask))
    }

    pub fn soft_limit(&self, resource: Resource) -> Option<u64> {
        self.soft_limits.get(&(resource as i32)).copied()
    }

    pub fn set_soft_limit(&mut self, resource: Resource, soft: u64) {
        self.soft_limits.insert(resource as i32, soft);
    }

    pub(crate) fn child_soft_limits(&self) -> Vec<(i32, u64)> {
        self.soft_limits.iter().map(|(r, v)| (*r, *v)).collect()
    }

    pub fn request_exit(&mut self, status: Status) {
        self.exit_request = Some(status);
    }

    pub fn exit_requested(&self) -> Option<Status> {
        self.exit_request
    }

    pub fn clear_exit(&mut self) {
        self.exit_request = None;
    }

    pub fn request_flow(&mut self, flow: Flow) {
        self.flow = flow;
    }

    pub fn take_flow(&mut self) -> Flow {
        std::mem::take(&mut self.flow)
    }

    pub fn in_condition(&self) -> bool {
        self.condition_depth > 0
    }

    pub fn errexit_active(&self) -> bool {
        self.options.errexit && !self.in_condition()
    }

    pub fn begin_condition(&mut self) {
        self.condition_depth += 1;
    }

    pub fn end_condition(&mut self) {
        self.condition_depth = self.condition_depth.saturating_sub(1);
    }

    pub fn call_depth(&self) -> u32 {
        self.calls
    }

    pub fn begin_call(&mut self) {
        self.calls += 1;
    }

    pub fn end_call(&mut self) {
        self.calls = self.calls.saturating_sub(1);
    }

    pub fn loop_depth(&self) -> u32 {
        self.loops
    }

    pub fn begin_loop(&mut self) {
        self.loops += 1;
    }

    pub fn end_loop(&mut self) {
        self.loops = self.loops.saturating_sub(1);
    }

    pub fn define_function(&mut self, name: FunctionName, function: Function) {
        Arc::make_mut(&mut self.functions).insert(name, function);
    }

    pub fn function(&self, name: &str) -> Option<&Function> {
        if self.functions.is_empty() {
            return None;
        }
        self.functions.get(name)
    }

    pub fn report(&mut self, diag: StructuredDiagnostic) {
        self.report_status(diag.code.status());
        self.reports.diags.push(diag);
    }

    pub fn report_status(&mut self, status: Status) {
        self.reports.status = self.reports.status.max(status);
    }

    pub fn take_reports(&mut self) -> Reports {
        std::mem::take(&mut self.reports)
    }

    pub fn parse(&self, src: &str) -> Result<shell_syntax::Program, shell_syntax::SyntaxError> {
        if self.aliases.is_empty() {
            return shell_syntax::parse(src);
        }
        let expanded = shell_syntax::expand_aliases(src, |name| self.aliases.get(name).cloned());
        shell_syntax::parse(&expanded).map_err(|mut err| {
            if expanded != src {
                err.span = shell_syntax::Span::new(0, src.len());
                err.message = format!("{} (after alias expansion)", err.message);
            }
            err
        })
    }

    pub fn first_fallback(&mut self, command: &str) -> bool {
        self.fallback_noticed.insert(command.to_string())
    }

    pub fn fork_detached(&self) -> Self {
        let mut child = Self {
            traps: self.traps.clone(),
            shell_pgid: self.shell_pgid,
            next_tx_id: self.next_tx_id,
            taint: self.taint,
            sandbox: self.sandbox.clone(),
            origin: self.origin.clone(),
            idle_ttl: Duration::from_secs(300),
            ..Self::blank(self.cwd.clone(), self.vars.clone())
        };
        child.set_state(self.state());
        child
    }

    pub fn fork_isolated(&self, parent_id: String) -> Self {
        Self {
            parent_id: Some(parent_id),
            protected_root: Some(self.cwd.clone()),
            ..self.fork_detached()
        }
    }

    pub fn touch(&mut self) {
        self.last_active_at = Instant::now();
    }

    pub fn is_expired(&self) -> bool {
        self.jobs.is_empty() && self.last_active_at.elapsed() > self.idle_ttl
    }

    pub fn begin_tx(&mut self, command: &str) {
        if self.tx_scope == 0 {
            self.close_tx();
            self.tx_open = true;
            self.tx_command.clear();
            self.tx_command.push_str(command);
        }
    }

    pub fn in_tx<R>(&mut self, command: &str, body: impl FnOnce(&mut Self) -> R) -> R {
        self.begin_tx(command);
        self.tx_scope += 1;
        let out = body(self);
        self.tx_scope -= 1;
        self.finish_tx();
        out
    }

    fn materialize_tx(&mut self) {
        if self.tx_open {
            self.tx_open = false;
            let id = format!("tx_{:03}", self.next_tx_id);
            self.next_tx_id += 1;
            let mut tx = TxRecord::new(id, self.tx_command.clone());
            tx.opaque_after = self.tx_pending_opaque.take();
            push_capped(&mut self.tx_log, tx);
        }
    }

    pub fn record_preimage(&mut self, path: &Path) -> bool {
        let captured = self.capture_one(path).map(drop);
        self.captured(captured)
    }

    pub fn record_tree(&mut self, path: &Path) -> bool {
        let captured = walk(vec![path.to_path_buf()], |next| self.capture_one(next));
        self.captured(captured)
    }

    fn captured(&mut self, result: Result<(), String>) -> bool {
        result
            .inspect_err(|reason| self.mark_capture_failed(reason))
            .is_ok()
    }

    fn capture_one(&mut self, path: &Path) -> Result<bool, String> {
        self.materialize_tx();
        let Some(tx) = self.tx_log.last_mut() else {
            return Ok(false);
        };
        let outcome = tx.capture(&mut self.undo_store, path)?;
        if outcome.fresh {
            self.redo_log.clear();
            self.opaque_floor = None;
        }
        Ok(outcome.descend)
    }

    pub fn record_output_target(&mut self, path: &Path) -> bool {
        let stateless = std::fs::metadata(path).is_ok_and(|m| {
            let kind = m.file_type();
            kind.is_char_device() || kind.is_fifo()
        });
        stateless || self.record_preimage(path)
    }

    fn mark_capture_failed(&mut self, reason: &str) {
        let command = if self.tx_open {
            &self.tx_command
        } else {
            self.tx_log.last().map_or("", |t| &t.command)
        };
        let what = format!("{command}: {reason}");
        self.mark_opaque(what);
        if let Some(tx) = self.tx_log.last_mut() {
            tx.postimages = Postimages::Unverifiable;
        }
    }

    fn carry_opaque(&mut self, what: String, unverifiable: bool) {
        self.mark_opaque(what);
        if unverifiable && let Some(top) = self.tx_log.last_mut() {
            top.postimages = Postimages::Unverifiable;
        }
    }

    pub fn mark_opaque(&mut self, what: String) {
        self.redo_log.clear();
        let slot = if self.tx_open {
            &mut self.tx_pending_opaque
        } else {
            match self.tx_log.last_mut() {
                Some(tx) => &mut tx.opaque_after,
                None => &mut self.opaque_floor,
            }
        };
        slot.get_or_insert(what);
    }

    pub fn finish_tx(&mut self) {
        if self.tx_scope == 0 {
            self.close_tx();
        }
    }

    fn close_tx(&mut self) {
        if self.tx_open {
            self.tx_open = false;
            if let Some(what) = self.tx_pending_opaque.take() {
                self.mark_opaque(what);
            }
        } else if self.tx_log.last().is_some_and(|t| t.preimages.is_empty())
            && let Some(empty) = self.tx_log.pop()
        {
            self.next_tx_id -= 1;
            if let Some(what) = empty.opaque_after {
                self.carry_opaque(what, empty.postimages.is_unverifiable());
            }
        } else if let Some(tx) = self.tx_log.last_mut()
            && tx.opaque_after.is_none()
            && tx.postimages.is_pending()
        {
            tx.postimages = Postimages::capture(
                tx.preimages.iter().map(|(path, _)| path.as_path()),
                TX_CAPTURE_MAX_COPY_BYTES,
                TX_CAPTURE_MAX_ENTRIES,
            );
        }
    }

    pub fn rollback_tx(&mut self, tx_id: &str) -> Result<usize, StructuredDiagnostic> {
        let pos = self
            .tx_log
            .iter()
            .position(|t| t.id == tx_id)
            .ok_or_else(|| {
                tx_error(Code::TxNotFound, format!("transaction `{tx_id}` not found"))
            })?;
        for (path, _) in self.tx_log[pos..]
            .iter()
            .rev()
            .flat_map(|t| t.preimages.iter().rev())
        {
            self.sandbox.check_write(path)?;
        }
        let drained: Vec<TxRecord> = self.tx_log.drain(pos..).collect();
        // Rollback does not undo what an external did after these records, so the marker keeps guarding the new top.
        if let Some(marked) = drained.iter().rev().find(|t| t.opaque_after.is_some()) {
            let what = marked.opaque_after.clone().unwrap_or_default();
            self.carry_opaque(what, marked.postimages.is_unverifiable());
        }
        let replaced = self.save_replaced(&drained);
        let restored = drained.iter().map(|t| t.preimages.len()).sum();
        for (path, pre) in drained.iter().rev().flat_map(|t| t.preimages.iter().rev()) {
            restore_state(path, pre)?;
        }
        if let Some(replaced) = replaced {
            let record = RedoRecord {
                txs: drained,
                replaced,
            };
            push_capped(&mut self.redo_log, record);
        }
        Ok(restored)
    }

    fn save_replaced(&mut self, txs: &[TxRecord]) -> Option<Vec<(PathBuf, Preimage)>> {
        let mut saved = TxRecord::new(String::new(), String::new());
        // Restoring an absent path deletes whatever is there, including a whole tree. Those roots
        // go first so a plain visit of the same path from another record cannot hide its children.
        let mut roots: Vec<(&PathBuf, bool)> = txs
            .iter()
            .flat_map(|t| &t.preimages)
            .map(|(path, pre)| (path, matches!(pre, Preimage::Absent)))
            .collect();
        roots.sort_by_key(|&(_, descend)| !descend);
        for (root, descend) in roots {
            walk(vec![root.clone()], |path| {
                let outcome = saved.capture(&mut self.undo_store, path)?;
                Ok(outcome.fresh && outcome.descend && descend)
            })
            .ok()?;
        }
        Some(saved.preimages)
    }

    pub fn redo_last(&mut self) -> Result<Option<(String, usize)>, StructuredDiagnostic> {
        self.close_tx();
        let Some(record) = self.redo_log.last() else {
            return Ok(None);
        };
        for (path, _) in record.replaced.iter().rev() {
            self.sandbox.check_write(path)?;
        }
        let Some(record) = self.redo_log.pop() else {
            return Ok(None);
        };
        for (path, state) in record.replaced.iter().rev() {
            restore_state(path, state)?;
        }
        let restored = record.replaced.len();
        let first = record.txs.first().map(|t| t.id.clone()).unwrap_or_default();
        self.tx_log.extend(record.txs);
        if self.tx_log.len() > LEDGER_MAX_RECORDS {
            self.tx_log.drain(..self.tx_log.len() - LEDGER_MAX_RECORDS);
        }
        Ok(Some((first, restored)))
    }

    pub fn redo_depth(&self) -> usize {
        self.redo_log.len()
    }

    pub fn undo_last(
        &mut self,
        force: bool,
    ) -> Result<Option<(String, usize)>, StructuredDiagnostic> {
        self.close_tx();
        let opaque = |message: String| tx_error(Code::TxOpaque, message);
        let Some(last) = self.tx_log.last() else {
            return self.opaque_floor.as_ref().map_or(Ok(None), |cmd| {
                Err(opaque(format!(
                    "\"{cmd}\" ran and is not undoable; nothing is recorded before it"
                )))
            });
        };
        if let Some(cmd) = &last.opaque_after
            && !force
        {
            let id = &last.id;
            let drifted = last
                .postimages
                .drifted(TX_CAPTURE_MAX_COPY_BYTES, TX_CAPTURE_MAX_ENTRIES);
            match drifted.as_deref() {
                Some([]) => {}
                Some(paths) => {
                    let paths: Vec<_> = paths.iter().map(|p| p.display().to_string()).collect();
                    return Err(opaque(format!(
                        "\"{cmd}\" modified {} after {id}; run \"undo --force\" or \"rollback {id}\" to overwrite external changes",
                        paths.join(", ")
                    )));
                }
                None => {
                    return Err(opaque(format!(
                        "\"{cmd}\" ran after {id} and is not undoable; run \"undo --force\" or \"rollback {id}\" to revert {id} anyway"
                    )));
                }
            }
        }
        let last = last.id.clone();
        let count = self.rollback_tx(&last)?;
        Ok(Some((last, count)))
    }

    pub fn record_read(&mut self, path: &Path) {
        let entry = path.to_string_lossy();
        if !self.read_files.iter().any(|seen| *seen == entry) {
            self.read_files.push(entry.into_owned());
        }
    }

    pub fn check_write_allowed(&self, path: &Path) -> Result<(), StructuredDiagnostic> {
        self.sandbox.check_write(path)
    }

    pub fn record_mutation(&mut self, path: impl Into<String>) {
        let p = path.into();
        if !self.mutated_files.contains(&p) {
            self.mutated_files.push(p);
        }
    }

    pub fn add_job(
        &mut self,
        pgid: Pid,
        pids: Vec<Pid>,
        last: Last,
        command: String,
        state: JobState,
    ) -> usize {
        let id = self.next_job_id;
        self.next_job_id += 1;
        self.jobs.push(Job {
            id,
            pgid,
            pids,
            last,
            command,
            state,
        });
        self.publish_job_groups();
        id
    }

    pub fn remove_job(&mut self, id: usize) -> Option<Job> {
        let at = self.jobs.iter().position(|j| j.id == id)?;
        let job = self.jobs.remove(at);
        self.publish_job_groups();
        Some(job)
    }

    pub fn retire_job(&mut self, id: usize, code: Status) {
        if let Some(job) = self.remove_job(id)
            && let Some(last) = job.last.pid()
        {
            self.finished_jobs.push((id, last, code));
        }
    }

    pub fn publish_job_groups(&self) {
        let own = self.shell_pgid;
        crate::job_signals::publish(
            self.jobs
                .iter()
                .filter(|j| j.pgid != own)
                .map(|j| j.pgid.as_raw()),
        );
    }

    pub fn give_terminal(&self, pgid: Pid) {
        if let Some(terminal) = &self.terminal {
            let _ = tcsetpgrp(&terminal.fd, pgid);
        }
    }

    pub fn restore_terminal(&self) {
        let Some(terminal) = &self.terminal else {
            return;
        };
        let _ = tcsetpgrp(&terminal.fd, self.shell_pgid);
        if let Some(saved) = &terminal.saved {
            let _ = tcsetattr(&terminal.fd, SetArg::TCSADRAIN, saved);
        }
    }
}
