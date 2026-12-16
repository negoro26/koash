use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use super::declare::{DeclKind, decl_run};
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};

static SIGNATURE: Signature = Signature {
    name: "readonly",
    aliases: &[],
    description: "Mark variables read only",
    flags: &[
        Flag::short_switch('p', "display declarations"),
        Flag::short_switch('a', "indexed array"),
        Flag::short_switch('A', "associative array"),
        Flag::short_switch('i', "integer arithmetic"),
    ],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: true,
};

pub(super) struct Readonly;

impl Builtin for Readonly {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        decl_run(DeclKind::Readonly, &SIGNATURE, session, args)
    }
}
