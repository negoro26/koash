use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::os::fd::OwnedFd;

use nix::sys::memfd::{MemFdCreateFlag, memfd_create};
use shell_kernel::Session;
use shell_surface::SurfaceMode;
use shell_value::StructuredDiagnostic;

use crate::pipeline::{Ctx, Stage, StageKind};

pub const STATE_FD: i32 = 63;

fn handoff_error(what: &str, e: &dyn std::fmt::Display) -> StructuredDiagnostic {
    StructuredDiagnostic::new("E_SPAWN", format!("{what}: {e}"), None, None)
}

fn state_file(session: &Session) -> Result<OwnedFd, StructuredDiagnostic> {
    let fd = memfd_create(c"koa-state", MemFdCreateFlag::MFD_CLOEXEC)
        .map_err(|e| handoff_error("state handoff", &e))?;
    let mut file = File::from(fd);
    session.child_state().write_to(&mut file)?;
    file.seek(SeekFrom::Start(0))
        .map_err(|e| handoff_error("state handoff", &e))?;
    Ok(file.into())
}

pub(crate) fn stage<'a>(
    session: &Session,
    ctx: &Ctx<'_>,
    text: String,
) -> Result<Stage<'a>, StructuredDiagnostic> {
    let exe = std::env::current_exe().map_err(|e| handoff_error("current_exe", &e))?;
    let mut argv = vec![exe.to_string_lossy().into_owned()];
    if ctx.mode == SurfaceMode::TernSurfaceProtocol {
        argv.push("--tsp".to_string());
    }
    argv.push("--state-fd".to_string());
    argv.push(STATE_FD.to_string());
    argv.push("-c".to_string());
    argv.push(text.clone());
    let mut stage = Stage::new(StageKind::Detached, text.clone(), argv);
    stage.display = Some(text);
    stage.state = Some(state_file(session)?);
    Ok(stage)
}
