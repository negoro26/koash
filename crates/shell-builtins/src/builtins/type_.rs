use std::borrow::Cow;

use shell_kernel::{Session, find_executable};
use shell_value::{
    Code, Record, RecordBatch, Rows, Schema, Status, StructuredDiagnostic, Value, record,
};

use super::common::usage_error;
use super::lookup;
use crate::args::Args;
use crate::builtin::{Flag, Run, Signature, TxPolicy, builtin};

record! {
    struct TypeRow<'a> {
        name: &'a str,
        kind: &'a str,
        detail: &'a str,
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
    let mut rows = Rows::with_capacity(
        Schema::of(TypeRow::COLUMNS).with_text_form(type_lines),
        parsed.operands.len(),
    );
    let mut missing = false;
    for &name in &parsed.operands {
        let found: Option<(&str, Cow<str>)> = if let Some(val) = session.aliases.get(name) {
            Some(("alias", Cow::Borrowed(val.as_str())))
        } else if let Some(function) = session.function(name) {
            Some((
                "function",
                Cow::Borrowed(function.def.body.span.slice(&function.source)),
            ))
        } else if lookup(name).is_some() || crate::INTERPRETER_BUILTINS.contains(&name) {
            Some(("builtin", Cow::Borrowed("")))
        } else {
            find_executable(session, name)
                .map(|path| ("external", Cow::Owned(path.display().to_string())))
        };
        match found {
            Some((kind, _)) if kinds_only => {
                kinds.push_str(if kind == "external" { "file" } else { kind });
                kinds.push('\n');
            }
            Some((kind, detail)) => rows.push(&TypeRow {
                name,
                kind,
                detail: &detail,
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
            session.report_status(Status::FAILURE);
        }
        return Ok(Value::from_bytes(kinds.into_bytes()));
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}

fn type_lines(batch: &RecordBatch, out: &mut Vec<u8>) {
    for row in batch.rows() {
        let name = row.get(0).as_str().unwrap_or_default();
        let kind = row.get(1).as_str().unwrap_or_default();
        let detail = row.get(2).as_str().unwrap_or_default();
        let line = match kind {
            "builtin" => format!("{name} is a shell builtin"),
            "external" => format!("{name} is {detail}"),
            "alias" => format!("{name} is aliased to `{detail}'"),
            "function" => function_text(name, detail),
            _ => String::new(),
        };
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
    }
}

fn function_text(name: &str, body: &str) -> String {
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
