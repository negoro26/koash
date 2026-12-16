use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use super::declare::{DeclKind, decl_run};
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};

static SIGNATURE: Signature = Signature {
    name: "export",
    aliases: &[],
    description: "Export environment variables",
    flags: &[
        Flag::short_switch('n', "remove the export attribute"),
        Flag::short_switch('p', "display declarations"),
    ],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: true,
};

pub(super) struct Export;

impl Builtin for Export {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        decl_run(DeclKind::Export, &SIGNATURE, session, args)
    }
}
