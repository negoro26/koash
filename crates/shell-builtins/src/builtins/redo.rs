use shell_kernel::Session;
use shell_value::{Record, Value};

use super::undo::{TxRow, ledger_step};
use crate::builtin::{Run, Signature, TxPolicy, builtin};

static SIGNATURE: Signature = Signature {
    name: "redo",
    description: "Re-apply the transactional micro-commit most recently undone",
    columns: <TxRow<'static> as Record>::COLUMNS,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

builtin!(Redo, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    ledger_step(session, &SIGNATURE, args, Session::redo_last)
}
