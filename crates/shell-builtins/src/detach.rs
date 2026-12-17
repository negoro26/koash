use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::ops::ControlFlow;
use std::os::fd::OwnedFd;

use nix::sys::memfd::{MemFdCreateFlag, memfd_create};
use shell_kernel::Session;
use shell_surface::SurfaceMode;
use shell_syntax::Span;
use shell_syntax::ast::{Command, RedirectKind};
use shell_value::{Code, StructuredDiagnostic};

use crate::pipeline::{Ctx, Kind, Stage};
use crate::walk::{Node, command_node};

pub(crate) fn source_text(ctx: &Ctx<'_>, span: Span, commands: &[Command]) -> String {
    let mut text = span.slice(ctx.source).to_string();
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
        let line = tail.find('\n').map_or(tail.len(), |n| n + 1);
        text.push('\n');
        text.push_str(ctx.source.get(body.start..body.end + line).unwrap_or(""));
    }
    text
}

pub const STATE_FD: i32 = 63;

fn handoff_error(what: &str, e: &dyn std::fmt::Display) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::Spawn, format!("{what}: {e}"), None, None)
}

fn state_file(session: &Session) -> Result<OwnedFd, StructuredDiagnostic> {
    let fd = memfd_create(c"koa-state", MemFdCreateFlag::MFD_CLOEXEC)
        .map_err(|e| handoff_error("state handoff", &e))?;
    let mut file = File::from(fd);
    session.snapshot().write_to(&mut file)?;
    file.seek(SeekFrom::Start(0))
        .map_err(|e| handoff_error("state handoff", &e))?;
    Ok(file.into())
}

pub(crate) fn handoff(
    session: &Session,
    ctx: &Ctx<'_>,
    text: String,
) -> Result<(Vec<String>, OwnedFd), StructuredDiagnostic> {
    let exe = std::env::current_exe().map_err(|e| handoff_error("current_exe", &e))?;
    let mut argv = vec![exe.to_string_lossy().into_owned()];
    if ctx.mode == SurfaceMode::TernSurfaceProtocol {
        argv.push("--tsp".to_string());
    }
    argv.push("--state-fd".to_string());
    argv.push(STATE_FD.to_string());
    argv.push("-c".to_string());
    argv.push(text);
    Ok((argv, state_file(session)?))
}

pub(crate) fn stage<'a>(
    session: &Session,
    ctx: &Ctx<'_>,
    text: String,
) -> Result<Stage<'a>, StructuredDiagnostic> {
    let (argv, state) = handoff(session, ctx, text)?;
    Ok(Stage::new(Kind::Detached(state), argv))
}
