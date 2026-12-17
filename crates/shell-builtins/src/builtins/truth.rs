use shell_kernel::Session;
use shell_value::{Status, Value};

use super::common::sole_stage_only;
use crate::builtin::{Builtin, Placement, Run, Signature, TxPolicy};
use crate::sink::Sink;

pub(super) struct Truth {
    status: Status,
    sig: &'static Signature,
}

impl Builtin for Truth {
    fn signature(&self) -> &'static Signature {
        self.sig
    }

    fn run(&self, _session: &mut Session, _args: &[String], _input: Value) -> Run {
        Err(sole_stage_only(self.sig))
    }

    fn run_alone(&self, _session: &mut Session, _args: &[String], _sink: &Sink) -> Status {
        self.status
    }
}

macro_rules! truth {
    ($ident:ident, $name:literal, $status:expr, $description:literal) => {
        pub(super) static $ident: Truth = Truth {
            status: $status,
            sig: &Signature {
                name: $name,
                description: $description,
                placement: Placement::SoleStage,
                tx: TxPolicy::Skip,
                ..Signature::BASE
            },
        };
    };
}

truth!(TRUE, "true", Status::OK, "Return a successful status");
truth!(
    FALSE,
    "false",
    Status::FAILURE,
    "Return an unsuccessful status"
);
truth!(
    COLON,
    ":",
    Status::OK,
    "Do nothing, return a successful status"
);
