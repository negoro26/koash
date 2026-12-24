use shell_syntax::ast::{
    Command, Compound, CompoundKind, FdVariable, Name, Pipeline, RedirectKind, Redirection,
    SimpleCommand, Word, WordPart,
};

use super::pipeline::Ctx;

fn words<'a>(ctx: &Ctx<'a>, words: &[Word]) -> Vec<&'a str> {
    let source = ctx.source;
    words.iter().map(|word| word.span.slice(source)).collect()
}

fn redirection(ctx: &Ctx<'_>, redir: &Redirection) -> String {
    let (sign, gap) = match redir.kind {
        RedirectKind::HereDoc => return redir.span.slice(ctx.source).to_string(),
        RedirectKind::HereString => ("<<<", " "),
        RedirectKind::Read => ("<", " "),
        RedirectKind::Write => (">", " "),
        RedirectKind::Append => (">>", " "),
        RedirectKind::Clobber => (">|", " "),
        RedirectKind::ReadWrite => ("<>", " "),
        RedirectKind::WriteBoth => ("&>", " "),
        RedirectKind::AppendBoth => ("&>>", " "),
        RedirectKind::DupRead => ("<&", ""),
        RedirectKind::DupWrite => (">&", ""),
    };
    let left = match (&redir.named, redir.fd) {
        (Some(FdVariable { name, index }), _) => match index {
            Some(index) => format!("{{{name}[{}]}}", index.span.slice(ctx.source)),
            None => format!("{{{name}}}"),
        },
        (None, Some(fd)) => fd.to_string(),
        (None, None) if gap.is_empty() => redir.kind.default_fd().to_string(),
        (None, None) => String::new(),
    };
    let target = match redir.target.parts.as_slice() {
        [WordPart::Literal { text, .. }] => text,
        _ => redir.target.span.slice(ctx.source),
    };
    format!("{left}{sign}{gap}{target}")
}

pub(crate) fn simple(ctx: &Ctx<'_>, command: &SimpleCommand) -> String {
    let assigned = command.assignments.iter().map(|a| a.span);
    let mut pieces: Vec<String> = assigned
        .chain(command.words.iter().map(|word| word.span))
        .map(|span| span.slice(ctx.source).to_string())
        .collect();
    pieces.extend(command.redirections.iter().map(|r| redirection(ctx, r)));
    pieces.join(" ")
}

pub(crate) fn pipeline(ctx: &Ctx<'_>, pipeline: &Pipeline) -> String {
    let spelled = pipeline.commands.iter().map(|command| match command {
        Command::Simple(command) => Some(simple(ctx, command)),
        _ => None,
    });
    match spelled.collect::<Option<Vec<_>>>() {
        Some(commands) if !pipeline.negated => commands.join(" | "),
        _ => pipeline.span.slice(ctx.source).trim_end().to_string(),
    }
}

pub(crate) fn command(ctx: &Ctx<'_>, command: &Command) -> String {
    match command {
        Command::Simple(command) => simple(ctx, command),
        Command::Compound(compound) => {
            let text = without_redirections(ctx, compound);
            let inner = text.strip_prefix('(').and_then(|t| t.strip_suffix(')'));
            match (&compound.kind, inner) {
                (CompoundKind::Subshell(_), Some(inner)) => format!("( {} )", inner.trim()),
                _ => text.to_string(),
            }
        }
        Command::Function(def) => def.span.slice(ctx.source).to_string(),
    }
}

pub(crate) fn without_redirections<'a>(ctx: &Ctx<'a>, compound: &Compound) -> &'a str {
    let first = compound.redirections.first();
    let end = first.map_or(compound.span.end, |redir| redir.span.start);
    let text = ctx.source.get(compound.span.start..end);
    text.unwrap_or("").trim_end()
}

pub(crate) fn loop_head(ctx: &Ctx<'_>, keyword: &str, var: &Name, list: Option<&[Word]>) -> String {
    let list = list.map_or_else(|| "\"$@\"".to_string(), |list| words(ctx, list).join(" "));
    format!("{keyword} {var} in {list}")
}

pub(crate) fn case_head(ctx: &Ctx<'_>, word: &Word) -> String {
    format!("case {} in ", word.span.slice(ctx.source))
}

pub(crate) fn header_part<'a>(ctx: &Ctx<'a>, compound: &Compound, at: usize) -> &'a str {
    let CompoundKind::ArithFor { header, .. } = &compound.kind else {
        return "";
    };
    let part = header.slice(ctx.source).split(';').nth(at);
    let part = part.unwrap_or("").trim_start();
    if part.is_empty() { "1" } else { part }
}

pub(crate) fn arith_body<'a>(ctx: &Ctx<'a>, compound: &Compound) -> &'a str {
    let text = without_redirections(ctx, compound);
    let inner = text.strip_prefix("((").and_then(|t| t.strip_suffix("))"));
    inner.unwrap_or(text)
}
