use shell_kernel::{Flow, Session};
use shell_value::{StructuredDiagnostic, Value};

use super::common::sole_stage_only;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};
use crate::sink::Sink;

macro_rules! flow_builtin {
    ($ty:ident, $name:literal, $description:literal) => {
        pub(super) struct $ty;

        impl $ty {
            const SIGNATURE: Signature = Signature {
                name: $name,
                aliases: &[],
                description: $description,
                flags: &[],
                columns: &[],
                input: InputMode::None,
                placement: Placement::SoleStage,
                tx: TxPolicy::Skip,
                strict_options: false,
            };
        }
    };
}

flow_builtin!(Return, "return", "Return from a function or sourced script");
flow_builtin!(
    Break,
    "break",
    "Leave the innermost enclosing loop, or the n-th"
);
flow_builtin!(
    Continue,
    "continue",
    "Start the next iteration of the enclosing loop, or the n-th"
);

static RETURN: Signature = Return::SIGNATURE;
static BREAK: Signature = Break::SIGNATURE;
static CONTINUE: Signature = Continue::SIGNATURE;

fn status_operand(name: &str, arg: &str, sink: &Sink) -> Result<i32, i32> {
    match arg.parse::<i64>() {
        Ok(n) => Ok((n & 0xff) as i32),
        Err(_) => {
            sink.stderr_line(&format!("koa: {name}: {arg}: numeric argument required"));
            Err(2)
        }
    }
}

impl Builtin for Return {
    fn signature(&self) -> &'static Signature {
        &RETURN
    }

    fn run(
        &self,
        _session: &mut Session,
        _args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        Err(sole_stage_only(&RETURN))
    }

    fn run_alone(&self, session: &mut Session, args: &[String], sink: &Sink) -> i32 {
        if session.call_depth() == 0 {
            sink.stderr_line("koa: return: can only `return' from a function or sourced script");
            return 2;
        }
        let status = match args.first() {
            Some(arg) => match status_operand("return", arg, sink) {
                Ok(status) | Err(status) => status,
            },
            None => session.last_status,
        };
        session.request_flow(Flow::Return);
        status
    }
}

fn loop_count(
    name: &str,
    session: &Session,
    args: &[String],
    sink: &Sink,
) -> Result<Option<u32>, i32> {
    let depth = session.loop_depth();
    if depth == 0 {
        sink.stderr_line(&format!(
            "koa: {name}: only meaningful in a `for', `while', or `until' loop"
        ));
        return Ok(None);
    }
    let Some(arg) = args.first() else {
        return Ok(Some(1));
    };
    match arg.parse::<i64>() {
        Ok(n) if n >= 1 => Ok(Some(u32::try_from(n).unwrap_or(u32::MAX).min(depth))),
        Ok(_) => {
            sink.stderr_line(&format!("koa: {name}: {arg}: loop count out of range"));
            Err(1)
        }
        Err(_) => {
            sink.stderr_line(&format!("koa: {name}: {arg}: numeric argument required"));
            Err(1)
        }
    }
}

macro_rules! loop_control {
    ($ty:ident, $sig:ident, $name:literal, $flow:expr) => {
        impl Builtin for $ty {
            fn signature(&self) -> &'static Signature {
                &$sig
            }

            fn run(
                &self,
                _session: &mut Session,
                _args: &[String],
                _input: Value,
            ) -> Result<Value, StructuredDiagnostic> {
                Err(sole_stage_only(&$sig))
            }

            fn run_alone(&self, session: &mut Session, args: &[String], sink: &Sink) -> i32 {
                match loop_count($name, session, args, sink) {
                    Ok(Some(n)) => {
                        session.request_flow($flow(n));
                        0
                    }
                    Ok(None) => 0,
                    Err(status) => status,
                }
            }
        }
    };
}

loop_control!(Break, BREAK, "break", Flow::Break);
loop_control!(Continue, CONTINUE, "continue", Flow::Continue);
