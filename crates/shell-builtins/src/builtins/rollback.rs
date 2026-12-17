use shell_kernel::Session;
use shell_value::{Record, Value};

use super::common::usage_error;
use super::undo::{TxRow, tx_result};
use crate::args::Args;
use crate::builtin::{Run, Signature, TxPolicy, builtin};

static SIGNATURE: Signature = Signature {
    name: "rollback",
    description: "Roll back filesystem state to a specific transaction ID",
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
    let count = session.rollback_tx(tx_id)?;
    tx_result(Some(((*tx_id).to_string(), count)))
}
