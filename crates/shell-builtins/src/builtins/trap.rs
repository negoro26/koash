use std::fmt::Write as _;

use shell_core::Session;
use shell_core::value::Status;

use super::common::letters;
use crate::alone;
use shell_core::exec::builtin::{Placement, Signature, TxPolicy};
use shell_core::exec::quote::{Quote, quote};
use shell_core::exec::sink::Sink;
use shell_core::exec::traps::EXIT;

static SIGNATURE: Signature = Signature {
    name: "trap",
    description: "Run a command on a signal, on exit (EXIT), after a failure (ERR) or before each command (DEBUG)",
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
    for (name, command) in session.traps.iter() {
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
    let (flags, rest) = match letters(args, "lpP") {
        Ok(parsed) => parsed,
        Err(flag) => {
            sink.stderr_line(&format!("koa: trap: -{flag}: invalid option"));
            sink.stderr_line("koa: trap: usage: trap [-Plp] [[action] signal_spec ...]");
            return Status::USAGE;
        }
    };
    if flags.contains('l') {
        sink.stdout(format!("{}\n", SIGNALS.join(" ")).into_bytes());
        return Status::OK;
    }
    if flags.contains('P') && rest.is_empty() {
        sink.stderr_line("koa: trap: -P requires at least one signal name");
        return Status::USAGE;
    }
    if flags.contains(['p', 'P']) {
        return print_traps(session, rest, flags.contains('P'), sink);
    }
    set_traps(session, rest, sink)
}

fn print_traps(session: &Session, specs: &[String], bare: bool, sink: &Sink) -> Status {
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
            if bare {
                let _ = writeln!(out, "{command}");
                continue;
            }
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
        let command = action.filter(|action| *action != "-");
        session.set_trap(&name, command.map(str::to_string));
    }
    status
}
