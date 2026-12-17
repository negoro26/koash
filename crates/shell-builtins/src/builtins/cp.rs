use shell_kernel::Session;
use shell_value::{Code, Value};

use super::common::what_if;
use super::fs_ops::{CopyOpts, copy_operand, plan_transfers};
use crate::args::Args;
use crate::builtin::{Flag, Run, Signature, builtin};

static SIGNATURE: Signature = Signature {
    name: "cp",
    description: "Copy files or directories",
    flags: &[
        Flag::switch('r', "recursive", "copy directories and their contents"),
        Flag::short_switch('R', "same as -r"),
        Flag::switch('n', "no-clobber", "never replace an existing file"),
        Flag::switch('f', "force", "remove an unwritable target and retry"),
        Flag::switch('p', "preserve", "keep mode and modification time"),
        Flag::switch('L', "dereference", "follow every symlink in the source"),
        Flag::switch('P', "no-dereference", "copy symlinks as symlinks"),
        Flag::switch('v', "verbose", "say what was copied"),
        Flag::long_switch("what-if", "preview copies without modifying disk"),
    ],
    strict_options: true,
    ..Signature::BASE
};

builtin!(Cp, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let transfers = plan_transfers(session, "cp", Code::Cp, &args.operands)?;
    if args.has("what-if") {
        let plan = transfers.iter().map(|t| {
            (
                "copy",
                t.dest_label.as_str(),
                format!("from {}", t.src_label),
            )
        });
        return Ok(what_if(plan));
    }
    let recursive = args.has("r") || args.has("R");
    let deref = args.last_of(&["L", "P"]);
    let nf = args.last_of(&["n", "f"]);
    let opts = CopyOpts {
        recursive,
        no_clobber: nf == Some("n"),
        force: nf == Some("f"),
        preserve: args.has("p"),
        dereference: deref == Some("L"),
        follow_operands: deref == Some("L") || (deref.is_none() && !recursive),
        verbose: args.has("v"),
    };
    let mut out = Vec::new();
    for t in &transfers {
        copy_operand(
            session,
            Code::Cp,
            &t.src,
            &t.dest,
            (&t.src_label, &t.dest_label),
            opts,
            &mut out,
        );
    }
    Ok(Value::from_bytes(out))
}
