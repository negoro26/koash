use shell_core::Session;
use shell_core::exec::builtin::{Run, Signature, TxPolicy};
use shell_core::value::{Status, Value};

use super::common::usage_error;
use crate::simple;

static SIGNATURE: Signature = Signature {
    name: "caller",
    description: "Print the line and file a function or sourced file was called from",
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

simple!(Caller, &SIGNATURE, run_caller);

fn run_caller(session: &mut Session, args: &[String]) -> Run {
    let depth = match args.first() {
        Some(text) => Some(text.parse::<usize>().map_err(|_| {
            usage_error(format!("caller: {text}: invalid number"), "caller [expr]")
        })?),
        None => None,
    };
    let site = session.vars.call_line(depth.unwrap_or(0));
    let line = match (site, depth) {
        (site, None) if site.is_some() || session.vars.file().is_some() => {
            let (line, file) = site.unwrap_or((0, None));
            format!("{line} {}\n", file.unwrap_or("NULL"))
        }
        (Some((line, Some(file))), Some(depth)) => {
            format!("{line} {} {file}\n", session.vars.call_name(depth + 1))
        }
        _ => {
            session.report_status(Status::FAILURE);
            return Ok(Value::Empty);
        }
    };
    Ok(Value::from_bytes(line.into_bytes()))
}
