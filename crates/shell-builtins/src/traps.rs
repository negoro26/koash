use shell_kernel::Session;
use shell_surface::SurfaceMode;

use crate::pipeline::run_text;
use crate::sink::Sink;

pub const EXIT: &str = "EXIT";
pub const ERR: &str = "ERR";

fn run(session: &mut Session, text: &str, mode: SurfaceMode) {
    if let Err(diag) = run_text(session, text, mode) {
        Sink::from_fds(&session.fds, mode).diag(&diag);
    }
}

pub(crate) fn fire_err(session: &mut Session, mode: SurfaceMode) {
    let Some(text) = session.traps.remove(ERR) else {
        return;
    };
    let status = session.last_status;
    run(session, &text, mode);
    session.last_status = status;
    session.traps.entry(ERR.to_string()).or_insert(text);
}

pub(crate) fn run_exit_trap(session: &mut Session, mode: SurfaceMode) -> i32 {
    let status = session.exit_requested().unwrap_or(session.last_status);
    let Some(text) = session.traps.remove(EXIT) else {
        return status;
    };
    session.clear_exit();
    session.last_status = status;
    run(session, &text, mode);
    session.exit_requested().unwrap_or(status)
}

pub fn finish(session: &mut Session, sink: &Sink) -> i32 {
    session.fds.install_base(sink.base());
    let status = run_exit_trap(session, sink.mode());
    session.fds.retire_run();
    status
}
