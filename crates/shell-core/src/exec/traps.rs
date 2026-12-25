use crate::value::Status;
use crate::{Flow, Session};
use nix::sys::signal::Signal;
use shell_syntax::ast::{Command, Name, Pipeline, SimpleCommand, WordPart};

use super::builtin::Registry;
use super::pipeline::{Ctx, is_checked, run_text};
use super::sink::{Base, Sink, Terminal};
use super::spell;

use crate::state::traps::signal_name;
pub use crate::state::traps::{CHLD, DEBUG, ERR, EXIT, RETURN};
use crate::sys::job_signals::{is_ending, stand_down, take_ending};

fn run(
    session: &mut Session,
    name: &'static str,
    text: &str,
    line: u32,
    terminal: Terminal,
    registry: &'static dyn Registry,
) {
    let status = session.last_status;
    session.busy_traps.push(name);
    let ran = if name == EXIT {
        run_text(session, text, line, terminal, registry)
    } else {
        session.trace_deeper(|s| run_text(s, text, line, terminal, registry))
    };
    if let Err(diag) = ran {
        Sink::from_fds(&session.fds, terminal).diag(&diag);
    }
    session.busy_traps.pop();
    session.last_status = status;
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
    let line = session.vars.lineno();
    run(session, name, &text, line, terminal, registry);
    session.vars.set_lineno(line);
}

fn publish_command(session: &mut Session, text: String) {
    if session.busy_traps.is_empty()
        && let Some(name) = Name::parse("BASH_COMMAND")
    {
        let _ = session.vars.set_scalar(&name, text);
    }
}

fn passed_on(session: &Session, command: &SimpleCommand, flow: Flow) -> bool {
    match command.words.first().map(|word| word.parts.as_slice()) {
        Some([WordPart::Literal { text, .. }]) => {
            session.function(text).is_some()
                || flow != Flow::Next && matches!(text.as_str(), "eval" | "source" | ".")
        }
        _ => false,
    }
}

pub(crate) fn current_command(session: &Session, ctx: &Ctx<'_>) -> String {
    let text = session.command.slice(ctx.source);
    if !session.busy_traps.is_empty() || text.is_empty() {
        let noted = session.vars.get_scalar("BASH_COMMAND");
        return noted.unwrap_or_default().to_string();
    }
    let parsed = shell_syntax::parse(text);
    let program = parsed.as_ref().ok();
    let item = program.and_then(|program| Some((program, program.items.first()?)));
    match item.and_then(|(program, item)| Some((program, item.pipeline.commands.first()?))) {
        Some((program, command)) => spell::command(
            &Ctx::new(ctx.terminal, ctx.registry, &program.source),
            command,
        ),
        None => text.to_string(),
    }
}

pub(crate) fn note_command(session: &mut Session, pipeline: &Pipeline, flow: Flow, ctx: &Ctx<'_>) {
    if !session.traps.used() || !session.busy_traps.is_empty() {
        return;
    }
    let text = match pipeline.commands.last() {
        Some(Command::Simple(simple)) if passed_on(session, simple, flow) => return,
        Some(Command::Compound(_)) if !is_checked(pipeline) => return,
        Some(command) => spell::command(ctx, command),
        None => return,
    };
    publish_command(session, text);
}

pub(crate) fn fire_debug(
    session: &mut Session,
    terminal: Terminal,
    registry: &'static dyn Registry,
    command: Option<String>,
) -> bool {
    if let Some(command) = command {
        publish_command(session, command);
    }
    let pipestatus = session.vars.pipestatus();
    run_once(session, DEBUG, terminal, registry);
    session.vars.restore_pipestatus(pipestatus);
    session.exit_requested().is_some()
}

