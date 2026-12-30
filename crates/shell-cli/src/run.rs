use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::fd::AsFd;
use std::process::ExitCode;

use shell_builtins::BUILTINS;
use shell_core::exec::diagnostics::{syntax_error_line, syntax_error_line_from};
use shell_core::exec::{Base, STATE_FD, finish, run_last_program, run_program};
use shell_core::{Session, SessionSnapshot};
use shell_syntax::{Status, SyntaxError, close_heredocs, parse};

use crate::attach;
use crate::invocation::{Input, Run, StartupFile};
use crate::surface::{self, SurfaceMode};

fn load_state(fd: i32) -> Result<SessionSnapshot, String> {
    let file = File::open(format!("/proc/self/fd/{fd}")).map_err(|e| format!("state: {e}"))?;
    let state = SessionSnapshot::read_from(file).map_err(|d| d.to_string());
    shell_core::close_inherited(fd);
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
            io::stdin()
                .read_to_end(&mut bytes)
                .map_err(|e| format!("stdin: {e}"))?;
            Ok((
                String::from_utf8_lossy(&bytes).into_owned(),
                "stdin".to_string(),
            ))
        }
    }
}

struct StdinLines {
    file: File,
    seekable: bool,
}

impl StdinLines {
    fn open() -> io::Result<Self> {
        let mut file = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let seekable = file.stream_position().is_ok();
        Ok(Self { file, seekable })
    }

    fn read_line(&mut self) -> io::Result<Option<String>> {
        let mut line = Vec::new();
        let mut buf = [0; 4096];
        let step = if self.seekable { buf.len() } else { 1 };
        loop {
            let read = match self.file.read(&mut buf[..step]) {
                Ok(read) => read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    if shell_core::ending_signal().is_some() {
                        return Ok(None);
                    }
                    continue;
                }
                Err(e) => return Err(e),
            };
            let end = buf[..read].iter().position(|&b| b == b'\n');
            let taken = end.map_or(read, |at| at + 1);
            line.extend_from_slice(&buf[..taken]);
            if taken < read {
                self.file
                    .seek(SeekFrom::Current(taken as i64 - read as i64))?;
            }
            if end.is_some() || read == 0 {
                break;
            }
        }
        Ok((!line.is_empty()).then(|| String::from_utf8_lossy(&line).into_owned()))
    }
}

fn stdin_failed(e: &io::Error) -> ! {
    eprintln!("koa: stdin: {e}");
    std::process::exit(127);
}

impl Iterator for StdinLines {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        self.read_line().unwrap_or_else(|e| stdin_failed(&e))
    }
}

