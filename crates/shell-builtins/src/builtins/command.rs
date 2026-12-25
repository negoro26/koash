use shell_core::Session;
use shell_core::value::Status;

use super::declare::definition;
use super::type_::{Resolved, resolve};
use crate::alone;
use shell_core::exec::builtin::{Placement, Signature, TxPolicy};
use shell_core::exec::quote::{Quote, quote};
use shell_core::exec::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "command",
    description: "Run a command without function lookup, or describe how a name resolves (-v, -V)",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(Command, &SIGNATURE, run_command);

fn describe(session: &Session, name: &str, verbose: bool) -> Option<String> {
    let (terse, long) = match resolve(session, name)? {
        Resolved::Alias(value) => (
            format!("alias {name}={}", quote(value, Quote::Single)),
            format!("{name} is aliased to `{value}'"),
        ),
        Resolved::Function(function) => (
            name.to_string(),
            format!("{name} is a function\n{}", definition(name, function)),
        ),
        Resolved::Keyword => (name.to_string(), format!("{name} is a shell keyword")),
        Resolved::Builtin => (name.to_string(), format!("{name} is a shell builtin")),
        Resolved::External(path) => {
            let path = path.to_string_lossy().into_owned();
            (path.clone(), format!("{name} is {path}"))
        }
    };
    Some(if verbose { long } else { terse })
}

fn run_command(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    let mut verbose = false;
    let mut describing = false;
    let mut rest = args;
    while let Some((flag, tail)) = rest.split_first() {
        match flag.as_str() {
            "-v" => describing = true,
            "-V" => {
                describing = true;
                verbose = true;
            }
            "-p" => {}
            "--" => {
                rest = tail;
                break;
            }
            _ => break,
        }
        rest = tail;
    }
    if !describing {
        sink.stderr_line(
            "koa: command: usage: command [-p] name [arg ...] | command -v|-V name ...",
        );
        return Status::USAGE;
    }
    let mut status = Status::OK;
    let mut out = String::new();
    for name in rest {
        match describe(session, name, verbose) {
            Some(line) => {
                out.push_str(&line);
                out.push('\n');
            }
            None => {
                if verbose {
                    sink.stderr_line(&format!("koa: command: {name}: not found"));
                }
                status = Status::FAILURE;
            }
        }
    }
    sink.stdout(out.into_bytes());
    status
}
