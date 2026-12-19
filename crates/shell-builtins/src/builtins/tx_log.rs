use shell_core::Session;
use shell_core::value::{Record, Rows, Value, record};

use super::common::usage_error;
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Run, Signature, TxPolicy};

record! {
    struct TxLogRow<'a> {
        command: Option<&'a str>,
        files: u64,
        opaque_after: Option<&'a str>,
        redo: u64,
        tx_id: Option<&'a str>,
    }
}

static SIGNATURE: Signature = Signature {
    name: "tx-log",
    aliases: &["tx_log"],
    description: "List recorded transactional micro-commits",
    columns: <TxLogRow<'static> as Record>::COLUMNS,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

builtin!(TxLog, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    if let Some(extra) = Args::parse(&SIGNATURE, args)?.operands.first() {
        return Err(usage_error(
            format!("tx-log takes no arguments, got '{extra}'"),
            "tx-log",
        ));
    }
    let redo = session.ledger.redo_depth() as u64;
    let mut rows = Rows::of::<TxLogRow>(session.ledger.log().len());
    for tx in session.ledger.log() {
        rows.push(&TxLogRow {
            command: Some(&tx.command),
            files: tx.preimages.len() as u64,
            opaque_after: tx.opaque_after.as_deref(),
            redo,
            tx_id: Some(&tx.id),
        });
    }
    if session.ledger.log().is_empty() && redo > 0 {
        rows.push(&TxLogRow {
            command: None,
            files: 0,
            opaque_after: None,
            redo,
            tx_id: None,
        });
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}
