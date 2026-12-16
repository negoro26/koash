use std::fs::File;
use std::io::Read;
use std::process::ExitCode;

use shell_builtins::diagnostics::{syntax_error_line, syntax_error_line_from};
use shell_builtins::{STATE_FD, Sink, finish, run_program};
use shell_kernel::{ChildState, CowWorkspace, Session};
use shell_surface::SurfaceMode;
use shell_syntax::SyntaxError;

use crate::invocation::{Flag, Input, Run};

fn load_state(fd: i32) -> Result<ChildState, String> {
    let file = File::open(format!("/proc/self/fd/{fd}")).map_err(|e| format!("state: {e}"))?;
    let state = ChildState::read_from(file).map_err(|d| d.to_string());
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

fn run_whole(session: &mut Session, text: &str, label: &str, sink: &Sink) -> Option<u8> {
    match session.parse(text) {
        Ok(program) => {
            run_program(session, &program, sink);
            None
        }
        Err(err) => {
            eprintln!("{}", syntax_error_line(label, text, &err));
            Some(2)
        }
    }
}

fn is_incomplete(err: &SyntaxError, chunk: &str) -> bool {
    let at_end = err.span.start >= chunk.trim_end().len();
    match err.code.as_str() {
        "E_UNEXPECTED_EOF" | "E_UNTERMINATED_HEREDOC" => true,
        code if code.starts_with("E_UNCLOSED") => true,
        "E_EXPECTED_COMMAND"
        | "E_EXPECTED_PIPE_CMD"
        | "E_EXPECTED_REDIR_TARGET"
        | "E_FUNC_BODY"
        | "E_TEST_SYNTAX" => at_end,
        _ => false,
    }
}

fn run_stdin(session: &mut Session, text: &str, label: &str, sink: &Sink) -> Option<u8> {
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

fn report_syntax(label: &str, chunk: &str, first_line: usize, err: &SyntaxError) -> u8 {
    eprintln!("{}", syntax_error_line_from(label, chunk, first_line, err));
    2
}

pub fn execute(run: Run) -> ExitCode {
    let (text, label) = match read_input(&run.input) {
        Ok(read) => read,
        Err(message) => {
            eprintln!("koa: {message}");
            return ExitCode::from(127);
        }
    };
    let mut session = match Session::new(false) {
        Ok(s) => s,
        Err(diag) => {
            eprintln!("koa: {diag}");
            return ExitCode::from(1);
        }
    };
    shell_kernel::forward_to_jobs(false);
    session.owns_process = true;
    if matches!(run.input, Input::Command(_)) {
        session.unbound_status = 127;
    }
    match run.state_fd {
        Some(fd) => {
            debug_assert_eq!(fd, STATE_FD);
            let adopted = load_state(fd)
                .and_then(|state| session.adopt_state(state).map_err(|d| d.to_string()));
            if let Err(message) = adopted {
                eprintln!("koa: {message}");
                return ExitCode::from(1);
            }
        }
        None => {
            if let Ok(cwd) = std::env::current_dir() {
                CowWorkspace::sweep_orphans(&cwd);
            }
        }
    }
    if let Some(name) = run.name {
        session.vars.set_script_name(name);
    }
    if !run.args.is_empty() {
        session.vars.set_positional(run.args);
    }
    for flag in run.flags {
        match flag {
            Flag::Errexit => session.errexit = true,
            Flag::Nounset => session.nounset = true,
            Flag::Noglob => session.noglob = true,
            Flag::Pipefail => session.pipefail = true,
        }
    }
    let mode = SurfaceMode::detect(run.tsp, false);
    let sink = Sink::tty(mode);
    let failed = match run.input {
        Input::Stdin => run_stdin(&mut session, &text, &label, &sink),
        _ => run_whole(&mut session, &text, &label, &sink),
    };
    if let Some(code) = failed {
        return ExitCode::from(code);
    }
    let code = finish(&mut session, &sink);
    ExitCode::from((code & 0xff) as u8)
}
