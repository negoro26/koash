use shell_core::Session;
use shell_core::value::Value;

use super::common::{HASHLINE_COLUMNS, operands_read_stdin};
use super::slice::{self, End};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{InputMode, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "tail",
    description: "Take last N records, file lines, or raw lines",
    flags: &slice::FLAGS,
    columns: HASHLINE_COLUMNS,
    input: InputMode::Lines,
    strict_options: true,
    text_tool: true,
    ..Signature::BASE
};

builtin!(
    Tail,
    &SIGNATURE,
    run,
    reads_input = reads_input,
    streams_stdin = streams_stdin
);

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    slice::run(session, &SIGNATURE, End::Tail, args, input)
}

fn streams_stdin(args: &[String], _wants_text: bool) -> bool {
    Args::parse(&SIGNATURE, args).is_ok_and(|args| args.operands.is_empty())
}

fn reads_input(args: &[String]) -> bool {
    operands_read_stdin(&SIGNATURE, args)
}
