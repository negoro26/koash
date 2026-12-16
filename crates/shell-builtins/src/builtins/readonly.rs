use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use super::declare::{ArrayKind, DeclFlags, apply_operand, list_declarations};
use crate::args::Args;
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Readonly;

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
        let args = Args::parse(&SIGNATURE, args)?;
        if args.has("p") {
            if args.operands.is_empty() {
                return Ok(list_declarations(session, "readonly", &[], |var| {
                    var.readonly
                }));
            }
            return Ok(Value::Empty);
        }
        let flags = DeclFlags {
            array: if args.has("A") {
                Some(ArrayKind::Assoc)
            } else if args.has("a") {
                Some(ArrayKind::Indexed)
            } else {
                None
            },
            integer: args.has("i"),
            export: false,
            readonly: true,
        };
        for operand in &args.operands {
            apply_operand(session, "readonly", "E_READONLY", operand, &flags, false);
        }
        Ok(Value::Empty)
    }
}
