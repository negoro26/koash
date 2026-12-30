use nix::unistd::Pid;
use serde::{Deserialize, Serialize};
use shell_syntax::Status;

const FINISHED_KEPT: usize = 4096;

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

    pub(crate) fn note(&self, shell_pgid: Pid) -> JobNote {
        JobNote {
            id: self.id,
            pid: self.leader(shell_pgid).as_raw(),
            command: self.command.clone(),
            stopped: self.state == JobState::Stopped,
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

/// The background jobs of a shell. Jobs come and go only through `Session`, which then tells the
/// signal handler which process groups are left.
#[derive(Debug)]
pub struct Jobs {
    live: Vec<Job>,
    finished: Vec<FinishedJob>,
    inherited: Vec<Job>,
    next_id: usize,
}

impl Jobs {
    pub(crate) fn new() -> Self {
        Self {
            live: Vec::new(),
            finished: Vec::new(),
            inherited: Vec::new(),
            next_id: 1,
        }
    }

    pub fn live(&self) -> &[Job] {
        &self.live
    }

    pub fn live_mut(&mut self) -> &mut [Job] {
        &mut self.live
    }

    pub fn finished(&self) -> &[FinishedJob] {
        &self.finished
    }

    pub fn finished_mut(&mut self) -> &mut [FinishedJob] {
        &mut self.finished
    }

    pub(crate) fn inherited(&self) -> &[Job] {
        &self.inherited
    }

    pub(crate) fn next_id(&self) -> usize {
        self.next_id
    }

    pub(crate) fn add(
        &mut self,
        shell: u32,
        pgid: Pid,
        pids: Vec<Pid>,
        last: Last,
        command: String,
        state: JobState,
    ) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        self.live.push(Job {
            processes: pids.len(),
            id,
            pgid,
            pids,
            last,
            command,
            state,
            shell,
            disowned: false,
            noticed: state == JobState::Stopped,
        });
        id
    }

    pub(crate) fn remove(&mut self, id: usize) -> Option<Job> {
        let at = self.live.iter().position(|j| j.id == id)?;
        Some(self.live.remove(at))
    }

    pub(crate) fn finish(&mut self, job: Job, status: Status, noticed: bool) {
        if let Some(pid) = job.last.pid()
            && !job.disowned
        {
            self.finished.push(FinishedJob {
                id: job.id,
                pid,
                status,
                shell: job.shell,
                waited: false,
                noticed,
                disowned: false,
                unsignaled: job.processes,
                command: job.command,
            });
        }
    }

    pub(crate) fn forget_oldest(&mut self) {
        let excess = self.finished.len().saturating_sub(FINISHED_KEPT);
        self.finished.drain(..excess);
    }

    pub(crate) fn disown(&mut self, shell: u32, id: usize, keep_pid: bool) {
        let Some(job) = self.live.iter_mut().find(|job| job.id == id) else {
            let mine = |job: &FinishedJob| job.shell == shell && job.id == id;
            if keep_pid {
                for job in self.finished.iter_mut().filter(|job| mine(job)) {
                    (job.waited, job.disowned) = (true, true);
                }
            } else {
                self.finished.retain(|job| !mine(job));
            }
            return;
        };
        job.disowned = true;
        if keep_pid && let Some(pid) = job.last.pid() {
            self.finished.push(FinishedJob {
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

    pub(crate) fn inherit(&mut self, notes: Vec<JobNote>) {
        self.inherited = notes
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
        let next = self.inherited.iter().map(|job| job.id + 1).max();
        self.next_id = next.unwrap_or(1);
    }
}

/// The subshells running inside one another, by number; the shell itself is 0.
#[derive(Debug)]
pub(crate) struct Shells {
    outer: Vec<u32>,
    current: u32,
    started: u32,
    jobs_from: usize,
}

impl Shells {
    pub(crate) fn new() -> Self {
        Self {
            outer: Vec::new(),
            current: 0,
            started: 0,
            jobs_from: 0,
        }
    }

    pub(crate) fn current(&self) -> u32 {
        self.current
    }

    /// Starts a subshell; `leave` takes what this returns.
    pub(crate) fn enter(&mut self) -> usize {
        self.started += 1;
        self.outer.push(self.current);
        self.current = self.started;
        self.jobs_from
    }

    pub(crate) fn leave(&mut self, jobs_from: usize) {
        self.current = self.outer.pop().unwrap_or(0);
        self.jobs_from = jobs_from;
    }

    pub(crate) fn hide_outer_jobs(&mut self) {
        self.jobs_from = self.outer.len();
    }

    pub(crate) fn hides_outer_jobs(&self) -> bool {
        self.jobs_from != 0
    }

    pub(crate) fn shows_jobs_of(&self, shell: u32) -> bool {
        self.current == shell || self.outer.iter().skip(self.jobs_from).any(|s| *s == shell)
    }
}
