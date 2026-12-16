use std::sync::Arc;

use shell_kernel::{Key, Session, VarError, VarValue};
use shell_syntax::ast::Name;

use crate::arith::parse_int;
use crate::builtin::{Placement, Signature, TxPolicy, alone};
use crate::sink::Sink;

static SIGNATURE: Signature = Signature::new(
    "unset",
    "Remove environment variables",
    &[],
    &[],
    Placement::SoleStage,
    TxPolicy::Track,
    false,
);

alone!(Unset, &SIGNATURE, unset_alone);

fn unset_alone(session: &mut Session, args: &[String], sink: &Sink) -> i32 {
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
