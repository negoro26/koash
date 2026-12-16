use std::path::PathBuf;

use shell_kernel::{Flow, Session};
use shell_value::{StructuredDiagnostic, Value};

use super::common::sole_stage_only;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};
use crate::diagnostics::syntax_error_line;
use crate::pipeline::run_parsed;
use crate::sink::Sink;

pub(super) struct Source;

static SIGNATURE: Signature = Signature {
    name: "source",
    aliases: &["."],
    description: "Run a file as shell code in this shell, with optional positional arguments",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    strict_options: false,
};

fn locate(session: &Session, file: &str) -> PathBuf {
    if !file.contains('/')
        && let Some(path) = session.vars.get_scalar("PATH")
        && let Some(found) = std::env::split_paths(path)
            .map(|dir| session.cwd.join(dir).join(file))
            .find(|candidate| candidate.is_file())
    {
        return found;
    }
    session.cwd.join(file)
}

impl Builtin for Source {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        _session: &mut Session,
        _args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        Err(sole_stage_only(&SIGNATURE))
    }

    fn run_alone(&self, session: &mut Session, args: &[String], sink: &Sink) -> i32 {
        let Some(file) = args.first() else {
            sink.stderr_line("koa: source: filename argument required");
            return 2;
        };
        let path = locate(session, file);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) => {
                sink.stderr_line(&format!("koa: {file}: {}", super::fs_ops::describe(&e)));
                return 1;
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        let program = match session.parse(&text) {
            Ok(program) => program,
            Err(err) => {
                sink.stderr_line(&syntax_error_line(file, &text, &err));
                return 2;
            }
        };
        let saved = (args.len() > 1).then(|| session.vars.replace_positional(args[1..].to_vec()));
        session.begin_call();
        let flow = run_parsed(session, &program, sink.mode());
        session.end_call();
        if let Some(saved) = saved {
            session.vars.set_positional(saved);
        }
        if !matches!(flow, Flow::Next | Flow::Return) {
            session.request_flow(flow);
        }
        session.last_status
    }
}
