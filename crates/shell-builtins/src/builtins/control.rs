use std::io::Write;

use shell_kernel::{FlowControl, Session};
use shell_value::{StructuredDiagnostic, Value};

use crate::builtin::{Builtin, InputMode, Placement, ReadBound, Signature, TxPolicy};

pub(super) struct Break;
pub(super) struct Continue;
pub(super) struct Return;
pub(super) struct Local;
pub(super) struct Shift;
pub(super) struct Read;

static BREAK_SIGNATURE: Signature = Signature {
    name: "break",
    aliases: &[],
    description: "Exit from enclosing for, while, or until loop",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

static CONTINUE_SIGNATURE: Signature = Signature {
    name: "continue",
    aliases: &[],
    description: "Resume next iteration of enclosing loop",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

static RETURN_SIGNATURE: Signature = Signature {
    name: "return",
    aliases: &[],
    description: "Return from a shell function or sourced script",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

static LOCAL_SIGNATURE: Signature = Signature {
    name: "local",
    aliases: &[],
    description: "Define local variables in a shell function",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

static SHIFT_SIGNATURE: Signature = Signature {
    name: "shift",
    aliases: &[],
    description: "Shift positional parameters",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

static READ_SIGNATURE: Signature = Signature {
    name: "read",
    aliases: &[],
    description: "Read a line from standard input into variables",
    flags: &[],
    columns: &[],
    input: InputMode::Lines,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

fn parse_loop_count(cmd: &str, args: &[String]) -> Result<usize, StructuredDiagnostic> {
    match args {
        [] => Ok(1),
        [n] => match n.parse::<usize>() {
            Ok(v) if v >= 1 => Ok(v),
            _ => Err(StructuredDiagnostic::new(
                "E_ARGS",
                format!("{cmd}: {n}: loop count out of range"),
                None,
                None,
            )),
        },
        _ => Err(StructuredDiagnostic::new(
            "E_ARGS",
            format!("{cmd}: too many arguments"),
            None,
            None,
        )),
    }
}

impl Builtin for Break {
    fn signature(&self) -> &'static Signature {
        &BREAK_SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let n = match parse_loop_count("break", args) {
            Ok(n) => n,
            Err(diag) => {
                if session.loop_depth > 0 {
                    session.flow_control = Some(FlowControl::Break(usize::MAX));
                }
                return Err(diag);
            }
        };
        if session.loop_depth == 0 {
            session.report(StructuredDiagnostic::new(
                "W_FLOW",
                "break: only meaningful in a `for`, `while`, or `until` loop",
                None,
                None,
            ));
            return Ok(Value::Empty);
        }
        session.flow_control = Some(FlowControl::Break(n));
        Ok(Value::Empty)
    }
}

impl Builtin for Continue {
    fn signature(&self) -> &'static Signature {
        &CONTINUE_SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let n = match parse_loop_count("continue", args) {
            Ok(n) => n,
            Err(diag) => {
                if session.loop_depth > 0 {
                    session.flow_control = Some(FlowControl::Break(usize::MAX));
                }
                return Err(diag);
            }
        };
        if session.loop_depth == 0 {
            session.report(StructuredDiagnostic::new(
                "W_FLOW",
                "continue: only meaningful in a `for`, `while`, or `until` loop",
                None,
                None,
            ));
            return Ok(Value::Empty);
        }
        session.flow_control = Some(FlowControl::Continue(n));
        Ok(Value::Empty)
    }
}

impl Builtin for Return {
    fn signature(&self) -> &'static Signature {
        &RETURN_SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        if session.call_stack.is_empty() && session.source_depth == 0 {
            return Err(StructuredDiagnostic::new(
                "E_FLOW",
                "return: can only `return` from a function or sourced script",
                None,
                None,
            ));
        }
        let code = match args {
            [] => session.last_status,
            [n] => {
                n.parse::<i32>().map_err(|_| {
                    StructuredDiagnostic::new(
                        "E_ARGS",
                        format!("return: {n}: numeric argument required"),
                        None,
                        None,
                    )
                })? & 0xff
            }
            _ => {
                return Err(StructuredDiagnostic::new(
                    "E_ARGS",
                    "return: too many arguments",
                    None,
                    None,
                ));
            }
        };
        session.flow_control = Some(FlowControl::Return(code));
        Ok(Value::Empty)
    }
}

impl Builtin for Local {
    fn signature(&self) -> &'static Signature {
        &LOCAL_SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        if session.call_stack.is_empty() {
            return Err(StructuredDiagnostic::new(
                "E_FLOW",
                "local: can only be used in a function",
                None,
                None,
            ));
        }
        for arg in args {
            let (name, val) = match arg.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (arg.as_str(), None),
            };
            if name.is_empty()
                || !name.bytes().enumerate().all(|(i, b)| {
                    (i == 0 && (b.is_ascii_alphabetic() || b == b'_'))
                        || (i > 0 && (b.is_ascii_alphanumeric() || b == b'_'))
                })
            {
                return Err(StructuredDiagnostic::new(
                    "E_FLOW",
                    format!("local: `{arg}`: not a valid identifier"),
                    None,
                    None,
                ));
            }
            session.declare_local(name, val);
        }
        Ok(Value::Empty)
    }
}

impl Builtin for Shift {
    fn signature(&self) -> &'static Signature {
        &SHIFT_SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let n = match args {
            [] => 1,
            [raw] => raw.parse::<usize>().map_err(|_| {
                StructuredDiagnostic::new(
                    "E_ARGS",
                    format!("shift: {raw}: numeric argument required"),
                    None,
                    None,
                )
            })?,
            _ => {
                return Err(StructuredDiagnostic::new(
                    "E_ARGS",
                    "shift: too many arguments",
                    None,
                    None,
                ));
            }
        };
        if session.shift_positional(n) {
            Ok(Value::Empty)
        } else {
            Err(StructuredDiagnostic::new(
                "E_FLOW",
                format!("shift: shift count out of range: {n}"),
                None,
                None,
            ))
        }
    }
}

