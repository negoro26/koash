use shell_core::Session;
use shell_core::value::{Status, Value};

use super::lookup;
use crate::alone;
use shell_core::exec::builtin::{Placement, Registry, Signature, TxPolicy};
use shell_core::exec::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "builtin",
    description: "Run a builtin command, skipping function lookup",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(BuiltinCmd, &SIGNATURE, run_builtin, registry);

fn run_builtin(
    session: &mut Session,
    args: &[String],
    sink: &Sink,
    registry: &'static dyn Registry,
) -> Status {
    let Some((name, rest)) = args.split_first() else {
        return Status::OK;
    };
    let Some(target) = lookup(name) else {
        sink.stderr_line(&format!("koa: builtin: {name}: not a shell builtin"));
        return Status::FAILURE;
    };
    if target.signature().placement == Placement::SoleStage {
        return target.run_alone(session, rest, sink, registry);
    }
    let result = target.run(session, rest, Value::Empty);
    let reports = session.take_reports();
    for diag in &reports.diags {
        sink.diag(diag);
    }
    match result {
        Ok(value) => {
            sink.emit(value, None);
            reports.status
        }
        Err(diag) => {
            sink.diag(&diag);
            diag.code.status()
        }
    }
}
