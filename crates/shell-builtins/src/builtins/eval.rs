use shell_core::value::Status;
use shell_core::{Flow, Session};

use crate::alone;
use shell_core::exec::builtin::{Placement, Registry, Signature, TxPolicy};
use shell_core::exec::pipeline::run_text;
use shell_core::exec::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "eval",
    description: "Run the arguments, joined by spaces, as shell code in this shell",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(Eval, &SIGNATURE, run_eval, registry);

fn run_eval(
    session: &mut Session,
    args: &[String],
    sink: &Sink,
    registry: &'static dyn Registry,
) -> Status {
    let text = args.join(" ");
    if text.trim().is_empty() {
        return Status::OK;
    }
    let line = session.vars.lineno();
    match session.trace_deeper(|s| run_text(s, &text, line, sink.terminal(), registry)) {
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
