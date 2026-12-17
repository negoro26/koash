use shell_kernel::Session;
use shell_value::Status;

use crate::builtin::{Placement, Signature, alone};
use crate::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "exit",
    description: "Exit the shell with a status",
    placement: Placement::SoleStage,
    ..Signature::BASE
};

alone!(Exit, &SIGNATURE, run_exit);

fn run_exit(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    let code = match args.first() {
        None => session.last_status,
        Some(arg) => match arg.parse::<i64>() {
            Ok(n) => Status::from_operand(n),
            Err(_) => {
                sink.stderr_line(&format!("koa: exit: {arg}: numeric argument required"));
                Status::USAGE
            }
        },
    };
    session.request_exit(code);
    code
}
