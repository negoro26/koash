use shell_kernel::Session;
use shell_value::Value;

use super::common::sole_stage_only;
use crate::builtin::{Builtin, Placement, Run, Signature, TxPolicy};
use crate::sink::Sink;

pub(super) struct Truth {
    status: i32,
    sig: &'static Signature,
}

impl Builtin for Truth {
    fn signature(&self) -> &'static Signature {
        self.sig
    }

    fn run(&self, _session: &mut Session, _args: &[String], _input: Value) -> Run {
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
            sig: &Signature::new(
                $name,
                $description,
                &[],
                &[],
                Placement::SoleStage,
                TxPolicy::Skip,
                false,
            ),
        };
    };
}

truth!(TRUE, "true", 0, "Return a successful status");
truth!(FALSE, "false", 1, "Return an unsuccessful status");
truth!(COLON, ":", 0, "Do nothing, return a successful status");
