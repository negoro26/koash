use shell_kernel::Session;
use shell_value::Value;

use super::common::{HASHLINE_COLUMNS, operands_read_stdin};
use super::slice::{self, End};
use crate::builtin::{InputMode, Placement, Run, Signature, TxPolicy, builtin};

static SIGNATURE: Signature = Signature {
    name: "head",
    aliases: &[],
    description: "Take first N records, file lines, or raw lines",
    flags: &slice::FLAGS,
    columns: HASHLINE_COLUMNS,
    input: InputMode::Lines,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: true,
};

builtin!(Head, &SIGNATURE, run, reads_input = reads_input);

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    slice::run(session, &SIGNATURE, End::Head, args, input)
}

fn reads_input(args: &[String]) -> bool {
    operands_read_stdin(&SIGNATURE, args)
}
