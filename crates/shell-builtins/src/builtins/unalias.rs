use shell_core::Session;
use shell_core::value::{Code, Value};

use super::common::usage_error;
use super::fs_ops::fail;
use crate::simple;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature, TxPolicy};

static SIGNATURE: Signature = Signature {
    name: "unalias",
    description: "Remove command aliases from this session",
    flags: &[Flag::short_switch('a', "remove every alias")],
    tx: TxPolicy::Skip,
    options_first: true,
    ..Signature::BASE
};

simple!(Unalias, &SIGNATURE, run_unalias);

fn run_unalias(session: &mut Session, args: &[String]) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    if args.has("a") {
        session.aliases.clear();
        return Ok(Value::Empty);
    }
    if args.operands.is_empty() {
        return Err(usage_error(
            "unalias: expected an alias name or -a",
            "unalias [-a] name [name ...]",
        ));
    }
    for name in &args.operands {
        if session.aliases.remove(*name).is_none() {
            fail(session, Code::Alias, format!("unalias: {name}: not found"));
        }
    }
    Ok(Value::Empty)
}
