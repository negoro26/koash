use shell_kernel::Session;

use super::declare::{DeclKind, decl_run};
use crate::builtin::{Flag, Run, Signature, simple};

static SIGNATURE: Signature = Signature {
    name: "readonly",
    description: "Mark variables read only",
    flags: &[
        Flag::short_switch('p', "display declarations"),
        Flag::short_switch('a', "indexed array"),
        Flag::short_switch('A', "associative array"),
        Flag::short_switch('i', "integer arithmetic"),
    ],
    strict_options: true,
    ..Signature::BASE
};

simple!(Readonly, &SIGNATURE, run_readonly);

fn run_readonly(session: &mut Session, args: &[String]) -> Run {
    decl_run(DeclKind::Readonly, &SIGNATURE, session, args)
}
