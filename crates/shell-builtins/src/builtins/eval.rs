use shell_kernel::{Flow, Session};
use shell_value::Status;

use crate::builtin::{Placement, Signature, TxPolicy, alone};
use crate::pipeline::run_text;
use crate::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "eval",
    description: "Run the arguments, joined by spaces, as shell code in this shell",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(Eval, &SIGNATURE, run_eval);

fn run_eval(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    let text = args.join(" ");
    if text.trim().is_empty() {
        return Status::OK;
    }
    match run_text(session, &text, sink.mode()) {
        Ok(flow) => {
            if flow != Flow::Next {
                session.request_flow(flow);
            }
            session.last_status
        }
        Err(diag) => {
            sink.diag(&diag);
            Status::USAGE
        }
    }
}
