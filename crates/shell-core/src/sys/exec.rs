use std::ffi::{CString, OsStr};
use std::io::{ErrorKind, Read};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, LazyLock};

use crate::value::{Code, Status, StructuredDiagnostic};
use nix::errno::Errno;
use nix::libc;
use nix::poll::{PollFd, PollFlags, poll};
use nix::sys::signal::{Signal, killpg};
use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid};
use nix::unistd::Pid;

use crate::state::io::Endpoint;
use crate::state::kill::wait_child;
use crate::state::session::{Job, JobState, Session};
use crate::sys::job_signals::{ForegroundWait, ending_signal, forget_signal, signal_foreground};

#[derive(Debug, Clone, Copy)]
pub enum ChildGroup {
    Shared,
    Leader,
    Join(Pid),
}

#[derive(Debug, Clone, Copy)]
pub struct ChildSetup<'a> {
    pub group: ChildGroup,
    pub tty: Option<BorrowedFd<'a>>,
    pub die_with_parent: bool,
    pub reset_signals: bool,
    pub ignore_interrupts: bool,
    pub landlock: Option<BorrowedFd<'a>>,
}

/// A `pre_exec` hook forces std to fork instead of using posix_spawn, so one is installed only when it has work to do.
pub fn prepare_child(command: &mut Command, setup: ChildSetup<'_>) {
    match setup.group {
        ChildGroup::Shared => {}
        ChildGroup::Leader => {
            command.process_group(0);
        }
        ChildGroup::Join(pgid) => {
            command.process_group(pgid.as_raw());
        }
    }
    let ChildSetup {
        tty,
        die_with_parent,
        reset_signals,
        ignore_interrupts,
        landlock,
        ..
    } = setup;
    if tty.is_none()
        && !die_with_parent
        && !reset_signals
        && !ignore_interrupts
        && landlock.is_none()
    {
        return;
    }
    let parent = std::process::id() as libc::pid_t;
    let tty = tty.map(|fd| fd.as_raw_fd());
    let landlock = landlock.map(|fd| fd.as_raw_fd());
    // SAFETY: between fork and exec only async-signal-safe libc calls run, without allocating.
    unsafe {
        command.pre_exec(move || {
            // The shell ignores SIGTTOU, so claiming the terminal must come before the reset below.
            if let Some(fd) = tty {
                libc::tcsetpgrp(fd, libc::getpid());
            }
            if die_with_parent {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                // The parent may already be gone, in which case the signal never comes.
                if libc::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
            }
            if let Some(fd) = landlock
                && (libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                    || libc::syscall(libc::SYS_landlock_restrict_self, fd, 0usize) != 0)
            {
                return Err(std::io::Error::last_os_error());
            }
            if reset_signals {
                for sig in [
                    libc::SIGINT,
                    libc::SIGQUIT,
                    libc::SIGTSTP,
                    libc::SIGTTIN,
                    libc::SIGTTOU,
                ] {
                    libc::signal(sig, libc::SIG_DFL);
                }
            }
            if ignore_interrupts {
                libc::signal(libc::SIGINT, libc::SIG_IGN);
                libc::signal(libc::SIGQUIT, libc::SIG_IGN);
            }
            Ok(())
        });
    }
}

pub struct ExternalSpec<'a> {
    pub argv: &'a [String],
    pub env: &'a [(String, String)],
    pub stdin: Stdio,
    pub stdout: Stdio,
    pub stderr: Stdio,
    pub extra_fds: Vec<(i32, OwnedFd)>,
    pub group: ChildGroup,
    pub claim_terminal: bool,
    pub ignore_interrupts: bool,
    pub koa_child: bool,
    pub exec_options: Option<&'a ExecOptions>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecOptions {
    name: Option<String>,
    login: bool,
    clear_env: bool,
}

impl ExecOptions {
    pub fn parse(words: &[String]) -> Result<(Self, usize), String> {
        let mut options = Self::default();
        let mut at = 0;
        while let Some(flags) = words.get(at).and_then(|word| word.strip_prefix('-')) {
            if flags.is_empty() {
                break;
            }
            at += 1;
            if flags == "-" {
                break;
            }
            for (index, flag) in flags.char_indices() {
                match flag {
                    'c' => options.clear_env = true,
                    'l' => options.login = true,
                    'a' => {
                        let attached = &flags[index + 1..];
                        let name = if attached.is_empty() {
                            at += 1;
                            words.get(at - 1).cloned()
                        } else {
                            Some(attached.to_string())
                        };
                        options.name = Some(name.ok_or("exec: -a: option requires an argument")?);
                        break;
                    }
                    _ => return Err(format!("exec: -{flag}: invalid option")),
                }
            }
        }
        Ok((options, at))
    }

