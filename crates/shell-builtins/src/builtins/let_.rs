use shell_kernel::Session;
use shell_value::Status;

use crate::builtin::{Placement, Signature, TxPolicy, alone};
use crate::expand::Expander;
use crate::pipeline::Ctx;
use crate::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "let",
    description: "Evaluate arithmetic expressions",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(Let, &SIGNATURE, run_let);

fn run_let(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    if args.is_empty() {
        sink.stderr_line("koa: let: expression expected");
        return Status::FAILURE;
    }
    let ctx = Ctx::new(sink.mode(), "");
    let mut expander = Expander::new(session, &ctx);
    let mut last = 0;
    for arg in args {
        match expander.arith_text(arg) {
            Ok(value) => last = value,
            Err(err) => {
                sink.stderr_line(&format!("koa: let: {}", err.diag.message));
                return Status::FAILURE;
            }
        }
    }
    Status::from_success(last != 0)
}
