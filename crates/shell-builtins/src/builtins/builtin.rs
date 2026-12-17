use shell_kernel::Session;
use shell_value::Value;

use super::lookup;
use crate::builtin::{Placement, Signature, TxPolicy, alone};
use crate::sink::{Sink, diag_status};

static SIGNATURE: Signature = Signature {
    name: "builtin",
    description: "Run a builtin command, skipping function lookup",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(BuiltinCmd, &SIGNATURE, run_builtin);

fn run_builtin(session: &mut Session, args: &[String], sink: &Sink) -> i32 {
    let Some((name, rest)) = args.split_first() else {
        return 0;
    };
    let Some(target) = lookup(name) else {
        sink.stderr_line(&format!("koa: builtin: {name}: not a shell builtin"));
        return 1;
    };
    if target.signature().placement == Placement::SoleStage {
        return target.run_alone(session, rest, sink);
    }
    match target.run(session, rest, Value::Empty) {
        Ok(value) => {
            sink.emit(value, None);
            0
        }
        Err(diag) => {
            sink.diag(&diag);
            diag_status(&diag)
        }
    }
}
