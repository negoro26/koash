use shell_kernel::Session;
use shell_value::{Rows, StructuredDiagnostic, Value, record};

use super::common::usage_error;
use crate::args::Args;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};

pub(super) struct TxLog;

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
    flags: &[],
    columns: crate::builtin::columns!["tx_id", "command", "files", "redo"],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

impl Builtin for TxLog {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        if let Some(extra) = Args::parse(&SIGNATURE, args)?.operands.first() {
            return Err(usage_error(
                format!("tx-log takes no arguments, got '{extra}'"),
                "tx-log",
            ));
        }
        let redo = session.redo_depth() as u64;
        let mut rows = Rows::of::<TxLogRow>(session.tx_log.len());
        for tx in &session.tx_log {
            rows.push(&TxLogRow {
                command: Some(&tx.command),
                files: tx.preimages.len() as u64,
                opaque_after: tx.opaque_after.as_deref(),
                redo,
                tx_id: Some(&tx.id),
            });
        }
        if session.tx_log.is_empty() && redo > 0 {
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
}
