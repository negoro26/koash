use shell_kernel::Session;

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

fn run_let(session: &mut Session, args: &[String], sink: &Sink) -> i32 {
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
