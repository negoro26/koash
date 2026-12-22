use shell_core::Session;
use shell_core::value::Value;

use super::common::{HASHLINE_COLUMNS, operands_read_stdin};
use super::slice::{self, End};
use crate::builtin;
use shell_core::exec::builtin::{InputMode, ReadBound, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "head",
    description: "Take first N records, file lines, or raw lines",
    flags: &slice::FLAGS,
    columns: HASHLINE_COLUMNS,
    input: InputMode::Lines,
    strict_options: true,
    text_tool: true,
    ..Signature::BASE
};

builtin!(
    Head,
    &SIGNATURE,
    run,
    reads_input = reads_input,
    read_bound = read_bound,
    unsupported_option = slice::trims_from_end
);

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    slice::run(session, &SIGNATURE, End::Head, args, input)
}

fn reads_input(args: &[String]) -> bool {
    operands_read_stdin(&SIGNATURE, args)
}

fn read_bound(args: &[String]) -> Option<ReadBound> {
    slice::head_read_bound(&SIGNATURE, args)
}
