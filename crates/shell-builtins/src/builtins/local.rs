use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use super::declare::{DeclFlags, apply_operand};
use crate::args::Args;
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Local;

static LOCAL_FLAGS: &[Flag] = &[
    Flag::short_switch('a', "indexed array"),
    Flag::short_switch('A', "associative array"),
    Flag::short_switch('i', "integer arithmetic"),
    Flag::short_switch('x', "export"),
    Flag::short_switch('r', "read only"),
];

static SIGNATURE: Signature = Signature {
    name: "local",
    aliases: &[],
    description: "Declare variables local to a function",
    flags: LOCAL_FLAGS,
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: true,
};

impl Builtin for Local {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let args = Args::parse(&SIGNATURE, args)?;
        let flags = DeclFlags::from_args(&args);
        for operand in &args.operands {
            apply_operand(session, "local", "E_LOCAL", operand, &flags, true);
        }
        Ok(Value::Empty)
    }
}
