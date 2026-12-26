use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::ops::ControlFlow;
use std::os::fd::OwnedFd;

use crate::state::scope::Shown;
use crate::state::session::names_pid;
use crate::value::{Code, Status, StructuredDiagnostic};
use crate::{Session, SessionSnapshot};
use nix::sys::memfd::{MemFdCreateFlag, memfd_create};
use shell_syntax::Span;
use shell_syntax::ast::{Command, ListItem, ListOp, RedirectKind};

use super::diagnostics::diag_cause;
use super::pipeline::{Ctx, Kind, Stage};
use super::walk::{Node, command_node};
use shell_syntax::continues;

pub(crate) fn wants_process(session: &Session, ctx: &Ctx<'_>, span: Span) -> bool {
    session.functions_name_pid || names_pid(span.slice(ctx.source))
}

pub(crate) fn list_stage<'a>(
    session: &mut Session,
    ctx: &Ctx<'_>,
    items: &[ListItem],
    span: Span,
) -> Result<Stage<'a>, StructuredDiagnostic> {
    let commands = items.iter().flat_map(|item| &item.pipeline.commands);
    subshell(
        session,
        ctx,
        source_text(ctx, span, commands),
        Shown::default(),
    )
}

pub(crate) fn list_span(ctx: &Ctx<'_>, items: &[ListItem]) -> Span {
    let [first, .., last] = items else {
        return items
            .first()
            .map_or(Span { start: 0, end: 0 }, |only| item_span(ctx, only));
    };
    Span {
        start: first.pipeline.span.start,
        end: item_span(ctx, last).end,
    }
}

fn item_span(ctx: &Ctx<'_>, item: &ListItem) -> Span {
    let Span { start, end } = item.pipeline.span;
    let operator = match item.op {
        Some(ListOp::Background) => ctx.source.get(end..).and_then(|rest| rest.find('&')),
        _ => None,
    };
    Span {
        start,
        end: operator.map_or(end, |at| end + at + 1),
    }
}

pub(crate) fn source_text<'c>(
    ctx: &Ctx<'_>,
    span: Span,
    commands: impl IntoIterator<Item = &'c Command>,
) -> String {
    let mut text = span.slice(ctx.source).to_string();
    let commands: Vec<&Command> = commands.into_iter().collect();
    if let [Command::Compound(compound)] = commands.as_slice()
        && let Some(last) = compound.redirections.last()
        && last.span.start >= span.end
    {
        text.push_str(" 2>&1");
    }
    let mut bodies = Vec::new();
    for command in commands {
        let _ = command_node(command, &mut |node| {
            if let Node::Redirections(redirs) = node {
                bodies.extend(
                    redirs
                        .iter()
                        .filter(|r| r.kind == RedirectKind::HereDoc)
                        .map(|r| r.target.span)
                        .filter(|body| body.start >= span.end),
                );
            }
            ControlFlow::Continue(())
        });
    }
    bodies.sort_unstable_by_key(|body| body.start);
    for body in bodies {
        let tail = ctx.source.get(body.end..).unwrap_or("");
        let mut line = 0;
        for next in tail.split_inclusive('\n') {
            line += next.len();
            if !continues(next) {
                break;
            }
        }
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(ctx.source.get(body.start..body.end + line).unwrap_or(""));
    }
    text
}

pub const STATE_FD: i32 = 63;

pub(crate) fn state_file(state: &SessionSnapshot) -> Result<OwnedFd, StructuredDiagnostic> {
    let fd = memfd_create(c"koa-state", MemFdCreateFlag::MFD_CLOEXEC)
        .map_err(|e| diag_cause(Code::Spawn, "state handoff", e))?;
    let mut file = File::from(fd);
    state.write_to(&mut file)?;
    file.seek(SeekFrom::Start(0))
        .map_err(|e| diag_cause(Code::Spawn, "state handoff", e))?;
    Ok(file.into())
}

pub(crate) fn argv(ctx: &Ctx<'_>, text: String) -> Result<Vec<String>, StructuredDiagnostic> {
    let exe = std::env::current_exe().map_err(|e| diag_cause(Code::Spawn, "current_exe", e))?;
    let mut argv = vec![exe.to_string_lossy().into_owned()];
    for arg in ctx.terminal.child_args() {
        argv.push((*arg).to_string());
    }
    argv.push("--state-fd".to_string());
    argv.push(STATE_FD.to_string());
    argv.push("-c".to_string());
    argv.push(text);
    Ok(argv)
}

pub(crate) fn subshell<'a>(
    session: &mut Session,
    ctx: &Ctx<'_>,
    text: String,
    shown: Shown,
) -> Result<Stage<'a>, StructuredDiagnostic> {
    let ending = std::mem::replace(&mut session.options.unbound_status, Status::FAILURE);
    let stage = stage(session, ctx, text, shown);
    session.options.unbound_status = ending;
    stage
}

pub(crate) fn stage<'a>(
    session: &Session,
    ctx: &Ctx<'_>,
    text: String,
    shown: Shown,
) -> Result<Stage<'a>, StructuredDiagnostic> {
    let state = state_file(&session.handoff_shown(shown))?;
    Ok(Stage::new(Kind::Detached(state), argv(ctx, text)?))
}
