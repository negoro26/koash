use std::borrow::Cow;

use shell_kernel::{Function, Session, find_executable};
use shell_value::{Code, Record, Rows, StructuredDiagnostic, Value, record};

use super::common::usage_error;
use super::lookup;
use crate::args::Args;
use crate::builtin::{Flag, Run, Signature, TxPolicy, builtin};

record! {
    struct TypeRow<'a> {
        name: &'a str,
        kind: &'a str,
        #[text] line: &'a str,
    }
}

static SIGNATURE: Signature = Signature {
    name: "type",
    description: "Describe how each command name would be interpreted (alias, function, builtin, external)",
    flags: &[Flag::short_switch(
        't',
        "print only the kind: alias, function, builtin or file",
    )],
    columns: <TypeRow<'static> as Record>::COLUMNS,
    tx: TxPolicy::Skip,
    strict_options: true,
    ..Signature::BASE
};

builtin!(TypeCmd, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let parsed = Args::parse(&SIGNATURE, args)?;
    if parsed.operands.is_empty() {
        return Err(usage_error("type requires a command name", "type NAME..."));
    }
    let kinds_only = parsed.has("t");
    let mut kinds = String::new();
    let mut rows = Rows::of::<TypeRow>(parsed.operands.len());
    let mut missing = false;
    for &name in &parsed.operands {
        let found: Option<(&str, Cow<str>)> = if let Some(val) = session.aliases.get(name) {
            Some(("alias", Cow::Owned(format!("{name} is aliased to `{val}'"))))
        } else if let Some(function) = session.function(name) {
            Some(("function", Cow::Owned(function_line(name, function))))
        } else if lookup(name).is_some() || crate::INTERPRETER_BUILTINS.contains(&name) {
            Some(("builtin", Cow::Owned(format!("{name} is a shell builtin"))))
        } else {
            find_executable(session, name).map(|path| {
                (
                    "external",
                    Cow::Owned(format!("{name} is {}", path.display())),
                )
            })
        };
        match found {
            Some((kind, _)) if kinds_only => {
                kinds.push_str(if kind == "external" { "file" } else { kind });
                kinds.push('\n');
            }
            Some((kind, line)) => rows.push(&TypeRow {
                name,
                kind,
                line: &line,
            }),
            None => {
                missing = true;
                if !kinds_only {
                    session.report(StructuredDiagnostic::new(
                        Code::NotFound,
                        format!("type: {name}: not found"),
                        None,
                        None,
                    ));
                }
            }
        }
    }
    if kinds_only {
        if missing {
            session.report(StructuredDiagnostic::new(
                Code::ReadEof,
                "type: command not found".to_string(),
                None,
                None,
            ));
        }
        return Ok(Value::from_bytes(kinds.into_bytes()));
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}

fn function_line(name: &str, function: &Function) -> String {
    let body = function.def.body.span.slice(&function.source);
    let body = body.trim();
    let body = body
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .unwrap_or(body);
    let statements: Vec<&str> = body
        .split(';')
        .map(str::trim)
        .filter(|stmt| !stmt.is_empty())
        .collect();
    let mut out = format!("{name} is a function\n{name} () \n{{ \n");
    for (i, stmt) in statements.iter().enumerate() {
        out.push_str("    ");
        out.push_str(stmt);
        if i + 1 < statements.len() {
            out.push(';');
        }
        out.push('\n');
    }
    out.push('}');
    out
}
