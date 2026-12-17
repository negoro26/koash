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
    ($ident:ident, $name:literal, $success:literal, $description:literal) => {
        pub(super) static $ident: Truth = Truth {
            status: Status::from_success($success),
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

truth!(TRUE, "true", true, "Return a successful status");
truth!(FALSE, "false", false, "Return an unsuccessful status");
truth!(COLON, ":", true, "Do nothing, return a successful status");
