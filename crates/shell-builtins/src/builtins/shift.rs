use shell_core::Session;
use shell_core::value::{Code, Status, Value};

use super::common::usage_error;
use super::fs_ops::fail;
use crate::simple;
use shell_core::exec::builtin::{Run, Signature, TxPolicy};

static SIGNATURE: Signature = Signature {
    name: "shift",
    description: "Shift the positional parameters",
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

simple!(Shift, &SIGNATURE, run_shift);

fn run_shift(session: &mut Session, args: &[String]) -> Run {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let words = if words.first().is_some_and(|w| *w == "--") {
        &words[1..]
    } else {
        &words
    };
    if words.len() > 1 {
        return Err(usage_error("shift: too many arguments", "shift [n]"));
    }
    let count = match words.first().copied() {
        None => 1,
        Some(word) => match word.parse::<i64>() {
            Ok(n) if n >= 0 => n as usize,
            Ok(_) => {
                fail(
                    session,
                    Code::Shift,
                    format!("shift: {word}: shift count out of range"),
                );
                return Ok(Value::Empty);
            }
            Err(_) if numeric(word) => {
                session.report_status(Status::FAILURE);
                return Ok(Value::Empty);
            }
            Err(_) => {
                return Err(usage_error(
                    format!("shift: {word}: numeric argument required"),
                    "shift [n]",
                ));
            }
        },
    };
    if !session.vars.shift(count) {
        if session.options.shift_verbose {
            fail(
                session,
                Code::Shift,
                format!("shift: {count}: shift count out of range"),
            );
        } else {
            session.report_status(Status::FAILURE);
        }
    }
    Ok(Value::Empty)
}

fn numeric(word: &str) -> bool {
    let digits = word.strip_prefix(['+', '-']).unwrap_or(word);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}
