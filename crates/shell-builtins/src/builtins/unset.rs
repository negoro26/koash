use std::sync::Arc;

use shell_kernel::{Key, Session, VarError, VarValue};
use shell_syntax::ast::Name;
use shell_value::{StructuredDiagnostic, Value};

use super::common::sole_stage_only;
use crate::arith::parse_int;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};
use crate::sink::Sink;

pub(super) struct Unset;

static SIGNATURE: Signature = Signature {
    name: "unset",
    aliases: &[],
    description: "Remove environment variables",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::SoleStage,
    tx: TxPolicy::Track,
    strict_options: false,
};

impl Builtin for Unset {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        _session: &mut Session,
        _args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        Err(sole_stage_only(&SIGNATURE))
    }

    fn run_alone(&self, session: &mut Session, args: &[String], sink: &Sink) -> i32 {
        let functions = args.first().is_some_and(|a| a == "-f");
        let mut status = 0;
        for arg in args.iter().filter(|a| !matches!(a.as_str(), "-f" | "-v")) {
            if let Err(message) = unset_one(session, arg, functions) {
                sink.stderr_line(&format!("koa: unset: {message}"));
                status = 1;
            }
        }
        status
    }
}

fn unset_one(session: &mut Session, arg: &str, function: bool) -> Result<(), String> {
    if function {
        let name = Name::parse(arg).ok_or_else(|| format!("`{arg}': not a valid identifier"))?;
        Arc::make_mut(&mut session.functions).remove(&name);
        return Ok(());
    }
    let (base, index) = match arg.strip_suffix(']').and_then(|a| a.split_once('[')) {
        Some((base, index)) => (base, Some(index)),
        None => (arg, None),
    };
    let name = Name::parse(base).ok_or_else(|| format!("`{arg}': not a valid identifier"))?;
    let result = match index {
        None => session.vars.unset(&name),
        Some(index) => {
            let assoc = matches!(
                session.vars.get(base).map(|v| &v.value),
                Some(VarValue::Assoc(_))
            );
            let key = if assoc {
                Key::Text(index.to_string())
            } else {
                let n = parse_int(index).ok_or_else(|| format!("{arg}: bad array subscript"))?;
                let at = session
                    .vars
                    .resolve_index(base, n)
                    .ok_or_else(|| format!("{arg}: bad array subscript"))?;
                Key::Index(at)
            };
            session.vars.unset_element(&name, &key)
        }
    };
    result.map_err(|e| match e {
        VarError::Readonly(name) => format!("{name}: cannot unset: readonly variable"),
        other => other.to_string(),
    })
}
