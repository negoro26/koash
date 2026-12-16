use shell_kernel::Session;

use super::declare::{DeclKind, decl_run};
use crate::builtin::{Flag, Placement, Run, Signature, TxPolicy, simple};

static SIGNATURE: Signature = Signature::new(
    "export",
    "Export environment variables",
    &[
        Flag::short_switch('n', "remove the export attribute"),
        Flag::short_switch('p', "display declarations"),
    ],
    &[],
    Placement::Any,
    TxPolicy::Track,
    true,
);

simple!(Export, &SIGNATURE, run_export);

fn run_export(session: &mut Session, args: &[String]) -> Run {
    decl_run(DeclKind::Export, &SIGNATURE, session, args)
}
