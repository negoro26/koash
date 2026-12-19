use shell_core::Session;
use shell_core::value::{Code, Value};

use super::common::what_if;
use super::fs_ops::{MoveOpts, move_operand, plan_transfers};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "mv",
    description: "Move or rename files",
    flags: &[
        Flag::switch('n', "no-clobber", "never replace an existing file"),
        Flag::switch(
            'f',
            "force",
            "replace existing files without asking (the default)",
        ),
        Flag::switch('v', "verbose", "say what was moved"),
        Flag::long_switch("what-if", "preview moves without modifying disk"),
    ],
    strict_options: true,
    ..Signature::BASE
};

builtin!(Mv, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let transfers = plan_transfers(session, "mv", Code::Mv, &args.operands)?;
    if args.has("what-if") {
        let plan = transfers.iter().map(|t| {
            (
                "move",
                t.dest_label.as_str(),
                format!("from {}", t.src_label),
            )
        });
        return Ok(what_if(plan));
    }
    let opts = MoveOpts {
        no_clobber: args.last_of(&["n", "f"]) == Some("n"),
        verbose: args.has("v"),
    };
    let mut out = Vec::new();
    for t in &transfers {
        move_operand(session, Code::Mv, t, opts, &mut out);
    }
    Ok(Value::from_bytes(out))
}
