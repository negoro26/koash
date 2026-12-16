use shell_kernel::Session;
use shell_value::{RecordBatch, StructuredDiagnostic, Value};

use super::first::{run_take, slice_sig};
use crate::builtin::{Builtin, Signature};

pub(super) struct Last;

static SIGNATURE: Signature = slice_sig("last", "Take last N records", false);

impl Builtin for Last {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        _session: &mut Session,
        args: &[String],
        input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        run_take(args, input, RecordBatch::tail_rows)
    }
}
