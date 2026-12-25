use std::sync::Arc;

use shell_core::value::Status;
use shell_core::{Key, Session, VarError, VarValue};
use shell_syntax::ast::Name;

use super::let_::evaluate;
use crate::alone;
use shell_core::exec::builtin::{Placement, Registry, Signature};
use shell_core::exec::expand::Expander;
use shell_core::exec::pipeline::Ctx;
use shell_core::exec::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "unset",
    description: "Remove environment variables",
    placement: Placement::SoleStage,
    ..Signature::BASE
};

alone!(Unset, &SIGNATURE, unset_alone, registry);

fn unset_alone(
    session: &mut Session,
    args: &[String],
    sink: &Sink,
    registry: &'static dyn Registry,
) -> Status {
    let mut only = None;
    let mut rest = args;
    while let [flag, after @ ..] = rest {
        match flag.as_str() {
            "-f" => only = Some(Kind::Function),
            "-v" => only = Some(Kind::Variable),
            "-n" => only = Some(Kind::Reference),
            "--" => {
                rest = after;
                break;
            }
            _ => break,
        }
        rest = after;
    }
    let ctx = Ctx::new(sink.terminal(), registry, "");
    let mut status = Status::OK;
    for arg in rest {
        if let Err(message) = unset_one(session, &ctx, arg, only) {
            sink.stderr_line(&format!("koa: unset: {message}"));
            status = Status::FAILURE;
        }
    }
    status
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Function,
    Variable,
    Reference,
}

fn unset_one(
    session: &mut Session,
    ctx: &Ctx<'_>,
    arg: &str,
    only: Option<Kind>,
) -> Result<(), String> {
    let is_function = session.functions.contains_key(arg);
    if only == Some(Kind::Function)
        || only.is_none() && is_function && session.vars.get(arg).is_none()
    {
        if session
            .function(arg)
            .is_some_and(|function| function.readonly)
        {
            return Err(format!("{arg}: cannot unset: readonly function"));
        }
        if is_function {
            Arc::make_mut(&mut session.functions).remove(arg);
        }
        return Ok(());
    }
    let (base, index) = match arg.strip_suffix(']').and_then(|a| a.split_once('[')) {
        Some((base, index)) => (base, Some(index)),
        None => (arg, None),
    };
    let name = Name::parse(base).ok_or_else(|| format!("`{arg}': not a valid identifier"))?;
    if only == Some(Kind::Reference) && session.vars.reference(base).is_some() {
        session.vars.drop_reference(&name, false);
        return Ok(());
    }
    let result = match index {
        None => session.vars.unset(&name),
        Some(index) => match session.vars.get(base).map(|v| &v.value) {
            Some(VarValue::Assoc(_)) => session
                .vars
                .unset_element(&name, &Key::Text(index.to_string())),
            Some(VarValue::Indexed(_)) if matches!(index, "@" | "*") => session
                .vars
                .assign(&name, VarValue::Indexed(Default::default())),
            _ => {
                let bad = || format!("{arg}: bad array subscript");
                let n = evaluate(&mut Expander::new(session, ctx), index).map_err(|_| bad())?;
                let at = session.vars.resolve_index(base, n).ok_or_else(bad)?;
                session.vars.unset_element(&name, &Key::Index(at))
            }
        },
    };
    result.map_err(|e| match e {
        VarError::Readonly(name) => format!("{name}: cannot unset: readonly variable"),
        other => other.to_string(),
    })
}
