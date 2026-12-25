use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::ops::ControlFlow;
use std::os::fd::OwnedFd;

use crate::value::{Code, Status, StructuredDiagnostic};
use crate::{Session, SessionSnapshot};
use nix::sys::memfd::{MemFdCreateFlag, memfd_create};
use shell_syntax::Span;
use shell_syntax::ast::{Command, RedirectKind};

use super::diagnostics::diag_cause;
use super::pipeline::{Ctx, Kind, Stage};
use super::walk::{Node, command_node};
use shell_syntax::continues;

pub(crate) fn source_text(ctx: &Ctx<'_>, span: Span, commands: &[Command]) -> String {
    let mut text = span.slice(ctx.source).to_string();
    if let [Command::Compound(compound)] = commands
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
) -> Result<Stage<'a>, StructuredDiagnostic> {
    let ending = std::mem::replace(&mut session.options.unbound_status, Status::FAILURE);
    let stage = stage(session, ctx, text);
    session.options.unbound_status = ending;
    stage
}

pub(crate) fn stage<'a>(
    session: &Session,
    ctx: &Ctx<'_>,
    text: String,
) -> Result<Stage<'a>, StructuredDiagnostic> {
    let state = state_file(&session.handoff())?;
    Ok(Stage::new(Kind::Detached(state), argv(ctx, text)?))
}
