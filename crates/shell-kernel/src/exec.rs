use std::io::ErrorKind;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::LazyLock;

use nix::errno::Errno;
use nix::libc;
use nix::sys::signal::{Signal, killpg};
use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid};
use nix::unistd::Pid;
use shell_value::{Code, Status, StructuredDiagnostic};

use crate::kill::wait_group;
use crate::session::{JobState, Session};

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
        landlock,
        ..
    } = setup;
    if tty.is_none() && !die_with_parent && !reset_signals && landlock.is_none() {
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

fn lift_then_dup_above_targets(
    command: &mut Command,
    fds: Vec<(i32, OwnedFd)>,
) -> std::io::Result<Vec<OwnedFd>> {
    let floor = fds.iter().map(|(target, _)| *target).max().unwrap_or(0);
    let mut mappings = Vec::with_capacity(fds.len());
    let mut lifted = Vec::with_capacity(fds.len());
    for (target, fd) in fds {
        let mut parked = Vec::new();
        let copy = loop {
            let copy = fd.try_clone()?;
            if copy.as_raw_fd() > floor {
                break copy;
            }
            parked.push(copy);
        };
        mappings.push((target, copy.as_raw_fd()));
        lifted.push(copy);
    }
    if !mappings.is_empty() {
        // SAFETY: only dup2 and fcntl run between fork and exec.
        unsafe {
            command.pre_exec(move || {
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
                Ok(())
            });
        }
    }
    Ok(lifted)
}

static PROCESS_CWD: LazyLock<PathBuf> =
    LazyLock::new(|| std::env::current_dir().unwrap_or_default());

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
    // A failed chdir in the child is indistinguishable from a missing program, so check up front.
    if matches!(std::fs::metadata(&session.cwd), Err(e) if e.kind() == ErrorKind::NotFound) {
        let cwd = session.cwd.display();
        return Err(failure(
            Status::FAILURE,
            Code::Cwd,
            format!("current directory {cwd} no longer exists"),
        ));
    }
    let temp_path = spec.env.iter().rev().find(|(k, _)| k == "PATH");
    let resolved = if program.contains('/') {
        None
    } else {
        let path = temp_path.map(|(_, v)| v.as_str());
        path.or_else(|| session.vars.get_scalar("PATH"))
            .and_then(|path| find_in_path(path, &session.cwd, program))
    };
    let mut command = Command::new(resolved.as_deref().unwrap_or(Path::new(program)));
    if resolved.is_some() {
        command.arg0(program);
    }
    command
        .args(args)
        .stdin(spec.stdin)
        .stdout(spec.stdout)
        .stderr(spec.stderr);
    if session.cwd != *PROCESS_CWD {
        command.current_dir(&session.cwd);
    }
    if let Some(pairs) = session.vars.exported_env() {
        command.env_clear().envs(pairs.iter().map(|(k, v)| (k, v)));
    }
    command.envs(spec.env.iter().map(|(k, v)| (k, v)));
    let tty = spec
        .claim_terminal
        .then(|| session.tty.as_ref().map(AsFd::as_fd))
        .flatten();
    let (sandbox, _) = session.sandbox.build_ruleset();
    let setup = ChildSetup {
        group: spec.group,
        tty,
        die_with_parent: false,
        reset_signals: session.interactive,
        landlock: sandbox.as_ref().map(AsFd::as_fd),
    };
    prepare_child(&mut command, setup);
    if let Some(mask) = session.child_umask() {
        // SAFETY: umask is async-signal-safe.
        unsafe {
            command.pre_exec(move || {
                libc::umask(mask);
                Ok(())
            });
        }
    }
    let mut lifted = lift_then_dup_above_targets(&mut command, spec.extra_fds)
        .map_err(|e| spawn_error(program, &e))?;
    lifted.extend(sandbox);
    install_soft_limits(&mut command, session.child_soft_limits());
    Ok((command, lifted))
}

