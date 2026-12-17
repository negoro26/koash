use shell_kernel::Session;
use shell_value::Value;

use super::common::usage_error;
use super::undo::tx_result;
use crate::args::Args;
use crate::builtin::{InputMode, Placement, Run, Signature, TxPolicy, builtin};

static SIGNATURE: Signature = Signature {
    name: "rollback",
    aliases: &[],
    description: "Roll back filesystem state to a specific transaction ID",
    flags: &[],
    columns: crate::builtin::columns!["tx_id", "restored_files"],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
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
