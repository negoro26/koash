use std::collections::BTreeMap;

use shell_kernel::{CaseAttr, Key, Session, VarValue, Variable};
use shell_surface::SurfaceMode;
use shell_syntax::ast::Name;
use shell_value::{Code, Value};

use super::fs_ops::fail;
use crate::args::Args;
use crate::builtin::{Builtin, Flag, Run, Signature};
use crate::expand::{ExpandError, Expander};
use crate::pipeline::Ctx;
use crate::quote::{Quote, assignment_rhs};

enum Listing {
    Nothing,
    Declare,
    Only(fn(&Variable) -> bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Implied {
    Nothing,
    Export,
    Readonly,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Locality {
    Always,
    InFunction,
    Never,
}

struct Spec {
    sig: &'static Signature,
    code: Code,
    listing: Listing,
    implied: Implied,
    locality: Locality,
}

pub(super) struct Decl {
    spec: &'static Spec,
}

impl Builtin for Decl {
    fn signature(&self) -> &'static Signature {
        self.spec.sig
    }

    fn run(&self, session: &mut Session, args: &[String], _input: Value) -> Run {
        run_decl(self.spec, session, args)
    }
}

static DECLARE_SIG: Signature = Signature {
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

static LOCAL_SIG: Signature = Signature {
    name: "local",
    description: "Declare variables local to a function",
    flags: &[
        Flag::short_switch('a', "indexed array"),
        Flag::short_switch('A', "associative array"),
        Flag::short_switch('i', "integer arithmetic"),
        Flag::short_switch('x', "export"),
        Flag::short_switch('r', "read only"),
    ],
    strict_options: true,
    ..Signature::BASE
};

static READONLY_SIG: Signature = Signature {
    name: "readonly",
    description: "Mark variables read only",
    flags: &[
        Flag::short_switch('p', "display declarations"),
        Flag::short_switch('a', "indexed array"),
        Flag::short_switch('A', "associative array"),
        Flag::short_switch('i', "integer arithmetic"),
    ],
    strict_options: true,
    ..Signature::BASE
};

static EXPORT_SIG: Signature = Signature {
    name: "export",
    description: "Export environment variables",
    flags: &[
        Flag::short_switch('n', "remove the export attribute"),
        Flag::short_switch('p', "display declarations"),
    ],
    strict_options: true,
    ..Signature::BASE
};

static DECLARE_SPEC: Spec = Spec {
    sig: &DECLARE_SIG,
    code: Code::Declare,
    listing: Listing::Declare,
    implied: Implied::Nothing,
    locality: Locality::InFunction,
};

static LOCAL_SPEC: Spec = Spec {
    sig: &LOCAL_SIG,
    code: Code::Local,
    listing: Listing::Nothing,
    implied: Implied::Nothing,
    locality: Locality::Always,
};

static READONLY_SPEC: Spec = Spec {
    sig: &READONLY_SIG,
    code: Code::Readonly,
    listing: Listing::Only(|var| var.readonly),
    implied: Implied::Readonly,
    locality: Locality::Never,
};

static EXPORT_SPEC: Spec = Spec {
    sig: &EXPORT_SIG,
    code: Code::Export,
    listing: Listing::Only(|var| var.exported),
    implied: Implied::Export,
    locality: Locality::Never,
};

pub(super) static DECLARE: Decl = Decl {
    spec: &DECLARE_SPEC,
};
pub(super) static LOCAL: Decl = Decl { spec: &LOCAL_SPEC };
pub(super) static READONLY: Decl = Decl {
    spec: &READONLY_SPEC,
};
pub(super) static EXPORT: Decl = Decl { spec: &EXPORT_SPEC };

enum Request<'a> {
    Functions(&'a [&'a str]),
    Declarations {
        keep: fn(&Variable) -> bool,
        names: &'a [&'a str],
    },
    Variables,
    Nothing,
    Unexport(&'a [&'a str]),
    Define {
        attrs: Attributes,
        local: bool,
        names: &'a [&'a str],
    },
}

fn request<'a>(spec: &Spec, args: &'a Args, in_function: bool) -> Request<'a> {
    let names = &args.operands[..];
    match spec.listing {
        Listing::Declare => {
            if args.has("f") || args.has("F") {
                return Request::Functions(names);
            }
            if args.has("p") {
                return Request::Declarations {
                    keep: |_| true,
                    names,
                };
            }
            if names.is_empty() {
                return Request::Variables;
            }
        }
        Listing::Only(keep) if args.has("p") || (names.is_empty() && !args.has("n")) => {
            return if names.is_empty() {
                Request::Declarations { keep, names }
            } else {
                Request::Nothing
            };
        }
        Listing::Only(_) | Listing::Nothing => {}
    }
    if args.has("n") {
        return Request::Unexport(names);
    }
    let local = match spec.locality {
        Locality::Always => true,
        Locality::InFunction => in_function && !args.has("g"),
        Locality::Never => false,
    };
    Request::Define {
        attrs: Attributes {
            array: array_kind(args),
            integer: args.has("i"),
            export: args.has("x") || spec.implied == Implied::Export,
            readonly: args.has("r") || spec.implied == Implied::Readonly,
            case: case_attr(args),
        },
        local,
        names,
    }
}

