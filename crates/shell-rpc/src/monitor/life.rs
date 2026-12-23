use std::fs::File;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use nix::errno::Errno;
use nix::sys::signal::{Signal, kill, killpg};
use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid, waitpid};
use nix::unistd::Pid;

use super::lock;
use crate::supervisor;

const SUPERVISOR_WAIT: Duration = Duration::from_secs(5);
const SUPERVISOR_MARGIN: Duration = Duration::from_millis(500);
const SUPERVISOR_STOP_GRACE: Duration = Duration::from_secs(2);

pub(super) struct Process {
    pub(super) pid: Pid,
    pub(super) group: Option<PathBuf>,
    pub(super) gate: File,
}

impl Process {
    fn order_kill(&mut self) {
        let _ = self.gate.write_all(&[supervisor::KILL]);
    }
}

#[derive(Default)]
enum Stage {
    #[default]
    Starting,
    Running(Process),
    Exited,
    Ended(String),
}

#[derive(Default)]
struct State {
    stage: Stage,
    dismissed: bool,
}

impl State {
    fn gone(&self) -> bool {
        matches!(self.stage, Stage::Exited | Stage::Ended(_))
    }
}

#[derive(Default)]
pub(super) struct Life {
    state: Mutex<State>,
    changed: Condvar,
}

impl Life {
    fn enter(&self, stage: Stage) {
        lock(&self.state).stage = stage;
        self.changed.notify_all();
    }

    pub(super) fn start(&self, process: Process) {
        self.enter(Stage::Running(process));
    }

    pub(super) fn exited(&self) {
        self.enter(Stage::Exited);
    }

    pub(super) fn end(&self, how: String) {
        self.enter(Stage::Ended(how));
    }

    pub(super) fn is_led_by(&self, supervisor: i32) -> bool {
        matches!(&lock(&self.state).stage, Stage::Running(process) if process.pid.as_raw() == supervisor)
    }

    pub(super) fn gone(&self) -> bool {
        lock(&self.state).gone()
    }

    pub(super) fn describe(&self, grace: Duration) -> Option<String> {
        let (state, _) = self
            .changed
            .wait_timeout_while(lock(&self.state), grace, |state| {
                !matches!(state.stage, Stage::Ended(_))
            })
            .unwrap_or_else(PoisonError::into_inner);
        match &state.stage {
            Stage::Ended(how) => Some(how.clone()),
            _ => None,
        }
    }

    pub(super) fn dismiss(&self) {
        let mut state = lock(&self.state);
        state.dismissed = true;
        if let Stage::Running(process) = &mut state.stage {
            process.order_kill();
        }
        self.changed.notify_all();
    }

    pub(super) fn terminate(&self) {
        if let Stage::Running(process) = &lock(&self.state).stage {
            let _ = kill(process.pid, Signal::SIGKILL);
            if let Some(dir) = &process.group {
                kill_group(dir);
            }
        }
    }

    pub(super) fn reap(&self, pid: Pid) -> std::io::Result<ExitStatus> {
        let ended = retried(|| waitid(Id::Pid(pid), WaitPidFlag::WEXITED | WaitPidFlag::WNOWAIT));
        self.exited();
        let ended = ended?;
        retried(|| waitpid(pid, None))?;
        exit_status(ended)
    }

    pub(super) fn escalate(&self) {
        let state = self
            .changed
            .wait_while(lock(&self.state), |state| !state.gone() && !state.dismissed)
            .unwrap_or_else(PoisonError::into_inner);
        let (mut state, _) = self
            .changed
            .wait_timeout_while(state, SUPERVISOR_WAIT + SUPERVISOR_MARGIN, |state| {
                !state.gone()
            })
            .unwrap_or_else(PoisonError::into_inner);
        if let Stage::Running(process) = &mut state.stage {
            let _ = kill(process.pid, Signal::SIGCONT);
            process.order_kill();
        }
        let (state, _) = self
            .changed
            .wait_timeout_while(state, SUPERVISOR_STOP_GRACE, |state| !state.gone())
            .unwrap_or_else(PoisonError::into_inner);
        if let Stage::Running(process) = &state.stage {
            let _ = killpg(process.pid, Signal::SIGKILL);
        }
    }
}

fn retried<T>(mut wait: impl FnMut() -> nix::Result<T>) -> nix::Result<T> {
    loop {
        match wait() {
            Err(Errno::EINTR) => {}
            done => return done,
        }
    }
}

fn exit_status(ended: WaitStatus) -> std::io::Result<ExitStatus> {
    match ended {
        WaitStatus::Exited(_, code) => Ok(ExitStatus::from_raw(code << 8)),
        WaitStatus::Signaled(_, signal, core) => {
            Ok(ExitStatus::from_raw(signal as i32 | (i32::from(core) << 7)))
        }
        _ => Err(std::io::Error::other("the supervisor did not exit")),
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "cgroup.kill belongs to the monitor and is written directly by path; no agent names it"
)]
fn kill_group(dir: &Path) {
    let kill_file = dir.join("cgroup.kill");
    if kill_file.exists() && std::fs::write(kill_file, "1").is_ok() {
        return;
    }
    let members = std::fs::read_to_string(dir.join("cgroup.procs")).unwrap_or_default();
    for pid in members
        .split_whitespace()
        .filter_map(|pid| pid.parse::<i32>().ok())
    {
        let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
    }
}
