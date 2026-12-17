use shell_kernel::Session;
use shell_value::{Column, Datum, Rows, Schema, Value};

use super::common::{text_lines, usage_error};
use crate::args::Args;
use crate::builtin::{InputMode, Placement, Run, Signature, TxPolicy, builtin};

const COLUMNS: &[Column] = &[Column::new("count")];

static SIGNATURE: Signature = Signature {
    name: "count",
    aliases: &["length"],
    description: "Count rows in a structured table or lines in byte input",
    flags: &[],
    columns: COLUMNS,
    input: InputMode::Table,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: true,
};

builtin!(Count, &SIGNATURE, run);

fn run(_session: &mut Session, args: &[String], input: Value) -> Run {
    let parsed = Args::parse(&SIGNATURE, args)?;
    if !parsed.operands.is_empty() {
        return Err(usage_error("count takes no arguments", "count"));
    }
    let n = match input {
        Value::Empty => 0u64,
        Value::Batch(batch) => batch.nrows() as u64,
        Value::Bytes(bytes) => text_lines(&bytes).count() as u64,
    };
    let mut rows = Rows::new(Schema::of(COLUMNS));
    rows.push_with(|out| out.put(Datum::UInt(n)));
    Ok(Value::from_batch(rows.finish()))
}
