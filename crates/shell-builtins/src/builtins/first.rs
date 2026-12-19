use shell_core::Session;
use shell_core::value::{RecordBatch, StructuredDiagnostic, Value};

use crate::builtin;
use shell_core::exec::builtin::{InputMode, ReadBound, Run, Signature};

pub(super) const fn slice_sig(
    name: &'static str,
    description: &'static str,
    strict: bool,
) -> Signature {
    Signature {
        name,
        description,
        input: InputMode::Table,
        strict_options: strict,
        ..Signature::BASE
    }
}

fn count(args: &[String]) -> usize {
    args.first()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
}

pub(super) fn run_take(
    args: &[String],
    input: Value,
    take: impl FnOnce(&mut RecordBatch, usize),
) -> Result<Value, StructuredDiagnostic> {
    let n = count(args);
    let mut batch = input.into_batch();
    take(&mut batch, n);
    Ok(Value::from_batch(batch))
}

static SIGNATURE: Signature = slice_sig("first", "Take first N records", false);

builtin!(First, &SIGNATURE, run, read_bound = read_bound);

fn read_bound(args: &[String]) -> Option<ReadBound> {
    Some(ReadBound::Lines(
        u64::try_from(count(args)).unwrap_or(u64::MAX),
    ))
}

fn run(_session: &mut Session, args: &[String], input: Value) -> Run {
    run_take(args, input, RecordBatch::truncate_rows)
}
