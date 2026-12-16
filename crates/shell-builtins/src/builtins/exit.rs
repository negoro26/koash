use shell_kernel::Session;

use crate::builtin::{Placement, Signature, TxPolicy, alone};
use crate::sink::Sink;

static SIGNATURE: Signature = Signature::new(
    "exit",
    "Exit the shell with a status",
    &[],
    &[],
    Placement::SoleStage,
    TxPolicy::Track,
    false,
);

alone!(Exit, &SIGNATURE, run_exit);

fn run_exit(session: &mut Session, args: &[String], sink: &Sink) -> i32 {
    let code = match args.first() {
        None => session.last_status,
        Some(arg) => match arg.parse::<i64>() {
            Ok(n) => (n & 0xff) as i32,
            Err(_) => {
                sink.stderr_line(&format!("koa: exit: {arg}: numeric argument required"));
                2
            }
        },
    };
    session.request_exit(code);
    code
}
