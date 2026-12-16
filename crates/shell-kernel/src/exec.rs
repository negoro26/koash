use std::io::ErrorKind;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use nix::libc;
use nix::sys::signal::{Signal, killpg};
use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid};
use nix::unistd::Pid;
use shell_value::StructuredDiagnostic;

use crate::kill::wait_group;
use crate::session::{JobState, Session};
use crate::vars::Exported;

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
        ..
    } = setup;
    if tty.is_none() && !die_with_parent && !reset_signals {
        return;
    }
    let parent = std::process::id() as libc::pid_t;
    let tty = tty.map(|fd| fd.as_raw_fd());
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
    pub status: i32,
    pub diag: StructuredDiagnostic,
}

fn spawn_error(program: &str, e: &std::io::Error) -> SpawnError {
    let (status, code, what) = match e.kind() {
        ErrorKind::NotFound if program.contains('/') => {
            (127, "E_NOT_FOUND", "No such file or directory".to_string())
        }
        ErrorKind::NotFound => (127, "E_NOT_FOUND", "command not found".to_string()),
        ErrorKind::PermissionDenied => (126, "E_NOT_EXECUTABLE", "Permission denied".to_string()),
        _ if e.raw_os_error() == Some(libc::ENOEXEC) => {
            (126, "E_NOT_EXECUTABLE", "Exec format error".to_string())
        }
        _ => (127, "E_SPAWN", e.to_string()),
    };
    SpawnError {
        status,
        diag: StructuredDiagnostic::new(code, format!("{program}: {what}"), None, None),
    }
}

