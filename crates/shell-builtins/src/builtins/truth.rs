use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use super::common::sole_stage_only;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};
use crate::sink::Sink;

pub(super) struct Truth {
    status: i32,
    sig: &'static Signature,
}

impl Builtin for Truth {
    fn signature(&self) -> &'static Signature {
        self.sig
    }

    fn run(
        &self,
        _session: &mut Session,
        _args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        Err(sole_stage_only(self.sig))
    }

    fn run_alone(&self, _session: &mut Session, _args: &[String], _sink: &Sink) -> i32 {
        self.status
    }
}

macro_rules! truth {
    ($ident:ident, $name:literal, $status:expr, $description:literal) => {
        pub(super) static $ident: Truth = Truth {
            status: $status,
            sig: &Signature {
                name: $name,
                aliases: &[],
                description: $description,
                flags: &[],
                columns: &[],
                input: InputMode::None,
                placement: Placement::SoleStage,
                tx: TxPolicy::Skip,
                strict_options: false,
            },
        };
    };
}

truth!(TRUE, "true", 0, "Return a successful status");
truth!(FALSE, "false", 1, "Return an unsuccessful status");
truth!(COLON, ":", 0, "Do nothing, return a successful status");
