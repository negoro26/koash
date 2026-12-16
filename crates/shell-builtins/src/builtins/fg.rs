use nix::sys::signal::{Signal, killpg};
use shell_kernel::Session;

use super::common::job_index;
use crate::builtin::{Placement, Signature, TxPolicy, alone};
use crate::sink::Sink;
use crate::wiring::finish_foreground;

static SIGNATURE: Signature = Signature::new(
    "fg",
    "Resume a job in the foreground",
    &[],
    &[],
    Placement::SoleStage,
    TxPolicy::Track,
    false,
);

alone!(Fg, &SIGNATURE, run_fg);

fn run_fg(session: &mut Session, args: &[String], sink: &Sink) -> i32 {
    let default = session.jobs.len().checked_sub(1);
    let Some(idx) = job_index(session, args.first(), default) else {
        sink.stderr_line("fg: no current job");
        return 1;
    };
    let job = session.jobs[idx].clone();
    sink.stderr_line(&job.command);
    session.give_terminal(job.pgid);
    session.kill.track(job.pgid);
    let _ = killpg(job.pgid, Some(Signal::SIGCONT));
    let status = finish_foreground(
        session,
        sink,
        job.pgid,
        &job.pids,
        job.last_pid,
        &job.command,
        Some(job.id),
    );
    session.kill.untrack(job.pgid);
    status.status
}
