use std::io::ErrorKind;
use std::path::PathBuf;

use shell_core::Session;
use shell_core::exec::Base;
use shell_core::value::Status;

use crate::invocation::StartupFile;
use crate::run::{OnSyntaxError, run_lines};

fn rc_path() -> Option<(PathBuf, bool)> {
    match std::env::var_os("KOA_RC") {
        Some(path) if path.is_empty() => None,
        Some(path) => Some((path.into(), true)),
        None => std::env::var_os("HOME").map(|home| (PathBuf::from(home).join(".koarc"), false)),
    }
}

pub fn run_startup_file(session: &mut Session, sink: &Base, file: StartupFile) -> Option<Status> {
    let (path, explicit) = match file {
        StartupFile::None => return None,
        StartupFile::Default => rc_path()?,
        StartupFile::Named(path) => (path, true),
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if !explicit && e.kind() == ErrorKind::NotFound => return None,
        Err(e) => {
            eprintln!("koa: {}: {e}", path.display());
            return None;
        }
    };
    run_lines(
        session,
        text.split_inclusive('\n'),
        &path.display().to_string(),
        sink,
        OnSyntaxError::Continue,
    );
    if let Some(code) = session.exit_requested() {
        return Some(code);
    }
    session.last_status = Status::OK;
    None
}
