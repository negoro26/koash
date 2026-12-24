use crate::value::Status;
use crate::{Flow, Session};
use nix::sys::signal::Signal;

use super::builtin::Registry;
use super::pipeline::run_text;
use super::sink::{Base, Sink, Terminal};

pub const EXIT: &str = "EXIT";
pub const ERR: &str = "ERR";
pub const RETURN: &str = "RETURN";

fn run(session: &mut Session, text: &str, terminal: Terminal, registry: &'static dyn Registry) {
    if let Err(diag) = run_text(session, text, terminal, registry) {
        Sink::from_fds(&session.fds, terminal).diag(&diag);
    }
}

pub(crate) fn fire_err(session: &mut Session, terminal: Terminal, registry: &'static dyn Registry) {
    if session.call_depth() > 0 {
        return;
    }
    run_once(session, ERR, terminal, registry);
}

fn run_once(
    session: &mut Session,
    name: &'static str,
    terminal: Terminal,
    registry: &'static dyn Registry,
) {
    if session.busy_traps.contains(&name) {
        return;
    }
    let Some(text) = session.traps.get(name).cloned() else {
        return;
    };
    let status = session.last_status;
    session.busy_traps.push(name);
    run(session, &text, terminal, registry);
    session.busy_traps.pop();
    session.last_status = status;
}

pub(crate) fn enter_function(session: &mut Session) -> Option<String> {
    session.traps.remove(RETURN)
}

pub(crate) fn leave_function(
    session: &mut Session,
    inherited: Option<String>,
    flow: Flow,
    terminal: Terminal,
    registry: &'static dyn Registry,
) {
    if matches!(flow, Flow::Exit | Flow::Abort) {
        return;
    }
    run_once(session, RETURN, terminal, registry);
    if let Some(text) = inherited {
        session.traps.insert(RETURN.to_string(), text);
    }
}

pub(crate) fn fire_pending(
    session: &mut Session,
    terminal: Terminal,
    registry: &'static dyn Registry,
) {
    for sig in crate::take_pending_signals() {
        let Ok(sig) = Signal::try_from(sig) else {
            continue;
        };
        let name = sig.as_str().trim_start_matches("SIG");
        let Some(text) = session.traps.get(name).cloned() else {
            continue;
        };
        let status = session.last_status;
        run(session, &text, terminal, registry);
        session.last_status = status;
    }
}

pub(crate) fn run_exit_trap(
    session: &mut Session,
    terminal: Terminal,
    registry: &'static dyn Registry,
) -> Status {
    let status = session.exit_requested().unwrap_or(session.last_status);
    let Some(text) = session.traps.remove(EXIT) else {
        return status;
    };
    session.clear_exit();
    session.last_status = status;
    run(session, &text, terminal, registry);
    session.exit_requested().unwrap_or(status)
}

pub fn finish(session: &mut Session, sink: &Base, registry: &'static dyn Registry) -> Status {
    session.fds.install_base(sink.endpoints());
    let status = run_exit_trap(session, sink.terminal(), registry);
    session.fds.retire_run();
    status
}
