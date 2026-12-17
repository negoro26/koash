use shell_kernel::Session;
use shell_kernel::options::{OptionId, Scope};
use shell_value::Status;

use crate::builtin::{Placement, Signature, TxPolicy, alone};
use crate::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "shopt",
    description: "Set (-s), unset (-u) or query (-q) shell options; dotglob, globstar and nullglob are supported",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(Shopt, &SIGNATURE, shopt_alone);

fn row(session: &Session, id: OptionId) -> String {
    let state = if session.options.get(id) { "on" } else { "off" };
    format!("{:<20}\t{state}\n", id.def().name)
}

fn shopt_alone(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    let (mode, names) = match args.split_first() {
        Some((flag, names)) if matches!(flag.as_str(), "-s" | "-u" | "-q") => {
            (flag.as_str(), names)
        }
        _ => ("", args),
    };
    let mut listing = String::new();
    if names.is_empty() && mode != "-q" {
        for id in OptionId::all(Scope::Shopt) {
            let on = session.options.get(id);
            if match mode {
                "-s" => on,
                "-u" => !on,
                _ => true,
            } {
                listing.push_str(&row(session, id));
            }
        }
        sink.stdout(listing.into_bytes());
        return Status::OK;
    }
    let mut status = Status::OK;
    for name in names {
        let Some(id) = OptionId::find(name, Scope::Shopt) else {
            sink.stderr_line(&format!("koa: shopt: {name}: invalid shell option name"));
            status = Status::FAILURE;
            continue;
        };
        match mode {
            "-s" => session.options.set(id, true),
            "-u" => session.options.set(id, false),
            "-q" => status = status.max(Status::from_success(session.options.get(id))),
            _ => {
                status = status.max(Status::from_success(session.options.get(id)));
                listing.push_str(&row(session, id));
            }
        }
    }
    sink.stdout(listing.into_bytes());
    status
}
