use serde_json::{Value as JsonVal, json};
use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, StructuredRecord, Value};

use super::common::usage_error;
use crate::args::Args;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Undo;

static SIGNATURE: Signature = Signature {
    name: "undo",
    aliases: &[],
    description: "Undo the most recent transactional micro-commit",
    flags: &[],
    columns: crate::builtin::columns!["tx_id", "restored_files"],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

impl Builtin for Undo {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        ledger_step(session, &SIGNATURE, args, Session::undo_last)
    }
}

type LedgerStep = fn(&mut Session) -> Result<Option<(String, usize)>, StructuredDiagnostic>;

pub(super) fn ledger_step(
    session: &mut Session,
    sig: &'static Signature,
    args: &[String],
    step: LedgerStep,
) -> Result<Value, StructuredDiagnostic> {
    if let Some(extra) = Args::parse(sig, args)?.operands.first() {
        return Err(usage_error(
            format!("{} takes no arguments, got '{extra}'", sig.name),
            sig.name,
        ));
    }
    tx_result(step(session)?)
}

pub(super) fn tx_result(restored: Option<(String, usize)>) -> Result<Value, StructuredDiagnostic> {
    match restored {
        Some((tx_id, count)) => {
            let mut rec = StructuredRecord::new();
            rec.insert("tx_id".to_string(), JsonVal::String(tx_id));
            rec.insert("restored_files".to_string(), json!(count));
            Value::from_records(vec![rec])
        }
        None => Value::from_records(Vec::new()),
    }
}
