use std::collections::BTreeMap;

use shell_core::value::{Code, Value};
use shell_core::{Flow, Key, Session, VarError, VarValue};
use shell_syntax::ast::Name;

use super::fs_ops::fail;
use super::read::{Input, delimiter, indexed_name, option_value};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature, TxPolicy};
use shell_core::exec::pipeline::run_text;
use shell_core::exec::quote::{Quote, quote};
use shell_core::exec::sink::Terminal;

const DEFAULT_QUANTUM: usize = 5000;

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
        Flag::valued(
            'O',
            "origin",
            "store from index ORIGIN on and keep the other elements",
        ),
        Flag::valued(
            'C',
            "callback",
            "run CALLBACK with the index and the record every QUANTUM records",
        ),
        Flag::valued(
            'c',
            "quantum",
            "records between two runs of CALLBACK (default 5000)",
        ),
    ],
    tx: TxPolicy::Skip,
    strict_options: true,
    options_first: true,
    ..Signature::BASE
};

builtin!(Mapfile, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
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
    let Some(origin) = option_value(
        session,
        Code::Mapfile,
        "mapfile",
        args.value("origin"),
        "invalid array origin",
        |v| v.parse::<u64>().ok(),
    ) else {
        return Ok(Value::Empty);
    };
    let Some(quantum) = option_value(
        session,
        Code::Mapfile,
        "mapfile",
        args.value("quantum"),
        "invalid callback quantum",
        |v| v.parse::<usize>().ok().filter(|&n| n > 0),
    ) else {
        return Ok(Value::Empty);
    };
    let Some(input) = Input::choose(session, Code::Mapfile, "mapfile", args.value("fd"), input)
    else {
        return Ok(Value::Empty);
    };
    let mut reading = Reading {
        delim: delimiter(&args),
        trim: args.has("trim"),
        skip: skip.unwrap_or(0),
        left: count.unwrap_or(usize::MAX),
    };
    let Some(callback) = args.value("callback") else {
        let records = reading.batch(&input, usize::MAX);
        let stored = match origin {
            None => {
                let map = (0u64..).zip(records).collect();
                session.vars.assign(&name, VarValue::Indexed(map))
            }
            Some(origin) => put(session, &name, origin, records),
        };
        if let Err(err) = stored {
            fail(session, Code::Mapfile, err.to_string());
        }
        return Ok(Value::Empty);
    };

    let input = input.resumable();
    let quantum = quantum.unwrap_or(DEFAULT_QUANTUM);
    let mut at = origin.unwrap_or(0);
    let mut stored = match origin {
        None => session
            .vars
            .assign(&name, VarValue::Indexed(BTreeMap::new())),
        Some(_) => Ok(()),
    };
    while stored.is_ok() {
        let mut records = reading.batch(&input, quantum);
        let full = records.len() == quantum;
        let last = records.pop();
        let before = records.len() as u64;
        stored = put(session, &name, at, records);
        at += before;
        let Some(last) = last.filter(|_| stored.is_ok()) else {
            break;
        };
        if full {
            let text = format!("{callback} {at} {}", quote(&last, Quote::Single));
            let line = session.vars.lineno();
            let flow = session.trace_deeper(|session| {
                run_text(session, &text, line, Terminal::PLAIN, &crate::BUILTINS)
            })?;
            if flow != Flow::Next {
                session.request_flow(flow);
                return Ok(Value::Empty);
            }
        }
        stored = put(session, &name, at, vec![last]);
        at += 1;
        if !full {
            break;
        }
    }
    if let Err(err) = stored {
        fail(session, Code::Mapfile, err.to_string());
    }
    Ok(Value::Empty)
}

fn put(
    session: &mut Session,
    name: &Name,
    origin: u64,
    records: Vec<String>,
) -> Result<(), VarError> {
    let elements = (origin..).map(Key::Index).zip(records).collect();
    session.vars.put_elements(name, elements, true)
}

struct Reading {
    delim: u8,
    trim: bool,
    skip: usize,
    left: usize,
}

impl Reading {
    fn batch(&mut self, input: &Input, most: usize) -> Vec<String> {
        let stdin = std::io::stdin();
        let mut source = input.source(&stdin);
        if self.left == usize::MAX && most == usize::MAX {
            source.read_ahead();
        }
        let mut records: Vec<String> = Vec::new();
        while self.left > 0 && records.len() < most {
            let mut bytes = Vec::new();
            let Ok(ended) = source.read_until(self.delim, &mut bytes) else {
                break;
            };
            if !ended && bytes.is_empty() {
                break;
            }
            if self.skip > 0 {
                self.skip -= 1;
                continue;
            }
            if ended && !self.trim {
                bytes.push(self.delim);
            }
            if let Some(nul) = memchr::memchr(0, &bytes) {
                bytes.truncate(nul);
            }
            records.push(
                String::from_utf8(bytes)
                    .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
            );
            if self.left != usize::MAX {
                self.left -= 1;
            }
        }
        let _ = source.rewind();
        records
    }
}
