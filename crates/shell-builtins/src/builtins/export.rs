use shell_kernel::Session;
use shell_syntax::ast::Name;
use shell_value::{StructuredDiagnostic, Value};

use super::declare::{DeclFlags, apply_operand, list_declarations};
use super::fs_ops::fail;
use crate::args::Args;
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Export;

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
        let args = Args::parse(&SIGNATURE, args)?;
        if args.has("p") || (args.operands.is_empty() && !args.has("n")) {
            if args.operands.is_empty() {
                return Ok(list_declarations(session, "export", &[], |var| {
                    var.exported
                }));
            }
            return Ok(Value::Empty);
        }
        if args.has("n") {
            for operand in &args.operands {
                let Some(name) = Name::parse(operand) else {
                    fail(
                        session,
                        "E_EXPORT",
                        format!("export: '{operand}': not a valid identifier"),
                    );
                    continue;
                };
                session.vars.set_exported(&name, false);
            }
            return Ok(Value::Empty);
        }
        let flags = DeclFlags {
            array: None,
            integer: false,
            export: true,
            readonly: false,
        };
        for operand in &args.operands {
            apply_operand(session, "export", "E_EXPORT", operand, &flags, false);
        }
        Ok(Value::Empty)
    }
}
