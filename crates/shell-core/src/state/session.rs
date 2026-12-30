use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use crate::value::{Code, SeenSecrets, Status, StructuredDiagnostic, TaintLevel};
use nix::sys::resource::{Resource, getrlimit, setrlimit};
use nix::sys::signal::{SigHandler, Signal, signal};
use nix::sys::stat::{Mode, umask};
use nix::sys::termios::{SetArg, Termios, tcgetattr, tcsetattr};
use nix::unistd::{Pid, getpgrp, isatty, setpgid, tcgetpgrp, tcsetpgrp};
use serde::{Deserialize, Serialize};
use shell_syntax::ast::{Command, CompoundKind, FunctionDef, FunctionName, ListOp, Name};

use crate::policy::confine::{Ceiling, Gate, WriteRoots};
use crate::policy::landlock::SandboxPolicy;
use crate::state::budget::Pool;
use crate::state::cwd::{Cwd, deleted_process_cwd};
use crate::state::io::{Endpoint, Fds};
use crate::state::kill::KillSwitch;
use crate::state::ledger::Ledger;
use crate::state::options::{OptionId, Options};
use crate::state::scope::ForkImage;
use crate::state::traps::{DEBUG, Traps};
use crate::state::vars::Vars;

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
            .or_else(|e| deleted_process_cwd().ok_or(e))
            .map(|cwd| (cwd, false))
            .map_err(|e| StructuredDiagnostic::from_io(Code::Getcwd, &e, None)),
    }
}

static OWN_FORKS: OnceLock<u64> = OnceLock::new();

pub fn own_forks_follow_ulimit() {
    if let Ok((soft, _)) = getrlimit(Resource::RLIMIT_NPROC) {
        let _ = OWN_FORKS.set(soft);
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the kernel checks RLIMIT_NPROC of the process that forks; only the soft limit moves, so a subshell can end its own"
)]
fn limit_own_forks(soft: Option<u64>) {
    let Some(&inherited) = OWN_FORKS.get() else {
        return;
    };
    let wanted = soft.unwrap_or(inherited);
    if let Ok((current, hard)) = getrlimit(Resource::RLIMIT_NPROC)
        && current != wanted
    {
        let _ = setrlimit(Resource::RLIMIT_NPROC, wanted.min(hard), hard);
    }
}

struct Masks {
    inherited: u32,
    process: u32,
}

static MASKS: Mutex<Option<Masks>> = Mutex::new(None);

#[expect(
    clippy::disallowed_methods,
    reason = "the worker caps its own process once at startup; every later process inherits the cap"
)]
pub fn cap_process(caps: &[(Resource, u64)]) -> Result<(), StructuredDiagnostic> {
    for &(resource, cap) in caps {
        let refuse = |e: nix::errno::Errno| {
            StructuredDiagnostic::new(
                Code::Param,
                format!("cannot cap {resource:?}: {e}"),
                None,
                None,
            )
        };
        let (_, hard) = getrlimit(resource).map_err(refuse)?;
        let capped = hard.min(cap);
        setrlimit(resource, capped, capped).map_err(refuse)?;
    }
    Ok(())
}

#[expect(
    clippy::disallowed_methods,
    reason = "class F debt: the process umask is lowered from session scope; a per-session worker removes it"
)]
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
    pub file: Option<Arc<str>>,
    pub exported: bool,
    pub readonly: bool,
}

pub(crate) fn names_pid(text: &str) -> bool {
    memchr::memmem::find(text.as_bytes(), b"BASHPID").is_some()
}

const IMPORT_PREFIX: &str = "BASH_FUNC_";
const IMPORT_SUFFIX: &str = "%%";

pub type Functions = BTreeMap<FunctionName, Arc<Function>>;

