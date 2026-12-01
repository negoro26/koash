use std::io::ErrorKind;
use std::os::fd::{AsRawFd, RawFd};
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

#[derive(Debug, Clone, Copy)]
pub enum ChildGroup {
    Shared,
    Leader,
    Join(Pid),
}

#[derive(Debug, Clone, Copy)]
pub struct ChildSetup {
    pub group: ChildGroup,
    pub tty: Option<RawFd>,
    pub die_with_parent: bool,
    pub landlock_fd: Option<RawFd>,
}

pub fn prepare_child(command: &mut Command, setup: ChildSetup) {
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
        landlock_fd,
        ..
    } = setup;
    let parent = std::process::id() as libc::pid_t;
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
            if let Some(fd) = landlock_fd {
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::syscall(libc::SYS_landlock_restrict_self, fd, 0usize) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            for sig in [
                libc::SIGINT,
                libc::SIGQUIT,
                libc::SIGPIPE,
                libc::SIGTSTP,
                libc::SIGTTIN,
                libc::SIGTTOU,
            ] {
                libc::signal(sig, libc::SIG_DFL);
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
    pub group: ChildGroup,
    pub claim_terminal: bool,
}

#[derive(Debug)]
pub struct SpawnError {
    pub status: i32,
    pub diag: StructuredDiagnostic,
}

pub fn spawn_external(session: &Session, spec: ExternalSpec) -> Result<Child, SpawnError> {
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

    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(&session.cwd)
        .env_clear()
        .envs(session.env.materialize())
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .stdin(spec.stdin)
        .stdout(spec.stdout)
        .stderr(spec.stderr);
    let (landlock_ruleset, landlock_status) = session.sandbox.build_ruleset();
    session.record_landlock_status(landlock_status);
    let tty = spec
        .claim_terminal
        .then(|| session.tty.as_ref().map(AsRawFd::as_raw_fd))
        .flatten();
    prepare_child(
        &mut command,
        ChildSetup {
            group: spec.group,
            tty,
            die_with_parent: false,
            landlock_fd: landlock_ruleset.as_ref().map(AsRawFd::as_raw_fd),
        },
    );

    let child = command.spawn().map_err(|e| {
        if spec.claim_terminal {
            session.restore_terminal();
        }
        let (status, code, what) = match e.kind() {
            ErrorKind::NotFound if program.contains('/') => {
                (127, "E_NOT_FOUND", "No such file or directory".to_string())
            }
            ErrorKind::NotFound => (127, "E_NOT_FOUND", "command not found".to_string()),
            ErrorKind::PermissionDenied => {
                (126, "E_NOT_EXECUTABLE", "Permission denied".to_string())
            }
            _ => (127, "E_SPAWN", e.to_string()),
        };
        SpawnError {
            status,
            diag: StructuredDiagnostic::new(code, format!("{program}: {what}"), None, None),
        }
    })?;
    if spec.claim_terminal {
        // The child does the same before exec; whichever runs first wins, so neither can lose the race.
        session.give_terminal(Pid::from_raw(child.id() as i32));
    }
    Ok(child)
}

pub fn find_executable(session: &Session, name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let is_executable = |candidate: &Path| {
        std::fs::metadata(candidate)
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if name.contains('/') {
        return is_executable(&session.cwd.join(name)).then(|| PathBuf::from(name));
    }
    let path = session.env.get("PATH")?;
    std::env::split_paths(&path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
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
