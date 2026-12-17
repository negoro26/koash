use shell_kernel::Session;
use shell_value::{Code, RecordBatch, StructuredDiagnostic, Value};

use crate::builtin::{InputMode, Run, Signature, builtin};

static SIGNATURE: Signature = Signature {
    name: "select",
    description: "Project specific columns from structured records",
    input: InputMode::Table,
    ..Signature::BASE
};

builtin!(Select, &SIGNATURE, run);

fn run(_session: &mut Session, args: &[String], input: Value) -> Run {
    if args.is_empty() {
        return Err(StructuredDiagnostic::new(
            Code::Args,
            "select requires at least one column name",
            None,
            Some("example: ls | select name size".to_string()),
        ));
    }
    let mut batch = input.into_batch();
    let keep: Vec<usize> = args.iter().filter_map(|col| batch.col_index(col)).collect();
    if keep.is_empty() {
        return Ok(Value::from_batch(RecordBatch::empty()));
    }
    batch.select_columns(&keep);
    Ok(Value::from_batch(batch))
}