fn run_decl(spec: &Spec, session: &mut Session, args: &[String]) -> Run {
    let args = Args::parse(spec.sig, args)?;
    match request(spec, &args, session.call_depth() > 0) {
        Request::Functions(names) => Ok(list_functions(session, names)),
        Request::Declarations { keep, names } => {
            Ok(list_declarations(session, spec.sig.name, names, keep))
        }
        Request::Variables => Ok(list_variables(session)),
        Request::Nothing => Ok(Value::Empty),
        Request::Unexport(names) => {
            for operand in names {
                let Some(name) = Name::parse(operand) else {
                    fail(
                        session,
                        spec.code,
                        format!("{}: '{operand}': not a valid identifier", spec.sig.name),
                    );
                    continue;
                };
                session.vars.set_exported(&name, false);
            }
            Ok(Value::Empty)
        }
        Request::Define {
            attrs,
            local,
            names,
        } => {
            for operand in names {
                apply_operand(session, spec, operand, &attrs, local);
            }
            Ok(Value::Empty)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArrayKind {
    Indexed,
    Assoc,
}

struct Attributes {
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
    Bare,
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
        Action::Bare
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
    spec: &Spec,
    operand: &str,
    attrs: &Attributes,
    local: bool,
) -> bool {
    let Some(op) = parse_operand(operand) else {
        refuse(
            session,
            spec,
            format!("'{operand}': not a valid identifier"),
        );
        return false;
    };
    if local && let Err(err) = session.vars.declare_local(&op.name) {
        refuse(session, spec, err);
        return false;
    }
    if attrs.case != CaseAttr::Plain {
        session.vars.set_case(&op.name, attrs.case);
    }
    let existing = session
        .vars
        .get(op.name.as_str())
        .map(|var| var.value.clone());
    if !apply_kind(session, spec, &op, existing.as_ref(), attrs) {
        return false;
    }
    if attrs.integer {
        session.vars.set_integer(&op.name, true);
    }
    let applied = match &op.action {
        Action::Bare => {
            if session.vars.get(op.name.as_str()).is_none()
                && let Err(err) = session.vars.assign(&op.name, VarValue::Unset)
            {
                refuse(session, spec, err);
                return false;
            }
            true
        }
        Action::Element { subscript, value } => apply_element(session, spec, &op, subscript, value),
        Action::Scalar(text) => apply_scalar(session, &op, text),
    };
    if !applied {
        return false;
    }
    if attrs.export {
        session.vars.set_exported(&op.name, true);
    }
    if attrs.readonly {
        session.vars.set_readonly(&op.name);
    }
    true
}

fn apply_kind(
    session: &mut Session,
    spec: &Spec,
    op: &Operand,
    existing: Option<&VarValue>,
    attrs: &Attributes,
) -> bool {
    let Some(want) = attrs.array else {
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
        refuse(session, spec, format!("{}: {message}", op.name));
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
        refuse(session, spec, err);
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
    spec: &Spec,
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
                refuse(session, spec, format!("{subscript}: bad array subscript"));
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
            refuse(session, spec, err);
            false
        }
    }
}

fn arith(session: &mut Session, text: &str) -> Result<i64, ExpandError> {
    let ctx = Ctx::new(SurfaceMode::Plain, "");
    let mut expander = Expander::new(session, &ctx);
    expander.arith_text(text)
}

fn list_functions(session: &mut Session, names: &[&str]) -> Value {
    let mut lines = Vec::new();
    if names.is_empty() {
        for name in session.functions.keys() {
            lines.push(name.to_string());
        }
    } else {
        for name in names {
            if session.functions.contains_key(*name) {
                lines.push((*name).to_string());
            } else {
                fail(session, Code::Func, format!("declare: {name}: not found"));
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

pub(super) fn list_variables(session: &Session) -> Value {
    let lines = session
        .vars
        .snapshot()
        .vars
        .into_iter()
        .filter_map(|(name, var)| {
            assignment_rhs(&var.value, Quote::Bare).map(|rhs| format!("{name}={rhs}"))
        })
        .collect();
    join_lines(lines)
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
    let mut out = if attrs.is_empty() {
        String::from("declare -- ")
    } else {
        format!("declare -{attrs} ")
    };
    out.push_str(name);
    if let Some(rhs) = assignment_rhs(&var.value, Quote::Double) {
        out.push('=');
        out.push_str(&rhs);
    }
    out
}

fn refuse(session: &mut Session, spec: &Spec, message: impl std::fmt::Display) {
    fail(session, spec.code, format!("{}: {message}", spec.sig.name));
}
