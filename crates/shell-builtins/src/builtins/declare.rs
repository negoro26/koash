use std::collections::BTreeMap;

use shell_core::exec::sink::Terminal;
use shell_core::value::{Code, Status, StructuredDiagnostic, Value};
use shell_core::{CaseAttr, Function, Session, VarValue, Variable, Vars};
use shell_syntax::ast::{Assignment, Command, CompoundKind, ListOp, Name};

use super::fs_ops::fail;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Builtin, Flag, Run, Signature};
use shell_core::exec::expand::Expander;
use shell_core::exec::pipeline::Ctx;
use shell_core::exec::quote::{Quote, assignment_rhs, quote};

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
        Flag::short_switch('n', "make the name a reference to another variable"),
        Flag::short_switch('p', "display declarations"),
        Flag::short_switch('f', "display function definitions"),
        Flag::short_switch('F', "display function names only"),
    ],
    strict_options: true,
    options_first: true,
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
        Flag::short_switch('n', "make the name a reference to another variable"),
    ],
    strict_options: true,
    options_first: true,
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
        Flag::short_switch('f', "mark functions read only"),
    ],
    strict_options: true,
    options_first: true,
    ..Signature::BASE
};

static EXPORT_SIG: Signature = Signature {
    name: "export",
    description: "Export environment variables",
    flags: &[
        Flag::short_switch('n', "remove the export attribute"),
        Flag::short_switch('a', "indexed array"),
        Flag::short_switch('A', "associative array"),
        Flag::short_switch('f', "export functions"),
        Flag::short_switch('p', "display declarations"),
    ],
    strict_options: true,
    options_first: true,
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

enum FunctionList {
    Names,
    Attributes,
    Definitions,
}

enum Request<'a> {
    Functions {
        list: FunctionList,
        keep: fn(&Function) -> bool,
        names: &'a [&'a str],
    },
    ExportFunctions {
        names: &'a [&'a str],
        on: bool,
    },
    SealFunctions(&'a [&'a str]),
    Declarations {
        keep: fn(&Variable) -> bool,
        names: &'a [&'a str],
    },
    Variables,
    Unexport(&'a [&'a str]),
    Define {
        attrs: Attributes,
        local: bool,
        names: &'a [&'a str],
    },
}

fn request<'a>(spec: &Spec, args: &'a Args, in_function: bool) -> Request<'a> {
    let names = &args.operands[..];
    if spec.implied == Implied::Export && args.has("f") {
        return if names.is_empty() {
            Request::Functions {
                list: FunctionList::Definitions,
                keep: |function| function.exported,
                names,
            }
        } else {
            Request::ExportFunctions {
                names,
                on: !args.has("n"),
            }
        };
    }
    if spec.implied == Implied::Readonly && args.has("f") {
        return if names.is_empty() {
            Request::Functions {
                list: FunctionList::Definitions,
                keep: |function| function.readonly,
                names,
            }
        } else {
            Request::SealFunctions(names)
        };
    }
    let keep: fn(&Function) -> bool = match (args.has("x"), args.has("r")) {
        (false, false) => |_| true,
        (true, false) => |function| function.exported,
        (false, true) => |function| function.readonly,
        (true, true) => |function| function.exported && function.readonly,
    };
    match spec.listing {
        Listing::Declare => {
            if args.has("F") {
                return Request::Functions {
                    list: if names.is_empty() || args.has("p") {
                        FunctionList::Attributes
                    } else {
                        FunctionList::Names
                    },
                    keep,
                    names,
                };
            }
            if args.has("f") && args.has("x") && !names.is_empty() {
                return Request::ExportFunctions { names, on: true };
            }
            if args.has("f") && args.has("r") && !names.is_empty() {
                return Request::SealFunctions(names);
            }
            if args.has("f") {
                return Request::Functions {
                    list: FunctionList::Definitions,
                    keep,
                    names,
                };
            }
            if args.has("p") {
                return Request::Declarations {
                    keep: |_| true,
                    names,
                };
            }
            if names.is_empty() && args.has("n") {
                return Request::Declarations {
                    keep: |var| var.refers.is_some(),
                    names,
                };
            }
            if names.is_empty() {
                return Request::Variables;
            }
        }
        Listing::Only(keep) if names.is_empty() && (args.has("p") || !args.has("n")) => {
            return Request::Declarations { keep, names };
        }
        Listing::Only(_) | Listing::Nothing => {}
    }
    if args.has("n") && spec.implied == Implied::Export {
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
            reference: args.has("n"),
        },
        local,
        names,
    }
}

