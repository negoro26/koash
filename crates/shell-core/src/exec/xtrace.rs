use std::borrow::Cow;

use shell_syntax::ast::{ArrayElement, AssignValue, Assignment, Name, Word};

use super::expand::Expander;
use super::pipeline::{Ctx, failure};
use super::quote::{Quote, quote};
use super::sink::write_endpoint;
use crate::{Session, WriteFaults};

fn prefix(session: &mut Session, ctx: &Ctx<'_>) -> String {
    let Some(written) = session.vars.get_scalar("PS4").map(str::to_string) else {
        return String::new();
    };
    let ps4 = if written.contains(['$', '`', '\\']) {
        let line = session.vars.lineno();
        let pipestatus = session.vars.pipestatus();
        session.options.xtrace = false;
        let shown = Expander::new(session, ctx).prompt(&written);
        session.options.xtrace = true;
        session.vars.set_lineno(line);
        session.vars.restore_pipestatus(pipestatus);
        shown.unwrap_or_else(|err| {
            failure(session, ctx, &err, false);
            written
        })
    } else {
        written
    };
    let mut out = String::new();
    if let Some(first) = ps4.chars().next() {
        out.extend(std::iter::repeat_n(first, session.trace_depth as usize));
    }
    out.push_str(&ps4);
    out
}

#[cold]
#[inline(never)]
pub(crate) fn line(session: &mut Session, ctx: &Ctx<'_>, text: &str) {
    let mut out = prefix(session, ctx);
    out.push_str(text);
    out.push('\n');
    let chosen = session.vars.get_scalar("BASH_XTRACEFD");
    let chosen = chosen.and_then(|fd| session.fds.get(fd.parse().ok()?));
    if let Some(endpoint) = chosen.or_else(|| session.fds.get(2)) {
        let _ = write_endpoint(endpoint, out.into_bytes(), &WriteFaults::default());
    }
}

fn word(text: &str) -> String {
    if text.is_empty() {
        "''".to_string()
    } else {
        quote(text, Quote::Bare)
    }
}

pub(crate) fn operand(text: &str) -> &str {
    if text.is_empty() { "''" } else { text }
}

#[cold]
#[inline(never)]
pub(crate) fn command(
    session: &mut Session,
    ctx: &Ctx<'_>,
    env: &[(String, String)],
    argv: &[String],
) {
    for (name, value) in env {
        assigned(session, ctx, &format!("{name}="), value);
    }
    let words: Vec<String> = argv.iter().map(|arg| word(arg)).collect();
    line(session, ctx, &words.join(" "));
    if !matches!(argv[0].as_str(), "export" | "readonly") {
        return;
    }
    for arg in &argv[1..] {
        if let Some((name, value)) = arg.split_once('=')
            && Name::parse(name.strip_suffix('+').unwrap_or(name)).is_some()
        {
            assigned(session, ctx, &format!("{name}="), value);
        }
    }
}

fn assigned(session: &mut Session, ctx: &Ctx<'_>, head: &str, value: &str) {
    let value = match value {
        "" => Cow::Borrowed(""),
        value => Cow::Owned(quote(value, Quote::Bare)),
    };
    line(session, ctx, &format!("{head}{value}"));
}

fn element(ctx: &Ctx<'_>, element: &ArrayElement) -> String {
    let value = element.value.span.slice(ctx.source);
    match &element.key {
        Some(key) => format!("[{}]={value}", key.span.slice(ctx.source)),
        None => value.to_string(),
    }
}

#[cold]
#[inline(never)]
pub(crate) fn assignment(
    session: &mut Session,
    ctx: &Ctx<'_>,
    assignment: &Assignment,
    value: Option<&str>,
) {
    let sign = if assignment.append { "+=" } else { "=" };
    let name = &assignment.name;
    let head = match &assignment.index {
        Some(index) => format!("{name}[{}]{sign}", index.span.slice(ctx.source)),
        None => format!("{name}{sign}"),
    };
    match (&assignment.value, value) {
        (AssignValue::Array(elements), _) => {
            let elements: Vec<String> = elements.iter().map(|e| element(ctx, e)).collect();
            line(session, ctx, &format!("{head}({})", elements.join(" ")));
        }
        (AssignValue::Scalar(_), value) => assigned(session, ctx, &head, value.unwrap_or("")),
    }
}

pub(crate) fn operator<'a>(ctx: &Ctx<'a>, left: &Word, right: &Word) -> &'a str {
    let between = ctx.source.get(left.span.end..right.span.start);
    between.unwrap_or("").trim()
}

pub(crate) fn unary_operator<'a>(ctx: &Ctx<'a>, operand: &Word) -> &'a str {
    let before = ctx.source.get(..operand.span.start).unwrap_or("");
    before.split_whitespace().next_back().unwrap_or("")
}
