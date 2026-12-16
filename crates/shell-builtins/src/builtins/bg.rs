use nix::sys::signal::{Signal, killpg};
use shell_kernel::{JobState, Session};

use super::common::job_index;
use crate::builtin::{Placement, Signature, TxPolicy, alone};
use crate::sink::Sink;

static SIGNATURE: Signature = Signature::new(
    "bg",
    "Resume a stopped job in the background",
    &[],
    &[],
    Placement::SoleStage,
    TxPolicy::Track,
    false,
);

alone!(Bg, &SIGNATURE, run_bg);

fn run_bg(session: &mut Session, args: &[String], sink: &Sink) -> i32 {
    let default = session
        .jobs
        .iter()
        .rposition(|j| j.state == JobState::Stopped);
    let Some(idx) = job_index(session, args.first(), default) else {
        sink.stderr_line("bg: no stopped job");
        return 1;
    };
    let job = &mut session.jobs[idx];
    job.state = JobState::Running;
    let _ = killpg(job.pgid, Some(Signal::SIGCONT));
    sink.stderr_line(&format!("[{}]+ {} &", job.id, job.command));
    0
}