    fn arg0(&self, program: &str) -> String {
        let dash = if self.login { "-" } else { "" };
        format!("{dash}{}", self.name.as_deref().unwrap_or(program))
    }
}

#[derive(Debug)]
pub struct SpawnError {
    pub status: Status,
    pub diag: StructuredDiagnostic,
}

fn failure(status: Status, code: Code, message: String) -> SpawnError {
    SpawnError {
        status,
        diag: StructuredDiagnostic::new(code, message, None, None),
    }
}

fn missing_interpreter(program: &Path) -> Option<String> {
    let mut head = [0; 256];
    let read = std::fs::File::open(program).ok()?.read(&mut head).ok()?;
    let line = head[..read].split(|b| *b == b'\n').next()?;
    let line = String::from_utf8_lossy(line.strip_prefix(b"#!")?);
    let name = line
        .trim_start_matches([' ', '\t'])
        .split([' ', '\t'])
        .next()?;
    Some(name.replace('\r', "^M"))
}

fn is_plain_script(program: &Path) -> bool {
    if !is_executable(program) {
        return false;
    }
    let mut head = [0; 80];
    let Ok(read) = std::fs::File::open(program).and_then(|mut file| file.read(&mut head)) else {
        return false;
    };
    let head = &head[..read];
    let line = head.split(|b| *b == b'\n').next().unwrap_or_default();
    !head.starts_with(b"#!") && !head.starts_with(b"\x7fELF") && !line.contains(&0)
}

fn start_error(cwd: &Path, program: &str, found: &OsStr, e: &std::io::Error) -> SpawnError {
    let absent = e.kind() == ErrorKind::NotFound && found.as_encoded_bytes().contains(&b'/');
    match absent
        .then(|| missing_interpreter(&cwd.join(found)))
        .flatten()
    {
        Some(interpreter) => failure(
            Status::NOT_EXECUTABLE,
            Code::NotExecutable,
            format!(
                "{}: {interpreter}: bad interpreter: No such file or directory",
                found.to_string_lossy()
            ),
        ),
        None => spawn_error(program, e),
    }
}

fn spawn_error(program: &str, e: &std::io::Error) -> SpawnError {
    let (status, code, what) = match e.kind() {
        ErrorKind::NotFound if program.contains('/') => (
            Status::NOT_FOUND,
            Code::NotFound,
            "No such file or directory".to_string(),
        ),
        ErrorKind::NotFound => (
            Status::NOT_FOUND,
            Code::NotFound,
            "command not found".to_string(),
        ),
        ErrorKind::PermissionDenied => (
            Status::NOT_EXECUTABLE,
            Code::NotExecutable,
            "Permission denied".to_string(),
        ),
        _ if e.raw_os_error() == Some(libc::ENOEXEC) => (
            Status::NOT_EXECUTABLE,
            Code::NotExecutable,
            "Exec format error".to_string(),
        ),
        _ => (Status::NOT_FOUND, Code::Spawn, e.to_string()),
    };
    failure(status, code, format!("{program}: {what}"))
}

struct Lifted {
    mappings: Vec<(i32, i32)>,
    fds: Vec<OwnedFd>,
}

pub fn duplicate_from(fd: BorrowedFd<'_>, lowest: i32) -> std::io::Result<OwnedFd> {
    // SAFETY: F_DUPFD_CLOEXEC takes only integers, and the `BorrowedFd` keeps `fd` open for the call.
    let copy = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, lowest) };
    if copy < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a non-negative F_DUPFD_CLOEXEC result is a new descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(copy) })
}

fn lift_above_targets(fds: Vec<(i32, OwnedFd)>) -> std::io::Result<Lifted> {
    let floor = fds.iter().map(|(target, _)| *target).max().unwrap_or(0);
    let mut mappings = Vec::with_capacity(fds.len());
    let mut lifted = Vec::with_capacity(fds.len());
    for (target, fd) in fds {
        let copy = duplicate_from(fd.as_fd(), floor + 1)?;
        mappings.push((target, copy.as_raw_fd()));
        lifted.push(copy);
    }
    Ok(Lifted {
        mappings,
        fds: lifted,
    })
}

