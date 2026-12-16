use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use super::common::usage_error;
use super::fs_ops::fail;
use crate::builtin::{Placement, Run, Signature, TxPolicy, simple};

static SIGNATURE: Signature = Signature::new(
    "shift",
    "Shift the positional parameters",
    &[],
    &[],
    Placement::Any,
    TxPolicy::Skip,
    false,
);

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
        Some(word) if word.parse::<i64>().is_ok_and(|n| n < 0) => {
            fail(
                session,
                "E_SHIFT",
                format!("shift: {word}: shift count out of range"),
            );
            return Ok(Value::Empty);
        }
        Some(word) => parse_count(word)?,
    };
    if !session.vars.shift(count) {
        fail(
            session,
            "E_SHIFT",
            format!("shift: {count}: shift count out of range"),
        );
    }
    Ok(Value::Empty)
}

fn parse_count(word: &str) -> Result<usize, StructuredDiagnostic> {
    let out_of_range = || {
        usage_error(
            format!("shift: {word}: shift count out of range"),
            "shift [n]",
        )
    };
    match word.parse::<i64>() {
        Ok(n) if n >= 0 => Ok(n as usize),
        Ok(_) => Err(out_of_range()),
        Err(_) if numeric(word) => Err(out_of_range()),
        Err(_) => Err(usage_error(
            format!("shift: {word}: numeric argument required"),
            "shift [n]",
        )),
    }
}

fn numeric(word: &str) -> bool {
    let digits = word.strip_prefix(['+', '-']).unwrap_or(word);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}