/// Installed after the fd mappings so a lowered RLIMIT_NOFILE cannot refuse their dup2 targets.
fn install_soft_limits(command: &mut Command, limits: Vec<(i32, u64)>) {
    if limits.is_empty() {
        return;
    }
    // SAFETY: only getrlimit and setrlimit run between fork and exec, without allocating.
    unsafe {
        command.pre_exec(move || {
            for &(resource, soft) in &limits {
                let mut current = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                if libc::getrlimit(resource as _, &mut current) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                current.rlim_cur = soft.min(current.rlim_max);
                if libc::setrlimit(resource as _, &current) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

pub fn spawn_external(session: &mut Session, spec: ExternalSpec) -> Result<Child, SpawnError> {
    let (argv, claim_terminal) = (spec.argv, spec.claim_terminal);
    let (mut command, _lifted) = prepare(session, spec)?;
    let child = command.spawn().map_err(|e| {
        if claim_terminal {
            session.restore_terminal();
        }
        spawn_error(&argv[0], &e)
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
        Ok((mut command, _)) => spawn_error(&argv[0], &command.exec()),
        Err(err) => err,
    }
}

pub fn close_inherited(fd: i32) {
    let _ = nix::unistd::close(fd);
}

fn is_executable(candidate: &Path) -> bool {
    std::fs::metadata(candidate).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn find_in_path(path: &str, cwd: &Path, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(&cwd.join(candidate)))
}

pub fn find_executable(session: &Session, name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return is_executable(&session.cwd.join(name)).then(|| PathBuf::from(name));
    }
    find_in_path(session.vars.get_scalar("PATH")?, &session.cwd, name)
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
}

fn finished(status: WaitStatus) -> Option<(Pid, Status)> {
    match status {
        WaitStatus::Exited(pid, code) => Some((pid, Status::from_code(code))),
        WaitStatus::Signaled(pid, sig, _) => Some((pid, Status::signaled(sig as i32))),
        _ => None,
    }
}

/// Waits on `pgid` only, never a bare `waitpid(-1)`, so unrelated children are not reaped.
pub fn wait_foreground(pgid: Pid, pids: &[Pid], watch: Option<Pid>) -> ForegroundOutcome {
    let mut alive = pids.to_vec();
    let mut outcome = ForegroundOutcome {
        watched: None,
        exits: Vec::with_capacity(pids.len()),
        stopped: None,
    };
    while !alive.is_empty() {
        match wait_group(pgid, true) {
            Ok(Some(WaitStatus::Stopped(_, sig))) => {
                outcome.stopped = Some(Stopped {
                    signal: sig as i32,
                    alive,
                });
                break;
            }
            Ok(Some(status)) => {
                if let Some((pid, code)) = finished(status) {
                    alive.retain(|&p| p != pid);
                    outcome.exits.push((pid, code));
                    if Some(pid) == watch {
                        outcome.watched = Some(code);
                    }
                }
            }
            Ok(None) | Err(Errno::EINTR) => {}
            Err(_) => break,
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

const FINISHED_JOBS_KEPT: usize = 64;

pub fn reap_background_jobs(session: &mut Session) -> Vec<String> {
    let mut notices = Vec::new();
    for job in &mut session.jobs {
        while !matches!(job.state, JobState::Done(_)) {
            let (pid, code) = match wait_group(job.pgid, false) {
                Ok(Some(status)) => match finished(status) {
                    Some(done) => done,
                    None => {
                        if matches!(status, WaitStatus::Stopped(..)) {
                            job.state = JobState::Stopped;
                        }
                        continue;
                    }
                },
                Ok(None) => break,
                Err(Errno::EINTR) => continue,
                Err(_) => {
                    job.pids.clear();
                    (Pid::from_raw(0), Status::OK)
                }
            };
            if Some(pid) == job.last_pid {
                job.last_status = Some(code);
            }
            job.pids.retain(|&p| p != pid);
            if job.pids.is_empty() {
                let code = job.last_status.unwrap_or(code);
                job.state = JobState::Done(code);
                if let Some(last) = job.last_pid {
                    session.finished_jobs.push((job.id, last, code));
                }
                notices.push(format!(
                    "[{}]+ Done ({code})               {}",
                    job.id, job.command
                ));
            }
        }
    }
    session
        .jobs
        .retain(|j| !matches!(j.state, JobState::Done(_)));
    session.publish_job_groups();
    let excess = session
        .finished_jobs
        .len()
        .saturating_sub(FINISHED_JOBS_KEPT);
    session.finished_jobs.drain(..excess);
    notices
}