impl Builtin for Read {
    fn signature(&self) -> &'static Signature {
        &READ_SIGNATURE
    }

    fn read_bound(&self, _args: &[String]) -> Option<ReadBound> {
        Some(ReadBound::Lines(1))
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let mut raw_mode = false;
        let mut prompt: Option<&str> = None;
        let mut vars: Vec<&str> = Vec::new();
        let mut i = 0;
        while i < args.len() {
            let arg = args[i].as_str();
            if vars.is_empty() && arg == "--" {
                i += 1;
                while i < args.len() {
                    vars.push(args[i].as_str());
                    i += 1;
                }
                break;
            }
            if vars.is_empty() && arg == "-r" {
                raw_mode = true;
                i += 1;
                continue;
            }
            if vars.is_empty() && arg == "-p" {
                i += 1;
                let Some(p) = args.get(i) else {
                    return Err(StructuredDiagnostic::new(
                        "E_ARGS",
                        "read: -p: option requires an argument",
                        None,
                        None,
                    ));
                };
                prompt = Some(p.as_str());
                i += 1;
                continue;
            }
            vars.push(arg);
            i += 1;
        }
        if let Some(p) = prompt {
            let _ = std::io::stderr().write_all(p.as_bytes());
            let _ = std::io::stderr().flush();
        }
        let input_bytes = input.into_text_bytes();
        let line_opt = if !input_bytes.is_empty() {
            Some(String::from_utf8_lossy(&input_bytes).into_owned())
        } else if let Some(queue) = session.stdin_lines.as_mut() {
            queue.pop_front()
        } else {
            None
        };
        let Some(raw_line) = line_opt else {
            assign_read_vars(session, &vars, "");
            return Err(StructuredDiagnostic::new("E_EOF", "", None, None));
        };
        let had_nl = raw_line.ends_with('\n');
        let mut line = raw_line.strip_suffix('\n').unwrap_or(&raw_line).to_string();
        if !raw_mode {
            line = unescape_read(&line);
        }
        assign_read_vars(session, &vars, &line);
        if had_nl {
            Ok(Value::Empty)
        } else {
            Err(StructuredDiagnostic::new("E_EOF", "", None, None))
        }
    }
}

fn unescape_read(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn assign_read_vars(session: &mut Session, vars: &[&str], line: &str) {
    if vars.is_empty() {
        session.env.insert("REPLY".to_string(), line.to_string());
        return;
    }
    let ifs = session
        .env
        .get("IFS")
        .unwrap_or_else(|| " \t\n".to_string());
    if ifs.is_empty() {
        session.env.insert(vars[0].to_string(), line.to_string());
        for var in &vars[1..] {
            session.env.insert((*var).to_string(), String::new());
        }
        return;
    }
    let is_ifs_ws = |c: char| ifs.contains(c) && matches!(c, ' ' | '\t' | '\n');
    let is_ifs = |c: char| ifs.contains(c);
    let mut rest = line.trim_start_matches(is_ifs_ws);
    for (idx, &var) in vars.iter().enumerate() {
        if idx + 1 == vars.len() {
            let trimmed = rest.trim_end_matches(is_ifs_ws);
            session.env.insert(var.to_string(), trimmed.to_string());
            return;
        }
        let end = rest.find(is_ifs).unwrap_or(rest.len());
        let field = &rest[..end];
        session.env.insert(var.to_string(), field.to_string());
        rest = &rest[end..];
        rest = rest.trim_start_matches(is_ifs_ws);
        if let Some(ch) = rest.chars().next()
            && is_ifs(ch)
            && !is_ifs_ws(ch)
        {
            rest = &rest[ch.len_utf8()..];
            rest = rest.trim_start_matches(is_ifs_ws);
        }
    }
}
