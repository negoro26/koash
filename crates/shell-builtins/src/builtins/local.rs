use shell_kernel::Session;

use super::declare::{DeclKind, decl_run};
use crate::builtin::{Flag, Placement, Run, Signature, TxPolicy, simple};

static LOCAL_FLAGS: &[Flag] = &[
    Flag::short_switch('a', "indexed array"),
    Flag::short_switch('A', "associative array"),
    Flag::short_switch('i', "integer arithmetic"),
    Flag::short_switch('x', "export"),
    Flag::short_switch('r', "read only"),
];

static SIGNATURE: Signature = Signature::new(
    "local",
    "Declare variables local to a function",
    LOCAL_FLAGS,
    &[],
    Placement::Any,
    TxPolicy::Track,
    true,
);

simple!(Local, &SIGNATURE, run_local);

fn run_local(session: &mut Session, args: &[String]) -> Run {
    decl_run(DeclKind::Local, &SIGNATURE, session, args)
}
