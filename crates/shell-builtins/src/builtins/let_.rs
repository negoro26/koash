use shell_core::Session;
use shell_core::value::{Code, Status, StructuredDiagnostic};
use shell_syntax::{completed_operands, parse_arith};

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

fn expansion_start(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    text.bytes().position(|byte| {
        match byte {
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            b'$' | b'`' if depth == 0 => return true,
            _ => {}
        }
        false
    })
}

fn evaluate(expander: &mut Expander<'_>, text: &str) -> Result<i64, ExpandError> {
    let cut = expansion_start(text);
    let body = &text[..cut.unwrap_or(text.len())];
    let (effects, message) = match (parse_arith(body), cut) {
        (Ok(expr), None) => return expander.arith_command(&expr),
        (Ok(expr), Some(_)) => (
            completed_operands(expr),
            String::from("arithmetic syntax error: operand expected"),
        ),
        (Err(err), _) => (err.effects.map(|effects| *effects), err.message),
    };
    expander.run_effects(effects.as_ref()).map_err(plain)?;
    Err(syntax_error(text, &message))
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
