use shell_kernel::Session;
use shell_kernel::test_eval::{TestContext, TestError, run_test};
use shell_value::{Status, Value};

use super::common::sole_stage_only;
use crate::builtin::{Builtin, Placement, Run, Signature, TxPolicy};
use crate::sink::Sink;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Test,
    Bracket,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Test => "test",
            Kind::Bracket => "[",
        }
    }
}

pub(super) struct TestCmd {
    kind: Kind,
    sig: &'static Signature,
}

impl Builtin for TestCmd {
    fn signature(&self) -> &'static Signature {
        self.sig
    }

    fn run(&self, _session: &mut Session, _args: &[String], _input: Value) -> Run {
        Err(sole_stage_only(self.sig))
    }

    fn run_alone(&self, session: &mut Session, args: &[String], sink: &Sink) -> Status {
        let tested = match self.kind {
            Kind::Test => args,
            Kind::Bracket => match args.split_last() {
                Some((last, init)) if last == "]" => init,
                _ => {
                    sink.stderr_line("koa: [: missing `]'");
                    return Status::USAGE;
                }
            },
        };
        let var_is_set = |name: &str| session.vars.is_set(name);
        let option_is_set = |name: &str| match name {
            "errexit" => session.options.errexit,
            "noglob" => session.options.noglob,
            "nounset" => session.options.nounset,
            "pipefail" => session.options.pipefail,
            _ => false,
        };
        let ctx = TestContext {
            cwd: &session.cwd,
            var_is_set: &var_is_set,
            option_is_set: &option_is_set,
        };
        match run_test(tested, &ctx) {
            Ok(ok) => Status::from_success(ok),
            Err(err) => {
                sink.stderr_line(&format!(
                    "koa: {}: {}",
                    self.kind.name(),
                    error_message(&err)
                ));
                Status::USAGE
            }
        }
    }
}

fn error_message(err: &TestError) -> String {
    match err {
        TestError::IntegerExpected(operand) => format!("{operand}: integer expected"),
        TestError::UnknownOperator(op) => format!("{op}: unknown operator"),
        TestError::MissingArgument(op) => format!("{op}: missing argument"),
        TestError::TooManyArguments => "too many arguments".to_string(),
    }
}

static TEST_SIG: Signature = Signature {
    name: "test",
    description: "Check file types, compare strings and numbers",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

static BRACKET_SIG: Signature = Signature {
    name: "[",
    description: "Check file types, compare strings and numbers",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

pub(super) static TEST: TestCmd = TestCmd {
    kind: Kind::Test,
    sig: &TEST_SIG,
};

pub(super) static BRACKET: TestCmd = TestCmd {
    kind: Kind::Bracket,
    sig: &BRACKET_SIG,
};
