use shell_core::Session;
use shell_core::state::options::{OptionId, Options, Scope};
use shell_core::value::{Code, Status, StructuredDiagnostic};

use crate::alone;
use shell_core::exec::builtin::{Placement, Signature, TxPolicy};
use shell_core::exec::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "shopt",
    description: "Set (-s), unset (-u), query (-q) or print (-p) shell options; an option koa does not implement can only stay at its default",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(Shopt, &SIGNATURE, shopt_alone);

const USAGE: &str = "shopt: usage: shopt [-pqsu] [-o] [optname ...]";

#[derive(Default)]
struct Flags {
    print: bool,
    quiet: bool,
    set: bool,
    unset: bool,
    set_options: bool,
}

fn parse_flags(args: &[String]) -> Result<(Flags, &[String]), String> {
    let mut flags = Flags::default();
    for (at, arg) in args.iter().enumerate() {
        if arg == "--" {
            return Ok((flags, &args[at + 1..]));
        }
        let Some(letters) = arg.strip_prefix('-').filter(|l| !l.is_empty()) else {
            return Ok((flags, &args[at..]));
        };
        for letter in letters.chars() {
            match letter {
                'p' => flags.print = true,
                'q' => flags.quiet = true,
                's' => flags.set = true,
                'u' => flags.unset = true,
                'o' => flags.set_options = true,
                _ => return Err(format!("{arg}: invalid option")),
            }
        }
    }
    Ok((flags, &[]))
}

fn line(flags: &Flags, session: &Session, id: OptionId, listing_all: bool) -> String {
    let name = id.def().name;
    let on = session.options.get(id);
    match (flags.print, flags.set_options) {
        (true, false) => format!("shopt -{} {name}\n", if on { 's' } else { 'u' }),
        (true, true) => format!("set {}o {name}\n", if on { '-' } else { '+' }),
        (false, true) if listing_all => {
            format!("{name:<15}\t{}\n", if on { "on" } else { "off" })
        }
        (false, _) => format!("{name:<20}\t{}\n", if on { "on" } else { "off" }),
    }
}

fn refusal(name: &str, on: bool) -> StructuredDiagnostic {
    StructuredDiagnostic::new(
        Code::Unsupported,
        format!(
            "shopt: {name}: koa does not implement this option, so it cannot be turned {}",
            if on { "on" } else { "off" }
        ),
        None,
        Some("only the option's default state is accepted".to_string()),
    )
}

fn shopt_alone(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    let (flags, names) = match parse_flags(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            sink.stderr_line(&format!("koa: shopt: {message}"));
            sink.stderr_line(&format!("koa: {USAGE}"));
            return Status::USAGE;
        }
    };
    if flags.set && flags.unset {
        sink.stderr_line("koa: shopt: cannot set and unset shell options simultaneously");
        return Status::FAILURE;
    }
    let scope = if flags.set_options {
        Scope::Set
    } else {
        Scope::Shopt
    };
    let mut out = String::new();
    let mut status = Status::OK;
    if names.is_empty() {
        for id in OptionId::all(scope) {
            let on = session.options.get(id);
            let wanted = match (flags.set, flags.unset) {
                (true, _) => on,
                (_, true) => !on,
                _ => true,
            };
            if wanted && !flags.quiet {
                out.push_str(&line(&flags, session, id, true));
            }
        }
        sink.stdout(out.into_bytes());
        return status;
    }
    for name in names {
        let Some(id) = OptionId::find(name, scope) else {
            let kind = if flags.set_options {
                "invalid option name"
            } else {
                "invalid shell option name"
            };
            sink.stderr_line(&format!("koa: shopt: {name}: {kind}"));
            status = Status::FAILURE;
            continue;
        };
        if flags.set || flags.unset {
            if Options::can_set(id, flags.set) {
                session.options.set(id, flags.set);
            } else {
                sink.diag(&refusal(name, flags.set));
                status = Status::FAILURE;
            }
            continue;
        }
        if !session.options.get(id) {
            status = Status::FAILURE;
        }
        if !flags.quiet {
            out.push_str(&line(&flags, session, id, false));
        }
    }
    sink.stdout(out.into_bytes());
    status
}
