use std::fmt::Write as _;

use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use super::common::sole_stage_only;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};
use crate::expand::shell_quote;
use crate::sink::Sink;
use crate::traps::EXIT;

pub(super) struct Trap;

static SIGNATURE: Signature = Signature {
    name: "trap",
    aliases: &[],
    description: "Run a command when the shell exits (EXIT) or a command fails (ERR)",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    strict_options: false,
};

const SIGNALS: [&str; 22] = [
    "HUP", "INT", "QUIT", "ILL", "TRAP", "ABRT", "BUS", "FPE", "KILL", "USR1", "SEGV", "USR2",
    "PIPE", "ALRM", "TERM", "STKFLT", "CHLD", "CONT", "STOP", "TSTP", "TTIN", "TTOU",
];

fn canonical(spec: &str) -> Option<String> {
    let upper = spec.to_ascii_uppercase();
    let name = upper.strip_prefix("SIG").unwrap_or(&upper);
    match name {
        "EXIT" | "0" => Some(EXIT.to_string()),
        "ERR" | "DEBUG" | "RETURN" => Some(name.to_string()),
        _ => match name.parse::<usize>() {
            Ok(n) if (1..=SIGNALS.len()).contains(&n) => Some(SIGNALS[n - 1].to_string()),
            _ => SIGNALS.contains(&name).then(|| name.to_string()),
        },
    }
}

fn listing(session: &Session) -> String {
    let mut out = String::new();
    for (name, command) in &session.traps {
        let _ = writeln!(out, "trap -- {} {name}", shell_quote(command));
    }
    out
}

impl Builtin for Trap {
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
        let args = match args.first().map(String::as_str) {
            Some("--") => &args[1..],
            _ => args,
        };
        match args {
            [] => {
                sink.stdout(listing(session).into_bytes());
                return 0;
            }
            [flag] if flag == "-p" => {
                sink.stdout(listing(session).into_bytes());
                return 0;
            }
            [flag] if flag == "-l" => {
                sink.stdout(format!("{}\n", SIGNALS.join(" ")).into_bytes());
                return 0;
            }
            _ => {}
        }
        let (action, specs) = match args {
            [only] if canonical(only).is_some() => (None, args),
            [action, specs @ ..] => (Some(action.as_str()), specs),
            [] => return 0,
        };
        let mut status = 0;
        for spec in specs {
            let Some(name) = canonical(spec) else {
                sink.stderr_line(&format!("koa: trap: {spec}: invalid signal specification"));
                status = 1;
                continue;
            };
            match action {
                None | Some("-") => {
                    session.traps.remove(&name);
                }
                Some(command) => {
                    session.traps.insert(name, command.to_string());
                }
            }
        }
        status
    }
}
