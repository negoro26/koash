use shell_core::Session;
use shell_core::state::options::{Effect, OptionId, Scope};
use shell_core::value::{
    Code, Datum, Record, RecordBatch, Rows, Schema, StructuredDiagnostic, Value, record,
};

use super::common::usage_error;
use super::declare::list_variables;
use crate::simple;
use shell_core::exec::builtin::{Run, Signature, TxPolicy};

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
        for id in OptionId::all(Scope::Set) {
            rows.push(&OptionRow {
                option: id.def().name,
                enabled: session.options.get(id),
            });
        }
        return Ok(Value::from_batch(rows.finish()));
    }

    if args == ["+o"] {
        return Ok(Value::from_bytes(option_script(session).into_bytes()));
    }

    let (changes, positional, deferred) = parse(args)?;
    let mut ignored = Vec::new();
    for (id, enable) in changes {
        let changes_state = session.options.get(id) != enable;
        session.options.set(id, enable);
        if changes_state && matches!(id.def().effect, Effect::Inert { .. }) {
            ignored.push(id.def().name);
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

fn option_script(session: &Session) -> String {
    OptionId::all(Scope::Set)
        .map(|id| {
            let sign = if session.options.get(id) { '-' } else { '+' };
            format!("set {sign}o {}\n", id.def().name)
        })
        .collect()
}

const USAGE: &str = "set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]";

type Changes = Vec<(OptionId, bool)>;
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
                        let Some(option) = OptionId::find(name, Scope::Set) else {
                            let diag =
                                usage_error(format!("set: {name}: invalid option name"), USAGE);
                            return Ok((changes, None, Some(diag)));
                        };
                        option
                    } else {
                        OptionId::by_letter(letter).ok_or_else(|| {
                            let sign = if enable { '-' } else { '+' };
                            usage_error(format!("set: {sign}{letter}: invalid option"), USAGE)
                        })?
                    };
                    if enable && option.def().effect == Effect::Refused {
                        return Err(usage_error(
                            format!("set: {} is not supported", option.def().name),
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
