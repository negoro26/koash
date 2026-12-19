use std::collections::BTreeMap;

use shell_core::value::{Code, Value};
use shell_core::{Session, VarValue};

use super::fs_ops::fail;
use super::read::{Input, ScanEnd, indexed_name, option_value, scan_record};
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
    let delim = match args.value("delim") {
        None => Some(b'\n'),
        Some(d) => d.bytes().next(),
    };

    let stdin = std::io::stdin();
    let input = Input::new(session, input);
    let mut source = input.source(&stdin);

    let mut records: Vec<String> = Vec::new();
    let mut stored = 0usize;
    let mut skipped = 0usize;
    loop {
        if count.is_some_and(|c| stored >= c) {
            break;
        }
        let record = match scan_record(&mut source, delim, None, true) {
            Ok(record) => record,
            Err(_) => break,
        };
        let eof = record.end == ScanEnd::Eof;
        let mut bytes = record.bytes;
        if eof && bytes.is_empty() {
            break;
        }
        if trim && delim.is_some_and(|d| bytes.last() == Some(&d)) {
            bytes.pop();
        }
        if skipped < skip {
            skipped += 1;
            continue;
        }
        records.push(String::from_utf8_lossy(&bytes).into_owned());
        stored += 1;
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
