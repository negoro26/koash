use shell_kernel::Session;
use shell_syntax::ast::Arith;
use shell_syntax::{TRAILING_INPUT, parse_arith};
use shell_value::{Code, Status, StructuredDiagnostic};

use crate::builtin::{Placement, Signature, TxPolicy, alone};
use crate::expand::{ExpandError, Expander, Failure};
use crate::pipeline::{Ctx, failure};
use crate::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "let",
    description: "Evaluate arithmetic expressions",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(Let, &SIGNATURE, run_let);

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

fn evaluated_prefix(prefix: &str) -> Option<Arith> {
    let mut prefix = prefix.trim_end();
    loop {
        if let Ok(expr) = parse_arith(prefix) {
            return Some(expr);
        }
        prefix = prefix[..prefix.rfind(',')?].trim_end();
    }
}

fn settled_before<'a>(body: &'a str, at: usize, message: &str) -> Option<&'a str> {
    let head = body.get(..at)?;
    let rest = &body[at..];
    let token_end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '@' | '#')))
        .unwrap_or(rest.len());
    let token = &rest[..token_end];
    let malformed_number =
        token.starts_with(|c: char| c.is_ascii_digit()) && parse_arith(token).is_err();
    if message.ends_with(TRAILING_INPUT) && !malformed_number {
        Some(head)
    } else {
        head.rfind(',').map(|comma| &head[..comma])
    }
}

fn evaluate(expander: &mut Expander<'_>, text: &str) -> Result<i64, ExpandError> {
    let cut = expansion_start(text);
    let body = &text[..cut.unwrap_or(text.len())];
    let (completed, message) = match (parse_arith(body), cut) {
        (Ok(expr), None) => return expander.arith_command(&expr),
        (Ok(_), Some(_)) => (
            body.rfind(',').map(|at| &body[..at]),
            String::from("arithmetic syntax error: operand expected"),
        ),
        (Err(err), _) => (
            settled_before(body, err.span.start, &err.message),
            err.message,
        ),
    };
    if let Some(expr) = completed.and_then(evaluated_prefix) {
        expander.arith_command(&expr)?;
    }
    Err(syntax_error(text, &message))
}

fn run_let(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    if args.is_empty() {
        sink.stderr_line("koa: let: expression expected");
        return Status::FAILURE;
    }
    let ctx = Ctx::new(sink.mode(), "");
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
