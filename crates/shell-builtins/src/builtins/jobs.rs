use shell_core::value::Status;
use shell_core::{JobState, Session};

use crate::alone;
use shell_core::exec::builtin::{Placement, Signature};
use shell_core::exec::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "jobs",
    description: "List background and stopped jobs",
    placement: Placement::SoleStage,
    ..Signature::BASE
};

alone!(Jobs, &SIGNATURE, list_jobs);

fn list_jobs(session: &mut Session, _args: &[String], sink: &Sink) -> Status {
    let mut out = String::new();
    for job in session.jobs.iter().filter(|job| !job.disowned) {
        let state = match job.state {
            JobState::Running => "Running",
            JobState::Stopped => "Stopped",
        };
        out.push_str(&format!("[{}]+ {state:<23} {}\n", job.id, job.command));
    }
    if !out.is_empty() {
        sink.stdout(out.into_bytes());
    }
    Status::OK
}
