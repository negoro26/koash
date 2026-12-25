use shell_core::value::{Code, Status, StructuredDiagnostic, Value};
use shell_core::{GetoptsCursor, Session};
use shell_syntax::ast::Name;

use super::common::usage_error;
use super::fs_ops::fail;
use crate::simple;
use shell_core::exec::builtin::{Run, Signature, TxPolicy};

static SIGNATURE: Signature = Signature {
    name: "getopts",
    description: "Parse option characters from the positional parameters",
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

simple!(Getopts, &SIGNATURE, run_getopts);

struct Names {
    target: Name,
    optind: Name,
    optarg: Name,
}

enum Resume {
    Fresh,
    Inside(usize),
}

struct Ctx<'a> {
    chars: &'a str,
    silent: bool,
    words: &'a [String],
    optind: usize,
    names: Names,
}

fn run_getopts(session: &mut Session, args: &[String]) -> Run {
    let args = match args {
        [dashes, rest @ ..] if dashes == "--" => rest,
        _ => args,
    };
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
                Code::Getopts,
                format!("getopts: `{name_word}': not a valid identifier"),
            );
            return Ok(Value::Empty);
        }
    };
    let (Some(optind), Some(optarg)) = (Name::parse("OPTIND"), Name::parse("OPTARG")) else {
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
    set_var(session, &optind, optind_value.to_string());

    if optind_value > words.len() {
        optind_value = words.len() + 1;
        return end_of_options(session, &target, &optind, optind_value);
    }
    let word = words[optind_value - 1].clone();
    let resume = match session.vars.getopts_cursor() {
        Some(cursor) if cursor.optind == optind_value && cursor.offset < word.len() => {
            Resume::Inside(cursor.offset)
        }
        _ => Resume::Fresh,
    };

    let ctx = Ctx {
        chars,
        silent,
        words: &words,
        optind: optind_value,
        names: Names {
            target,
            optind,
            optarg,
        },
    };
    if let Resume::Inside(at) = resume {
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

fn step(
    session: &mut Session,
    ctx: &Ctx<'_>,
    word: &str,
    at: usize,
) -> Result<Value, StructuredDiagnostic> {
    let c = word.as_bytes()[at];
    let chars = ctx.chars.as_bytes();
    let found = chars.iter().position(|&b| b == c);
    let needs_arg = found.is_some_and(|i| chars.get(i + 1) == Some(&b':'));
    let ch = (c as char).to_string();
    match (found, needs_arg) {
        (None, _) => {
            if !ctx.silent {
                warn(session, format!("getopts: illegal option -- {ch}"));
            }
            emit(session, ctx, "?", if ctx.silent { &ch } else { "" });
            advance(session, ctx, word, at);
        }
        (Some(_), false) => {
            emit(session, ctx, &ch, "");
            advance(session, ctx, word, at);
        }
        (Some(_), true) => {
            let rest = &word[at + 1..];
            if !rest.is_empty() {
                emit(session, ctx, &ch, rest);
                consume(session, ctx, ctx.optind + 1);
            } else if ctx.optind < ctx.words.len() {
                emit(session, ctx, &ch, &ctx.words[ctx.optind]);
                consume(session, ctx, ctx.optind + 2);
            } else if ctx.silent {
                emit(session, ctx, ":", &ch);
                consume(session, ctx, ctx.optind + 1);
            } else {
                warn(
                    session,
                    format!("getopts: option requires an argument -- {ch}"),
                );
                emit(session, ctx, "?", "");
                consume(session, ctx, ctx.optind + 1);
            }
        }
    }
    Ok(Value::Empty)
}

fn emit(session: &mut Session, ctx: &Ctx<'_>, target: &str, optarg: &str) {
    set_var(session, &ctx.names.target, target.to_string());
    set_var(session, &ctx.names.optarg, optarg.to_string());
}

fn consume(session: &mut Session, ctx: &Ctx<'_>, optind: usize) {
    set_var(session, &ctx.names.optind, optind.to_string());
    session.vars.set_getopts_cursor(None);
}

fn warn(session: &mut Session, message: String) {
    session.report(StructuredDiagnostic::new(
        Code::GetoptsWarning,
        message,
        None,
        None,
    ));
}

fn end_of_options(
    session: &mut Session,
    target: &Name,
    optind: &Name,
    optind_value: usize,
) -> Result<Value, StructuredDiagnostic> {
    set_var(session, target, "?".to_string());
    set_var(session, optind, optind_value.to_string());
    session.report_status(Status::FAILURE);
    Ok(Value::Empty)
}

fn advance(session: &mut Session, ctx: &Ctx<'_>, word: &str, at: usize) {
    if at + 1 < word.len() {
        session.vars.set_getopts_cursor(Some(GetoptsCursor {
            optind: ctx.optind,
            offset: at + 1,
        }));
    } else {
        consume(session, ctx, ctx.optind + 1);
    }
}

fn set_var(session: &mut Session, name: &Name, value: String) {
    let _ = session.vars.set_scalar(name, value);
}
