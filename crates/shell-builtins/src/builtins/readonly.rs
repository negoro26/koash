use shell_kernel::Session;

use super::declare::{DeclKind, decl_run};
use crate::builtin::{Flag, Placement, Run, Signature, TxPolicy, simple};

static SIGNATURE: Signature = Signature::new(
    "readonly",
    "Mark variables read only",
    &[
        Flag::short_switch('p', "display declarations"),
        Flag::short_switch('a', "indexed array"),
        Flag::short_switch('A', "associative array"),
        Flag::short_switch('i', "integer arithmetic"),
    ],
    &[],
    Placement::Any,
    TxPolicy::Track,
    true,
);

simple!(Readonly, &SIGNATURE, run_readonly);

fn run_readonly(session: &mut Session, args: &[String]) -> Run {
    decl_run(DeclKind::Readonly, &SIGNATURE, session, args)
}
