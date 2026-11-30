use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};

pub(super) struct True;
pub(super) struct False;

static TRUE_SIGNATURE: Signature = Signature {
    name: "true",
    aliases: &[":"],
    description: "Return exit status 0 without side effects",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

static FALSE_SIGNATURE: Signature = Signature {
    name: "false",
    aliases: &[],
    description: "Return exit status 1 without side effects",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

impl Builtin for True {
    fn signature(&self) -> &'static Signature {
        &TRUE_SIGNATURE
    }

    fn run(
        &self,
        _session: &mut Session,
        _args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        Ok(Value::Empty)
    }
}

impl Builtin for False {
    fn signature(&self) -> &'static Signature {
        &FALSE_SIGNATURE
    }

    fn run(
        &self,
        _session: &mut Session,
        _args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        Err(StructuredDiagnostic::new("E_FALSE", "", None, None))
    }
}
