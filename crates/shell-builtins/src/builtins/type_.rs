use std::path::PathBuf;

use shell_core::value::{
    Code, Record, RecordBatch, Rows, Schema, Status, StructuredDiagnostic, Value, record,
};
use shell_core::{Session, find_executable, find_executables};

use super::common::usage_error;
use super::lookup;
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature, TxPolicy};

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
    flags: &[
        Flag::short_switch('t', "print only the kind: alias, function, builtin or file"),
        Flag::short_switch('p', "print the path only when the name runs a file"),
        Flag::short_switch(
            'P',
            "print the path found by searching PATH, whatever else the name is",
        ),
        Flag::short_switch(
            'a',
            "list every match: alias, function, builtin and each file on PATH",
        ),
    ],
    columns: <TypeRow<'static> as Record>::COLUMNS,
    tx: TxPolicy::Skip,
    strict_options: true,
    ..Signature::BASE
};

builtin!(TypeCmd, &SIGNATURE, run);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Table,
    Kind,
    FilePath,
    ForcedPath,
}

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let parsed = Args::parse(&SIGNATURE, args)?;
    if parsed.operands.is_empty() {
        return Err(usage_error("type requires a command name", "type NAME..."));
    }
    let mode = if parsed.has("P") {
        Mode::ForcedPath
    } else if parsed.has("p") {
        Mode::FilePath
    } else if parsed.has("t") {
        Mode::Kind
    } else {
        Mode::Table
    };
    let all = parsed.has("a");
    let mut text = String::new();
    let mut rows = Rows::with_capacity(
        Schema::of(TypeRow::COLUMNS).with_text_form(type_lines),
        parsed.operands.len(),
    );
    let mut missing = Vec::new();
    for &name in &parsed.operands {
        let found: Vec<Resolved<'_>> = match (mode, all) {
            (Mode::ForcedPath, true) => find_executables(session, name)
                .into_iter()
                .map(Resolved::External)
                .collect(),
            (Mode::ForcedPath, false) => find_executable(session, name)
                .map(Resolved::External)
                .into_iter()
                .collect(),
            (_, true) => resolve_all(session, name),
            (_, false) => resolve(session, name).into_iter().collect(),
        };
        if found.is_empty() {
            missing.push(name);
        }
        for resolved in found {
            match (mode, resolved) {
                (Mode::Table, resolved) => {
                    let path_text;
                    let (kind, detail) = match resolved {
                        Resolved::Alias(val) => ("alias", val),
                        Resolved::Function(body) => ("function", body),
                        Resolved::Builtin => ("builtin", ""),
                        Resolved::External(path) => {
                            path_text = path.display().to_string();
                            ("external", path_text.as_str())
                        }
                    };
                    rows.push(&TypeRow { name, kind, detail });
                }
                (Mode::Kind, resolved) => {
                    let kind = match resolved {
                        Resolved::Alias(_) => "alias",
                        Resolved::Function(_) => "function",
                        Resolved::Builtin => "builtin",
                        Resolved::External(_) => "file",
                    };
                    text.push_str(kind);
                    text.push('\n');
                }
                (Mode::FilePath | Mode::ForcedPath, Resolved::External(path)) => {
                    text.push_str(&path.display().to_string());
                    text.push('\n');
                }
                (Mode::FilePath | Mode::ForcedPath, _) => {}
            }
        }
    }
    if mode == Mode::Table {
        for name in missing {
            session.report(StructuredDiagnostic::new(
                Code::NotFound,
                format!("type: {name}: not found"),
                None,
                None,
            ));
        }
        return Ok(Value::from_batch(rows.finish_or_empty()));
    }
    if !missing.is_empty() {
        session.report_status(Status::FAILURE);
    }
    Ok(Value::from_bytes(text.into_bytes()))
}

pub(super) enum Resolved<'a> {
    Alias(&'a str),
    Function(&'a str),
    Builtin,
    External(PathBuf),
}

pub(super) fn resolve<'a>(session: &'a Session, name: &str) -> Option<Resolved<'a>> {
    if let Some(val) = session.aliases.get(name) {
        Some(Resolved::Alias(val.as_str()))
    } else if let Some(function) = session.function(name) {
        Some(Resolved::Function(
            function.def.body.span.slice(&function.source),
        ))
    } else if lookup(name).is_some() || shell_core::exec::INTERPRETER_BUILTINS.contains(&name) {
        Some(Resolved::Builtin)
    } else {
        find_executable(session, name).map(Resolved::External)
    }
}

fn resolve_all<'a>(session: &'a Session, name: &str) -> Vec<Resolved<'a>> {
    let mut found = Vec::new();
    if let Some(val) = session.aliases.get(name) {
        found.push(Resolved::Alias(val.as_str()));
    }
    if let Some(function) = session.function(name) {
        found.push(Resolved::Function(
            function.def.body.span.slice(&function.source),
        ));
    }
    if lookup(name).is_some() || shell_core::exec::INTERPRETER_BUILTINS.contains(&name) {
        found.push(Resolved::Builtin);
    }
    found.extend(
        find_executables(session, name)
            .into_iter()
            .map(Resolved::External),
    );
    found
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
