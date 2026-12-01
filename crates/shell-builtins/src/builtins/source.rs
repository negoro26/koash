use std::path::PathBuf;

use shell_kernel::{FlowControl, Session};
use shell_value::{StructuredDiagnostic, Value};

use super::common::resolve_path;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};
use crate::pipeline::run_program;
use crate::sink::Sink;

pub(super) struct Source;

static SIGNATURE: Signature = Signature {
    name: "source",
    aliases: &["."],
    description: "Execute commands from a file in the current shell environment",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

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
        Ok(Value::Empty)
    }
}

fn find_source_file(session: &Session, name: &str) -> PathBuf {
    if name.contains('/') {
        return resolve_path(session, name);
    }
    if let Some(path_env) = session.env.get("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    resolve_path(session, name)
}

pub(crate) fn run_source(session: &mut Session, args: &[String], sink: &Sink) -> i32 {
    let Some((filename, rest)) = args.split_first() else {
        sink.stderr_line("koa: source: filename argument required");
        return 2;
    };
    let path = find_source_file(session, filename);
    let src = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            sink.diag(&StructuredDiagnostic::from_io("E_SOURCE", &e, None));
            return 1;
        }
    };
    session.record_read(&path);
    let program = match session.parse(&src) {
        Ok(p) => p,
        Err(e) => {
            sink.diag(&e.into());
            return 2;
        }
    };
    let pushed = !rest.is_empty();
    if pushed {
        session.push_frame(rest.to_vec());
    }
    session.source_depth += 1;
    let mut status = run_program(session, &program, sink);
    session.source_depth = session.source_depth.saturating_sub(1);
    if let Some(FlowControl::Return(code)) = session.flow_control {
        session.flow_control = None;
        status = code;
    }
    if pushed {
        session.pop_frame();
    }
    status
}
