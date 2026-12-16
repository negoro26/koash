use shell_kernel::Session;
use shell_syntax::ast::Name;
use shell_value::{StructuredDiagnostic, Value};

use super::common::usage_error;
use super::fs_ops::fail;
use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Getopts;

static SIGNATURE: Signature = Signature {
    name: "getopts",
    aliases: &[],
    description: "Parse option characters from the positional parameters",
    flags: &[],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

const POS_VAR: &str = "KOA_GETOPTS_POS";

struct Names {
    target: Name,
    optind: Name,
    optarg: Name,
    pos: Name,
}

struct Ctx<'a> {
    chars: &'a str,
    silent: bool,
    words: &'a [String],
    optind: usize,
    names: Names,
}

impl Builtin for Getopts {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let (Some(optstring), Some(name_word)) = (args.first(), args.get(1)) else {
            return Err(usage_error(
                "getopts: optstring and name are required",
                "getopts optstring name [arg ...]",
            ));
        };
        if optstring.starts_with('-') {
            return Err(usage_error(
                format!("getopts: {optstring}: invalid option"),
                "getopts optstring name [arg ...]",
            ));
        }
        let target = match Name::parse(name_word) {
            Some(name) => name,
            None => {
                fail(
                    session,
                    "E_GETOPTS",
                    format!("getopts: `{name_word}': not a valid identifier"),
                );
                return Ok(Value::Empty);
            }
        };
        let (Some(optind), Some(optarg), Some(pos)) = (
            Name::parse("OPTIND"),
            Name::parse("OPTARG"),
            Name::parse(POS_VAR),
        ) else {
            return Ok(Value::Empty);
        };

        let words: Vec<String> = if args.len() > 2 {
            args[2..].to_vec()
        } else {
            session.vars.positional().to_vec()
        };
        let silent = optstring.starts_with(':');
        let chars = optstring.strip_prefix(':').unwrap_or(optstring);
        let mut optind_value = session
            .vars
            .get_scalar("OPTIND")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1)
            .max(1);

        let mut pos_at = session
            .vars
            .get_scalar(POS_VAR)
            .and_then(|v| v.parse::<usize>().ok());
        if pos_at.is_some_and(|p| p >= 1)
            && !words
                .get(optind_value - 1)
                .is_some_and(|word| pos_at.is_some_and(|p| p < word.len()))
        {
            pos_at = None;
            let _ = session.vars.unset(&pos);
        }

        if optind_value > words.len() {
            optind_value = words.len() + 1;
            return end_of_options(session, &target, &optind, optind_value);
        }
        let word = words[optind_value - 1].clone();

        let ctx = Ctx {
            chars,
            silent,
            words: &words,
            optind: optind_value,
            names: Names {
                target,
                optind,
                optarg,
                pos,
            },
        };
        if let Some(at) = pos_at {
            return step(session, &ctx, &word, at);
        }
        if word.len() <= 1 || !word.starts_with('-') {
            return end_of_options(session, &ctx.names.target, &ctx.names.optind, ctx.optind);
        }
        if word == "--" {
            return end_of_options(
                session,
                &ctx.names.target,
                &ctx.names.optind,
                ctx.optind + 1,
            );
        }
        step(session, &ctx, &word, 1)
    }
}

fn step(
    session: &mut Session,
    ctx: &Ctx<'_>,
    word: &str,
    at: usize,
) -> Result<Value, StructuredDiagnostic> {
    let c = word.as_bytes()[at];
    let found = ctx.chars.as_bytes().iter().position(|&b| b == c);
    let needs_arg = found.is_some_and(|i| ctx.chars.as_bytes().get(i + 1) == Some(&b':'));
    match (found, needs_arg) {
        (None, _) => {
            set_var(session, &ctx.names.target, "?".to_string());
            if ctx.silent {
                set_var(session, &ctx.names.optarg, (c as char).to_string());
            } else {
                set_var(session, &ctx.names.optarg, String::new());
                session.report(StructuredDiagnostic::new(
                    "W_GETOPTS",
                    format!("getopts: illegal option -- {}", c as char),
                    None,
                    None,
                ));
            }
            advance(session, ctx, word, at);
        }
        (Some(_), false) => {
            set_var(session, &ctx.names.target, (c as char).to_string());
            set_var(session, &ctx.names.optarg, String::new());
            advance(session, ctx, word, at);
        }
        (Some(_), true) => {
            let rest = &word[at + 1..];
            if !rest.is_empty() {
                set_var(session, &ctx.names.target, (c as char).to_string());
                set_var(session, &ctx.names.optarg, rest.to_string());
                set_var(session, &ctx.names.optind, (ctx.optind + 1).to_string());
                let _ = session.vars.unset(&ctx.names.pos);
            } else if ctx.optind < ctx.words.len() {
                set_var(session, &ctx.names.target, (c as char).to_string());
                set_var(session, &ctx.names.optarg, ctx.words[ctx.optind].clone());
                set_var(session, &ctx.names.optind, (ctx.optind + 2).to_string());
                let _ = session.vars.unset(&ctx.names.pos);
            } else if ctx.silent {
                set_var(session, &ctx.names.target, ":".to_string());
                set_var(session, &ctx.names.optarg, (c as char).to_string());
                set_var(session, &ctx.names.optind, (ctx.optind + 1).to_string());
                let _ = session.vars.unset(&ctx.names.pos);
            } else {
                set_var(session, &ctx.names.target, "?".to_string());
                set_var(session, &ctx.names.optarg, String::new());
                session.report(StructuredDiagnostic::new(
                    "W_GETOPTS",
                    format!("getopts: option requires an argument -- {}", c as char),
                    None,
                    None,
                ));
                set_var(session, &ctx.names.optind, (ctx.optind + 1).to_string());
                let _ = session.vars.unset(&ctx.names.pos);
            }
        }
    }
    Ok(Value::Empty)
}

fn end_of_options(
    session: &mut Session,
    target: &Name,
    optind: &Name,
    optind_value: usize,
) -> Result<Value, StructuredDiagnostic> {
    set_var(session, target, "?".to_string());
    set_var(session, optind, optind_value.to_string());
    fail(
        session,
        "E_GETOPTS_END",
        "getopts: end of options".to_string(),
    );
    Ok(Value::Empty)
}

fn advance(session: &mut Session, ctx: &Ctx<'_>, word: &str, at: usize) {
    if at + 1 < word.len() {
        set_var(session, &ctx.names.pos, (at + 1).to_string());
    } else {
        set_var(session, &ctx.names.optind, (ctx.optind + 1).to_string());
        let _ = session.vars.unset(&ctx.names.pos);
    }
}

fn set_var(session: &mut Session, name: &Name, value: String) {
    let _ = session.vars.set_scalar(name, value);
}