fn install_fd_mappings(command: &mut Command, mappings: Vec<(i32, i32)>) {
    unsafe {
        command.pre_exec(move || {
            for &(target, source) in &mappings {
                if source == target {
                    // dup2 onto itself would leave close-on-exec set.
                    if libc::fcntl(target, libc::F_SETFD, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                } else if libc::dup2(source, target) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

fn lift_above(fds: Vec<(i32, OwnedFd)>) -> std::io::Result<Vec<(i32, OwnedFd)>> {
    let floor = fds.iter().map(|(target, _)| *target).max().unwrap_or(0);
    fds.into_iter()
        .map(|(target, fd)| {
            let mut parked = Vec::new();
            loop {
                let copy = fd.try_clone()?;
                if copy.as_raw_fd() > floor {
                    return Ok((target, copy));
                }
                parked.push(copy);
            }
        })
        .collect()
}

struct Prepared {
    command: Command,
    program: String,
    lifted: Vec<(i32, OwnedFd)>,
    claim_terminal: bool,
}

fn prepare(session: &mut Session, spec: ExternalSpec) -> Result<Prepared, SpawnError> {
    let Some((program, args)) = spec.argv.split_first() else {
        return Err(SpawnError {
            status: 127,
            diag: StructuredDiagnostic::new("E_SPAWN", "empty command", None, None),
        });
    };

    // A failed chdir in the child is indistinguishable from a missing program, so check up front.
    if matches!(std::fs::metadata(&session.cwd), Err(e) if e.kind() == ErrorKind::NotFound) {
        return Err(SpawnError {
            status: 1,
            diag: StructuredDiagnostic::new(
                "E_CWD",
                format!(
                    "current directory {} no longer exists",
                    session.cwd.display()
                ),
                None,
                None,
            ),
        });
    }

    let resolved = (!program.contains('/'))
        .then(|| {
            let temp_path = spec.env.iter().rev().find(|(k, _)| k == "PATH");
            let path = match temp_path {
                Some((_, v)) => v.as_str(),
                None => session.vars.get_scalar("PATH")?,
            };
            find_in_path(path, &session.cwd, program)
        })
        .flatten();
    let mut command = Command::new(resolved.as_deref().unwrap_or(Path::new(program)));
    if resolved.is_some() {
        command.arg0(program);
    }
    command
        .args(args)
        .current_dir(&session.cwd)
        .stdin(spec.stdin)
        .stdout(spec.stdout)
        .stderr(spec.stderr);
    if let Exported::Pairs(pairs) = session.vars.exported_env() {
        command.env_clear().envs(pairs.iter().map(|(k, v)| (k, v)));
    }
    command.envs(spec.env.iter().map(|(k, v)| (k, v)));
    let tty = spec
        .claim_terminal
        .then(|| session.tty.as_ref().map(AsFd::as_fd))
        .flatten();
    prepare_child(
        &mut command,
        ChildSetup {
            group: spec.group,
            tty,
            die_with_parent: false,
            reset_signals: session.interactive,
        },
    );
    let lifted = lift_above(spec.extra_fds).map_err(|e| spawn_error(program, &e))?;
    if !lifted.is_empty() {
        install_fd_mappings(
            &mut command,
            lifted
                .iter()
                .map(|(target, fd)| (*target, fd.as_raw_fd()))
                .collect(),
        );
    }

    Ok(Prepared {
        command,
        program: program.clone(),
        lifted,
        claim_terminal: spec.claim_terminal,
    })
}

pub fn spawn_external(session: &mut Session, spec: ExternalSpec) -> Result<Child, SpawnError> {
    let Prepared {
        mut command,
        program,
        lifted,
        claim_terminal,
    } = prepare(session, spec)?;
    let child = command.spawn().map_err(|e| {
        if claim_terminal {
            session.restore_terminal();
        }
        spawn_error(&program, &e)
    })?;
    drop(lifted);
    if claim_terminal {
        // The child does the same before exec; whichever runs first wins, so neither can lose the race.
        session.give_terminal(Pid::from_raw(child.id() as i32));
    }
    Ok(child)
}

pub fn replace_process(session: &mut Session, spec: ExternalSpec) -> SpawnError {
    match prepare(session, spec) {
        Ok(Prepared {
            mut command,
            program,
            ..
        }) => spawn_error(&program, &command.exec()),
        Err(err) => err,
    }
}

pub fn close_inherited(fd: i32) {
    let _ = nix::unistd::close(fd);
}

fn is_executable(candidate: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    std::fs::metadata(candidate).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub fn find_in_path(path: &str, cwd: &Path, name: &str) -> Option<PathBuf> {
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
    pub watched: Option<i32>,
    pub exits: Vec<(Pid, i32)>,
    pub stopped: Option<Stopped>,
}

/// Waits on `pgid` only, never a bare `waitpid(-1)`, so unrelated children are not reaped.
pub fn wait_foreground(pgid: Pid, pids: &[Pid], watch: Option<Pid>) -> ForegroundOutcome {
    let mut alive = pids.to_vec();
    let mut watched = None;
    let mut exits = Vec::with_capacity(pids.len());
    while !alive.is_empty() {
        match wait_group(pgid, true) {
            Ok(Some(WaitStatus::Exited(pid, code))) => {
                alive.retain(|&p| p != pid);
                exits.push((pid, code));
                if Some(pid) == watch {
                    watched = Some(code);
                }
            }
            Ok(Some(WaitStatus::Signaled(pid, sig, _))) => {
                alive.retain(|&p| p != pid);
                exits.push((pid, 128 + sig as i32));
                if Some(pid) == watch {
                    watched = Some(128 + sig as i32);
                }
            }
            Ok(Some(WaitStatus::Stopped(_, sig))) => {
                return ForegroundOutcome {
                    watched,
                    exits,
                    stopped: Some(Stopped {
                        signal: sig as i32,
                        alive,
                    }),
                };
            }
            Ok(Some(_)) | Ok(None) | Err(nix::errno::Errno::EINTR) => {}
            Err(_) => break,
        }
    }
    ForegroundOutcome {
        watched,
        exits,
        stopped: None,
    }
}

pub fn group_stopped(pgid: Pid) -> bool {
    matches!(
        waitid(
            Id::PGid(pgid),
            WaitPidFlag::WSTOPPED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT,
        ),
        Ok(WaitStatus::Stopped(..))
    )
}

pub fn resume_group(pgid: Pid) {
    let _ = killpg(pgid, Signal::SIGCONT);
}

const FINISHED_JOBS_KEPT: usize = 64;

pub fn reap_background_jobs(session: &mut Session) -> Vec<String> {
    let mut notices = Vec::new();
    for job in &mut session.jobs {
        if matches!(job.state, JobState::Done(_)) {
            continue;
        }
        loop {
            let finished = match wait_group(job.pgid, false) {
                Ok(Some(WaitStatus::Exited(pid, code))) => Some((pid, code)),
                Ok(Some(WaitStatus::Signaled(pid, sig, _))) => Some((pid, 128 + sig as i32)),
                Ok(Some(WaitStatus::Stopped(..))) => {
                    job.state = JobState::Stopped;
                    None
                }
                Ok(Some(_)) => None,
                Ok(None) => break,
                Err(nix::errno::Errno::EINTR) => None,
                Err(_) => {
                    job.pids.clear();
                    Some((Pid::from_raw(0), 0))
                }
            };
            if let Some((pid, code)) = finished {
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
                    break;
                }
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
