use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use super::undo::ledger_step;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Redo;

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

impl Builtin for Redo {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        ledger_step(session, &SIGNATURE, args, Session::redo_last)
    }
}
