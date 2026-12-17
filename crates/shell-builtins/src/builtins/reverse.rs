use shell_kernel::Session;
use shell_value::Value;

use super::common::usage_error;
use super::first::slice_sig;
use crate::args::Args;
use crate::builtin::{Run, Signature, builtin};

static SIGNATURE: Signature = slice_sig("reverse", "Reverse the order of structured records", true);

builtin!(Reverse, &SIGNATURE, run);

fn run(_session: &mut Session, args: &[String], input: Value) -> Run {
    let parsed = Args::parse(&SIGNATURE, args)?;
    if !parsed.operands.is_empty() {
        return Err(usage_error("reverse takes no arguments", "reverse"));
    }
    let mut batch = input.into_batch();
    batch.reverse_rows();
    Ok(Value::from_batch(batch))
}
