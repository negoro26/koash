use shell_core::Session;
use shell_core::value::{Record, Value};

use super::common::usage_error;
use super::undo::{TxRow, tx_result};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature, TxPolicy};

static SIGNATURE: Signature = Signature {
    name: "rollback",
    description: "Roll back filesystem state to a specific transaction ID",
    flags: &[Flag::switch(
        'f',
        "force",
        "go on when the present files cannot be kept for redo, losing them",
    )],
    columns: <TxRow<'static> as Record>::COLUMNS,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

builtin!(Rollback, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let [tx_id] = args.operands.as_slice() else {
        return Err(usage_error(
            "rollback takes exactly one transaction ID (e.g. tx_001)",
            "rollback TX_ID",
        ));
    };
    let count = session.rollback_tx(tx_id, args.has("force"))?;
    tx_result(Some(((*tx_id).to_string(), count)))
}
