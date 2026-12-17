use std::collections::BTreeMap;

use shell_kernel::{CaseAttr, Key, Session, VarValue, Variable};
use shell_surface::SurfaceMode;
use shell_syntax::ast::Name;
use shell_value::{Code, Value};

use super::fs_ops::fail;
use crate::args::Args;
use crate::builtin::{Flag, Run, Signature, simple};
use crate::expand::{ExpandError, Expander};
use crate::pipeline::Ctx;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeclKind {
    Declare,
    Local,
    Readonly,
    Export,
}

static SIGNATURE: Signature = Signature {
    name: "declare",
    aliases: &["typeset"],
    description: "Declare variables and their attributes",
    flags: &[
        Flag::short_switch('a', "indexed array"),
        Flag::short_switch('A', "associative array"),
        Flag::short_switch('i', "integer arithmetic"),
        Flag::short_switch('x', "export"),
        Flag::short_switch('r', "read only"),
        Flag::short_switch('g', "global scope"),
        Flag::short_switch('u', "uppercase values on assignment"),
        Flag::short_switch('l', "lowercase values on assignment"),
        Flag::short_switch('p', "display declarations"),
        Flag::short_switch('f', "display function definitions"),
        Flag::short_switch('F', "display function names only"),
    ],
    strict_options: true,
    ..Signature::BASE
};

simple!(Declare, &SIGNATURE, run_declare);

fn run_declare(session: &mut Session, args: &[String]) -> Run {
    decl_run(DeclKind::Declare, &SIGNATURE, session, args)
}

pub(super) fn decl_run(
    kind: DeclKind,
    sig: &'static Signature,
    session: &mut Session,
    args: &[String],
) -> Run {
    let args = Args::parse(sig, args)?;
    match kind {
        DeclKind::Declare => {
            if args.has("f") || args.has("F") {
                return Ok(list_functions(session, &args));
            }
            if args.has("p") {
                return Ok(list_declarations(
                    session,
                    "declare",
                    &args.operands,
                    |_| true,
                ));
            }
            if args.operands.is_empty() {
                return Ok(list_variables(session));
            }
        }
        DeclKind::Readonly if args.has("p") => {
            return Ok(if args.operands.is_empty() {
                list_declarations(session, "readonly", &[], |var| var.readonly)
            } else {
                Value::Empty
            });
        }
        DeclKind::Readonly if args.operands.is_empty() => {
            return Ok(list_declarations(session, "readonly", &[], |var| {
                var.readonly
            }));
        }
        DeclKind::Export if args.has("p") || (args.operands.is_empty() && !args.has("n")) => {
            return Ok(if args.operands.is_empty() {
                list_declarations(session, "export", &[], |var| var.exported)
            } else {
                Value::Empty
            });
        }
        _ => {}
    }
    if kind == DeclKind::Export && args.has("n") {
        for operand in &args.operands {
            let Some(name) = Name::parse(operand) else {
                fail(
                    session,
                    Code::Export,
                    format!("export: '{operand}': not a valid identifier"),
                );
                continue;
            };
            session.vars.set_exported(&name, false);
        }
        return Ok(Value::Empty);
    }
    let flags = DeclFlags {
        array: array_kind(&args),
        integer: args.has("i"),
        export: args.has("x") || kind == DeclKind::Export,
        readonly: args.has("r") || kind == DeclKind::Readonly,
        case: case_attr(&args),
    };
    let cmd = match kind {
        DeclKind::Declare => "declare",
        DeclKind::Local => "local",
        DeclKind::Readonly => "readonly",
        DeclKind::Export => "export",
    };
    let scoped = kind == DeclKind::Local
        || (kind == DeclKind::Declare && session.call_depth() > 0 && !args.has("g"));
    for operand in &args.operands {
        apply_operand(session, cmd, error_code(kind), operand, &flags, scoped);
    }
    Ok(Value::Empty)
}

