use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use super::common::sole_stage_only;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};
use crate::expand::Expander;
use crate::pipeline::Ctx;
use crate::sink::Sink;

pub(super) struct Let;

static SIGNATURE: Signature = Signature {
    name: "let",
    aliases: &[],
    description: "Evaluate arithmetic expressions",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    strict_options: false,
};

impl Builtin for Let {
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
        if args.is_empty() {
            sink.stderr_line("koa: let: expression expected");
            return 1;
        }
        let ctx = Ctx {
            mode: sink.mode(),
            source: "",
        };
        let mut expander = Expander::new(session, &ctx);
        let mut last = 0;
        for arg in args {
            match expander.arith_text(arg) {
                Ok(value) => last = value,
                Err(err) => {
                    sink.stderr_line(&format!("koa: let: {}", err.diag.message));
                    return 1;
                }
            }
        }
        i32::from(last == 0)
    }
}