fn run_decl(spec: &Spec, session: &mut Session, args: &[String]) -> Run {
    if let [flag, names @ ..] = args
        && flag == "+n"
    {
        for name in names.iter().filter_map(|name| Name::parse(name)) {
            session.vars.drop_reference(&name, true);
        }
        return Ok(Value::Empty);
    }
    let args = Args::parse(spec.sig, args)?;
    if spec.locality == Locality::Always && !session.vars.in_function() {
        refuse(session, spec, "can only be used in a function");
        return Ok(Value::Empty);
    }
    match request(spec, &args, session.vars.in_function()) {
        Request::Functions { list, keep, names } => Ok(list_functions(session, &list, keep, names)),
        Request::SealFunctions(names) => {
            for name in names {
                if !session.seal_function(name) {
                    refuse(session, spec, format!("{name}: not a function"));
                }
            }
            Ok(Value::Empty)
        }
        Request::ExportFunctions { names, on } => {
            for name in names {
                if !session.export_function(name, on) {
                    refuse(session, spec, format!("{name}: not a function"));
                }
            }
            Ok(Value::Empty)
        }
        Request::Declarations { keep, names } => {
            Ok(list_declarations(session, spec.sig.name, names, keep))
        }
        Request::Variables => Ok(list_variables(session)),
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
    reference: bool,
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
    Element(&'a str),
    Scalar(&'a str),
}

struct Operand<'a> {
    name: Name,
    append: bool,
    action: Action<'a>,
    subscripted: bool,
    value: &'a str,
}

fn parse_operand(operand: &str) -> Option<Operand<'_>> {
    let bytes = operand.as_bytes();
    let mut end = 0;
    while end < bytes.len() && (bytes[end] == b'_' || bytes[end].is_ascii_alphanumeric()) {
        end += 1;
    }
    let name = Name::parse(&operand[..end])?;
    let mut rest = &operand[end..];
    let subscript = match rest.strip_prefix('[') {
        Some(_) => {
            let (subscript, after) = rest.split_at(subscript_len(rest.as_bytes())?);
            rest = after;
            Some(subscript)
        }
        None => None,
    };
    let assigns = !rest.is_empty();
    let (append, rest) = if let Some(value) = rest.strip_prefix("+=") {
        (true, value)
    } else if let Some(value) = rest.strip_prefix('=') {
        (false, value)
    } else if rest.is_empty() {
        (false, rest)
    } else {
        return None;
    };
    let action = match subscript {
        _ if !assigns => Action::Bare,
        Some(subscript) => Action::Element(subscript),
        None => Action::Scalar(rest),
    };
    Some(Operand {
        name,
        append,
        action,
        subscripted: subscript.is_some(),
        value: rest,
    })
}

fn subscript_len(text: &[u8]) -> Option<usize> {
    let mut quote = None;
    let mut open = 0;
    let mut at = 0;
    while let Some(&byte) = text.get(at) {
        match (byte, quote) {
            (b'\\', None | Some(b'"')) => at += 1,
            (_, Some(end)) if byte == end => quote = None,
            (_, Some(_)) => {}
            (b'\'' | b'"', None) => quote = Some(byte),
            (b'[', None) => open += 1,
            (b']', None) => {
                open -= 1;
                if open == 0 {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

fn apply_operand(
    session: &mut Session,
    spec: &Spec,
    operand: &str,
    attrs: &Attributes,
    local: bool,
) -> bool {
    let elements = spec.locality != Locality::Never;
    let parsed = parse_operand(operand).filter(|op| elements || !op.subscripted);
    let Some(op) = parsed else {
        refuse(
            session,
            spec,
            format!("'{operand}': not a valid identifier"),
        );
        return false;
    };
    if local
        && attrs.reference
        && let Action::Scalar(text) = op.action
        && text.split('[').next() == Some(op.name.as_str())
    {
        let warning = format!(
            "{}: warning: {}: circular name reference",
            spec.sig.name, op.name
        );
        return !fail(session, Code::ReferenceWarning, warning);
    }
    if local && let Err(err) = session.vars.declare_local(&op.name) {
        refuse(session, spec, err);
        return false;
    }
    if attrs.reference {
        let target = match op.action {
            Action::Scalar(text) => text.to_string(),
            Action::Element(_) => operand.to_string(),
            Action::Bare => {
                let current = session.vars.declared(op.name.as_str(), &session.options);
                let current = current.as_deref();
                let named = current.and_then(|var| var.refers.as_deref().or(var.value.first()));
                named.unwrap_or_default().to_string()
            }
        };
        if let Err(err) = session.vars.refer(&op.name, &target) {
            refuse(session, spec, err);
            return false;
        }
        return true;
    }
    let existing = session
        .vars
        .get(op.name.as_str())
        .map(|var| var.value.clone())
        .filter(|value| !(local && attrs.array.is_some() && matches!(value, VarValue::Scalar(_))));
    if !apply_kind(session, spec, &op, existing.as_ref(), attrs) {
        return false;
    }
    if attrs.case != CaseAttr::Plain {
        session.vars.set_case(&op.name, attrs.case);
    }
    if attrs.integer {
        session.vars.set_integer(&op.name, true);
    }
    let applied = match &op.action {
        Action::Bare => {
            if !session.vars.is_declared(op.name.as_str())
                && let Err(err) = session.vars.assign(&op.name, VarValue::Unset)
            {
                refuse(session, spec, err);
                return false;
            }
            let var = session.vars.get(op.name.as_str());
            let valued = var.is_some_and(|var| var.value.is_set());
            if session.options.allexport && !local && !valued {
                session.vars.set_exported(&op.name, true);
            }
            true
        }
        Action::Element(subscript) => {
            let value = quote(op.value, Quote::Single);
            assign_source(session, spec, operand, &op, subscript, &value)
        }
        Action::Scalar(text)
            if text.starts_with('(') && text.ends_with(')') && is_array(session, &op.name) =>
        {
            assign_source(session, spec, operand, &op, "", text)
        }
        Action::Scalar(text) => apply_scalar(session, &op, text),
    };
    if !applied {
        return false;
    }
    if attrs.export {
        session.vars.export(&op.name, &session.options);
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
    let implied = op.subscripted && !matches!(existing, Some(VarValue::Assoc(_)));
    let Some(want) = attrs.array.or(implied.then_some(ArrayKind::Indexed)) else {
        return true;
    };
    if session.vars.is_readonly(&op.name) {
        refuse(session, spec, format!("{}: readonly variable", op.name));
        return false;
    }
    let refusal = match (existing, want) {
        (Some(VarValue::Indexed(_)), ArrayKind::Assoc) => {
            Some("cannot convert indexed to associative array")
        }
        (Some(VarValue::Assoc(_)), ArrayKind::Indexed) => {
            Some("cannot convert associative to indexed array")
        }
        _ => None,
    };
    if let Some(message) = refusal {
        refuse(session, spec, format!("{}: {message}", op.name));
        return false;
    }
    let existing = existing.filter(|value| !matches!(value, VarValue::Unset));
    let replacement = match (existing, want) {
        (Some(VarValue::Scalar(text)), ArrayKind::Indexed) => Some(VarValue::Indexed(
            [(0u64, text.clone())].into_iter().collect(),
        )),
        (Some(VarValue::Scalar(text)), ArrayKind::Assoc) => Some(VarValue::Assoc(BTreeMap::from(
            [("0".to_string(), text.clone())],
        ))),
        (None, _) => Some(match want {
            ArrayKind::Indexed => VarValue::Indexed(BTreeMap::new()),
            ArrayKind::Assoc => VarValue::Assoc(BTreeMap::new()),
        }),
        (Some(_), _) => None,
    };
    let Some(value) = replacement else {
        return true;
    };
    let changed = if existing.is_some() {
        session.vars.assign(&op.name, value)
    } else {
        session.vars.declare_array(&op.name, value)
    };
    if let Err(err) = changed {
        refuse(session, spec, err);
        return false;
    }
    true
}

fn apply_scalar(session: &mut Session, op: &Operand, text: &str) -> bool {
    let ctx = Ctx::new(Terminal::PLAIN, &crate::BUILTINS, "");
    let mut expander = Expander::new(session, &ctx);
    match expander.assign_scalar(&op.name, text.to_string(), op.append) {
        Ok(()) => true,
        Err(err) => {
            session.report(err.diag);
            false
        }
    }
}

fn is_array(session: &Session, name: &Name) -> bool {
    matches!(
        session.vars.get(name.as_str()).map(|var| &var.value),
        Some(VarValue::Indexed(_) | VarValue::Assoc(_))
    )
}

pub(super) struct Target<'a> {
    name: Name,
    subscript: &'a str,
}

impl<'a> Target<'a> {
    pub(super) fn parse(text: &'a str) -> Option<Self> {
        let op = parse_operand(text).filter(|op| matches!(op.action, Action::Bare))?;
        let subscript = &text[op.name.as_str().len()..];
        (subscript != "[]").then_some(Self {
            name: op.name,
            subscript,
        })
    }

    pub(super) fn whole(&self) -> Option<&Name> {
        self.subscript.is_empty().then_some(&self.name)
    }

    pub(super) fn assign(
        &self,
        session: &mut Session,
        text: String,
    ) -> Result<(), StructuredDiagnostic> {
        let ctx = Ctx::new(Terminal::PLAIN, &crate::BUILTINS, "");
        let mut expander = Expander::new(session, &ctx);
        if self.subscript.is_empty() {
            return expander
                .assign_scalar(&self.name, text, false)
                .map_err(|err| err.diag);
        }
        let place = format!("{}{}", self.name, self.subscript);
        let assignment = sole_assignment(&format!("{place}={}", quote(&text, Quote::Single)))
            .ok_or_else(|| {
                StructuredDiagnostic::new(
                    Code::Subscript,
                    format!("{place}: bad array subscript"),
                    None,
                    None,
                )
            })?;
        expander.assign(&assignment).map_err(|err| err.diag)
    }
}

fn sole_assignment(source: &str) -> Option<Assignment> {
    let mut program = shell_syntax::parse(source).ok()?;
    let item = program.items.pop().filter(|_| program.items.is_empty())?;
    match <[Command; 1]>::try_from(item.pipeline.commands) {
        Ok([Command::Simple(mut simple)])
            if simple.words.is_empty()
                && simple.redirections.is_empty()
                && simple.assignments.len() == 1 =>
        {
            simple.assignments.pop()
        }
        _ => None,
    }
}

fn assign_source(
    session: &mut Session,
    spec: &Spec,
    operand: &str,
    op: &Operand,
    subscript: &str,
    value: &str,
) -> bool {
    let sign = if op.append { "+=" } else { "=" };
    let Some(assignment) = sole_assignment(&format!("{}{subscript}{sign}{value}", op.name)) else {
        refuse(
            session,
            spec,
            format!("'{operand}': not a valid assignment"),
        );
        return false;
    };
    let ctx = Ctx::new(Terminal::PLAIN, &crate::BUILTINS, "");
    match Expander::new(session, &ctx).assign(&assignment) {
        Ok(()) => true,
        Err(err) => {
            session.report(err.diag);
            false
        }
    }
}

pub(super) fn definition(name: &str, function: &Function) -> String {
    let body = &function.def.body;
    let written = body.span.slice(&function.source);
    let one_line =
        body.redirections.is_empty() && function.def.heredocs.is_none() && !written.contains('\n');
    let CompoundKind::Brace(items) = &body.kind else {
        return function.text().trim_end().to_string();
    };
    if !one_line {
        return function.text().trim_end().to_string();
    }
    let mut out = format!("{name} () \n{{ \n    ");
    for (index, item) in items.iter().enumerate() {
        out.push_str(item.pipeline.span.slice(&function.source));
        let last = index + 1 == items.len();
        out.push_str(match item.op {
            Some(ListOp::And) => " && ",
            Some(ListOp::Or) => " || ",
            Some(ListOp::Background) if last => " &",
            Some(ListOp::Background) => " & ",
            Some(ListOp::Seq) if !last => ";\n    ",
            Some(ListOp::Seq) | None => "",
        });
    }
    out.push_str("\n}");
    out
}

fn describe_function(name: &str, function: &Function, list: &FunctionList) -> String {
    let attributes = match (function.readonly, function.exported) {
        (false, false) => "f",
        (false, true) => "fx",
        (true, false) => "fr",
        (true, true) => "frx",
    };
    match list {
        FunctionList::Names => name.to_string(),
        FunctionList::Attributes => format!("declare -{attributes} {name}"),
        FunctionList::Definitions if attributes != "f" => {
            format!(
                "{}\ndeclare -{attributes} {name}",
                definition(name, function)
            )
        }
        FunctionList::Definitions => definition(name, function),
    }
}

fn list_functions(
    session: &mut Session,
    list: &FunctionList,
    keep: fn(&Function) -> bool,
    names: &[&str],
) -> Value {
    let mut lines = Vec::new();
    if names.is_empty() {
        for (name, function) in session.functions.iter() {
            if keep(function) {
                lines.push(describe_function(name.as_str(), function, list));
            }
        }
    } else {
        for name in names {
            if let Some(function) = session.function(name) {
                lines.push(match list {
                    FunctionList::Definitions => definition(name, function),
                    _ => describe_function(name, function, list),
                });
            } else {
                session.report_status(Status::FAILURE);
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
        for (name, var) in session.vars.all(&session.options) {
            if keep(&var) {
                lines.push(render_declaration(&name, &var));
            }
        }
    } else {
        for operand in operands {
            match Name::parse(operand) {
                Some(name) => {
                    let found = session.vars.declared(name.as_str(), &session.options);
                    match found.map(|var| render_declaration(name.as_str(), &var)) {
                        Some(line) => lines.push(line),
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
    let vars = session.vars.all(&session.options).into_iter();
    let lines = vars
        .filter(|(name, var)| var.is_set() && (var.readonly || !Vars::is_computed(name)))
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
    match var.refers.as_deref() {
        Some("") => return format!("declare -n {name}"),
        Some(target) => return format!("declare -n {name}=\"{target}\""),
        None => {}
    }
    let attrs = var.attributes();
    let mut out = if attrs.is_empty() {
        String::from("declare -- ")
    } else {
        format!("declare -{attrs} ")
    };
    out.push_str(name);
    if var.is_set()
        && let Some(rhs) = assignment_rhs(&var.value, Quote::Double)
    {
        out.push('=');
        out.push_str(&rhs);
    }
    out
}

fn refuse(session: &mut Session, spec: &Spec, message: impl std::fmt::Display) {
    fail(session, spec.code, format!("{}: {message}", spec.sig.name));
}
