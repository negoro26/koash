use shell_core::Session;
use shell_core::value::{Column, Datum, Rows, Schema, Value};

use super::common::{text_lines, usage_error};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{InputMode, Run, Signature};

const COLUMNS: &[Column] = &[Column::new("count")];

static SIGNATURE: Signature = Signature {
    name: "count",
    aliases: &["length"],
    description: "Count rows in a structured table or lines in byte input",
    columns: COLUMNS,
    input: InputMode::Table,
    strict_options: true,
    ..Signature::BASE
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