const fn error_code(kind: DeclKind) -> Code {
    match kind {
        DeclKind::Declare => Code::Declare,
        DeclKind::Local => Code::Local,
        DeclKind::Readonly => Code::Readonly,
        DeclKind::Export => Code::Export,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArrayKind {
    Indexed,
    Assoc,
}

struct DeclFlags {
    array: Option<ArrayKind>,
    integer: bool,
    export: bool,
    readonly: bool,
    case: CaseAttr,
}

fn array_kind(args: &Args) -> Option<ArrayKind> {
    if args.has("A") {
        Some(ArrayKind::Assoc)
    } else if args.has("a") {
        Some(ArrayKind::Indexed)
    } else {
        None
    }
}

fn case_attr(args: &Args) -> CaseAttr {
    if args.has("u") {
        CaseAttr::Upper
    } else if args.has("l") {
        CaseAttr::Lower
    } else {
        CaseAttr::Plain
    }
}

enum Action<'a> {
    Attrs,
    Element { subscript: &'a str, value: &'a str },
    Scalar(&'a str),
}

struct Operand<'a> {
    name: Name,
    append: bool,
    action: Action<'a>,
}

fn parse_operand(operand: &str) -> Option<Operand<'_>> {
    let bytes = operand.as_bytes();
    let mut end = 0;
    while end < bytes.len() && (bytes[end] == b'_' || bytes[end].is_ascii_alphanumeric()) {
        end += 1;
    }
    let name = Name::parse(&operand[..end])?;
    let mut rest = &operand[end..];
    let subscript = if let Some(after) = rest.strip_prefix('[') {
        let (inner, used) = scan_bracket(after)?;
        rest = &rest[used..];
        Some(inner)
    } else {
        None
    };
    let (append, rest) = if let Some(value) = rest.strip_prefix("+=") {
        (true, value)
    } else if let Some(value) = rest.strip_prefix('=') {
        (false, value)
    } else {
        (false, rest)
    };
    let action = if rest.is_empty() {
        if subscript.is_some() {
            return None;
        }
        Action::Attrs
    } else if let Some(subscript) = subscript {
        Action::Element {
            subscript,
            value: rest,
        }
    } else {
        Action::Scalar(rest)
    };
    Some(Operand {
        name,
        append,
        action,
    })
}

fn scan_bracket(text: &str) -> Option<(&str, usize)> {
    let mut len = 0;
    let mut rest = text;
    loop {
        let ch = rest.chars().next()?;
        let ch_len = ch.len_utf8();
        match ch {
            ']' => return Some((&text[..len], len + 1)),
            '\'' | '"' => {
                let (_, used) = if ch == '\'' {
                    scan_quoted(rest)
                } else {
                    scan_double(rest)
                };
                len += used;
                rest = &rest[used..];
            }
            '\\' => {
                let skip = ch_len
                    + rest[ch_len..]
                        .chars()
                        .next()
                        .map_or(0, |next| next.len_utf8());
                len += skip;
                rest = &rest[skip..];
            }
            _ => {
                len += ch_len;
                rest = &rest[ch_len..];
            }
        }
    }
}

fn scan_quoted(text: &str) -> (String, usize) {
    match text[1..].find('\'') {
        Some(at) => (text[1..1 + at].to_string(), at + 2),
        None => (text[1..].to_string(), text.len()),
    }
}

fn scan_double(text: &str) -> (String, usize) {
    let mut out = String::new();
    let mut rest = &text[1..];
    let mut used = 1;
    loop {
        let Some(ch) = rest.chars().next() else {
            return (out, used);
        };
        let ch_len = ch.len_utf8();
        if ch == '"' {
            return (out, used + 1);
        }
        if ch == '\\' {
            let after = &rest[ch_len..];
            let Some(next) = after.chars().next() else {
                out.push('\\');
                return (out, used + ch_len);
            };
            let next_len = next.len_utf8();
            if matches!(next, '$' | '`' | '"' | '\\') {
                out.push(next);
            } else {
                out.push('\\');
                out.push(next);
            }
            used += ch_len + next_len;
            rest = &rest[ch_len + next_len..];
            continue;
        }
        out.push(ch);
        used += ch_len;
        rest = &rest[ch_len..];
    }
}

fn apply_operand(
    session: &mut Session,
    cmd: &str,
    code: Code,
    operand: &str,
    flags: &DeclFlags,
    local: bool,
) -> bool {
    let Some(op) = parse_operand(operand) else {
        fail(
            session,
            code,
            format!("{cmd}: '{operand}': not a valid identifier"),
        );
        return false;
    };
    if local && let Err(err) = session.vars.declare_local(&op.name) {
        fail(session, code, format!("{cmd}: {err}"));
        return false;
    }
    if flags.case != CaseAttr::Plain {
        session.vars.set_case(&op.name, flags.case);
    }
    let existing = session
        .vars
        .get(op.name.as_str())
        .map(|var| var.value.clone());
    if !apply_kind(session, cmd, code, &op, existing.as_ref(), flags) {
        return false;
    }
    if flags.integer {
        session.vars.set_integer(&op.name, true);
    }
    let applied = match &op.action {
        Action::Attrs => {
            if session.vars.get(op.name.as_str()).is_none()
                && let Err(err) = session.vars.assign(&op.name, VarValue::Unset)
            {
                fail(session, code, format!("{cmd}: {err}"));
                return false;
            }
            true
        }
        Action::Element { subscript, value } => {
            apply_element(session, cmd, code, &op, subscript, value)
        }
        Action::Scalar(text) => apply_scalar(session, &op, text),
    };
    if !applied {
        return false;
    }
    if flags.export {
        session.vars.set_exported(&op.name, true);
    }
    if flags.readonly {
        session.vars.set_readonly(&op.name);
    }
    true
}

