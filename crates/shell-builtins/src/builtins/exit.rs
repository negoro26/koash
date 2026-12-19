use shell_core::Session;
use shell_core::value::Status;

use crate::alone;
use shell_core::exec::builtin::{Placement, Signature};
use shell_core::exec::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "exit",
    description: "Exit the shell with a status",
    placement: Placement::SoleStage,
    ..Signature::BASE
};

alone!(Exit, &SIGNATURE, run_exit);

fn run_exit(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    let args = args.strip_prefix(&["--".to_owned()]).unwrap_or(args);
    let Some((first, rest)) = args.split_first() else {
        let code = session.last_status;
        session.request_exit(code);
        return code;
    };
    let Ok(operand) = first.trim_matches([' ', '\t', '\n']).parse::<i64>() else {
        sink.stderr_line(&format!("koa: exit: {first}: numeric argument required"));
        return Status::USAGE;
    };
    if !rest.is_empty() {
        sink.stderr_line("koa: exit: too many arguments");
        return Status::USAGE;
    }
    let code = Status::from_operand(operand);
    session.request_exit(code);
    code
}