pub(crate) fn announce(session: &mut Session, pipeline: &Pipeline, ctx: &Ctx<'_>) -> bool {
    let line = session.vars.lineno();
    for command in &pipeline.commands {
        if let Command::Simple(simple) = command
            && session.debug_armed()
        {
            session.vars.set_lineno(ctx.line_at(simple.span.start));
            let text = spell::simple(ctx, simple);
            if fire_debug(session, ctx.terminal, ctx.registry, Some(text)) {
                return true;
            }
        }
    }
    session.vars.set_lineno(line);
    false
}

pub(crate) fn has_err(session: &Session) -> bool {
    session.traps.used() && session.traps.contains_key(ERR)
}

pub(crate) fn fire_err(session: &mut Session, ctx: &Ctx<'_>) {
    run_once(session, ERR, ctx.terminal, ctx.registry);
}

#[derive(Default)]
pub struct Withheld([Option<String>; 3]);

const WITHHELD: [&str; 3] = [DEBUG, RETURN, ERR];

fn withhold(session: &mut Session, names: &[&str]) -> Withheld {
    if session.traps.is_empty() {
        return Withheld::default();
    }
    let options = session.options;
    Withheld(WITHHELD.map(|name| {
        let inherited = if name == ERR {
            options.errtrace
        } else {
            options.functrace
        };
        (names.contains(&name) && !inherited)
            .then(|| session.traps.remove(name))
            .flatten()
    }))
}

pub fn enter_source(session: &mut Session) -> Withheld {
    withhold(session, &[DEBUG])
}

pub(crate) fn enter_function(session: &mut Session) -> Withheld {
    withhold(session, &WITHHELD)
}

pub fn resume(session: &mut Session, withheld: Withheld) {
    for (name, text) in WITHHELD.into_iter().zip(withheld.0) {
        if let Some(text) = text
            && (name == RETURN || session.traps.get(name).is_none_or(String::is_empty))
        {
            session.traps.insert(name, text);
        }
    }
}

pub(crate) fn leave_function(
    session: &mut Session,
    withheld: Withheld,
    flow: Flow,
    terminal: Terminal,
    registry: &'static dyn Registry,
) {
    if matches!(flow, Flow::Exit | Flow::Abort) {
        return;
    }
    fire_return(session, terminal, registry);
    resume(session, withheld);
}

pub fn fire_return(session: &mut Session, terminal: Terminal, registry: &'static dyn Registry) {
    if session.flow == Flow::Next && session.exit_requested().is_none() {
        run_once(session, RETURN, terminal, registry);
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
        let name = signal_name(sig);
        let Some(text) = session.traps.get(name).cloned() else {
            if session.shell() != 0 || is_ending(sig) {
                crate::queue_signal(sig as i32);
            }
            continue;
        };
        run(session, name, &text, 1, terminal, registry);
    }
    fire_children(session, terminal, registry);
}

pub fn fire_children(session: &mut Session, terminal: Terminal, registry: &'static dyn Registry) {
    if !session.traps_children() || session.busy_traps.contains(&CHLD) {
        return;
    }
    if !session.interactive() {
        crate::reap_background_jobs_silent(session);
    }
    for _ in 0..session.take_ended_children() {
        let Some(text) = session.traps.get(CHLD).cloned() else {
            break;
        };
        run(session, CHLD, &text, 1, terminal, registry);
        if session.exit_requested().is_some() {
            break;
        }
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
    let ended = if session.shell() == 0 {
        stand_down()
    } else {
        take_ending()
    };
    run(session, EXIT, &text, 1, terminal, registry);
    if let Some(sig) = ended {
        if session.shell() == 0 {
            session.ended_by = Some(sig);
        } else {
            crate::queue_signal(sig as i32);
        }
    }
    session.exit_requested().unwrap_or(status)
}

pub fn finish(session: &mut Session, sink: &Base, registry: &'static dyn Registry) -> Status {
    session.fds.install_base(sink.endpoints());
    let status = run_exit_trap(session, sink.terminal(), registry);
    session.ended_by = session.ended_by.or_else(stand_down);
    session.fds.retire_run();
    status
}
