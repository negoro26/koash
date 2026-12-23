use std::fmt::Write as _;

use shell_core::Session;
use shell_core::value::Status;

use crate::alone;
use shell_core::exec::builtin::{Placement, Signature, TxPolicy};
use shell_core::exec::quote::{Quote, quote};
use shell_core::exec::sink::Sink;
use shell_core::exec::traps::EXIT;

static SIGNATURE: Signature = Signature {
    name: "trap",
    description: "Run a command when the shell exits (EXIT) or a command fails (ERR)",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(Trap, &SIGNATURE, run_trap);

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

fn display_name(name: &str) -> String {
    if matches!(name, EXIT | "ERR" | "DEBUG" | "RETURN") {
        name.to_string()
    } else {
        format!("SIG{name}")
    }
}

fn listing(session: &Session) -> String {
    let mut out = String::new();
    for (name, command) in &session.traps {
        let _ = writeln!(
            out,
            "trap -- {} {}",
            quote(command, Quote::Single),
            display_name(name)
        );
    }
    out
}

fn run_trap(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    match args {
        [dashes, rest @ ..] if dashes == "--" => set_traps(session, rest, sink),
        [flag, specs @ ..] if flag == "-p" => {
            let specs = match specs {
                [dashes, rest @ ..] if dashes == "--" => rest,
                _ => specs,
            };
            print_traps(session, specs, sink)
        }
        [flag] if flag == "-l" => {
            sink.stdout(format!("{}\n", SIGNALS.join(" ")).into_bytes());
            Status::OK
        }
        _ => set_traps(session, args, sink),
    }
}

fn print_traps(session: &Session, specs: &[String], sink: &Sink) -> Status {
    if specs.is_empty() {
        sink.stdout(listing(session).into_bytes());
        return Status::OK;
    }
    let mut out = String::new();
    let mut status = Status::OK;
    for spec in specs {
        let Some(name) = canonical(spec) else {
            sink.stderr_line(&format!("koa: trap: {spec}: invalid signal specification"));
            status = Status::FAILURE;
            continue;
        };
        if let Some(command) = session.traps.get(&name) {
            let _ = writeln!(
                out,
                "trap -- {} {}",
                quote(command, Quote::Single),
                display_name(&name)
            );
        }
    }
    sink.stdout(out.into_bytes());
    status
}

fn set_traps(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    if args.is_empty() {
        sink.stdout(listing(session).into_bytes());
        return Status::OK;
    }
    let (action, specs) = match args {
        [only] if canonical(only).is_some() => (None, args),
        [action, specs @ ..] => (Some(action.as_str()), specs),
        _ => return Status::OK,
    };
    let mut status = Status::OK;
    for spec in specs {
        let Some(name) = canonical(spec) else {
            sink.stderr_line(&format!("koa: trap: {spec}: invalid signal specification"));
            status = Status::FAILURE;
            continue;
        };
        if !session.interactive() && session.ignored_on_entry.contains(&name) {
            continue;
        }
        match action {
            None | Some("-") => {
                session.traps.remove(&name);
            }
            Some(command) => {
                if name == "DEBUG" && !command.is_empty() {
                    sink.stderr_line(
                        "koa: W_UNSUPPORTED: trap: DEBUG not implemented, the command never runs",
                    );
                }
                session.traps.insert(name, command.to_string());
            }
        }
    }
    status
}
