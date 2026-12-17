use std::fmt::Write;

use shell_kernel::{Session, VarValue};
use shell_value::{
    Code, Datum, Record, RecordBatch, Rows, Schema, StructuredDiagnostic, Value, record,
};

use super::common::usage_error;
use crate::builtin::{Run, Signature, TxPolicy, simple};

record! {
    struct OptionRow<'a> {
        option: &'a str,
        enabled: bool,
    }
}

static SIGNATURE: Signature = Signature {
    name: "set",
    description: "List variables, inspect or toggle shell options (-e errexit, -C noclobber, -f noglob, -u nounset, -o pipefail)",
    columns: <OptionRow<'static> as Record>::COLUMNS,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

simple!(Set, &SIGNATURE, run_set);

fn option_lines(batch: &RecordBatch, out: &mut Vec<u8>) {
    for row in batch.rows() {
        let state = if row.get(1) == Datum::Bool(true) {
            "on"
        } else {
            "off"
        };
        let name = row.get(0).as_str().unwrap_or_default();
        out.extend_from_slice(format!("{name:<15}\t{state}\n").as_bytes());
    }
}

fn run_set(session: &mut Session, args: &[String]) -> Run {
    if args.is_empty() {
        return Ok(list_variables(session));
    }
    if args == ["-o"] {
        let mut rows = Rows::new(Schema::of(OptionRow::COLUMNS).with_text_form(option_lines));
        for (option, enabled) in [
            ("errexit", session.options.errexit),
            ("noclobber", session.options.noclobber),
            ("noglob", session.options.noglob),
            ("nounset", session.options.nounset),
            ("pipefail", session.options.pipefail),
        ] {
            rows.push(&OptionRow { option, enabled });
        }
        return Ok(Value::from_batch(rows.finish()));
    }

    let (changes, positional, deferred) = parse(args)?;
    let mut ignored = Vec::new();
    for (option, enable) in changes {
        match option.support {
            Support::Errexit => session.options.errexit = enable,
            Support::Noclobber => session.options.noclobber = enable,
            Support::Noglob => session.options.noglob = enable,
            Support::Nounset => session.options.nounset = enable,
            Support::Pipefail => session.options.pipefail = enable,
            Support::Ignored => ignored.push(option.name),
            Support::Refused => {}
        }
    }
    if let Some(params) = positional {
        session.vars.set_positional(params);
    }
    if !ignored.is_empty() {
        session.report(StructuredDiagnostic::new(
            Code::UnsupportedWarning,
            format!("set: {} not implemented, ignored", ignored.join(", ")),
            None,
            None,
        ));
    }
    match deferred {
        Some(diag) => Err(diag),
        None => Ok(Value::Empty),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Support {
    Errexit,
    Noclobber,
    Noglob,
    Nounset,
    Pipefail,
    Ignored,
    Refused,
}

struct ShellOption {
    name: &'static str,
    letter: Option<char>,
    support: Support,
}

const fn opt(name: &'static str, letter: Option<char>, support: Support) -> ShellOption {
    ShellOption {
        name,
        letter,
        support,
    }
}

static OPTIONS: [ShellOption; 27] = [
    opt("allexport", Some('a'), Support::Ignored),
    opt("braceexpand", Some('B'), Support::Ignored),
    opt("emacs", None, Support::Ignored),
    opt("errexit", Some('e'), Support::Errexit),
    opt("errtrace", Some('E'), Support::Ignored),
    opt("functrace", Some('T'), Support::Ignored),
    opt("hashall", Some('h'), Support::Ignored),
    opt("histexpand", Some('H'), Support::Ignored),
    opt("history", None, Support::Ignored),
    opt("ignoreeof", None, Support::Ignored),
    opt("interactive-comments", None, Support::Ignored),
    opt("keyword", Some('k'), Support::Ignored),
    opt("monitor", Some('m'), Support::Ignored),
    opt("noclobber", Some('C'), Support::Noclobber),
    opt("noexec", Some('n'), Support::Refused),
    opt("noglob", Some('f'), Support::Noglob),
    opt("nolog", None, Support::Ignored),
    opt("notify", Some('b'), Support::Ignored),
    opt("nounset", Some('u'), Support::Nounset),
    opt("onecmd", Some('t'), Support::Refused),
    opt("physical", Some('P'), Support::Ignored),
    opt("pipefail", None, Support::Pipefail),
    opt("posix", None, Support::Ignored),
    opt("privileged", Some('p'), Support::Ignored),
    opt("verbose", Some('v'), Support::Ignored),
    opt("vi", None, Support::Ignored),
    opt("xtrace", Some('x'), Support::Ignored),
];

const USAGE: &str = "set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]";

type Changes = Vec<(&'static ShellOption, bool)>;
type Parsed = (Changes, Option<Vec<String>>, Option<StructuredDiagnostic>);

fn parse(args: &[String]) -> Result<Parsed, StructuredDiagnostic> {
    let mut changes = Vec::new();
    let mut rest = args.iter().map(String::as_str);
    while let Some(arg) = rest.next() {
        let enable = match arg.chars().next() {
            Some('-') => true,
            Some('+') => false,
            _ => {
                let params = std::iter::once(arg).chain(rest).map(String::from).collect();
                return Ok((changes, Some(params), None));
            }
        };
        match &arg[1..] {
            "" => break,
            "-" if enable => {
                let params = rest.map(String::from).collect();
                return Ok((changes, Some(params), None));
            }
            letters => {
                for letter in letters.chars() {
                    let option = if letter == 'o' {
                        let Some(name) = rest.next() else {
                            let diag = usage_error("set: -o/+o requires an option name", USAGE);
                            return Ok((changes, None, Some(diag)));
                        };
                        let Some(option) = OPTIONS.iter().find(|o| o.name == name) else {
                            let diag =
                                usage_error(format!("set: {name}: invalid option name"), USAGE);
                            return Ok((changes, None, Some(diag)));
                        };
                        option
                    } else {
                        OPTIONS
                            .iter()
                            .find(|o| o.letter == Some(letter))
                            .ok_or_else(|| {
                                let sign = if enable { '-' } else { '+' };
                                usage_error(format!("set: {sign}{letter}: invalid option"), USAGE)
                            })?
                    };
                    if option.support == Support::Refused {
                        return Err(usage_error(
                            format!("set: {} is not supported", option.name),
                            USAGE,
                        ));
                    }
                    changes.push((option, enable));
                }
            }
        }
    }
    Ok((changes, None, None))
}

fn list_variables(session: &Session) -> Value {
    let mut out = String::new();
    for (name, var) in session.vars.snapshot().vars {
        let _ = match &var.value {
            VarValue::Unset => continue,
            VarValue::Scalar(text) => writeln!(out, "{name}={}", scalar_form(text)),
            VarValue::Indexed(map) => {
                let items: Vec<String> = map
                    .iter()
                    .map(|(key, text)| format!("[{key}]={}", element_form(text)))
                    .collect();
                writeln!(out, "{name}=({})", items.join(" "))
            }
            VarValue::Assoc(map) => {
                let items: String = map
                    .iter()
                    .map(|(key, text)| format!("[{key}]={} ", element_form(text)))
                    .collect();
                writeln!(out, "{name}=({items})")
            }
        };
    }
    Value::from_bytes(out.into_bytes())
}

fn has_control(text: &str) -> bool {
    text.chars().any(|ch| ch.is_control())
}

fn ansi_c(text: &str) -> String {
    let mut out = String::from("$'");
    for ch in text.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            ch if ch.is_control() => {
                let _ = write!(out, "\\{:03o}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out.push('\'');
    out
}

fn scalar_form(text: &str) -> String {
    const SAFE: &str = "%+,-./:=@_";
    if has_control(text) {
        ansi_c(text)
    } else if text
        .chars()
        .all(|ch| ch.is_alphanumeric() || SAFE.contains(ch))
    {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

fn element_form(text: &str) -> String {
    if has_control(text) {
        return ansi_c(text);
    }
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
