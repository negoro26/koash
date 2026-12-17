use shell_kernel::Session;
use shell_value::{Rows, StructuredDiagnostic, Value, record};

use super::common::usage_error;
use crate::args::Args;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Undo;

record! { struct TxRow<'a> { restored_files: u64, tx_id: &'a str } }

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
    let mut rows = Rows::of::<TxRow>(1);
    if let Some((tx_id, count)) = restored {
        rows.push(&TxRow {
            restored_files: count as u64,
            tx_id: &tx_id,
        });
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}
