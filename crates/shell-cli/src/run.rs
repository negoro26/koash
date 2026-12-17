use std::fs::File;
use std::io::Read;
use std::process::ExitCode;

use shell_builtins::diagnostics::{syntax_error_line, syntax_error_line_from};
use shell_builtins::{STATE_FD, Sink, finish, run_program};
use shell_kernel::{Session, SessionSnapshot};
use shell_surface::SurfaceMode;
use shell_syntax::{Code, Status, SyntaxError, parse};

use crate::attach;
use crate::invocation::{Flag, Input, Run};

fn load_state(fd: i32) -> Result<SessionSnapshot, String> {
    let file = File::open(format!("/proc/self/fd/{fd}")).map_err(|e| format!("state: {e}"))?;
    let state = SessionSnapshot::read_from(file).map_err(|d| d.to_string());
    shell_kernel::close_inherited(fd);
    state
}

fn read_input(input: &Input) -> Result<(String, String), String> {
    match input {
        Input::Command(text) => Ok((text.clone(), "-c".to_string())),
        Input::File(path) => {
            let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok((
                String::from_utf8_lossy(&bytes).into_owned(),
                path.display().to_string(),
            ))
        }
        Input::Stdin => {
            let mut bytes = Vec::new();
            std::io::stdin()
                .read_to_end(&mut bytes)
                .map_err(|e| format!("stdin: {e}"))?;
            Ok((
                String::from_utf8_lossy(&bytes).into_owned(),
                "stdin".to_string(),
            ))
        }
    }
}

fn run_whole(session: &mut Session, text: &str, label: &str, sink: &Sink) -> Option<Status> {
    match session.parse(text) {
        Ok(program) => {
            run_program(session, &program, sink);
            None
        }
        Err(err) => {
            eprintln!("{}", syntax_error_line(label, text, &err));
            Some(Status::USAGE)
        }
    }
}

fn is_incomplete(err: &SyntaxError, chunk: &str) -> bool {
    let at_end = err.span.start >= chunk.trim_end().len();
    match err.code {
        Code::UnexpectedEof
        | Code::UnterminatedHeredoc
        | Code::Unclosed
        | Code::UnclosedArith
        | Code::UnclosedBacktick
        | Code::UnclosedBrace
        | Code::UnclosedDoubleQuote
        | Code::UnclosedSingleQuote
        | Code::UnclosedSubst => true,
        Code::ExpectedCommand
        | Code::ExpectedPipeCmd
        | Code::ExpectedRedirTarget
        | Code::FuncBody
        | Code::TestSyntax => at_end,
        _ => false,
    }
}

fn run_stdin(session: &mut Session, text: &str, label: &str, sink: &Sink) -> Option<Status> {
    let mut chunk = String::new();
    let mut first_line = 1;
    let mut line_no = 0;
    for line in text.split_inclusive('\n') {
        line_no += 1;
        if chunk.is_empty() {
            first_line = line_no;
        }
        chunk.push_str(line);
        if chunk.trim().is_empty() {
            chunk.clear();
            continue;
        }
        match session.parse(&chunk) {
            Ok(program) => {
                run_program(session, &program, sink);
                chunk.clear();
                if session.exit_requested().is_some() {
                    return None;
                }
            }
            Err(err) if is_incomplete(&err, &chunk) => {}
            Err(err) => return Some(report_syntax(label, &chunk, first_line, &err)),
        }
    }
    if chunk.trim().is_empty() {
        return None;
    }
    match session.parse(&chunk) {
        Ok(program) => {
            run_program(session, &program, sink);
            None
        }
        Err(err) => Some(report_syntax(label, &chunk, first_line, &err)),
    }
}

fn report_syntax(label: &str, chunk: &str, first_line: usize, err: &SyntaxError) -> Status {
    eprintln!("{}", syntax_error_line_from(label, chunk, first_line, err));
    Status::USAGE
}

pub fn execute(run: Run) -> ExitCode {
    let (text, label) = read_input(&run.input).unwrap_or_else(|message| {
        eprintln!("koa: {message}");
        std::process::exit(127);
    });
    if run.noexec {
        return match parse(&text) {
            Ok(_) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("{}", syntax_error_line(&label, &text, &err));
                ExitCode::from(2)
            }
        };
    }
    if let Input::Command(script) = &run.input
        && run.name.is_none()
        && run.args.is_empty()
        && run.flags.is_empty()
        && run.state_fd.is_none()
        && !run.tsp
        && let Some(code) = attach::try_attach_socket(script)
    {
        return code;
    }
    let mut session = Session::new(false).unwrap_or_else(|diag| {
        eprintln!("koa: {diag}");
        std::process::exit(1);
    });
    shell_kernel::forward_to_jobs(false);
    session.owns_process = true;
    if matches!(run.input, Input::Command(_)) {
        session.options.unbound_status = Status::NOT_FOUND;
        session.options.command = true;
    }
    match run.state_fd {
        Some(fd) => {
            debug_assert_eq!(fd, STATE_FD);
            match load_state(fd) {
                Ok(snapshot) => session.adopt(snapshot),
                Err(message) => {
                    eprintln!("koa: {message}");
                    return ExitCode::from(1);
                }
            }
        }
        None => {
            if let Ok(cwd) = std::env::current_dir() {
                shell_kernel::sweep_orphans(&cwd);
            }
        }
    }
    if let Some(name) = run.name {
        if matches!(run.input, Input::File(_)) {
            session.vars.set_bash_source(&name);
        }
        session.vars.set_script_name(name);
    }
    if !run.args.is_empty() {
        session.vars.set_positional(run.args);
    }
    for flag in run.flags {
        match flag {
            Flag::Errexit => session.options.errexit = true,
            Flag::Nounset => session.options.nounset = true,
            Flag::Noglob => session.options.noglob = true,
            Flag::Pipefail => session.options.pipefail = true,
        }
    }
    let sink = Sink::tty(SurfaceMode::detect(run.tsp, false));
    let failed = match run.input {
        Input::Stdin => run_stdin(&mut session, &text, &label, &sink),
        _ => run_whole(&mut session, &text, &label, &sink),
    };
    if let Some(code) = failed {
        return ExitCode::from(code);
    }
    let code = finish(&mut session, &sink);
    ExitCode::from(code)
}
