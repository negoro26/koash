use std::collections::BTreeMap;

use shell_kernel::{Key, Session, VarValue, Variable};
use shell_surface::SurfaceMode;
use shell_syntax::ast::Name;
use shell_value::{StructuredDiagnostic, Value};

use super::fs_ops::fail;
use crate::args::Args;
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};
use crate::expand::{ExpandError, Expander};
use crate::pipeline::Ctx;

pub(super) struct Declare;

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
        Flag::short_switch('p', "display declarations"),
        Flag::short_switch('f', "display function definitions"),
        Flag::short_switch('F', "display function names only"),
    ],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: true,
};

impl Builtin for Declare {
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
        let flags = DeclFlags::from_args(&args);
        for operand in &args.operands {
            apply_operand(session, "declare", "E_DECLARE", operand, &flags, false);
        }
        Ok(Value::Empty)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArrayKind {
    Indexed,
    Assoc,
}

pub(crate) struct DeclFlags {
    pub array: Option<ArrayKind>,
    pub integer: bool,
    pub export: bool,
    pub readonly: bool,
}

impl DeclFlags {
    pub fn from_args(args: &Args) -> Self {
        Self {
            array: if args.has("A") {
                Some(ArrayKind::Assoc)
            } else if args.has("a") {
                Some(ArrayKind::Indexed)
            } else {
                None
            },
            integer: args.has("i"),
            export: args.has("x"),
            readonly: args.has("r"),
        }
    }
}

enum ValueSpec<'a> {
    Scalar(&'a str),
    Array(Vec<(Option<String>, String)>),
}

pub(crate) enum Action<'a> {
    Attrs,
    Element { subscript: &'a str, value: &'a str },
    Scalar(&'a str),
    Array(Vec<(Option<String>, String)>),
}

pub(crate) struct Operand<'a> {
    pub name: Name,
    pub append: bool,
    pub action: Action<'a>,
}

pub fn parse_operand(operand: &str) -> Option<Operand<'_>> {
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
        let ValueSpec::Scalar(value) = parse_value(rest) else {
            return None;
        };
        Action::Element { subscript, value }
    } else {
        match parse_value(rest) {
            ValueSpec::Scalar(value) => Action::Scalar(value),
            ValueSpec::Array(elements) => Action::Array(elements),
        }
    };
    Some(Operand {
        name,
        append,
        action,
    })
}

fn parse_value(value: &str) -> ValueSpec<'_> {
    if value.len() >= 2 && value.starts_with('(') && value.ends_with(')') {
        ValueSpec::Array(parse_elements(&value[1..value.len() - 1]))
    } else {
        ValueSpec::Scalar(value)
    }
}

fn parse_elements(inner: &str) -> Vec<(Option<String>, String)> {
    let mut out = Vec::new();
    let mut rest = inner;
    while !rest.trim().is_empty() {
        let trimmed = rest.trim_start();
        let (key, value_start) = if let Some(after_bracket) = trimmed.strip_prefix('[') {
            let Some((key_raw, used)) = scan_bracket(after_bracket) else {
                break;
            };
            let key = scan_token(key_raw).0;
            let after_bracket = &trimmed[1 + used..];
            let Some(after_eq) = after_bracket.trim_start().strip_prefix('=') else {
                break;
            };
            (Some(key), after_eq)
        } else {
            (None, trimmed)
        };
        let (value, used) = scan_token(value_start);
        out.push((key, value));
        rest = &value_start[used..];
    }
    out
}

// Scan one element token: quoted runs and bare characters until unquoted
// whitespace. Adjacent fragments concatenate, as in a shell word.
fn scan_token(text: &str) -> (String, usize) {
    let mut out = String::new();
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        if ch == ' ' || ch == '\t' || ch == '\n' {
            break;
        }
        let (piece, used) = match ch {
            '\'' => scan_single(rest),
            '"' => scan_double(rest),
            '\\' => {
                let after = &rest[1..];
                match after.chars().next() {
                    Some(next) => (next.to_string(), 1 + next.len_utf8()),
                    None => (String::new(), rest.len()),
                }
            }
            _ => (ch.to_string(), ch.len_utf8()),
        };
        out.push_str(&piece);
        rest = &rest[used..];
    }
    (out, text.len() - rest.len())
}