#[expect(
    clippy::disallowed_methods,
    reason = "runs in the child between fork and exec, so the umask and limits apply to the child only"
)]
fn install_child_steps(
    command: &mut Command,
    umask: Option<u32>,
    mappings: Vec<(i32, i32)>,
    limits: Vec<(i32, u64, u64)>,
) {
    if umask.is_none() && mappings.is_empty() && limits.is_empty() {
        return;
    }
    // SAFETY: only umask, dup2, fcntl, getrlimit and setrlimit run between fork and exec, without allocating.
    unsafe {
        command.pre_exec(move || {
            if let Some(mask) = umask {
                libc::umask(mask);
            }
            for &(target, source) in &mappings {
                // dup2 onto itself would leave close-on-exec set.
                let rc = if source == target {
                    libc::fcntl(target, libc::F_SETFD, 0)
                } else {
                    libc::dup2(source, target)
                };
                if rc < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            for &(resource, soft, hard) in &limits {
                let mut current = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                if libc::getrlimit(resource as _, &mut current) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                current.rlim_max = hard.min(current.rlim_max);
                current.rlim_cur = soft.min(current.rlim_max);
                if libc::setrlimit(resource as _, &current) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

const CLONE_INTO_CGROUP: u64 = 0x2_0000_0000;

/// A process that starts inside its group is never moved. A move waits for a machine-wide RCU grace period.
pub fn restart_in_cgroup(
    cgroup: BorrowedFd<'_>,
    args: &[CString],
    env: &[CString],
    stdin: BorrowedFd<'_>,
    stdout: BorrowedFd<'_>,
) -> std::io::Result<Pid> {
    let pointers = |list: &[CString]| -> Vec<*const libc::c_char> {
        let null = std::iter::once(std::ptr::null());
        list.iter().map(|text| text.as_ptr()).chain(null).collect()
    };
    let (argv, envp) = (pointers(args), pointers(env));
    // SAFETY: `clone_args` holds only integers, so all zero bytes are a valid value.
    let mut request: libc::clone_args = unsafe { std::mem::zeroed() };
    request.flags = CLONE_INTO_CGROUP;
    request.exit_signal = libc::SIGCHLD as u64;
    request.cgroup = cgroup.as_raw_fd() as u64;
    // SAFETY: `request` is live and the size passed is its own; the borrowed `cgroup` is open. With
    // no CLONE_VM the child gets a copy of memory, and it only runs the block below.
    let pid = unsafe {
        libc::syscall(
            libc::SYS_clone3,
            &raw const request,
            size_of::<libc::clone_args>(),
        )
    };
    if pid == 0 {
        // SAFETY: only sigemptyset, sigprocmask, signal, dup2, execve and _exit run, all
        // async-signal-safe; argv and envp are null-terminated and point into `args` and `env`,
        // which the child's copy of memory still holds. Nothing here allocates or locks.
        unsafe {
            let mut open: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&raw mut open);
            libc::sigprocmask(libc::SIG_SETMASK, &raw const open, std::ptr::null_mut());
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            if libc::dup2(stdin.as_raw_fd(), 0) == 0 && libc::dup2(stdout.as_raw_fd(), 1) == 1 {
                libc::execve(c"/proc/self/exe".as_ptr(), argv.as_ptr(), envp.as_ptr());
            }
            libc::_exit(127)
        }
    }
    if pid < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Pid::from_raw(pid as i32))
}

static PROCESS_CWD: LazyLock<PathBuf> =
    LazyLock::new(|| std::env::current_dir().unwrap_or_default());

#[expect(
    clippy::disallowed_methods,
    reason = "the one spawn funnel: every external command is built here"
)]
fn prepare(
    session: &mut Session,
    spec: ExternalSpec,
) -> Result<(Command, Vec<OwnedFd>), SpawnError> {
    let Some((program, args)) = spec.argv.split_first() else {
        return Err(failure(
            Status::NOT_FOUND,
            Code::Spawn,
            "empty command".to_string(),
        ));
    };
    if session.sandbox().dry_run && !spec.koa_child {
        return Err(failure(
            Status::NOT_EXECUTABLE,
            Code::Policy,
            format!("external program `{program}` blocked in dry_run mode"),
        ));
    }
    // A failed chdir in the child is indistinguishable from a missing program, so check up front.
    let deleted =
        matches!(std::fs::metadata(&*session.cwd), Err(e) if e.kind() == ErrorKind::NotFound);
    let start_dir = match session.cwd.held() {
        Some(dir) if deleted => Some(PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))),
        None if deleted => {
            let cwd = session.cwd.display();
            return Err(failure(
                Status::FAILURE,
                Code::Cwd,
                format!("current directory {cwd} no longer exists"),
            ));
        }
        _ => (*session.cwd != **PROCESS_CWD).then(|| session.cwd.to_path_buf()),
    };
    let temp_path = spec.env.iter().rev().find(|(k, _)| k == "PATH");
    let resolved = if program.contains('/') {
        None
    } else {
        let path = temp_path.map(|(_, v)| v.as_str());
        path.or_else(|| session.vars.get_scalar("PATH"))
            .and_then(|path| find_in_path(path, &session.cwd, program))
    };
    let found = resolved.as_deref().unwrap_or(Path::new(program));
    let own_script =
        (resolved.is_some() || program.contains('/')) && is_plain_script(&session.cwd.join(found));
    let mut command = if own_script {
        let koa = std::env::current_exe().map_err(|e| spawn_error(program, &e))?;
        let mut command = Command::new(koa);
        command.arg(found);
        command
    } else {
        Command::new(found)
    };
    match spec.exec_options {
        _ if own_script => {}
        Some(options) => drop(command.arg0(options.arg0(program))),
        None if resolved.is_some() => drop(command.arg0(program)),
        None => {}
    }
    command
        .args(args)
        .stdin(spec.stdin)
        .stdout(spec.stdout)
        .stderr(spec.stderr);
    if let Some(dir) = start_dir {
        command.current_dir(dir);
    }
    if let Some(pairs) = session.vars.exported_env() {
        command.env_clear().envs(pairs.iter().map(|(k, v)| (k, v)));
    }
    command.envs(session.exported_functions());
    command.envs(spec.env.iter().map(|(k, v)| (k, v)));
    command.env("_", found);
    if session.sandbox().restricted() {
        command.env_remove("KOA_SOCK");
    }
    if spec.exec_options.is_some_and(|options| options.clear_env) {
        command.env_clear();
    }
    let sandbox = session.landlock_ruleset().map_err(|diag| SpawnError {
        status: Status::FAILURE,
        diag,
    })?;
    let tty = spec
        .claim_terminal
        .then(|| session.terminal.as_ref().map(|t| t.fd.as_fd()))
        .flatten();
    let setup = ChildSetup {
        group: spec.group,
        tty,
        die_with_parent: false,
        reset_signals: session.interactive(),
        ignore_interrupts: spec.ignore_interrupts,
        landlock: sandbox.as_ref().map(AsFd::as_fd),
    };
    prepare_child(&mut command, setup);
    let lifted = lift_above_targets(spec.extra_fds).map_err(|e| spawn_error(program, &e))?;
    install_child_steps(
        &mut command,
        session.child_umask(),
        lifted.mappings,
        session.child_limits(),
    );
    let mut fds = lifted.fds;
    fds.extend(sandbox);
    Ok((command, fds))
}

