use std::path::PathBuf;

use shell_core::value::Status;
use shell_core::{Endpoint, Flow, Session};

use crate::alone;
use shell_core::exec::builtin::{Placement, Registry, Signature, TxPolicy};
use shell_core::exec::diagnostics::syntax_error_line;
use shell_core::exec::pipeline::{run_parsed, warn};
use shell_core::exec::sink::Sink;
use shell_core::exec::stages::read_endpoint;
use shell_core::exec::traps;

static SIGNATURE: Signature = Signature {
    name: "source",
    aliases: &["."],
    description: "Run a file as shell code in this shell, with optional positional arguments",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(Source, &SIGNATURE, run_source, registry);

fn run_source(
    session: &mut Session,
    args: &[String],
    sink: &Sink,
    registry: &'static dyn Registry,
) -> Status {
    let Some(file) = args.first() else {
        sink.stderr_line("koa: source: filename argument required");
        return Status::USAGE;
    };
    let status = source_file(session, file, args, sink, registry);
    traps::fire_return(session, sink.terminal(), registry);
    status
}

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

fn descriptor(file: &str) -> Option<u32> {
    match file {
        "/dev/stdin" => Some(0),
        _ => file.strip_prefix("/dev/fd/")?.parse().ok(),
    }
}

fn source_file(
    session: &mut Session,
    file: &str,
    args: &[String],
    sink: &Sink,
    registry: &'static dyn Registry,
) -> Status {
    let path = locate(session, file);
    let held = descriptor(file).and_then(|fd| session.fds.get(fd));
    let read = match held {
        Some(endpoint) if !matches!(endpoint, Endpoint::Closed) => read_endpoint(endpoint, None),
        _ => std::fs::read(&path),
    };
    let bytes = match read {
        Ok(bytes) => bytes,
        Err(e) => {
            sink.stderr_line(&format!("koa: {file}: {}", super::fs_ops::describe(&e)));
            return Status::FAILURE;
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let program = match session.parse_whole(&text) {
        Ok(program) => program,
        Err(err) => {
            sink.stderr_line(&syntax_error_line(file, &text, &err));
            return Status::USAGE;
        }
    };
    let saved = (args.len() > 1).then(|| session.vars.replace_positional(args[1..].to_vec()));
    session.begin_call();
    if path == session.cwd.join(file) {
        session.vars.push_source(file);
    } else {
        session.vars.push_source(&path.to_string_lossy());
    }
    warn(session, &program, sink.terminal());
    let withheld = traps::enter_source(session);
    let flow =
        session.trace_deeper(|s| run_parsed(s, &program, 1, sink.terminal(), registry, false));
    traps::resume(session, withheld);
    session.vars.pop_frame();
    session.end_call();
    if let Some(saved) = saved {
        session.vars.set_positional(saved);
    }
    if !matches!(flow, Flow::Next | Flow::Return) {
        session.request_flow(flow);
    }
    session.last_status
}