fn scan_single(text: &str) -> (String, usize) {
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

// Scan a `[...]` subscript body: text up to the first unquoted `]`, plus the
// bytes consumed including that bracket.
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
                    scan_single(rest)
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

pub fn apply_operand(
    session: &mut Session,
    cmd: &str,
    code: &'static str,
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
    let existing = session
        .vars
        .get(op.name.as_str())
        .map(|var| var.value.clone());
    let existing_kind = match existing.as_ref() {
        Some(VarValue::Assoc(_)) => Some(ArrayKind::Assoc),
        Some(VarValue::Indexed(_)) => Some(ArrayKind::Indexed),
        _ => None,
    };
    let target = flags.array.or(existing_kind).unwrap_or(ArrayKind::Indexed);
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
        Action::Array(elements) => apply_array(session, cmd, code, &op, elements, target),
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
    code: &'static str,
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
    let ctx = Ctx {
        mode: SurfaceMode::Plain,
        source: "",
    };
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
    code: &'static str,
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
    let Some(text) = eval_element(session, integer, text) else {
        return false;
    };
    match session.vars.set_element(&op.name, key, text, op.append) {
        Ok(()) => true,
        Err(err) => {
            fail(session, code, format!("{cmd}: {err}"));
            false
        }
    }
}

fn apply_array(
    session: &mut Session,
    cmd: &str,
    code: &'static str,
    op: &Operand,
    elements: &[(Option<String>, String)],
    target: ArrayKind,
) -> bool {
    let integer = session
        .vars
        .get(op.name.as_str())
        .is_some_and(|var| var.integer);
    let existing = session
        .vars
        .get(op.name.as_str())
        .map(|var| var.value.clone());
    match target {
        ArrayKind::Assoc => {
            let mut map = match (op.append, existing) {
                (true, Some(VarValue::Assoc(map))) => map,
                _ => BTreeMap::new(),
            };
            for (key, raw) in elements {
                let Some(key) = key else {
                    fail(
                        session,
                        code,
                        format!("{}: associative array elements need a key", op.name),
                    );
                    return false;
                };
                let Some(text) = eval_element(session, integer, raw) else {
                    return false;
                };
                map.insert(key.clone(), text);
            }
            finish(session, cmd, code, &op.name, VarValue::Assoc(map))
        }
        ArrayKind::Indexed => {
            let mut map = match (op.append, existing) {
                (true, Some(VarValue::Indexed(map))) => map,
                (true, Some(VarValue::Scalar(text))) => [(0u64, text)].into_iter().collect(),
                _ => BTreeMap::new(),
            };
            let mut next = map.keys().next_back().map_or(0, |key| key + 1);
            for (key, raw) in elements {
                let at = match key {
                    None => {
                        let at = next;
                        next += 1;
                        at
                    }
                    Some(key) => match arith(session, key) {
                        Ok(index) if index >= 0 => index as u64,
                        _ => {
                            fail(session, code, format!("{cmd}: {key}: bad array subscript"));
                            return false;
                        }
                    },
                };
                let Some(text) = eval_element(session, integer, raw) else {
                    return false;
                };
                map.insert(at, text);
            }
            finish(session, cmd, code, &op.name, VarValue::Indexed(map))
        }
    }
}

fn eval_element(session: &mut Session, integer: bool, raw: &str) -> Option<String> {
    if integer {
        match arith(session, raw) {
            Ok(value) => Some(value.to_string()),
            Err(err) => {
                session.report(err.diag);
                None
            }
        }
    } else {
        Some(raw.to_string())
    }
}

fn finish(
    session: &mut Session,
    cmd: &str,
    code: &'static str,
    name: &Name,
    value: VarValue,
) -> bool {
    match session.vars.assign(name, value) {
        Ok(()) => true,
        Err(err) => {
            fail(session, code, format!("{cmd}: {err}"));
            false
        }
    }
}

fn arith(session: &mut Session, text: &str) -> Result<i64, ExpandError> {
    let ctx = Ctx {
        mode: SurfaceMode::Plain,
        source: "",
    };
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
            let found =
                Name::parse(operand).is_some_and(|name| session.functions.contains_key(&name));
            if found {
                lines.push((*operand).to_string());
            } else {
                fail(session, "E_FUNC", format!("declare: {operand}: not found"));
            }
        }
    }
    join_lines(lines)
}

pub(crate) fn list_declarations(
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
                            fail(session, "E_DECL", format!("{cmd}: {operand}: not found"));
                        }
                    }
                }
                None => {
                    fail(
                        session,
                        "E_DECL",
                        format!("{cmd}: '{operand}': not a valid identifier"),
                    );
                }
            }
        }
    }
    join_lines(lines)
}

fn join_lines(lines: Vec<String>) -> Value {
    let mut out = lines.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    Value::from_bytes(out.into_bytes())
}

pub(crate) fn render_declaration(name: &str, var: &Variable) -> String {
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
