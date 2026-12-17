use shell_kernel::Session;
use shell_value::{RecordBatch, StructuredDiagnostic, Value};

use crate::builtin::{InputMode, Placement, Run, Signature, TxPolicy, builtin};

static SIGNATURE: Signature = Signature {
    name: "reject",
    aliases: &[],
    description: "Drop specific columns from structured records",
    flags: &[],
    columns: &[],
    input: InputMode::Table,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: false,
};

builtin!(Reject, &SIGNATURE, run);

fn run(_session: &mut Session, args: &[String], input: Value) -> Run {
    if args.is_empty() {
        return Err(StructuredDiagnostic::new(
            "E_ARGS",
            "reject requires at least one column name",
            None,
            Some("example: ls | reject mode mtime".to_string()),
        ));
    }
    let mut batch = input.into_batch();
    let keep: Vec<usize> = batch
        .schema()
        .names()
        .enumerate()
        .filter_map(|(idx, name)| (!args.iter().any(|drop| drop == name)).then_some(idx))
        .collect();
    if keep.is_empty() {
        return Ok(Value::from_batch(RecordBatch::empty()));
    }
    batch.select_columns(&keep);
    Ok(Value::from_batch(batch))
}
