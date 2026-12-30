use shell_core::Session;
use shell_core::value::{Record, Rows, StructuredDiagnostic, Value, record};

use super::common::usage_error;
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature, TxPolicy};

record! { pub(super) struct TxRow<'a> { restored_files: u64, tx_id: &'a str } }

static SIGNATURE: Signature = Signature {
    name: "undo",
    description: "Undo the most recent transactional micro-commit",
    flags: &[Flag::switch(
        'f',
        "force",
        "undo even when a command ran or changed the files after the transaction, losing what cannot be kept",
    )],
    columns: <TxRow<'static> as Record>::COLUMNS,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

builtin!(Undo, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let force = Args::parse(&SIGNATURE, args)?.has("force");
    ledger_step(session, &SIGNATURE, args, |s| s.undo_last(force))
}

pub(super) fn ledger_step(
    session: &mut Session,
    sig: &'static Signature,
    args: &[String],
    step: impl FnOnce(&mut Session) -> Result<Option<(String, usize)>, StructuredDiagnostic>,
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
