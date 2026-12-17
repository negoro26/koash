use shell_kernel::Session;

use super::declare::{DeclKind, decl_run};
use crate::builtin::{Flag, Run, Signature, simple};

static SIGNATURE: Signature = Signature {
    name: "export",
    description: "Export environment variables",
    flags: &[
        Flag::short_switch('n', "remove the export attribute"),
        Flag::short_switch('p', "display declarations"),
    ],
    strict_options: true,
    ..Signature::BASE
};

simple!(Export, &SIGNATURE, run_export);

fn run_export(session: &mut Session, args: &[String]) -> Run {
    decl_run(DeclKind::Export, &SIGNATURE, session, args)
}
