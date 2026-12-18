#![expect(
    clippy::disallowed_methods,
    reason = "the supervisor starts its own binary as the session body; there is no session, policy or user command to funnel"
)]
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::prctl;
use nix::sys::signal::{SigSet, SigmaskHow, Signal, kill, sigprocmask};
use nix::sys::signalfd::{SfdFlags, SignalFd};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::{Pid, dup2, getpid, setsid};
use shell_value::{Code, StructuredDiagnostic};

use crate::protocol::io_err;

pub(crate) const GO: u8 = b'1';
pub(crate) const KILL: u8 = b'K';
const GRACE: Duration = Duration::from_secs(2);
const SWEEP_ROUNDS: usize = 1000;
const SWEEP_PAUSE: Duration = Duration::from_millis(2);

fn broken(what: &str, e: impl std::fmt::Display) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::Spawn, format!("{what}: {e}"), None, None)
}

fn children() -> Vec<Pid> {
    let me = getpid().as_raw() as u32;
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<i32>().ok()?;
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            let parent = stat
                .rsplit_once(')')?
                .1
                .split_whitespace()
                .nth(1)?
                .parse::<u32>()
                .ok()?;
            (parent == me).then(|| Pid::from_raw(pid))
        })
        .collect()
}

fn reap(body: Pid, ended: &mut Option<WaitStatus>) -> bool {
    loop {
        match waitpid(None, Some(WaitPidFlag::WNOHANG)) {
            Ok(WaitStatus::StillAlive) => return true,
            Ok(status) => {
                if status.pid() == Some(body) {
                    *ended = Some(status);
                }
            }
            Err(Errno::EINTR) => {}
            Err(_) => return false,
        }
    }
}

fn clear_session(body: Pid, ended: &mut Option<WaitStatus>) {
    for _ in 0..SWEEP_ROUNDS {
        let alive = children();
        for pid in &alive {
            let _ = kill(*pid, Signal::SIGKILL);
        }
        let more = reap(body, ended);
        if alive.is_empty() && !more {
            return;
        }
        thread::sleep(SWEEP_PAUSE);
    }
}

fn spawn_body(self_cap: Option<u64>) -> std::io::Result<std::process::Child> {
    let mut command = Command::new("/proc/self/exe");
    command.arg0("koa").arg("--worker-body");
    if let Some(memory_mb) = self_cap {
        command.arg("--self-cap").arg(memory_mb.to_string());
    }
    command
        .stdin(Stdio::inherit())
        .stdout(Stdio::null())
        .spawn()
}

fn take_gate() -> Result<File, StructuredDiagnostic> {
    let gate = std::io::stdout()
        .as_fd()
        .try_clone_to_owned()
        .map_err(io_err(Code::Stdin))?;
    let null = File::open("/dev/null").map_err(io_err(Code::Stdin))?;
    dup2(null.as_raw_fd(), 1).map_err(|e| broken("cannot release stdout", e))?;
    Ok(File::from(gate))
}

fn release_control() -> Result<(), StructuredDiagnostic> {
    let null = File::open("/dev/null").map_err(io_err(Code::Stdin))?;
    dup2(null.as_raw_fd(), 0).map_err(|e| broken("cannot release the control socket", e))?;
    Ok(())
}

fn finish(ended: Option<WaitStatus>) -> ! {
    match ended {
        Some(WaitStatus::Exited(_, code)) => std::process::exit(code),
        Some(WaitStatus::Signaled(_, signal, _)) => {
            let _ = kill(getpid(), signal);
            std::process::exit(128 + signal as i32)
        }
        _ => std::process::exit(0),
    }
}

pub fn run(self_cap: Option<u64>) -> Result<(), StructuredDiagnostic> {
    let mut open = SigSet::empty();
    open.add(Signal::SIGTERM);
    open.add(Signal::SIGINT);
    sigprocmask(SigmaskHow::SIG_UNBLOCK, Some(&open), None)
        .map_err(|e| broken("cannot restore signal handling", e))?;
    setsid().map_err(|e| broken("cannot become a session leader", e))?;
    prctl::set_child_subreaper(true).map_err(|e| broken("cannot become a subreaper", e))?;
    prctl::set_dumpable(false).map_err(|e| broken("cannot disable core dumps", e))?;
    let mut gate = take_gate()?;
    let mut go = [0u8; 1];
    if !matches!(gate.read(&mut go), Ok(1)) || go[0] != GO {
        return Ok(());
    }
    let body = spawn_body(self_cap).map_err(|e| broken("cannot start the worker", e))?;
    let body = Pid::from_raw(body.id() as i32);
    release_control()?;
    let mut mask = SigSet::empty();
    mask.add(Signal::SIGCHLD);
    sigprocmask(SigmaskHow::SIG_BLOCK, Some(&mask), None)
        .map_err(|e| broken("cannot watch the worker", e))?;
    let signals = SignalFd::with_flags(&mask, SfdFlags::SFD_NONBLOCK | SfdFlags::SFD_CLOEXEC)
        .map_err(|e| broken("cannot watch the worker", e))?;
    let mut ended = None;
    let mut deadline: Option<Instant> = None;
    let mut watching_gate = true;
    loop {
        reap(body, &mut ended);
        if ended.is_some() || deadline.is_some_and(|at| Instant::now() >= at) {
            break;
        }
        let wait = deadline.map_or(PollTimeout::NONE, |at| {
            let left = at.saturating_duration_since(Instant::now());
            PollTimeout::try_from(left).unwrap_or(PollTimeout::MAX)
        });
        let mut fds = vec![PollFd::new(signals.as_fd(), PollFlags::POLLIN)];
        if watching_gate {
            fds.push(PollFd::new(gate.as_fd(), PollFlags::POLLIN));
        }
        match poll(&mut fds, wait) {
            Ok(_) | Err(Errno::EINTR) => {}
            Err(e) => return Err(broken("cannot wait for the worker", e)),
        }
        let gate_ready = watching_gate
            && fds
                .get(1)
                .and_then(|fd| fd.revents())
                .is_some_and(|events| !events.is_empty());
        while let Ok(Some(_)) = signals.read_signal() {}
        if gate_ready {
            let mut byte = [0u8; 1];
            match gate.read(&mut byte) {
                Ok(1) if byte[0] == KILL => {
                    deadline.get_or_insert_with(|| Instant::now() + GRACE);
                }
                Ok(1) => {}
                _ => {
                    watching_gate = false;
                    deadline.get_or_insert_with(|| Instant::now() + GRACE);
                }
            }
        }
    }
    clear_session(body, &mut ended);
    finish(ended)
}
