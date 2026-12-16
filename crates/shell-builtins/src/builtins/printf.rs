use shell_kernel::Session;
use shell_syntax::ast::Name;
use shell_value::{StructuredDiagnostic, Value};

use super::common::usage_error;
use crate::args::Args;
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Printf;

const USAGE: &str = "printf [-v var] format [arguments]";

static SIGNATURE: Signature = Signature {
    name: "printf",
    aliases: &[],
    description: "Format and print data",
    flags: &[Flag::valued(
        'v',
        "",
        "assign the formatted output to a variable",
    )],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

impl Builtin for Printf {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let parsed = Args::parse_leading(&SIGNATURE, args)?;
        let target = parsed.value("v");
        let var = match target {
            Some(name) => Some(Name::parse(name).ok_or_else(|| {
                usage_error(format!("printf: `{name}': not a valid identifier"), USAGE)
            })?),
            None => None,
        };
        let operands: &[&str] = if parsed.operands.first().is_some_and(|op| *op == "--") {
            &parsed.operands[1..]
        } else {
            &parsed.operands
        };
        let Some(fmt) = operands.first() else {
            return Err(usage_error("printf: missing operand", USAGE));
        };
        let args: Vec<String> = operands[1..].iter().copied().map(String::from).collect();
        let printed = shell_kernel::printf::format(fmt, &args);
        for error in &printed.errors {
            let message = error.strip_prefix("printf: ").unwrap_or(error);
            session.report(StructuredDiagnostic::new("printf", message, None, None));
        }
        if let Some(var) = var {
            let text = String::from_utf8_lossy(&printed.bytes);
            if let Err(err) = session.vars.set_scalar(&var, text.into_owned()) {
                session.report(StructuredDiagnostic::new(
                    "printf",
                    err.to_string(),
                    None,
                    None,
                ));
            }
            return Ok(Value::Empty);
        }
        Ok(Value::from_bytes(printed.bytes))
    }
}
