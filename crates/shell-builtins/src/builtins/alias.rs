use std::fmt::Write;

use shell_core::Session;
use shell_core::value::{Code, Value};

use super::fs_ops::fail;
use crate::simple;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature, TxPolicy};
use shell_core::exec::quote::{Quote, quote};

static SIGNATURE: Signature = Signature {
    name: "alias",
    description: "Define or list command aliases for this session",
    flags: &[Flag::short_switch(
        'p',
        "print aliases in a form that can be reused as input",
    )],
    tx: TxPolicy::Skip,
    options_first: true,
    ..Signature::BASE
};

simple!(Alias, &SIGNATURE, run_alias);

const ILLEGAL_NAME_CHARS: &str = "()<>;&| \t\n\"'`\\$/";

fn is_legal_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(|c| ILLEGAL_NAME_CHARS.contains(c))
}

fn push_definition(out: &mut String, name: &str, value: &str) {
    let separator = if name.starts_with('-') { "-- " } else { "" };
    let _ = writeln!(
        out,
        "alias {separator}{name}={}",
        quote(value, Quote::Single)
    );
}

fn run_alias(session: &mut Session, args: &[String]) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let mut out = String::new();
    if args.operands.is_empty() {
        for (name, value) in &session.aliases {
            push_definition(&mut out, name, value);
        }
    }
    for operand in &args.operands {
        match operand.split_once('=') {
            Some((name, value)) if !name.is_empty() => {
                if is_legal_name(name) {
                    session.aliases.insert(name.to_string(), value.to_string());
                } else {
                    fail(
                        session,
                        Code::Alias,
                        format!("alias: `{name}': invalid alias name"),
                    );
                }
            }
            _ => match session.aliases.get(*operand) {
                Some(value) => push_definition(&mut out, operand, value),
                None => {
                    fail(session, Code::Alias, format!("alias: {operand}: not found"));
                }
            },
        }
    }
    Ok(if out.is_empty() {
        Value::Empty
    } else {
        Value::Bytes(out.into_bytes())
    })
}