pub fn spawn_external(session: &mut Session, spec: ExternalSpec) -> Result<Child, SpawnError> {
    let (argv, claim_terminal) = (spec.argv, spec.claim_terminal);
    let (mut command, _lifted) = prepare(session, spec)?;
    let child = command.spawn().map_err(|e| {
        if claim_terminal {
            session.restore_terminal();
        }
        start_error(&session.cwd, &argv[0], command.get_program(), &e)
    })?;
    if claim_terminal {
        // The child does the same before exec; whichever runs first wins, so neither can lose the race.
        session.give_terminal(Pid::from_raw(child.id() as i32));
    }
    Ok(child)
}

pub fn replace_process(session: &mut Session, spec: ExternalSpec) -> SpawnError {
    let argv = spec.argv;
    match prepare(session, spec) {
        Ok((mut command, _)) => {
            let err = command.exec();
            start_error(&session.cwd, &argv[0], command.get_program(), &err)
        }
        Err(err) => err,
    }
}

pub fn adopt_descriptors(session: &mut Session, below: i32) {
    for fd in 3..below {
        if !is_inherited(fd) {
            continue;
        }
        // SAFETY: the one caller (`--state-fd` startup in shell-cli) passes 3..STATE_FD before any
        // script runs; an open descriptor there without close-on-exec came across exec, and no
        // Rust value owns it (std and the startup path open with close-on-exec).
        let owned = unsafe {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            OwnedFd::from_raw_fd(fd)
        };
        let number = fd.unsigned_abs();
        session.fds.set(number, Endpoint::File(Arc::new(owned)));
    }
}