fn apply_kind(
    session: &mut Session,
    cmd: &str,
    code: Code,
    op: &Operand,
    existing: Option<&VarValue>,
    flags: &DeclFlags,
) -> bool {
    let Some(want) = flags.array else {
        return true;
    };
    let refusal = match (existing, want) {
        (Some(VarValue::Scalar(_)), ArrayKind::Assoc)
        | (Some(VarValue::Indexed(_)), ArrayKind::Assoc) => {
            let empty = matches!(existing, Some(VarValue::Indexed(map)) if map.is_empty());
            (!empty).then_some("cannot convert indexed to associative array")
        }
        (Some(VarValue::Assoc(map)), ArrayKind::Indexed) if !map.is_empty() => {
            Some("cannot convert associative to indexed array")
        }
        _ => None,
    };
    if let Some(message) = refusal {
        fail(session, code, format!("{cmd}: {}: {message}", op.name));
        return false;
    }
    let replacement = match (existing, want) {
        (Some(VarValue::Scalar(text)), ArrayKind::Indexed) => Some(VarValue::Indexed(
            [(0u64, text.clone())].into_iter().collect(),
        )),
        (Some(VarValue::Indexed(_)), ArrayKind::Assoc) => Some(VarValue::Assoc(BTreeMap::new())),
        (Some(VarValue::Assoc(_)), ArrayKind::Indexed) => Some(VarValue::Indexed(BTreeMap::new())),
        (None, _) => Some(match want {
            ArrayKind::Indexed => VarValue::Indexed(BTreeMap::new()),
            ArrayKind::Assoc => VarValue::Assoc(BTreeMap::new()),
        }),
        (Some(_), _) => None,
    };
    let Some(value) = replacement else {
        return true;
    };
    if let Err(err) = session.vars.assign(&op.name, value) {
        fail(session, code, format!("{cmd}: {err}"));
        return false;
    }
    true
}

fn apply_scalar(session: &mut Session, op: &Operand, text: &str) -> bool {
    let ctx = Ctx::new(SurfaceMode::Plain, "");
    let mut expander = Expander::new(session, &ctx);
    match expander.assign_scalar(&op.name, text.to_string(), op.append) {
        Ok(()) => true,
        Err(err) => {
            session.report(err.diag);
            false
        }
    }
}

fn apply_element(
    session: &mut Session,
    cmd: &str,
    code: Code,
    op: &Operand,
    subscript: &str,
    text: &str,
) -> bool {
    let assoc = matches!(
        session.vars.get(op.name.as_str()).map(|var| &var.value),
        Some(VarValue::Assoc(_))
    );
    let key = if assoc {
        Key::Text(subscript.to_string())
    } else {
        match arith(session, subscript) {
            Ok(index) if index >= 0 => Key::Index(index as u64),
            _ => {
                fail(
                    session,
                    code,
                    format!("{cmd}: {subscript}: bad array subscript"),
                );
                return false;
            }
        }
    };
    let integer = session
        .vars
        .get(op.name.as_str())
        .is_some_and(|var| var.integer);
    let text = if integer {
        match arith(session, text) {
            Ok(value) => value.to_string(),
            Err(err) => {
                session.report(err.diag);
                return false;
            }
        }
    } else {
        text.to_string()
    };
    match session.vars.set_element(&op.name, key, text, op.append) {
        Ok(()) => true,
        Err(err) => {
            fail(session, code, format!("{cmd}: {err}"));
            false
        }
    }
}

fn arith(session: &mut Session, text: &str) -> Result<i64, ExpandError> {
    let ctx = Ctx::new(SurfaceMode::Plain, "");
    let mut expander = Expander::new(session, &ctx);
    expander.arith_text(text)
}

fn list_functions(session: &mut Session, args: &Args) -> Value {
    let mut lines = Vec::new();
    if args.operands.is_empty() {
        for name in session.functions.keys() {
            lines.push(name.to_string());
        }
    } else {
        for operand in &args.operands {
            if session.functions.contains_key(*operand) {
                lines.push((*operand).to_string());
            } else {
                fail(
                    session,
                    Code::Func,
                    format!("declare: {operand}: not found"),
                );
            }
        }
    }
    join_lines(lines)
}

