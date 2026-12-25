use shell_core::Session;
use shell_core::sys::printf::Clock;
use shell_core::value::{Code, StructuredDiagnostic, Value};

use super::common::usage_error;
use super::declare::Target;
use crate::simple;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature, TxPolicy};

const USAGE: &str = "printf [-v var] format [arguments]";

static SIGNATURE: Signature = Signature {
    name: "printf",
    description: "Format and print data",
    flags: &[Flag::valued(
        'v',
        "",
        "assign the formatted output to a variable",
    )],
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

simple!(Printf, &SIGNATURE, run_printf);

fn run_printf(session: &mut Session, args: &[String]) -> Run {
    if matches!(args, [flag] if flag == "-v") {
        return Err(usage_error(
            "printf: -v: option requires an argument",
            USAGE,
        ));
    }
    let parsed = Args::parse_leading(&SIGNATURE, args)?;
    let target = parsed.value("v");
    let var = match target {
        Some(name) => Some(Target::parse(name).ok_or_else(|| {
            usage_error(format!("printf: `{name}': not a valid identifier"), USAGE)
        })?),
        None => None,
    };
    let operands: &[&str] = if parsed.operands.first().is_some_and(|op| *op == "--") {
        &parsed.operands[1..]
    } else {
        &parsed.operands
    };
    let Some(fmt) = operands.first() else {
        return Err(usage_error("printf: missing operand", USAGE));
    };
    let args: Vec<String> = operands[1..].iter().copied().map(String::from).collect();
    let clock = Clock {
        shell_start: session.vars.started_epoch(),
        zone: session.vars.get_scalar("TZ"),
    };
    let printed = shell_core::sys::printf::format(fmt, &args, clock);
    for error in &printed.errors {
        let message = error.strip_prefix("printf: ").unwrap_or(error);
        session.report(StructuredDiagnostic::new(Code::Printf, message, None, None));
    }
    for message in &printed.unsupported {
        let message = message.strip_prefix("printf: ").unwrap_or(message);
        session.report(StructuredDiagnostic::new(
            Code::Unsupported,
            message,
            None,
            Some("run it with TZ unchanged, or use date".to_string()),
        ));
    }
    for warning in &printed.warnings {
        let message = warning.strip_prefix("printf: ").unwrap_or(warning);
        session.report(StructuredDiagnostic::new(
            Code::PrintfWarning,
            message,
            None,
            None,
        ));
    }
    if let Some(var) = var {
        let text = String::from_utf8_lossy(&printed.bytes);
        if let Err(diag) = var.assign(session, text.into_owned()) {
            session.report(diag);
        }
        return Ok(Value::Empty);
    }
    Ok(Value::from_bytes(printed.bytes))
}
