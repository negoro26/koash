use shell_kernel::Session;

use crate::builtin::{Placement, Signature, TxPolicy, alone};
use crate::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "shopt",
    description: "Set (-s), unset (-u) or query (-q) shell options; dotglob and nullglob are supported",
    placement: Placement::SoleStage,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

alone!(Shopt, &SIGNATURE, shopt_alone);

const NAMES: [&str; 2] = ["dotglob", "nullglob"];

fn option<'a>(session: &'a mut Session, name: &str) -> Option<&'a mut bool> {
    match name {
        "dotglob" => Some(&mut session.options.dotglob),
        "nullglob" => Some(&mut session.options.nullglob),
        _ => None,
    }
}

fn shopt_alone(session: &mut Session, args: &[String], sink: &Sink) -> i32 {
    let (mode, names) = match args.split_first() {
        Some((flag, names)) if matches!(flag.as_str(), "-s" | "-u" | "-q") => {
            (flag.as_str(), names)
        }
        _ => ("", args),
    };
    let all = NAMES.map(String::from);
    let names = if names.is_empty() && mode.is_empty() {
        &all[..]
    } else {
        names
    };
    let mut status = 0;
    let mut listing = String::new();
    for name in names {
        let Some(slot) = option(session, name) else {
            sink.stderr_line(&format!("koa: shopt: {name}: invalid shell option name"));
            status = 1;
            continue;
        };
        match mode {
            "-s" => *slot = true,
            "-u" => *slot = false,
            "-q" => status |= i32::from(!*slot),
            _ => listing.push_str(&format!("{name}\t{}\n", if *slot { "on" } else { "off" })),
        }
    }
    sink.stdout(listing.into_bytes());
    status
}
