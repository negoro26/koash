use std::process::ExitCode;

use shell_builtins::BUILTINS;
use shell_core::exec::{Base, run_program};
use shell_core::value::Status;
use shell_core::{Session, reap_background_jobs};
use shell_syntax::needs_more_input;

use crate::invocation::{Flags, StartupFile};
use crate::surface::{self, SurfaceMode};
use crate::tui::{LineEditor, ReadLineResult};

fn report_finished_jobs(session: &mut Session) {
    for notice in reap_background_jobs(session) {
        eprintln!("{notice}");
    }
}

fn exec_line(session: &mut Session, sink: &Base, line: &str) -> Status {
    match session.parse(line) {
        Ok(program) => run_program(session, &program, sink, &BUILTINS),
        Err(err) => {
            eprintln!("koa: syntax error ({}): {}", err.code, err.message);
            Status::USAGE
        }
    }
}

pub fn run_interactive(force_tsp: bool, startup_file: StartupFile, flags: Flags) -> ExitCode {
    let mut session = match Session::new(true) {
        Ok(s) => s,
        Err(diag) => {
            eprintln!("koa: {diag}");
            return ExitCode::from(1);
        }
    };
    shell_core::forward_to_jobs(session.interactive());
    session
        .vars
        .set_last_arg(&crate::run::invoked_path(&session));
    for (id, on) in flags {
        session.set_option(id, on);
    }

    let mut editor = LineEditor::new();
    let sink = Base::tty(surface::terminal(SurfaceMode::detect(force_tsp)));
    if let Some(code) = crate::rc::run_startup_file(&mut session, &sink, startup_file) {
        return ExitCode::from(code);
    }
    let mut pending = String::new();
    loop {
        let prompt = if pending.is_empty() {
            report_finished_jobs(&mut session);
            let dir = session
                .cwd
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("/");
            format!("{dir} koa> ")
        } else {
            "> ".to_string()
        };
        let source = match editor.read_line(&prompt, &session.cwd, &session.aliases) {
            Ok(ReadLineResult::Eof) if pending.is_empty() => break,
            Ok(ReadLineResult::Eof) => std::mem::take(&mut pending),
            Ok(ReadLineResult::Interrupted) => {
                pending.clear();
                continue;
            }
            Ok(ReadLineResult::Line(raw)) => {
                if !pending.is_empty() {
                    pending.push('\n');
                }
                pending.push_str(&raw);
                if needs_more_input(&pending) {
                    continue;
                }
                std::mem::take(&mut pending)
            }
            Err(diag) => {
                eprintln!("koa: {diag}");
                return ExitCode::from(1);
            }
        };
        let trimmed = source.trim();
        if trimmed.is_empty() {
            continue;
        }
        let code = exec_line(&mut session, &sink, trimmed);
        session.last_status = code;
        editor
            .history
            .append(trimmed, &session.cwd.to_string_lossy(), code.code());
        if let Some(exit_code) = session.exit_requested() {
            return ExitCode::from(exit_code);
        }
    }
    ExitCode::from(session.last_status)
}
