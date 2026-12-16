use shell_kernel::Session;
use shell_kernel::test_eval::{TestContext, TestError, run_test};
use shell_value::{StructuredDiagnostic, Value};

use super::common::sole_stage_only;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};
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

    fn run(
        &self,
        _session: &mut Session,
        _args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        Err(sole_stage_only(self.sig))
    }

    fn run_alone(&self, session: &mut Session, args: &[String], sink: &Sink) -> i32 {
        let tested = match self.kind {
            Kind::Test => args,
            Kind::Bracket => match args.split_last() {
                Some((last, init)) if last == "]" => init,
                _ => {
                    sink.stderr_line("koa: [: missing `]'");
                    return 2;
                }
            },
        };
        let var_is_set = |name: &str| session.vars.is_set(name);
        let option_is_set = |name: &str| match name {
            "errexit" => session.errexit,
            "noglob" => session.noglob,
            "nounset" => session.nounset,
            "pipefail" => session.pipefail,
            _ => false,
        };
        let ctx = TestContext {
            cwd: &session.cwd,
            var_is_set: &var_is_set,
            option_is_set: &option_is_set,
        };
        match run_test(tested, &ctx) {
            Ok(true) => 0,
            Ok(false) => 1,
            Err(err) => {
                sink.stderr_line(&format!(
                    "koa: {}: {}",
                    self.kind.name(),
                    error_message(&err)
                ));
                2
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
    aliases: &[],
    description: "Check file types, compare strings and numbers",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    strict_options: false,
};

static BRACKET_SIG: Signature = Signature {
    name: "[",
    aliases: &[],
    description: "Check file types, compare strings and numbers",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    strict_options: false,
};

pub(super) static TEST: TestCmd = TestCmd {
    kind: Kind::Test,
    sig: &TEST_SIG,
};

pub(super) static BRACKET: TestCmd = TestCmd {
    kind: Kind::Bracket,
    sig: &BRACKET_SIG,
};
