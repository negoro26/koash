use std::io::Write;

use nix::fcntl::OFlag;

use shell_core::Session;
use shell_core::value::{Code, Value};

use super::common::resolve_path;
use super::fs_ops::{fail_io, writable};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, InputMode, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "tee",
    description: "Write piped output to files (undo-tracked); tables pass through, text runs GNU tee",
    flags: &[Flag::switch(
        'a',
        "append",
        "append to the given files instead of overwriting",
    )],
    input: InputMode::Bytes,
    strict_options: true,
    text_tool: true,
    ..Signature::BASE
};

builtin!(Tee, &SIGNATURE, run, text_writes = text_writes);

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    let parsed = Args::parse(&SIGNATURE, args)?;
    let append = parsed.has("append");
    if parsed.operands.is_empty() {
        return Ok(input);
    }
    let bytes = match &input {
        Value::Empty => Vec::new(),
        Value::Bytes(b) => b.clone(),
        Value::Batch(batch) => {
            let mut buf = Vec::new();
            batch.write_lines(&mut buf);
            buf
        }
    };
    for raw in parsed.operands {
        let path = resolve_path(session, raw);
        let Some(place) = writable(session, &path) else {
            continue;
        };
        session.record_output_target(&path);
        let mode = session.creation_mode(0o666);
        let flags = OFlag::O_CREAT
            | if append {
                OFlag::O_WRONLY | OFlag::O_APPEND
            } else {
                OFlag::O_WRONLY | OFlag::O_TRUNC
            };
        let file = place.open(flags, mode);
        match file.and_then(|mut f| f.write_all(&bytes)) {
            Ok(()) => session.record_mutation(path.to_string_lossy().to_string()),
            Err(e) => {
                fail_io(session, Code::Tee, format!("tee: {raw}"), &e);
            }
        };
    }
    Ok(input)
}

fn text_writes(args: &[String]) -> Option<Vec<String>> {
    let operands = Args::parse(&SIGNATURE, args).ok()?.operands;
    Some(operands.into_iter().map(str::to_string).collect())
}
