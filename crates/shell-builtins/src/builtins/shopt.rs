use shell_kernel::Session;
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

static OPTIONS: [(&str, bool); 59] = [
    ("array_expand_once", false),
    ("assoc_expand_once", false),
    ("autocd", false),
    ("bash_source_fullpath", false),
    ("cdable_vars", false),
    ("cdspell", false),
    ("checkhash", false),
    ("checkjobs", false),
    ("checkwinsize", true),
    ("cmdhist", true),
    ("compat31", false),
    ("compat32", false),
    ("compat40", false),
    ("compat41", false),
    ("compat42", false),
    ("compat43", false),
    ("compat44", false),
    ("complete_fullquote", true),
    ("direxpand", false),
    ("dirspell", false),
    ("dotglob", false),
    ("execfail", false),
    ("expand_aliases", false),
    ("extdebug", false),
    ("extglob", false),
    ("extquote", true),
    ("failglob", false),
    ("force_fignore", true),
    ("globasciiranges", true),
    ("globskipdots", true),
    ("globstar", true),
    ("gnu_errfmt", false),
    ("histappend", false),
    ("histreedit", false),
    ("histverify", false),
    ("hostcomplete", true),
    ("huponexit", false),
    ("inherit_errexit", false),
    ("interactive_comments", true),
    ("lastpipe", false),
    ("lithist", false),
    ("localvar_inherit", false),
    ("localvar_unset", false),
    ("login_shell", false),
    ("mailwarn", false),
    ("no_empty_cmd_completion", false),
    ("nocaseglob", false),
    ("nocasematch", false),
    ("noexpand_translation", false),
    ("nullglob", false),
    ("patsub_replacement", true),
    ("progcomp", true),
    ("progcomp_alias", false),
    ("promptvars", true),
    ("restricted_shell", false),
    ("shift_verbose", false),
    ("sourcepath", true),
    ("varredir_close", false),
    ("xpg_echo", false),
];

fn option_state(session: &Session, name: &str, default: bool) -> bool {
    match name {
        "dotglob" => session.options.dotglob,
        "globstar" => session.options.globstar,
        "nullglob" => session.options.nullglob,
        _ => default,
    }
}

fn set_option(session: &mut Session, name: &str, on: bool) {
    match name {
        "dotglob" => session.options.dotglob = on,
        "globstar" => session.options.globstar = on,
        "nullglob" => session.options.nullglob = on,
        _ => {}
    }
}

fn shopt_alone(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    let (mode, names) = match args.split_first() {
        Some((flag, names)) if matches!(flag.as_str(), "-s" | "-u" | "-q") => {
            (flag.as_str(), names)
        }
        _ => ("", args),
    };
    let mut status = Status::OK;
    let mut listing = String::new();
    if names.is_empty() && mode != "-q" {
        for (name, default) in OPTIONS {
            let on = option_state(session, name, default);
            if match mode {
                "-s" => on,
                "-u" => !on,
                _ => true,
            } {
                listing.push_str(&format!("{name:<20}\t{}\n", if on { "on" } else { "off" }));
            }
        }
        sink.stdout(listing.into_bytes());
        return Status::OK;
    }
    for name in names {
        let Some(default) = OPTIONS
            .iter()
            .find(|(option, _)| option == name)
            .map(|(_, default)| *default)
        else {
            sink.stderr_line(&format!("koa: shopt: {name}: invalid shell option name"));
            status = Status::FAILURE;
            continue;
        };
        match mode {
            "-s" => set_option(session, name, true),
            "-u" => set_option(session, name, false),
            "-q" => {
                status = status.max(Status::from_success(option_state(session, name, default)));
            }
            _ => {
                let on = option_state(session, name, default);
                status = status.max(Status::from_success(on));
                listing.push_str(&format!("{name:<20}\t{}\n", if on { "on" } else { "off" }));
            }
        }
    }
    sink.stdout(listing.into_bytes());
    status
}
