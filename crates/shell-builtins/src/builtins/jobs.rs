use shell_kernel::{JobState, Session};
use shell_value::Status;

use crate::builtin::{Placement, Signature, alone};
use crate::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "jobs",
    description: "List background and stopped jobs",
    placement: Placement::SoleStage,
    ..Signature::BASE
};

alone!(Jobs, &SIGNATURE, list_jobs);

fn list_jobs(session: &mut Session, _args: &[String], sink: &Sink) -> Status {
    let mut out = String::new();
    for job in &session.jobs {
        let state = match job.state {
            JobState::Running => "Running",
            JobState::Stopped => "Stopped",
            JobState::Done(_) => "Done",
        };
        out.push_str(&format!("[{}]+ {state:<23} {}\n", job.id, job.command));
    }
    if !out.is_empty() {
        sink.stdout(out.into_bytes());
    }
    Status::OK
}
