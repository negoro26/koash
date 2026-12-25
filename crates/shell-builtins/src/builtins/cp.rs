use shell_core::Session;
use shell_core::value::{Code, Value};

use super::common::what_if;
use super::fs_ops::{CopyOpts, Follow, Overwrite, copy_operand, plan_transfers};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature};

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

builtin!(Cp, &SIGNATURE, run, unsupported_option = names_attributes);

fn names_attributes(sig: &'static Signature, args: &[String]) -> Option<String> {
    let mut options = args.iter().take_while(|arg| *arg != "--");
    let list = options.find(|arg| arg.starts_with("--preserve="));
    list.cloned().or_else(|| Args::unknown_option(sig, args))
}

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
    let opts = CopyOpts {
        recursive,
        preserve: args.has("p"),
        verbose: args.has("v"),
        overwrite: if args.has("n") {
            Overwrite::Skip
        } else if args.has("f") {
            Overwrite::Force
        } else {
            Overwrite::Replace
        },
        follow: match args.last_of(&["L", "P"]) {
            Some("L") => Follow::All,
            Some(_) => Follow::Never,
            None if recursive => Follow::Never,
            None => Follow::Operands,
        },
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
