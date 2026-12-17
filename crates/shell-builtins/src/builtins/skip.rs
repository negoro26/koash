use shell_kernel::Session;
use shell_value::Value;

use super::common::usage_error;
use super::first::slice_sig;
use crate::args::Args;
use crate::builtin::{Run, Signature, builtin};

static SIGNATURE: Signature = slice_sig("skip", "Skip the first N records", true);

builtin!(Skip, &SIGNATURE, run);

fn run(_session: &mut Session, args: &[String], input: Value) -> Run {
    let parsed = Args::parse(&SIGNATURE, args)?;
    let n = match parsed.operands.as_slice() {
        [] => 1usize,
        [raw] => raw
            .parse::<usize>()
            .map_err(|_| usage_error(format!("skip: invalid count `{raw}`"), "skip [N]"))?,
        _ => return Err(usage_error("skip takes at most one count", "skip [N]")),
    };
    let mut batch = input.into_batch();
    batch.skip_rows(n);
    Ok(Value::from_batch(batch))
}