fn list_declarations(
    session: &mut Session,
    cmd: &str,
    operands: &[&str],
    keep: fn(&Variable) -> bool,
) -> Value {
    let mut lines = Vec::new();
    if operands.is_empty() {
        for (name, var) in session.vars.snapshot().vars {
            if keep(&var) {
                lines.push(render_declaration(&name, &var));
            }
        }
    } else {
        for operand in operands {
            match Name::parse(operand) {
                Some(name) => {
                    let found = session.vars.get(name.as_str()).cloned();
                    match found {
                        Some(var) => lines.push(render_declaration(name.as_str(), &var)),
                        None => {
                            fail(session, Code::Decl, format!("{cmd}: {operand}: not found"));
                        }
                    }
                }
                None => {
                    fail(
                        session,
                        Code::Decl,
                        format!("{cmd}: '{operand}': not a valid identifier"),
                    );
                }
            }
        }
    }
    join_lines(lines)
}

fn list_variables(session: &Session) -> Value {
    let mut lines = Vec::new();
    for (name, var) in session.vars.snapshot().vars {
        lines.push(render_bare(&name, &var));
    }
    join_lines(lines)
}

fn render_bare(name: &str, var: &Variable) -> String {
    match &var.value {
        VarValue::Unset => format!("{name}="),
        VarValue::Scalar(text) => format!("{name}={}", bare_value(text)),
        VarValue::Indexed(map) => {
            let items: Vec<String> = map
                .iter()
                .map(|(key, text)| format!("[{key}]={}", render_value(text)))
                .collect();
            format!("{name}=({})", items.join(" "))
        }
        VarValue::Assoc(map) => {
            let items: Vec<String> = map
                .iter()
                .map(|(key, text)| format!("[{key}]={} ", render_value(text)))
                .collect();
            format!("{name}=({})", items.concat())
        }
    }
}

fn bare_value(text: &str) -> String {
    let simple = !text.is_empty()
        && text.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(
                    ch,
                    '_' | '@' | '%' | '+' | '=' | ':' | ',' | '.' | '/' | '-' | '~' | '#'
                )
        });
    if simple {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

fn join_lines(lines: Vec<String>) -> Value {
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    Value::from_bytes(out.into_bytes())
}

fn render_declaration(name: &str, var: &Variable) -> String {
    let mut attrs = String::new();
    match &var.value {
        VarValue::Indexed(_) => attrs.push('a'),
        VarValue::Assoc(_) => attrs.push('A'),
        _ => {}
    }
    if var.integer {
        attrs.push('i');
    }
    if var.readonly {
        attrs.push('r');
    }
    if var.exported {
        attrs.push('x');
    }
    match var.case {
        CaseAttr::Upper => attrs.push('u'),
        CaseAttr::Lower => attrs.push('l'),
        CaseAttr::Plain => {}
    }
    let mut out = String::from("declare");
    if attrs.is_empty() {
        out.push_str(" -- ");
    } else {
        out.push_str(" -");
        out.push_str(&attrs);
        out.push(' ');
    }
    out.push_str(name);
    match &var.value {
        VarValue::Unset => {}
        VarValue::Scalar(text) => {
            out.push('=');
            out.push_str(&render_value(text));
        }
        VarValue::Indexed(map) => {
            let items: Vec<String> = map
                .iter()
                .map(|(key, text)| format!("[{key}]={}", render_value(text)))
                .collect();
            out.push_str(&format!("=({})", items.join(" ")));
        }
        VarValue::Assoc(map) => {
            let items: Vec<String> = map
                .iter()
                .map(|(key, text)| format!("[{key}]={} ", render_value(text)))
                .collect();
            out.push_str(&format!("=({})", items.concat()));
        }
    }
    out
}

fn render_value(text: &str) -> String {
    if text.chars().any(|ch| (ch as u32) < 0x20 || ch == '\u{7f}') {
        let mut out = String::from("$'");
        for ch in text.chars() {
            match ch {
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                '\r' => out.push_str("\\r"),
                '\\' => out.push_str("\\\\"),
                '\'' => out.push_str("\\'"),
                ch if (ch as u32) < 0x20 || ch == '\u{7f}' => {
                    out.push('\\');
                    out.push_str(&format!("{:03o}", ch as u32));
                }
                ch => out.push(ch),
            }
        }
        out.push('\'');
        out
    } else {
        let mut out = String::from('"');
        for ch in text.chars() {
            if matches!(ch, '\\' | '"' | '$' | '`') {
                out.push('\\');
            }
            out.push(ch);
        }
        out.push('"');
        out
    }
}
