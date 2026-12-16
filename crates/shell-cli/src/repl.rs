use std::io::{self, BufRead};
use std::process::ExitCode;

use shell_builtins::{Sink, run_program};
use shell_kernel::{Session, reap_background_jobs};
use shell_surface::SurfaceMode;
use shell_tui::{LineEditor, ReadLineResult};

fn report_finished_jobs(session: &mut Session) {
    for notice in reap_background_jobs(session) {
        eprintln!("{notice}");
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
    shell_kernel::forward_to_jobs(session.interactive);

    if session.interactive {
        let mut editor = LineEditor::new();
        let sink = Sink::tty(SurfaceMode::detect(force_tsp, true));
        if read_rc && let Some(code) = crate::rc::run_startup_file(&mut session, &sink) {
            return ExitCode::from((code & 0xff) as u8);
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
            match editor.read_line(&prompt, &session.cwd) {
                Ok(ReadLineResult::Eof) => break,
                Ok(ReadLineResult::Line(raw)) => {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let code = match session.parse(trimmed) {
                        Ok(program) => run_program(&mut session, &program, &sink),
                        Err(err) => {
                            eprintln!("koa: syntax error ({}): {}", err.code, err.message);
                            2
                        }
                    };
                    session.last_status = code;
                    editor
                        .history
                        .append(trimmed, &session.cwd.to_string_lossy(), code);
                    if let Some(exit_code) = session.exit_requested() {
                        return ExitCode::from((exit_code & 0xff) as u8);
                    }
                }
                Err(diag) => {
                    eprintln!("koa: {diag}");
                    return ExitCode::from(1);
                }
            }
        }
        return ExitCode::from((session.last_status & 0xff) as u8);
    }

    let stdin = io::stdin();
    let sink = Sink::tty(SurfaceMode::detect(force_tsp, false));
    let mut line = String::new();

    loop {
        report_finished_jobs(&mut session);
        line.clear();
        match stdin.lock().read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                session.last_status = match session.parse(trimmed) {
                    Ok(program) => run_program(&mut session, &program, &sink),
                    Err(err) => {
                        eprintln!("koa: syntax error ({}): {}", err.code, err.message);
                        2
                    }
                };
                if let Some(code) = session.exit_requested() {
                    return ExitCode::from((code & 0xff) as u8);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                continue;
            }
            Err(e) => {
                eprintln!("koa: read error: {e}");
                return ExitCode::from(1);
            }
        }
    }

    ExitCode::from((session.last_status & 0xff) as u8)
}
