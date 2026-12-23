use shell_core::Session;
use shell_core::value::{Code, Status, StructuredDiagnostic};
use shell_syntax::parse_expanded_arith;

use crate::alone;
use shell_core::exec::arith::plain;
use shell_core::exec::builtin::{Placement, Registry, Signature, TxPolicy};
use shell_core::exec::expand::{ExpandError, Expander, Failure};
use shell_core::exec::pipeline::{Ctx, failure};
use shell_core::exec::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "let",
    description: "Evaluate arithmetic expressions",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(Let, &SIGNATURE, run_let, registry);

fn syntax_error(text: &str, message: &str) -> ExpandError {
    ExpandError {
        diag: StructuredDiagnostic::new(Code::Arith, format!("let: {text}: {message}"), None, None),
        failure: Failure::Plain,
    }
}

pub(super) fn evaluate(expander: &mut Expander<'_>, text: &str) -> Result<i64, ExpandError> {
    match parse_expanded_arith(text) {
        Ok(expr) => expander.arith_command(&expr),
        Err(err) => {
            expander
                .run_effects(err.effects.as_deref())
                .map_err(plain)?;
            Err(syntax_error(text, &err.message))
        }
    }
}

fn run_let(
    session: &mut Session,
    args: &[String],
    sink: &Sink,
    registry: &'static dyn Registry,
) -> Status {
    if args.is_empty() {
        sink.stderr_line("koa: let: expression expected");
        return Status::FAILURE;
    }
    let ctx = Ctx::new(sink.terminal(), registry, "");
    let mut last = 0;
    for arg in args {
        let result = evaluate(&mut Expander::new(session, &ctx), arg);
        match result {
            Ok(value) => last = value,
            Err(err) => return failure(session, &ctx, &err, true).status,
        }
    }
    Status::from_success(last != 0)
}
