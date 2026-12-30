use nix::sys::signal::{Signal, killpg};
use shell_core::Session;
use shell_core::value::Status;

use super::common::job_index;
use crate::alone;
use shell_core::exec::builtin::{Placement, Signature};
use shell_core::exec::sink::Sink;
use shell_core::exec::wiring::finish_foreground;

static SIGNATURE: Signature = Signature {
    name: "fg",
    description: "Resume a job in the foreground",
    placement: Placement::SoleStage,
    ..Signature::BASE
};

alone!(Fg, &SIGNATURE, run_fg);

fn run_fg(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    let default = session.jobs.live().len().checked_sub(1);
    let Some(idx) = job_index(session, args.first(), default) else {
        sink.stderr_line("fg: no current job");
        return Status::FAILURE;
    };
    let job = session.jobs.live()[idx].clone();
    sink.stderr_line(&job.command);
    session.give_terminal(job.pgid);
    session.kill.track(job.pgid);
    let _ = killpg(job.pgid, Some(Signal::SIGCONT));
    let status = finish_foreground(
        session,
        sink,
        job.pgid,
        &job.pids,
        job.last.pid(),
        &job.command,
        Some(job.id),
    );
    session.kill.untrack(job.pgid);
    status.status
}