impl Function {
    pub fn text(&self) -> Cow<'_, str> {
        self.text_from(self.def.span.start)
    }

    fn text_from(&self, start: usize) -> Cow<'_, str> {
        let text = &self.source[start..self.def.span.end];
        match self.def.heredocs {
            Some(bodies) => Cow::Owned(format!("{text}\n{}", bodies.slice(&self.source))),
            None => Cow::Borrowed(text),
        }
    }

    fn env_value(&self) -> String {
        let body = self.text_from(self.def.body.span.start);
        match self.def.body.kind {
            CompoundKind::Brace(_) => format!("() {body}"),
            _ => format!("() {{ {body}\n}}"),
        }
    }

    fn import(name: &str, value: &str) -> Option<Self> {
        let mut program = shell_syntax::parse(&format!("{name} {value}")).ok()?;
        let item = program.items.pop().filter(|_| program.items.is_empty())?;
        if item.op == Some(ListOp::Background) {
            return None;
        }
        match <[Command; 1]>::try_from(item.pipeline.commands) {
            Ok([Command::Function(def)]) if def.name.as_str() == name && !name.contains('/') => {
                Some(Self {
                    def: Arc::new(def),
                    source: Arc::from(program.source),
                    file: Some("environment".into()),
                    exported: true,
                    readonly: false,
                })
            }
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
pub struct Reports {
    pub diags: Vec<StructuredDiagnostic>,
    pub status: Status,
    pub downstream: Status,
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
    pub shell: u32,
    pub disowned: bool,
    pub noticed: bool,
    pub(crate) processes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct JobNote {
    id: usize,
    pid: i32,
    command: String,
    stopped: bool,
}

pub(crate) struct Coproc {
    pub(crate) job: usize,
    pub(crate) shell: u32,
    pub(crate) names: [Name; 2],
    pub(crate) ends: [(u32, Weak<OwnedFd>); 2],
}

#[derive(Debug, Clone)]
pub struct FinishedJob {
    pub id: usize,
    pub pid: Pid,
    pub status: Status,
    pub shell: u32,
    pub waited: bool,
    pub command: String,
    pub noticed: bool,
    pub disowned: bool,
    pub(crate) unsignaled: usize,
}

impl Job {
    pub fn leader(&self, shell_pgid: Pid) -> Pid {
        match self.pids.first() {
            Some(&pid) if self.pgid == shell_pgid => pid,
            _ => self.pgid,
        }
    }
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

pub(crate) struct Terminal {
    pub(crate) fd: OwnedFd,
    saved: Option<Termios>,
}

#[derive(Debug, Clone)]
pub enum Refusal {
    Policy(StructuredDiagnostic),
    Precheck(String),
}

impl Refusal {
    pub fn message(self) -> String {
        match self {
            Self::Policy(diag) => diag.message,
            Self::Precheck(reason) => reason,
        }
    }

    pub(crate) fn into_diag(self) -> StructuredDiagnostic {
        match self {
            Self::Policy(diag) => diag,
            Self::Precheck(reason) => StructuredDiagnostic::new(Code::Policy, reason, None, None),
        }
    }
}

const MAX_NESTING: u32 = 24_000;

pub struct Session {
    retained: Pool,
    pub cwd: Cwd,
    origin: PathBuf,
    pub vars: Vars,
    pub fds: Fds,
    pub(crate) procsubst: Vec<u32>,
    pub functions: Arc<Functions>,
    pub traps: Traps,
    pub ignored_on_entry: HashSet<String>,
    pub last_status: Status,
    pub(crate) command: shell_syntax::Span,
    pub shell_pgid: Pid,
    pub(crate) terminal: Option<Terminal>,
    pub jobs: Vec<Job>,
    pub(crate) coprocs: Vec<Coproc>,
    pub finished_jobs: Vec<FinishedJob>,
    pub(crate) ended_children: usize,
    pub(crate) functions_name_pid: bool,
    pub next_job_id: usize,
    pub(crate) shell: u32,
    pub(crate) shells: u32,
    pub(crate) shell_chain: Vec<u32>,
    pub(crate) jobs_from: usize,
    pub(crate) inherited_jobs: Vec<Job>,
    pub(crate) trace_depth: u32,
    pub(crate) trace_shown: bool,
    pub(crate) exit_request: Option<Status>,
    pub(crate) flow: Flow,
    pub(crate) condition_depth: u32,
    pub(crate) calls: u32,
    nesting: u32,
    pub(crate) announced: bool,
    pub(crate) busy_traps: Vec<&'static str>,
    pub(crate) loops: u32,
    pub owns_process: bool,
    pub ended_by: Option<Signal>,
    pub(crate) missing_handlers: u32,
    pub mutated_files: Vec<String>,
    pub read_files: Vec<String>,
    sandbox: SandboxPolicy,
    ceiling: Ceiling,
    pinned: Option<Arc<WriteRoots>>,
    fds_opened_under: SandboxPolicy,
    pub ledger: Ledger,
    pub taint: TaintLevel,
    pub seen_secrets: Arc<SeenSecrets>,
    pub protected_root: Option<PathBuf>,
    pub last_active_at: Instant,
    pub idle_ttl: Duration,
    pub kill: KillSwitch,
    reports: Reports,
    fallback_noticed: HashSet<String>,
    pub aliases: BTreeMap<String, String>,
    pub dir_stack: Vec<PathBuf>,
    pub options: Options,
    pub umask: u32,
    pub(crate) soft_limits: BTreeMap<i32, u64>,
    pub(crate) hard_limits: BTreeMap<i32, u64>,
}

fn invoked_path(session: &Session) -> PathBuf {
    let invoked = std::env::args_os().next().unwrap_or_default();
    let path = if invoked.as_encoded_bytes().contains(&b'/') {
        Some(PathBuf::from(invoked))
    } else {
        crate::find_executable(session, &invoked.to_string_lossy())
    };
    path.or_else(|| std::env::current_exe().ok())
        .unwrap_or_default()
}

impl Session {
    pub(crate) fn blank(cwd: PathBuf, vars: Vars) -> Self {
        Self {
            retained: Pool::default(),
            origin: cwd.clone(),
            cwd: cwd.into(),
            vars,
            fds: Fds::default(),
            procsubst: Vec::new(),
            functions: Arc::default(),
            traps: Traps::default(),
            ignored_on_entry: HashSet::new(),
            last_status: Status::OK,
            command: shell_syntax::Span::empty(0),
            shell_pgid: getpgrp(),
            terminal: None,
            jobs: Vec::new(),
            coprocs: Vec::new(),
            finished_jobs: Vec::new(),
            ended_children: 0,
            functions_name_pid: false,
            next_job_id: 1,
            shell: 0,
            shells: 0,
            shell_chain: vec![0],
            jobs_from: 0,
            inherited_jobs: Vec::new(),
            trace_depth: 0,
            trace_shown: false,
            exit_request: None,
            flow: Flow::Next,
            condition_depth: 0,
            calls: 0,
            nesting: 0,
            announced: false,
            busy_traps: Vec::new(),
            loops: 0,
            owns_process: false,
            ended_by: None,
            missing_handlers: 0,
            mutated_files: Vec::new(),
            read_files: Vec::new(),
            sandbox: SandboxPolicy::default(),
            ceiling: Ceiling::unbounded(),
            pinned: None,
            fds_opened_under: SandboxPolicy::default(),
            ledger: Ledger::new(),
            taint: TaintLevel::TrustedLocal,
            seen_secrets: Arc::default(),
            protected_root: None,
            last_active_at: Instant::now(),
            idle_ttl: Duration::from_secs(900),
            kill: KillSwitch::default(),
            reports: Reports::default(),
            fallback_noticed: HashSet::new(),
            aliases: BTreeMap::new(),
            dir_stack: Vec::new(),
            options: Options::default(),
            umask: with_masks(|masks| masks.inherited),
            soft_limits: BTreeMap::new(),
            hard_limits: BTreeMap::new(),
        }
    }

    pub fn retained(&self) -> &Pool {
        &self.retained
    }

    pub fn set_cwd(&mut self, dir: PathBuf) {
        self.cwd = dir.into();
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
        self.options.flag_string(self.interactive())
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
        session.import_functions();
        let invoked = invoked_path(&session);
        session.vars.set_last_arg(&invoked.to_string_lossy());
        let shell = if invoked.is_absolute() {
            invoked
        } else {
            session.cwd.join(invoked)
        };
        session.vars.set_shell(shell.into_os_string());
        if session.vars.get("OPTIND").is_none()
            && let Some(name) = Name::parse("OPTIND")
        {
            let _ = session.vars.set_scalar(&name, "1".to_string());
        }
        if session.vars.get("PS4").is_none()
            && let Some(name) = Name::parse("PS4")
        {
            let _ = session.vars.set_scalar(&name, "+ ".to_string());
        }
        if interactive && isatty(0).unwrap_or(false) {
            session.claim_terminal()?;
        } else if !interactive {
            session.record_ignored_signals();
        }
        Ok(session)
    }

    fn record_ignored_signals(&mut self) {
        const TRAPABLE: [(Signal, &str); 10] = [
            (Signal::SIGHUP, "HUP"),
            (Signal::SIGINT, "INT"),
            (Signal::SIGQUIT, "QUIT"),
            (Signal::SIGTERM, "TERM"),
            (Signal::SIGALRM, "ALRM"),
            (Signal::SIGUSR1, "USR1"),
            (Signal::SIGUSR2, "USR2"),
            (Signal::SIGTSTP, "TSTP"),
            (Signal::SIGTTIN, "TTIN"),
            (Signal::SIGTTOU, "TTOU"),
        ];
        for (sig, name) in TRAPABLE {
            // SAFETY: `sigaction` is a C struct of integers, a signal set and a nullable function
            // pointer, so all zero bytes are a valid value.
            let mut old: nix::libc::sigaction = unsafe { std::mem::zeroed() };
            // SAFETY: a null new action only queries; the kernel writes the current one into `old`,
            // a live local of the type the call expects.
            let rc = unsafe { nix::libc::sigaction(sig as i32, std::ptr::null(), &mut old) };
            if rc == 0 && old.sa_sigaction == nix::libc::SIG_IGN {
                self.ignored_on_entry.insert(name.to_string());
                self.traps.insert(name, String::new());
            }
        }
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
            // SAFETY: the obligation concerns the code a handler runs, and SIG_IGN runs none.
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

    #[expect(
        clippy::disallowed_methods,
        reason = "class F debt: the process umask is lowered from session scope; a per-session worker removes it"
    )]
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

    fn soft_limit(&self, resource: Resource) -> Option<u64> {
        self.soft_limits.get(&(resource as i32)).copied()
    }

    pub fn limits(&self, resource: Resource) -> (u64, u64) {
        let (soft, hard) = getrlimit(resource).unwrap_or((0, 0));
        let hard_set = self.hard_limits.get(&(resource as i32)).copied();
        (
            self.soft_limit(resource).unwrap_or(soft),
            hard_set.unwrap_or(hard),
        )
    }

    pub fn set_limits(&mut self, resource: Resource, (soft, hard): (u64, u64)) {
        self.soft_limits.insert(resource as i32, soft);
        self.hard_limits.insert(resource as i32, hard);
        self.apply_own_limits();
    }

    pub(crate) fn apply_own_limits(&self) {
        let limit = self.soft_limit(Resource::RLIMIT_FSIZE).unwrap_or(u64::MAX);
        self.fds.faults().set_file_limit(limit);
        limit_own_forks(self.soft_limit(Resource::RLIMIT_NPROC));
    }

    pub(crate) fn child_limits(&self) -> Vec<(i32, u64, u64)> {
        let hard = |r| self.hard_limits.get(r).copied().unwrap_or(u64::MAX);
        self.soft_limits
            .iter()
            .map(|(r, soft)| (*r, *soft, hard(r)))
            .collect()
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

    pub(crate) fn debug_armed(&self) -> bool {
        self.traps.traces_commands() && !self.busy_traps.contains(&DEBUG)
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

    pub(crate) fn enter(&mut self, cost: u32) -> Result<(), StructuredDiagnostic> {
        if self.nesting + cost > MAX_NESTING {
            return Err(StructuredDiagnostic::new(
                Code::Nesting,
                "maximum nesting level exceeded",
                None,
                None,
            ));
        }
        self.nesting += cost;
        Ok(())
    }

    pub(crate) fn leave(&mut self, cost: u32) {
        self.nesting -= cost;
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

    pub fn define_function(&mut self, name: FunctionName, mut function: Function) -> bool {
        let old = self.functions.get(name.as_str());
        if old.is_some_and(|old| old.readonly) {
            return false;
        }
        function.exported |= self.options.allexport || old.is_some_and(|old| old.exported);
        self.functions_name_pid |= names_pid(&function.text());
        Arc::make_mut(&mut self.functions).insert(name, Arc::new(function));
        true
    }

    pub fn seal_function(&mut self, name: &str) -> bool {
        match Arc::make_mut(&mut self.functions).get_mut(name) {
            Some(function) => {
                Arc::make_mut(function).readonly = true;
                true
            }
            None => false,
        }
    }

    pub fn export_function(&mut self, name: &str, on: bool) -> bool {
        match Arc::make_mut(&mut self.functions).get_mut(name) {
            Some(function) => {
                Arc::make_mut(function).exported = on;
                true
            }
            None => false,
        }
    }

    pub fn exported_functions(&self) -> impl Iterator<Item = (String, String)> {
        self.functions
            .iter()
            .filter(|(_, function)| function.exported)
            .map(|(name, function)| {
                (
                    format!("{IMPORT_PREFIX}{name}{IMPORT_SUFFIX}"),
                    function.env_value(),
                )
            })
    }

    fn import_functions(&mut self) {
        let mut refused = Vec::new();
        let functions = Arc::make_mut(&mut self.functions);
        self.vars.retain_foreign(|(key, value)| {
            let name = key
                .to_str()
                .and_then(|key| key.strip_prefix(IMPORT_PREFIX)?.strip_suffix(IMPORT_SUFFIX));
            let value = value.to_str().filter(|value| value.starts_with("() {"));
            let (Some(name), Some(value)) = (name, value) else {
                return true;
            };
            match Function::import(name, value) {
                Some(function) => {
                    self.functions_name_pid |= names_pid(value);
                    functions.insert(function.def.name.clone(), Arc::new(function));
                    false
                }
                None => {
                    refused.push(name.to_string());
                    true
                }
            }
        });
        for name in refused {
            self.report(StructuredDiagnostic::new(
                Code::FuncWarning,
                format!("the environment's definition of function `{name}' is not one function definition, ignored"),
                None,
                None,
            ));
        }
    }

    pub fn set_option(&mut self, id: OptionId, on: bool) {
        self.options.set(id, on);
        self.vars.set_export_all(self.options.allexport);
    }

    pub fn shell(&self) -> u32 {
        self.shell
    }

    pub fn visible_jobs(&self) -> Vec<&Job> {
        let shells = &self.shell_chain[self.jobs_from..];
        let inherited = self.inherited_jobs.iter().filter(|_| self.jobs_from == 0);
        let own = self.jobs.iter();
        inherited
            .chain(own.filter(|job| !job.disowned && shells.contains(&job.shell)))
            .collect()
    }

    pub fn trace_deeper<T>(&mut self, body: impl FnOnce(&mut Self) -> T) -> T {
        self.trace_depth += 1;
        let out = body(self);
        self.trace_depth -= 1;
        out
    }

    pub(crate) fn hide_outer_jobs(&mut self) {
        self.jobs_from = self.shell_chain.len() - 1;
    }

    pub(crate) fn job_notes(&self) -> Vec<JobNote> {
        let note = |job: &Job| JobNote {
            id: job.id,
            pid: job.leader(self.shell_pgid).as_raw(),
            command: job.command.clone(),
            stopped: job.state == JobState::Stopped,
        };
        self.visible_jobs().into_iter().map(note).collect()
    }

    pub(crate) fn inherit_jobs(&mut self, notes: Vec<JobNote>) {
        self.inherited_jobs = notes
            .into_iter()
            .map(|note| Job {
                id: note.id,
                pgid: Pid::from_raw(note.pid),
                pids: vec![Pid::from_raw(note.pid)],
                last: Last::None,
                command: note.command,
                state: if note.stopped {
                    JobState::Stopped
                } else {
                    JobState::Running
                },
                shell: 0,
                disowned: false,
                processes: 0,
                noticed: true,
            })
            .collect();
        self.next_job_id = self
            .inherited_jobs
            .iter()
            .map(|job| job.id + 1)
            .max()
            .unwrap_or(1);
    }

    pub fn function(&self, name: &str) -> Option<&Arc<Function>> {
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

    pub fn settle_status(&mut self, status: Status) {
        self.reports.status = status;
    }

    pub fn report_downstream_status(&mut self, status: Status) {
        self.reports.downstream = self.reports.downstream.max(status);
    }

    pub fn take_reports(&mut self) -> Reports {
        std::mem::take(&mut self.reports)
    }

    pub fn parse(&self, src: &str) -> Result<shell_syntax::Program, shell_syntax::SyntaxError> {
        if self.aliases.is_empty() {
            return shell_syntax::parse(src);
        }
        let expanded = shell_syntax::expand_aliases(src, |name| self.aliases.get(name).cloned())?;
        shell_syntax::parse(&expanded).map_err(|mut err| {
            if expanded != src {
                err.span = shell_syntax::Span::new(0, src.len());
                err.message = format!("{} (after alias expansion)", err.message);
            }
            err
        })
    }

    pub fn parse_whole(
        &self,
        src: &str,
    ) -> Result<shell_syntax::Program, shell_syntax::SyntaxError> {
        shell_syntax::close_heredocs(src, |text| self.parse(text))
    }

    pub fn first_fallback(&mut self, command: &str) -> bool {
        self.fallback_noticed.insert(command.to_string())
    }

    pub fn is_procsubst_fd(&self, fd: u32) -> bool {
        self.procsubst.contains(&fd)
    }

    pub fn resolve_path(&self, raw: &str) -> PathBuf {
        let p = Path::new(raw);
        if raw.is_empty() || p.is_absolute() {
            p.to_path_buf()
        } else {
            self.cwd.join(p)
        }
    }

    pub fn fork_image(&self, isolated: bool) -> ForkImage {
        ForkImage {
            snapshot: self.snapshot(),
            traps: BTreeMap::clone(&self.traps),
            taint: self.taint,
            seen_secrets: (*self.seen_secrets).clone(),
            origin: self.origin.clone(),
            ledger_next_id: self.ledger.next_id,
            isolated,
        }
    }

    pub fn from_fork_image(image: ForkImage, ceiling: Ceiling) -> Self {
        let mut child = Self::restore(image.snapshot);
        child.traps = image.traps.into();
        child.arm_traps();
        child.taint = image.taint;
        child.seen_secrets = Arc::new(image.seen_secrets);
        child.origin = image.origin;
        child.set_ceiling(ceiling);
        child.idle_ttl = Duration::from_secs(300);
        child.ledger.next_id = image.ledger_next_id;
        if image.isolated {
            child.protected_root = Some(child.cwd.to_path_buf());
        }
        child
    }

    pub fn begin_tx(&mut self, command: &str) {
        self.ledger.begin(command);
    }

    pub fn in_tx<R>(&mut self, command: &str, body: impl FnOnce(&mut Self) -> R) -> R {
        self.ledger.begin(command);
        self.ledger.scope += 1;
        let out = body(self);
        self.ledger.scope -= 1;
        self.ledger.finish();
        out
    }

    pub fn finish_tx(&mut self) {
        self.ledger.finish();
    }

    pub fn mark_opaque(&mut self, what: String) {
        self.ledger.mark_opaque(what);
    }

    pub fn record_preimage(&mut self, path: &Path) {
        self.ledger.record_preimage(path);
    }

    pub fn record_postimage_hash(&mut self, path: &Path, len: u64, mode: u32, hash: u64) {
        self.ledger.record_postimage_hash(path, len, mode, hash);
    }

    pub fn hash_postimage_slices(slices: &[&[u8]]) -> u64 {
        crate::state::postimage::hash_slices(slices)
    }

    pub fn record_move(&mut self, src: &Path, dest: &Path) {
        self.ledger.record_move(src, dest);
    }

    pub fn record_tree(&mut self, path: &Path) {
        self.ledger.record_tree(path);
    }

    pub fn record_output_target(&mut self, path: &Path) {
        self.ledger.record_output_target(path);
    }

    pub fn rollback_tx(&mut self, tx_id: &str, force: bool) -> Result<usize, StructuredDiagnostic> {
        let gate = self.gate()?;
        self.ledger.rollback(&gate, tx_id, force)
    }

    pub fn undo_last(
        &mut self,
        force: bool,
    ) -> Result<Option<(String, usize)>, StructuredDiagnostic> {
        let gate = self.gate()?;
        self.ledger.undo_last(&gate, force)
    }

    pub fn redo_last(
        &mut self,
        force: bool,
    ) -> Result<Option<(String, usize)>, StructuredDiagnostic> {
        let gate = self.gate()?;
        self.ledger.redo_last(&gate, force)
    }

    pub fn sandbox(&self) -> &SandboxPolicy {
        &self.sandbox
    }

    pub fn ceiling(&self) -> &Ceiling {
        &self.ceiling
    }

    pub fn set_ceiling(&mut self, ceiling: Ceiling) {
        self.sandbox = ceiling.policy().clone();
        self.pinned = ceiling.roots().cloned();
        self.ceiling = ceiling;
    }

    fn deny_all(&mut self) {
        self.sandbox = SandboxPolicy::deny_all();
        self.pinned = None;
    }

    pub(crate) fn seal_deny_all(&mut self) {
        self.ceiling = Ceiling::deny_all();
        self.deny_all();
    }

    pub fn admit_policy(
        &mut self,
        request: Option<&SandboxPolicy>,
        precheck: impl FnOnce(&mut Session, &SandboxPolicy) -> Option<String>,
    ) -> Result<(), Refusal> {
        let narrowed = match self.ceiling.narrow(request, &self.origin) {
            Ok(narrowed) => narrowed,
            Err(diag) => {
                self.deny_all();
                return Err(Refusal::Policy(diag));
            }
        };
        self.deny_all();
        self.reconcile_descriptors(&narrowed.policy);
        if let Some(reason) = precheck(self, &narrowed.policy) {
            self.deny_all();
            return Err(Refusal::Precheck(reason));
        }
        self.pinned = narrowed.roots;
        self.sandbox = narrowed.policy;
        Ok(())
    }

    pub fn touch(&mut self) {
        self.last_active_at = Instant::now();
    }

    pub fn is_expired(&self) -> bool {
        self.last_active_at.elapsed() > self.idle_ttl
    }

    pub fn record_read(&mut self, path: &Path) {
        let entry = path.to_string_lossy();
        if !self.read_files.iter().any(|seen| *seen == entry) {
            self.read_files.push(entry.into_owned());
        }
    }

    fn write_roots(&self) -> Result<Option<Arc<WriteRoots>>, StructuredDiagnostic> {
        if self.sandbox.dry_run || !self.sandbox.write_access.is_restricted() {
            return Ok(None);
        }
        self.pinned.clone().map(Some).ok_or_else(|| {
            StructuredDiagnostic::new(
                Code::Policy,
                "session policy has no held writable roots".to_string(),
                None,
                None,
            )
        })
    }

    pub fn gate(&self) -> Result<Gate, StructuredDiagnostic> {
        if self.sandbox.dry_run {
            return Ok(Gate::Dry);
        }
        Ok(self.write_roots()?.map_or(Gate::Open, Gate::Roots))
    }

    pub(crate) fn landlock_ruleset(&self) -> Result<Option<OwnedFd>, StructuredDiagnostic> {
        let roots = self.write_roots()?;
        self.sandbox.ruleset(roots.as_deref())
    }

    pub fn confine_process(&mut self) -> Result<bool, StructuredDiagnostic> {
        if !self.ceiling.policy().restricted() {
            return Ok(false);
        }
        let abi = crate::policy::landlock::probe_landlock_abi();
        self.ceiling
            .policy()
            .enforceable_at(abi)
            .map_err(|message| StructuredDiagnostic::new(Code::Policy, message, None, None))?;
        let spill = crate::state::spill::pin_worker_dir().map_err(|e| {
            StructuredDiagnostic::new(
                Code::Policy,
                format!("cannot prepare spill directory: {e}"),
                None,
                None,
            )
        })?;
        let ruleset = self.ceiling.policy().ruleset_with_leaves(
            abi,
            self.ceiling.roots().map(Arc::as_ref),
            &[spill],
        )?;
        crate::policy::landlock::confine_process(ruleset.as_ref())
    }

    fn reconcile_descriptors(&mut self, sandbox: &SandboxPolicy) {
        if !self.fds_opened_under.same_write_scope(sandbox) {
            self.fds.drop_files();
            self.fds_opened_under = sandbox.clone();
        }
    }

    pub fn end_exec(&mut self) {
        self.sandbox = self.ceiling.policy().clone();
        self.pinned = self.ceiling.roots().cloned();
    }

    pub fn record_mutation(&mut self, path: impl Into<String>) {
        let p = path.into();
        if !self.mutated_files.contains(&p) {
            self.mutated_files.push(p);
        }
    }

    /// Whether nothing would have to run in this process after its last command.
    pub(crate) fn nothing_left_to_do(&self) -> bool {
        self.owns_process
            && !self.interactive()
            && !self.traps.used()
            && self.jobs.is_empty()
            && self.coprocs.is_empty()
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
            processes: pids.len(),
            id,
            pgid,
            pids,
            last,
            command,
            state,
            shell: self.shell,
            disowned: false,
            noticed: state == JobState::Stopped,
        });
        self.publish_job_groups();
        id
    }

    pub(crate) fn is_coproc_end(&self, endpoint: &Endpoint) -> bool {
        let mut ends = self.coprocs.iter().flat_map(|coproc| &coproc.ends);
        ends.any(|(_, end)| endpoint.is_file(end))
    }

    pub(crate) fn without_coprocs(&self, fds: &Fds) -> Fds {
        let mut fds = fds.clone();
        if !self.coprocs.is_empty() {
            fds.close_where(|fd, endpoint| fd > 2 && self.is_coproc_end(endpoint));
        }
        fds
    }

    pub(crate) fn retire_coprocs(&mut self) {
        let (shell, jobs) = (self.shell, &self.jobs);
        let over = |coproc: &mut Coproc| {
            coproc.shell == shell && !jobs.iter().any(|job| job.id == coproc.job)
        };
        let ended: Vec<Coproc> = self.coprocs.extract_if(.., over).collect();
        for coproc in ended {
            for name in &coproc.names {
                let _ = self.vars.unset(name);
            }
            self.fds.close_where(|fd, open| {
                coproc.ends.iter().any(|(n, e)| *n == fd && open.is_file(e))
            });
        }
    }

    pub fn remove_job(&mut self, id: usize) -> Option<Job> {
        let at = self.jobs.iter().position(|j| j.id == id)?;
        let job = self.jobs.remove(at);
        self.publish_job_groups();
        Some(job)
    }

    pub fn retire_job(&mut self, id: usize, code: Status, noticed: bool) {
        if let Some(job) = self.remove_job(id)
            && let Some(last) = job.last.pid()
            && !job.disowned
        {
            self.finished_jobs.push(FinishedJob {
                id,
                pid: last,
                status: code,
                shell: job.shell,
                waited: false,
                noticed,
                disowned: false,
                unsignaled: job.processes,
                command: job.command,
            });
        }
    }

    pub fn disown_job(&mut self, id: usize, keep_pid: bool) {
        let shell = self.shell;
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) else {
            let mine = |job: &FinishedJob| job.shell == shell && job.id == id;
            if keep_pid {
                for job in self.finished_jobs.iter_mut().filter(|job| mine(job)) {
                    (job.waited, job.disowned) = (true, true);
                }
            } else {
                self.finished_jobs.retain(|job| !mine(job));
            }
            return;
        };
        job.disowned = true;
        if keep_pid && let Some(pid) = job.last.pid() {
            self.finished_jobs.push(FinishedJob {
                id,
                pid,
                status: Status::OK,
                shell: job.shell,
                waited: true,
                noticed: true,
                disowned: true,
                unsignaled: 0,
                command: job.command.clone(),
            });
        }
    }

    pub fn publish_job_groups(&self) {
        let own = self.shell_pgid;
        crate::sys::job_signals::publish(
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
