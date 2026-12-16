use shell_kernel::{Flow, Session};
use shell_value::{StructuredDiagnostic, Value};

use super::common::sole_stage_only;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};
use crate::pipeline::run_text;
use crate::sink::Sink;

pub(super) struct Eval;

static SIGNATURE: Signature = Signature {
    name: "eval",
    aliases: &[],
    description: "Run the arguments, joined by spaces, as shell code in this shell",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    strict_options: false,
};

impl Builtin for Eval {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        _session: &mut Session,
        _args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        Err(sole_stage_only(&SIGNATURE))
    }

    fn run_alone(&self, session: &mut Session, args: &[String], sink: &Sink) -> i32 {
        let text = args.join(" ");
        if text.trim().is_empty() {
            return 0;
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
                2
            }
        }
    }
}
