use nix::sys::signal::{Signal, killpg};
use shell_core::value::Status;
use shell_core::{JobState, Session};

use super::common::job_index;
use crate::alone;
use shell_core::exec::builtin::{Placement, Signature};
use shell_core::exec::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "bg",
    description: "Resume a stopped job in the background",
    placement: Placement::SoleStage,
    ..Signature::BASE
};

alone!(Bg, &SIGNATURE, run_bg);

fn run_bg(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    let default = session
        .jobs
        .live()
        .iter()
        .rposition(|j| j.state == JobState::Stopped);
    let Some(idx) = job_index(session, args.first(), default) else {
        sink.stderr_line("bg: no stopped job");
        return Status::FAILURE;
    };
    let job = &mut session.jobs.live_mut()[idx];
    job.state = JobState::Running;
    let _ = killpg(job.pgid, Some(Signal::SIGCONT));
    sink.stderr_line(&format!("[{}]+ {} &", job.id, job.command));
    Status::OK
}
