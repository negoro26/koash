use std::process::ExitCode;

use shell_builtins::{Sink, run_program};
use shell_kernel::{Session, reap_background_jobs};
use shell_surface::SurfaceMode;
use shell_tui::{LineEditor, ReadLineResult};
use shell_value::Status;

fn report_finished_jobs(session: &mut Session) {
    for notice in reap_background_jobs(session) {
        eprintln!("{notice}");
    }
}

fn exec_line(session: &mut Session, sink: &Sink, line: &str) -> Status {
    match session.parse(line) {
        Ok(program) => run_program(session, &program, sink),
        Err(err) => {
            eprintln!("koa: syntax error ({}): {}", err.code, err.message);
            Status::USAGE
        }
    }
}

pub fn run_interactive(force_tsp: bool, read_rc: bool) -> ExitCode {
    let mut session = match Session::new(true) {
        Ok(s) => s,
        Err(diag) => {
            eprintln!("koa: {diag}");
            return ExitCode::from(1);
        }
    };
    shell_kernel::forward_to_jobs(session.interactive());
    session
        .vars
        .set_last_arg(&crate::run::invoked_path(&session));

    let mut editor = LineEditor::new();
    let sink = Sink::tty(SurfaceMode::detect(force_tsp));
    if read_rc && let Some(code) = crate::rc::run_startup_file(&mut session, &sink) {
        return ExitCode::from(code);
    }
    loop {
        report_finished_jobs(&mut session);
        let prompt = format!(
            "{} koa> ",
            session
                .cwd
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("/")
        );
        match editor.read_line(&prompt, &session.cwd, &session.aliases) {
            Ok(ReadLineResult::Eof) => break,
            Ok(ReadLineResult::Line(raw)) => {
                let trimmed = raw.trim();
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
            Err(diag) => {
                eprintln!("koa: {diag}");
                return ExitCode::from(1);
            }
        }
    }
    ExitCode::from(session.last_status)
}
