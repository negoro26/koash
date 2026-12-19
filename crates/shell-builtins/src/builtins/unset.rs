use std::sync::Arc;

use shell_core::value::Status;
use shell_core::{Key, Session, VarError, VarValue};
use shell_syntax::ast::Name;

use crate::alone;
use shell_core::exec::arith::parse_int;
use shell_core::exec::builtin::{Placement, Signature};
use shell_core::exec::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "unset",
    description: "Remove environment variables",
    placement: Placement::SoleStage,
    ..Signature::BASE
};

alone!(Unset, &SIGNATURE, unset_alone);

fn unset_alone(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    let functions = args.first().is_some_and(|a| a == "-f");
    let mut status = Status::OK;
    for arg in args.iter().filter(|a| !matches!(a.as_str(), "-f" | "-v")) {
        if let Err(message) = unset_one(session, arg, functions) {
            sink.stderr_line(&format!("koa: unset: {message}"));
            status = Status::FAILURE;
        }
    }
    status
}

fn unset_one(session: &mut Session, arg: &str, function: bool) -> Result<(), String> {
    if function {
        if session.functions.contains_key(arg) {
            Arc::make_mut(&mut session.functions).remove(arg);
        }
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
