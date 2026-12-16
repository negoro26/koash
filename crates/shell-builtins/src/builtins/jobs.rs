use shell_kernel::{JobState, Session};

use crate::builtin::{Placement, Signature, TxPolicy, alone};
use crate::sink::Sink;

static SIGNATURE: Signature = Signature::new(
    "jobs",
    "List background and stopped jobs",
    &[],
    &[],
    Placement::SoleStage,
    TxPolicy::Track,
    false,
);

alone!(Jobs, &SIGNATURE, list_jobs);

fn list_jobs(session: &mut Session, _args: &[String], sink: &Sink) -> i32 {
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
    0
}
