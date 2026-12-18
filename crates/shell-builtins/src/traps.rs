use nix::sys::signal::Signal;
use shell_kernel::{Flow, Session};
use shell_surface::SurfaceMode;
use shell_value::Status;

use crate::pipeline::run_text;
use crate::sink::{Base, Sink};

pub const EXIT: &str = "EXIT";
pub const ERR: &str = "ERR";
pub const RETURN: &str = "RETURN";

fn run(session: &mut Session, text: &str, mode: SurfaceMode) {
    if let Err(diag) = run_text(session, text, mode) {
        Sink::from_fds(&session.fds, mode).diag(&diag);
    }
}

pub(crate) fn fire_err(session: &mut Session, mode: SurfaceMode) {
    if session.call_depth() > 0 {
        return;
    }
    let Some(text) = session.traps.remove(ERR) else {
        return;
    };
    let status = session.last_status;
    run(session, &text, mode);
    session.last_status = status;
    session.traps.entry(ERR.to_string()).or_insert(text);
}

pub(crate) fn enter_function(session: &mut Session) -> Option<String> {
    session.traps.remove(RETURN)
}

pub(crate) fn leave_function(
    session: &mut Session,
    inherited: Option<String>,
    flow: Flow,
    mode: SurfaceMode,
) {
    if matches!(flow, Flow::Exit | Flow::Abort) {
        return;
    }
    if let Some(text) = session.traps.get(RETURN).cloned() {
        let status = session.last_status;
        run(session, &text, mode);
        session.last_status = status;
    }
    if let Some(text) = inherited {
        session.traps.insert(RETURN.to_string(), text);
    }
}

pub(crate) fn fire_pending(session: &mut Session, mode: SurfaceMode) {
    for sig in shell_kernel::take_pending_signals() {
        let Ok(sig) = Signal::try_from(sig) else {
            continue;
        };
        let name = sig.as_str().trim_start_matches("SIG");
        let Some(text) = session.traps.get(name).cloned() else {
            continue;
        };
        let status = session.last_status;
        run(session, &text, mode);
        session.last_status = status;
    }
}

pub(crate) fn run_exit_trap(session: &mut Session, mode: SurfaceMode) -> Status {
    let status = session.exit_requested().unwrap_or(session.last_status);
    let Some(text) = session.traps.remove(EXIT) else {
        return status;
    };
    session.clear_exit();
    session.last_status = status;
    run(session, &text, mode);
    session.exit_requested().unwrap_or(status)
}

pub fn finish(session: &mut Session, sink: &Base) -> Status {
    session.fds.install_base(sink.endpoints());
    let status = run_exit_trap(session, sink.mode());
    session.fds.retire_run();
    status
}
