use shell_kernel::Session;
use shell_value::{RecordBatch, Value};

use super::first::{run_take, slice_sig};
use crate::builtin::{Run, Signature, builtin};

static SIGNATURE: Signature = slice_sig("last", "Take last N records", false);

builtin!(Last, &SIGNATURE, run);

fn run(_session: &mut Session, args: &[String], input: Value) -> Run {
    run_take(args, input, RecordBatch::tail_rows)
}
