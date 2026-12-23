use std::collections::BTreeMap;

use shell_core::value::{Code, Value};
use shell_core::{Session, VarValue};

use super::fs_ops::fail;
use super::read::{Input, delimiter, indexed_name, option_value};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature, TxPolicy};

static SIGNATURE: Signature = Signature {
    name: "mapfile",
    aliases: &["readarray"],
    description: "Read input records into an array variable",
    flags: &[
        Flag::switch('t', "trim", "strip the delimiter from each record"),
        Flag::valued(
            'd',
            "delim",
            "end each record at the first character of DELIM",
        ),
        Flag::valued('u', "fd", "read from descriptor FD"),
        Flag::valued('n', "count", "store at most COUNT records"),
        Flag::valued('s', "skip", "skip the first SKIP records"),
    ],
    tx: TxPolicy::Skip,
    strict_options: true,
    ..Signature::BASE
};

builtin!(Mapfile, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let trim = args.has("trim");
    let name_word = args.operands.first().copied().unwrap_or("MAPFILE");
    let Some(name) = indexed_name(session, "mapfile", Code::Mapfile, name_word) else {
        return Ok(Value::Empty);
    };
    let Some(count) = option_value(
        session,
        Code::Mapfile,
        "mapfile",
        args.value("count"),
        "invalid line count",
        |v| v.parse::<usize>().ok(),
    ) else {
        return Ok(Value::Empty);
    };
    let count = count.filter(|&n| n > 0);
    let Some(skip) = option_value(
        session,
        Code::Mapfile,
        "mapfile",
        args.value("skip"),
        "invalid skip count",
        |v| v.parse::<usize>().ok(),
    ) else {
        return Ok(Value::Empty);
    };
    let skip = skip.unwrap_or(0);
    let delim = delimiter(&args);

    let stdin = std::io::stdin();
    let Some(input) = Input::choose(session, Code::Mapfile, "mapfile", args.value("fd"), input)
    else {
        return Ok(Value::Empty);
    };
    let mut source = input.source(&stdin);
    if count.is_none() {
        source.read_ahead();
    }

    let mut records: Vec<String> = Vec::new();
    let mut skipped = 0usize;
    while count.is_none_or(|c| records.len() < c) {
        let mut bytes = Vec::new();
        let Ok(ended) = source.read_until(delim, &mut bytes) else {
            break;
        };
        if !ended && bytes.is_empty() {
            break;
        }
        if skipped < skip {
            skipped += 1;
            continue;
        }
        if ended && !trim {
            bytes.push(delim);
        }
        if let Some(nul) = memchr::memchr(0, &bytes) {
            bytes.truncate(nul);
        }
        records.push(
            String::from_utf8(bytes)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
        );
    }
    let _ = source.rewind();

    let map: BTreeMap<u64, String> = records
        .into_iter()
        .enumerate()
        .map(|(i, r)| (i as u64, r))
        .collect();
    if let Err(err) = session.vars.assign(&name, VarValue::Indexed(map)) {
        fail(session, Code::Mapfile, err.to_string());
    }
    Ok(Value::Empty)
}