fn is_inherited(fd: RawFd) -> bool {
    // SAFETY: F_GETFD takes no pointers; a number that is not open only returns EBADF.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    flags >= 0 && flags & libc::FD_CLOEXEC == 0
}

pub fn close_inherited(fd: i32) {
    if fd > 2 && is_inherited(fd) {
        let _ = nix::unistd::close(fd);
    }
}

fn is_executable(candidate: &Path) -> bool {
    std::fs::metadata(candidate).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn path_matches<'a>(
    path: &'a str,
    cwd: &'a Path,
    name: &'a str,
) -> impl Iterator<Item = PathBuf> + 'a {
    std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(move |dir| dir.join(name))
        .filter(move |candidate| is_executable(&cwd.join(candidate)))
}

fn find_in_path(path: &str, cwd: &Path, name: &str) -> Option<PathBuf> {
    path_matches(path, cwd, name).next()
}

pub(crate) fn names_no_file(session: &Session, name: &str, env: &[(String, String)]) -> bool {
    let assigned = env.iter().rev().find(|(name, _)| name == "PATH");
    let path = match assigned {
        Some((_, path)) => Some(path.as_str()),
        None => session.vars.get_scalar("PATH"),
    };
    let is_file = |dir: PathBuf| {
        std::fs::metadata(session.cwd.join(dir).join(name)).is_ok_and(|meta| !meta.is_dir())
    };
    !name.contains('/') && path.is_some_and(|path| !std::env::split_paths(path).any(is_file))
}

pub fn find_executable(session: &Session, name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return is_executable(&session.cwd.join(name)).then(|| PathBuf::from(name));
    }
    find_in_path(session.vars.get_scalar("PATH")?, &session.cwd, name)
}

pub fn find_executables(session: &Session, name: &str) -> Vec<PathBuf> {
    match session.vars.get_scalar("PATH") {
        Some(path) if !name.contains('/') => path_matches(path, &session.cwd, name).collect(),
        _ => find_executable(session, name).into_iter().collect(),
    }
}

#[derive(Debug)]
pub struct Stopped {
    pub signal: i32,
    pub alive: Vec<Pid>,
}

#[derive(Debug)]
pub struct ForegroundOutcome {
    pub watched: Option<Status>,
    pub exits: Vec<(Pid, Status)>,
    pub stopped: Option<Stopped>,
    pub ended: bool,
}

fn finished(status: WaitStatus) -> Option<(Pid, Status)> {
    match status {
        WaitStatus::Exited(pid, code) => Some((pid, Status::from_code(code))),
        WaitStatus::Signaled(pid, sig, _) => Some((pid, Status::signaled(sig as i32))),
        _ => None,
    }
}

