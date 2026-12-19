use shell_core::value::Status;
use shell_core::{Flow, Session};

use crate::alone;
use shell_core::exec::builtin::{Placement, Signature, TxPolicy};
use shell_core::exec::sink::Sink;

static RETURN: Signature = Signature {
    name: "return",
    description: "Return from a function or sourced script",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

static BREAK: Signature = Signature {
    name: "break",
    description: "Leave the innermost enclosing loop, or the n-th",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

static CONTINUE: Signature = Signature {
    name: "continue",
    description: "Start the next iteration of the enclosing loop, or the n-th",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(Return, &RETURN, run_return);
alone!(Break, &BREAK, run_break);
alone!(Continue, &CONTINUE, run_continue);

fn status_operand(name: &str, arg: &str, sink: &Sink) -> Result<Status, Status> {
    match arg.parse::<i64>() {
        Ok(n) => Ok(Status::from_operand(n)),
        Err(_) => {
            sink.stderr_line(&format!("koa: {name}: {arg}: numeric argument required"));
            Err(Status::USAGE)
        }
    }
}

fn run_return(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    if session.call_depth() == 0 {
        sink.stderr_line("koa: return: can only `return' from a function or sourced script");
        return Status::USAGE;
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

fn loop_count(
    name: &str,
    session: &Session,
    args: &[String],
    sink: &Sink,
) -> Result<Option<u32>, Status> {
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
            Err(Status::FAILURE)
        }
        Err(_) => {
            sink.stderr_line(&format!("koa: {name}: {arg}: numeric argument required"));
            Err(Status::FAILURE)
        }
    }
}

fn loop_control(
    name: &str,
    flow: fn(u32) -> Flow,
    session: &mut Session,
    args: &[String],
    sink: &Sink,
) -> Status {
    match loop_count(name, session, args, sink) {
        Ok(Some(n)) => {
            session.request_flow(flow(n));
            Status::OK
        }
        Ok(None) => Status::OK,
        Err(status) => status,
    }
}

fn run_break(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    loop_control("break", Flow::Break, session, args, sink)
}

fn run_continue(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    loop_control("continue", Flow::Continue, session, args, sink)
}
