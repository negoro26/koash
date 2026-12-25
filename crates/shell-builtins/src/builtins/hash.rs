use shell_core::value::{Code, Value};
use shell_core::{Session, find_executable};

use super::fs_ops::fail;
use super::lookup;
use crate::simple;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature, TxPolicy};

static SIGNATURE: Signature = Signature {
    name: "hash",
    description: "Remember or forget command locations",
    flags: &[Flag::short_switch('r', "forget all remembered commands")],
    tx: TxPolicy::Skip,
    strict_options: true,
    options_first: true,
    ..Signature::BASE
};

simple!(Hash, &SIGNATURE, run_hash);

fn run_hash(session: &mut Session, args: &[String]) -> Run {
    let parsed = Args::parse(&SIGNATURE, args)?;
    if parsed.has("r") {
        return Ok(Value::Empty);
    }
    if parsed.operands.is_empty() {
        return Ok(Value::from_bytes(b"hash: hash table empty\n".to_vec()));
    }
    for operand in &parsed.operands {
        if lookup(operand).is_none() && find_executable(session, operand).is_none() {
            fail(session, Code::Hash, format!("hash: {operand}: not found"));
        }
    }
    Ok(Value::Empty)
}
