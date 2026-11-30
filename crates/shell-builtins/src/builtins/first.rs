use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use crate::builtin::{Builtin, InputMode, Placement, ReadBound, Signature, TxPolicy};

pub(super) struct First;

static SIGNATURE: Signature = Signature {
    name: "first",
    aliases: &[],
    description: "Take first N records",
    flags: &[],
    columns: &[],
    input: InputMode::Table,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: false,
};

impl Builtin for First {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn read_bound(&self, args: &[String]) -> Option<ReadBound> {
        let n = args
            .first()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(1);
        Some(ReadBound::Lines(n))
    }

    fn run(
        &self,
        _session: &mut Session,
        args: &[String],
        input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let n = args
            .first()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(1);
        let mut batch = input.into_batch()?;
        batch.truncate_rows(n);
        Ok(Value::from_batch(batch))
    }
}
