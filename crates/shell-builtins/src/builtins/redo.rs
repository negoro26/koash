use shell_kernel::Session;
use shell_value::Value;

use super::undo::ledger_step;
use crate::builtin::{InputMode, Placement, Run, Signature, TxPolicy, builtin};

static SIGNATURE: Signature = Signature {
    name: "redo",
    aliases: &[],
    description: "Re-apply the transactional micro-commit most recently undone",
    flags: &[],
    columns: crate::builtin::columns!["tx_id", "restored_files"],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

builtin!(Redo, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    ledger_step(session, &SIGNATURE, args, Session::redo_last)
}