fn run_whole(
    session: &mut Session,
    text: &str,
    label: &str,
    sink: &Base,
    is_last: bool,
) -> Option<Status> {
    match session.parse_whole(text) {
        Ok(program) => {
            if is_last {
                run_last_program(session, &program, sink, &BUILTINS);
            } else {
                run_program(session, &program, sink, &BUILTINS);
            }
            None
        }
        Err(err) => {
            eprintln!("{}", syntax_error_line(label, text, &err));
            Some(Status::USAGE)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OnSyntaxError {
    Stop,
    Continue,
}

fn continues_on_next_line(chunk: &str) -> bool {
    chunk
        .strip_suffix('\n')
        .is_some_and(|line| line.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1)
}

pub(crate) fn run_lines(
    session: &mut Session,
    lines: impl Iterator<Item = impl AsRef<str>>,
    label: &str,
    sink: &Base,
    on_error: OnSyntaxError,
) -> Option<Status> {
    let mut chunk = String::new();
    let mut first_line = 1;
    for (index, line) in lines.enumerate() {
        if chunk.is_empty() {
            first_line = index + 1;
        }
        chunk.push_str(line.as_ref());
        if chunk.trim().is_empty() {
            chunk.clear();
            continue;
        }
        match session.parse(&chunk) {
            Ok(_) if continues_on_next_line(&chunk) => {}
            Ok(program) => {
                run_program(session, &program, sink, &BUILTINS);
                chunk.clear();
                if session.exit_requested().is_some() || shell_core::ending_signal().is_some() {
                    return None;
                }
            }
            Err(err) if err.at_eof => {}
            Err(err) => {
                let status = report_syntax(label, &chunk, first_line, &err);
                chunk.clear();
                if on_error == OnSyntaxError::Stop {
                    return Some(status);
                }
            }
        }
    }
    if chunk.trim().is_empty() {
        return None;
    }
    match session.parse_whole(&chunk) {
        Ok(program) => {
            run_program(session, &program, sink, &BUILTINS);
            None
        }
        Err(err) => {
            let status = report_syntax(label, &chunk, first_line, &err);
            (on_error == OnSyntaxError::Stop).then_some(status)
        }
    }
}

fn report_syntax(label: &str, chunk: &str, first_line: usize, err: &SyntaxError) -> Status {
    eprintln!("{}", syntax_error_line_from(label, chunk, first_line, err));
    Status::USAGE
}

pub fn execute(run: Run) -> ExitCode {
    if !run.noexec
        && run.state_fd.is_none()
        && run.attachable_command().is_none()
        && let Some(code) = attach::refuse_unattachable()
    {
        return code;
    }
    let by_line = matches!(run.input, Input::Stdin) && !run.noexec;
    let (text, label) = if by_line {
        (String::new(), "stdin".to_string())
    } else {
        read_input(&run.input).unwrap_or_else(|message| {
            eprintln!("koa: {message}");
            std::process::exit(127);
        })
    };
    if run.noexec {
        return match close_heredocs(&text, parse) {
            Ok(program) => {
                for warning in &program.warnings {
                    eprintln!("koa: warning: {warning}");
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("{}", syntax_error_line(&label, &text, &err));
                ExitCode::from(2)
            }
        };
    }
    if let Some(script) = run.attachable_command()
        && let Some(code) = attach::try_attach_socket(script)
    {
        return code;
    }
    let mut session = Session::new(false).unwrap_or_else(|diag| {
        eprintln!("koa: {diag}");
        std::process::exit(1);
    });
    shell_core::forward_to_jobs(false);
    shell_core::signals_end_script();
    session.owns_process = true;
    shell_core::own_forks_follow_ulimit();
    if matches!(run.input, Input::Command(_)) {
        session.options.unbound_status = Status::NOT_FOUND;
        session.options.command = true;
    }
    match run.state_fd {
        Some(fd) => {
            debug_assert_eq!(fd, STATE_FD);
            session.take_reports();
            let adopted = load_state(fd)
                .and_then(|snapshot| session.adopt_handoff(snapshot).map_err(|d| d.to_string()));
            if let Err(message) = adopted {
                eprintln!("koa: {message}");
                return ExitCode::from(1);
            }
            shell_core::adopt_descriptors(&mut session, STATE_FD);
            if session.vars.in_function() {
                session.begin_call();
            }
        }
        None => {
            for diag in session.take_reports().diags {
                eprintln!("koa: {diag}");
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
    for (id, on) in run.flags {
        session.set_option(id, on);
    }
    let sink = Base::tty(surface::terminal(SurfaceMode::detect(run.tsp)));
    if let Some(path) = run.startup_file
        && let Some(code) =
            crate::rc::run_startup_file(&mut session, &sink, StartupFile::Named(path))
    {
        return ExitCode::from(code);
    }
    let failed = match run.input {
        Input::Stdin => {
            let lines = StdinLines::open().unwrap_or_else(|e| stdin_failed(&e));
            run_lines(&mut session, lines, &label, &sink, OnSyntaxError::Stop)
        }
        Input::Command(_) => run_whole(&mut session, &text, &label, &sink, true),
        _ => run_whole(&mut session, &text, &label, &sink, false),
    };
    if let Some(code) = failed {
        return ExitCode::from(code);
    }
    let code = finish(&mut session, &sink, &BUILTINS);
    if let Some(sig) = session.ended_by {
        shell_core::die_of(sig);
    }
    ExitCode::from(code)
}
