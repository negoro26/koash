use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use nix::errno::Errno;
use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, sigaction};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::Pid;
use shell_core::value::Status;
use shell_core::{FinishedJob, Job, JobState, Session, reap_background_jobs_silent};

use super::common::usage_error;
use super::declare::Target;
use super::disown::find;
use crate::alone;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Placement, Registry, Signature};
use shell_core::exec::sink::Sink;
use shell_core::exec::traps::fire_children;

const POLL_MIN: Duration = Duration::from_millis(1);
const POLL_MAX: Duration = Duration::from_millis(20);

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn note_interrupt(_: i32) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

struct InterruptGuard(Option<SigAction>);

impl InterruptGuard {
    fn install(enabled: bool) -> Self {
        INTERRUPTED.store(false, Ordering::SeqCst);
        let action = SigAction::new(
            SigHandler::Handler(note_interrupt),
            SaFlags::empty(),
            SigSet::empty(),
        );
        let previous = if enabled {
            // SAFETY: the handler must be async-signal-safe; `note_interrupt` does one atomic store
            // to a static and calls nothing else.
            unsafe { sigaction(Signal::SIGINT, &action) }.ok()
        } else {
            None
        };
        Self(previous)
    }
}

impl Drop for InterruptGuard {
    fn drop(&mut self) {
        if let Some(previous) = &self.0 {
            // SAFETY: `previous` is the SIGINT action the kernel returned in `install`, so this puts
            // back a handler the process was already running under and introduces no new code.
            unsafe {
                let _ = sigaction(Signal::SIGINT, previous);
            }
        }
    }
}

enum Outcome {
    Finished(Status),
    Stopped(Status),
    Interrupted(Status),
    Killed,
}

static SIGNATURE: Signature = Signature {
    name: "wait",
    description: "Wait for background jobs to finish",
    flags: &[
        Flag::short_switch('n', "wait for the next job to finish"),
        Flag::short_switch('f', "wait for the end of a job, not for a stop"),
        Flag::valued('p', "", "store the process id of the job in a variable"),
    ],
    strict_options: true,
    placement: Placement::SoleStage,
    options_first: true,
    ..Signature::BASE
};

alone!(Wait, &SIGNATURE, wait_alone, registry);

const USAGE: &str = "wait [-fn] [-p var] [id ...]";

struct Collected {
    pid: Option<Pid>,
    status: Status,
}

const NOTHING: Collected = Collected {
    pid: None,
    status: Status::NOT_FOUND,
};

fn interruption(session: &Session) -> Option<Status> {
    if INTERRUPTED.swap(false, Ordering::SeqCst) {
        return Some(Status::INTERRUPTED);
    }
    match shell_core::ending_signal() {
        Some(Signal::SIGINT) => Some(Status::INTERRUPTED),
        Some(_) => Some(session.last_status),
        None => session.trapped_signal().map(Status::signaled),
    }
}

#[derive(Clone, Copy)]
struct Waiting<'a> {
    sink: &'a Sink,
    registry: &'static dyn Registry,
    through_stops: bool,
}

impl Waiting<'_> {
    fn fire_children(self, session: &mut Session) {
        fire_children(session, self.sink.terminal(), self.registry);
    }
}

fn wait_alone(
    session: &mut Session,
    args: &[String],
    sink: &Sink,
    registry: &'static dyn Registry,
) -> Status {
    let _guard = InterruptGuard::install(session.interactive());
    let args = match Args::parse(&SIGNATURE, args) {
        Ok(args) => args,
        Err(diag) => {
            sink.diag(&diag);
            return Status::USAGE;
        }
    };
    let target = match args.value("p").map(|text| (text, Target::parse(text))) {
        None => None,
        Some((_, Some(target))) => Some(target),
        Some((text, None)) => {
            sink.diag(&usage_error(
                format!("wait: `{text}': not a valid identifier"),
                USAGE,
            ));
            return Status::FAILURE;
        }
    };
    if let Some(name) = target.as_ref().and_then(Target::whole)
        && let Err(err) = session.vars.unset(name)
    {
        sink.stderr_line(&format!("koa: wait: {err}"));
        return Status::FAILURE;
    }
    let how = Waiting {
        sink,
        registry,
        through_stops: args.has("f"),
    };
    let waited = if args.has("n") {
        wait_next(session, how, &args.operands)
    } else {
        wait_each(session, how, &args.operands)
    };
    let done = match waited {
        Ok(done) => done,
        Err(status) => return status,
    };
    if let Some((target, pid)) = target.zip(done.pid)
        && let Err(diag) = target.assign(session, pid.to_string())
    {
        sink.diag(&diag);
        return Status::FAILURE;
    }
    done.status
}

