use shell_kernel::Session;
use shell_value::Value;

use super::common::{HASHLINE_COLUMNS, operands_read_stdin};
use super::slice::{self, End};
use crate::builtin::{InputMode, Run, Signature, builtin};

static SIGNATURE: Signature = Signature {
    name: "head",
    description: "Take first N records, file lines, or raw lines",
    flags: &slice::FLAGS,
    columns: HASHLINE_COLUMNS,
    input: InputMode::Lines,
    strict_options: true,
    ..Signature::BASE
};

builtin!(Head, &SIGNATURE, run, reads_input = reads_input);

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    slice::run(session, &SIGNATURE, End::Head, args, input)
}

fn reads_input(args: &[String]) -> bool {
    operands_read_stdin(&SIGNATURE, args)
}