fn end_of(pid: Pid) -> Option<OwnedFd> {
    // SAFETY: pidfd_open takes a pid and a flags word, no pointers; a dead pid only returns an error.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid.as_raw(), 0) };
    let fd = RawFd::try_from(fd).ok().filter(|fd| *fd >= 0)?;
    // SAFETY: a non-negative pidfd_open result is a new descriptor that nothing else owns.
    Some(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Waits on each pid, never on the group or on `-1`: a program may leave the group, and unrelated children are not reaped.
pub fn wait_foreground(pids: &[Pid], watch: Option<Pid>, own_group: bool) -> ForegroundOutcome {
    let mut alive = pids.to_vec();
    let mut outcome = ForegroundOutcome {
        watched: None,
        exits: Vec::with_capacity(pids.len()),
        stopped: None,
        ended: false,
    };
    let waiting = ForegroundWait::begin();
    let mut interrupted = false;
    let mut ends: Vec<(Pid, OwnedFd)> = Vec::new();
    if pids.len() > 1 || waiting.watches_signals() {
        ends.extend(pids.iter().filter_map(|&pid| Some((pid, end_of(pid)?))));
    }
    while !alive.is_empty() {
        match ending_signal() {
            Some(Signal::SIGINT) => {
                if own_group && !interrupted {
                    signal_foreground(Signal::SIGINT);
                }
                interrupted = true;
            }
            Some(sig) => {
                if own_group {
                    signal_foreground(sig);
                }
                outcome.ended = true;
                return outcome;
            }
            None => {}
        }
        let block = alive.len() == 1 && !waiting.watches_signals();
        let before = alive.len();
        for pid in alive.clone() {
            match wait_child(pid, block) {
                Ok(Some(WaitStatus::Stopped(_, sig))) => {
                    outcome.stopped = Some(Stopped {
                        signal: sig as i32,
                        alive,
                    });
                    return outcome;
                }
                Ok(Some(status)) => {
                    if let Some((_, code)) = finished(status) {
                        alive.retain(|&p| p != pid);
                        outcome.exits.push((pid, code));
                        if Some(pid) == watch {
                            outcome.watched = Some(code);
                        }
                    }
                }
                Ok(None) | Err(Errno::EINTR) => {}
                Err(_) => alive.retain(|&p| p != pid),
            }
        }
        if !block && alive.len() == before {
            let mut fds: Vec<PollFd> = ends
                .iter()
                .filter(|(pid, _)| alive.contains(pid))
                .map(|(_, end)| PollFd::new(end.as_fd(), PollFlags::POLLIN))
                .collect();
            let _ = poll(&mut fds, STOP_CHECK);
        }
    }
    let last = pids.last().copied();
    let died = |(pid, code): &(Pid, Status)| {
        Some(*pid) == last && *code == Status::signaled(Signal::SIGINT as i32)
    };
    if ending_signal() == Some(Signal::SIGINT) {
        outcome.ended = own_group || outcome.exits.iter().any(died);
        if !outcome.ended {
            forget_signal(Signal::SIGINT);
        }
    }
    outcome
}

pub fn group_stopped(pgid: Pid) -> bool {
    let flags = WaitPidFlag::WSTOPPED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT;
    matches!(waitid(Id::PGid(pgid), flags), Ok(WaitStatus::Stopped(..)))
}

pub fn resume_group(pgid: Pid) {
    let _ = killpg(pgid, Signal::SIGCONT);
}

const STOP_CHECK: u16 = 50;
const FINISHED_JOBS_KEPT: usize = 4096;

fn poll_job(job: &mut Job) -> Option<Status> {
    for pid in job.pids.clone() {
        loop {
            match wait_child(pid, false) {
                Ok(Some(WaitStatus::Stopped(..))) => {
                    job.noticed &= job.state == JobState::Stopped;
                    job.state = JobState::Stopped;
                }
                Ok(Some(status)) => {
                    if let Some((pid, code)) = finished(status)
                        && let Some(code) = job.exited(pid, code)
                    {
                        return Some(code);
                    }
                }
                Err(Errno::EINTR) => {}
                Ok(None) => break,
                Err(_) => {
                    job.pids.retain(|&p| p != pid);
                    break;
                }
            }
        }
    }
    job.pids
        .is_empty()
        .then(|| job.last.status().unwrap_or(Status::OK))
}

pub fn reap_background_jobs(session: &mut Session) -> Vec<String> {
    let done: Vec<(usize, Status, String)> = session
        .jobs
        .iter_mut()
        .filter_map(|job| {
            let code = poll_job(job)?;
            Some((
                job.id,
                code,
                format!("[{}]+ Done ({code})               {}", job.id, job.command),
            ))
        })
        .collect();
    let mut notices = Vec::with_capacity(done.len());
    for (id, code, notice) in done {
        session.retire_job(id, code, true);
        notices.push(notice);
    }
    let excess = session
        .finished_jobs
        .len()
        .saturating_sub(FINISHED_JOBS_KEPT);
    session.finished_jobs.drain(..excess);
    notices
}

pub fn reap_background_jobs_silent(session: &mut Session) {
    if session.jobs.is_empty() {
        return;
    }
    let done: Vec<(usize, Status)> = session
        .jobs
        .iter_mut()
        .filter_map(|job| Some((job.id, poll_job(job)?)))
        .collect();
    for (id, code) in done {
        session.retire_job(id, code, false);
    }
    let excess = session
        .finished_jobs
        .len()
        .saturating_sub(FINISHED_JOBS_KEPT);
    session.finished_jobs.drain(..excess);
}