fn wait_each(
    session: &mut Session,
    how: Waiting<'_>,
    operands: &[&str],
) -> Result<Collected, Status> {
    if operands.is_empty() {
        let running: Vec<usize> = session
            .jobs
            .live()
            .iter()
            .filter(|j| {
                j.shell == session.shell() && !j.disowned && (how.through_stops || running(j.state))
            })
            .map(|j| j.id)
            .collect();
        for id in running {
            settle(session, how, id)?;
        }
        return Ok(Collected {
            pid: None,
            status: Status::OK,
        });
    }
    let mut last = NOTHING;
    for operand in operands {
        last = match resolve(session, how.sink, operand) {
            Ok(id) => settle(session, how, id)?,
            Err(status) => Collected { pid: None, status },
        };
    }
    Ok(last)
}

fn wait_next(
    session: &mut Session,
    how: Waiting<'_>,
    operands: &[&str],
) -> Result<Collected, Status> {
    let wanted: Vec<usize> = operands
        .iter()
        .filter_map(|operand| resolve(session, how.sink, operand).ok())
        .collect();
    if wanted.is_empty() && !operands.is_empty() {
        return Ok(NOTHING);
    }
    let mut delay = POLL_MIN;
    loop {
        reap_background_jobs_silent(session);
        how.fire_children(session);
        let known = wanted
            .iter()
            .find(|id| finished(session, **id).is_some_and(|job| job.waited))
            .copied();
        let shell = session.shell();
        let of_interest = |id: usize| wanted.is_empty() || wanted.contains(&id);
        let next = known.or_else(|| {
            session
                .jobs
                .finished()
                .iter()
                .find(|job| job.shell == shell && !job.waited && of_interest(job.id))
                .map(|job| job.id)
        });
        if let Some(id) = next {
            return Ok(collect(session, id));
        }
        let pending = session.jobs.live().iter().any(|job| {
            job.shell == shell
                && !job.disowned
                && of_interest(job.id)
                && (how.through_stops || running(job.state))
        });
        if !pending {
            return Ok(NOTHING);
        }
        if let Some(status) = interruption(session) {
            return Err(status);
        }
        if session.kill.is_killed() {
            return Err(Status::KILLED);
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(POLL_MAX);
    }
}

fn running(state: JobState) -> bool {
    state == JobState::Running
}

fn finished(session: &Session, id: usize) -> Option<&FinishedJob> {
    session
        .jobs
        .finished()
        .iter()
        .rev()
        .find(|job| job.id == id)
}

fn collect(session: &mut Session, id: usize) -> Collected {
    let mut jobs = session.jobs.finished_mut().iter_mut().rev();
    match jobs.find(|job| job.id == id) {
        Some(job) => {
            job.waited = true;
            Collected {
                pid: Some(job.pid),
                status: job.status,
            }
        }
        None => NOTHING,
    }
}

fn settle(session: &mut Session, how: Waiting<'_>, id: usize) -> Result<Collected, Status> {
    if finished(session, id).is_some() {
        return Ok(collect(session, id));
    }
    match wait_for(session, id, how) {
        Outcome::Finished(status) => Ok(Collected {
            status,
            ..collect(session, id)
        }),
        Outcome::Stopped(code) => Err(report_stopped(session, how.sink, id, code)),
        Outcome::Interrupted(status) => Err(status),
        Outcome::Killed => Err(Status::KILLED),
    }
}

fn resolve(session: &Session, sink: &Sink, operand: &str) -> Result<usize, Status> {
    let digits = !operand.is_empty() && operand.bytes().all(|b| b.is_ascii_digit());
    let pid = operand.parse::<i32>().ok().filter(|_| digits);
    if pid.is_none() && !operand.starts_with('%') {
        sink.stderr_line(&format!("wait: `{operand}': not a pid or valid job spec"));
        return Err(Status::FAILURE);
    }
    let shell = session.shell();
    let of_shell = session
        .jobs
        .live()
        .iter()
        .filter(|job| job.shell == shell && !job.disowned);
    let mut done = session
        .jobs
        .finished()
        .iter()
        .rev()
        .filter(|job| job.shell == shell);
    let found = match (operand.strip_prefix('%'), pid.map(Pid::from_raw)) {
        (Some(name), _) => {
            let jobs: Vec<&Job> = of_shell.collect();
            find(&jobs, operand).ok().or_else(|| {
                let named = |job: &&FinishedJob| match name {
                    "" | "%" | "+" => !job.waited,
                    _ => !job.disowned && name.parse() == Ok(job.id),
                };
                done.find(named).map(|job| job.id)
            })
        }
        (None, Some(pid)) => of_shell
            .filter(|job| job.pids.contains(&pid) || job.last.pid() == Some(pid))
            .map(|job| job.id)
            .next()
            .or_else(|| done.find(|job| job.pid == pid).map(|job| job.id)),
        (None, None) => None,
    };
    if found.is_none() {
        sink.stderr_line(&format!(
            "wait: {operand}: not a job or child of this shell"
        ));
    }
    found.ok_or(Status::NOT_FOUND)
}

fn report_stopped(session: &Session, sink: &Sink, id: usize, code: Status) -> Status {
    let command = session
        .jobs
        .live()
        .iter()
        .find(|j| j.id == id)
        .map(|j| j.command.as_str())
        .unwrap_or_default();
    sink.stderr_line(&format!("\n[{id}]+ Stopped                 {command}"));
    code
}

fn wait_for(session: &mut Session, id: usize, how: Waiting<'_>) -> Outcome {
    if session.traps_children() {
        return wait_firing(session, id, how);
    }
    let Some(job) = session.jobs.live().iter().find(|j| j.id == id) else {
        return Outcome::Finished(Status::NOT_FOUND);
    };
    let (pids, last) = (job.pids.clone(), job.last);
    let outcome = match wait_pids(&pids, last.pid(), session, how.through_stops) {
        Outcome::Finished(code) => Outcome::Finished(last.status().unwrap_or(code)),
        other => other,
    };
    match outcome {
        Outcome::Finished(code) => session.retire_job(id, code, true),
        Outcome::Stopped(_) => {
            if let Some(job) = session.jobs.live_mut().iter_mut().find(|j| j.id == id) {
                job.state = JobState::Stopped;
            }
        }
        Outcome::Interrupted(_) | Outcome::Killed => {}
    }
    outcome
}

fn wait_firing(session: &mut Session, id: usize, how: Waiting<'_>) -> Outcome {
    let mut delay = POLL_MIN;
    loop {
        how.fire_children(session);
        if let Some(job) = finished(session, id) {
            return Outcome::Finished(job.status);
        }
        let Some(job) = session.jobs.live().iter().find(|job| job.id == id) else {
            return Outcome::Finished(Status::NOT_FOUND);
        };
        if !how.through_stops && !running(job.state) {
            return Outcome::Stopped(Status::signaled(Signal::SIGSTOP as i32));
        }
        if let Some(status) = interruption(session) {
            return Outcome::Interrupted(status);
        }
        if session.kill.is_killed() {
            return Outcome::Killed;
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(POLL_MAX);
    }
}

fn wait_pids(
    pids: &[Pid],
    last_pid: Option<Pid>,
    session: &Session,
    through_stops: bool,
) -> Outcome {
    let flags = if through_stops {
        WaitPidFlag::WNOHANG
    } else {
        WaitPidFlag::WUNTRACED | WaitPidFlag::WNOHANG
    };
    let mut status = Status::NOT_FOUND;
    for &pid in pids {
        let mut delay = POLL_MIN;
        loop {
            if let Some(status) = interruption(session) {
                return Outcome::Interrupted(status);
            }
            if session.kill.is_killed() {
                return Outcome::Killed;
            }
            let code = match waitpid(pid, Some(flags)) {
                Ok(WaitStatus::StillAlive) | Err(Errno::EINTR) => {
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(POLL_MAX);
                    continue;
                }
                Ok(WaitStatus::Exited(_, code)) => Status::from_code(code),
                Ok(WaitStatus::Signaled(_, sig, _)) => Status::signaled(sig as i32),
                Ok(WaitStatus::Stopped(_, sig)) => {
                    return Outcome::Stopped(Status::signaled(sig as i32));
                }
                Ok(_) => continue,
                Err(_) => break,
            };
            if Some(pid) == last_pid {
                status = code;
            }
            break;
        }
    }
    Outcome::Finished(status)
}
