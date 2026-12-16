use shell_kernel::{Session, find_executable};
use shell_value::{StructuredDiagnostic, Value};

use super::common::sole_stage_only;
use super::lookup;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};
use crate::sink::Sink;

pub(super) struct Command;

static SIGNATURE: Signature = Signature {
    name: "command",
    aliases: &[],
    description: "Run a command without function lookup, or describe how a name resolves (-v, -V)",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    strict_options: false,
};

fn describe(session: &Session, name: &str, verbose: bool) -> Option<String> {
    let (terse, long) = if let Some(value) = session.aliases.get(name) {
        (
            format!("alias {name}='{}'", value.replace('\'', "'\\''")),
            format!("{name} is aliased to `{value}'"),
        )
    } else if session.function(name).is_some() {
        (name.to_string(), format!("{name} is a function"))
    } else if lookup(name).is_some() || crate::INTERPRETER_BUILTINS.contains(&name) {
        (name.to_string(), format!("{name} is a shell builtin"))
    } else {
        let path = find_executable(session, name)?
            .to_string_lossy()
            .into_owned();
        (path.clone(), format!("{name} is {path}"))
    };
    Some(if verbose { long } else { terse })
}

impl Builtin for Command {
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
            return 2;
        }
        let mut status = 0;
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
                    status = 1;
                }
            }
        }
        sink.stdout(out.into_bytes());
        status
    }
}
