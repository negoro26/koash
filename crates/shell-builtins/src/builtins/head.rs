use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use super::common::{HASHLINE_COLUMNS, operands_read_stdin};
use super::slice::{self, End};
use crate::builtin::{Builtin, InputMode, Placement, ReadBound, Signature, TxPolicy};

pub(super) struct Head;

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

impl Builtin for Head {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn reads_input(&self, args: &[String]) -> bool {
        operands_read_stdin(&SIGNATURE, args)
    }

    fn read_bound(&self, args: &[String]) -> Option<ReadBound> {
        slice::head_read_bound(&SIGNATURE, args)
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        slice::run(session, &SIGNATURE, End::Head, args, input)
    }
}
