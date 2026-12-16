use shell_kernel::Session;
use shell_value::{RecordBatch, StructuredDiagnostic, Value};

use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};

pub(super) struct First;

pub(super) const fn slice_sig(
    name: &'static str,
    description: &'static str,
    strict: bool,
) -> Signature {
    Signature {
        name,
        aliases: &[],
        description,
        flags: &[],
        columns: &[],
        input: InputMode::Table,
        placement: Placement::Any,
        tx: TxPolicy::Track,
        strict_options: strict,
    }
}

pub(super) fn run_take(
    args: &[String],
    input: Value,
    take: impl FnOnce(&mut RecordBatch, usize),
) -> Result<Value, StructuredDiagnostic> {
    let n = args
        .first()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1);
    let mut batch = input.into_batch()?;
    take(&mut batch, n);
    Ok(Value::from_batch(batch))
}

static SIGNATURE: Signature = slice_sig("first", "Take first N records", false);

impl Builtin for First {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        _session: &mut Session,
        args: &[String],
        input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        run_take(args, input, RecordBatch::truncate_rows)
    }
}
