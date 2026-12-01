use std::borrow::Cow;
use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use nix::unistd::Pid;
use shell_kernel::arith::eval_arith;
use shell_kernel::{
    FlowControl, JobState, Session, command_word, expand_for_words_with, expand_word,
    expand_word_with, expand_words_with, find_executable, reap_background_jobs, unbound_variable,
};
use shell_surface::SurfaceMode;
use shell_syntax::{
    Command, ListOp, Pipeline, Program, RedirectKind, Redirection, SimpleCommand, Word, WordPart,
};
use shell_value::{RecordBatch, StructuredDiagnostic, TaintLevel, Value};

use crate::args::Args;
use crate::builtin::{Builtin, InputMode, Placement, TxPolicy};
use crate::builtins::common::{is_hashline, resolve_path};
use crate::builtins::lookup;
use crate::builtins::source::run_source;
use crate::builtins::test_cmd::{eval_binary_test, eval_double_bracket};
use crate::env_capture::EnvCapture;
use crate::sink::{Chunk, Sink, diag_status};
use crate::wiring::{
    Flow, LaunchError, Launched, Plan, finish_foreground, launch_external, read_bounded, read_pipe,
    read_pipe_watching, read_redirect_file, resolve_redirs,
};

pub const KILLED_STATUS: i32 = 124;

const NETWORK_COMMANDS: [&str; 6] = ["curl", "wget", "nc", "ssh", "scp", "rsync"];

pub(crate) enum StageKind<'a> {
    Assign,
    Builtin(&'static dyn Builtin),
    Compound(&'a Command),
    Function(Arc<Command>),
    Source,
    External,
}

pub(crate) struct Stage<'a> {
    pub kind: StageKind<'a>,
    pub label: String,
    pub argv: Vec<String>,
    pub display: Option<String>,
    pub env: Vec<(String, String)>,
    pub redirs: &'a [Redirection],
    pub pipe_both: bool,
    pub stage_count: usize,
    pub assign_status: i32,
}

fn is_special_builtin(name: &str) -> bool {
    matches!(
        name,
        "break"
            | "continue"
            | "return"
            | "local"
            | "shift"
            | "source"
            | "."
            | "exit"
            | "export"
            | "unset"
            | "set"
            | ":"
    )
}

pub fn run_program(session: &mut Session, program: &Program, sink: &Sink) -> i32 {
    if !session.jobs.is_empty() {
        for notice in reap_background_jobs(session) {
            sink.stderr_line(&notice);
        }
    }

    let mut status = session.last_status;
    let mut prev_op: Option<ListOp> = None;

    for item in &program.items {
        if session.flow_control.is_some() || session.should_exit.is_some() {
            break;
        }
        let skip = match prev_op {
            Some(ListOp::And) => status != 0,
            Some(ListOp::Or) => status == 0,
            _ => false,
        };
        if !skip {
            if session.kill.is_killed() {
                session.last_status = KILLED_STATUS;
                return KILLED_STATUS;
            }
            let background = matches!(item.op, Some(ListOp::Background));
            let unbound = session
                .nounset
                .then(|| unbound_variable(&item.pipeline, session))
                .flatten();
            let fatal = unbound.is_some() && item.pipeline.commands.len() == 1;
            status = match unbound {
                Some(name) => {
                    sink.stderr_line(&format!("koa: {name}: unbound variable"));
                    match (fatal, session.errexit) {
                        (true, false) => session.unbound_status,
                        _ => 1,
                    }
                }
                None => run_pipeline(session, &item.pipeline, background, &program.source, sink),
            };
            session.last_status = status;
            if fatal {
                if !session.interactive {
                    session.should_exit = Some(status);
                }
                break;
            }
            if session.should_exit.is_some() || session.flow_control.is_some() {
                break;
            }
            if session.errexit
                && session.errexit_guard == 0
                && status != 0
                && !item.pipeline.negated
                && !matches!(item.op, Some(ListOp::And | ListOp::Or))
            {
                if !session.interactive {
                    session.should_exit = Some(status);
                }
                break;
            }
        }
        prev_op = item.op;
    }

    status
}

fn run_pipeline(
    session: &mut Session,
    pipeline: &Pipeline,
    background: bool,
    source: &str,
    sink: &Sink,
) -> i32 {
    if pipeline.commands.is_empty() {
        return i32::from(pipeline.negated);
    }
    if pipeline.negated {
        session.errexit_guard += 1;
    }
    let result = run_pipeline_inner(session, pipeline, background, source, sink);
    if pipeline.negated {
        session.errexit_guard = session.errexit_guard.saturating_sub(1);
    }
    if pipeline.negated {
        i32::from(result == 0)
    } else {
        result
    }
}

fn simple_word_ref<'a>(word: &'a Word, session: &'a Session) -> Option<Cow<'a, str>> {
    match word.parts.as_slice() {
        [WordPart::Literal { text, .. }] if !text.contains(['{', '*', '?', '[']) => {
            Some(Cow::Borrowed(text.as_str()))
        }
        [WordPart::SingleQuoted { text, .. }] => Some(Cow::Borrowed(text.as_str())),
        [WordPart::Var { name, .. }] if !matches!(name.as_str(), "?" | "$" | "@" | "*" | "#") => {
            let val = session.env.get_ref(name)?;
            if val.is_empty() || val.contains(['*', '?', '[']) {
                return None;
            }
            Some(val)
        }
        _ => None,
    }
}

fn word_as_i64_fast(word: &Word, session: &Session) -> Option<i64> {
    match word.parts.as_slice() {
        [WordPart::Literal { text, .. }] => text.parse::<i64>().ok(),
        [WordPart::Var { name, .. }] if !matches!(name.as_str(), "?" | "$" | "@" | "*" | "#") => {
            session.env.get_i64_fast(name).flatten()
        }
        _ => None,
    }
}

fn try_eval_bracket_binary(session: &Session, words: &[Word], is_bracket: bool) -> Option<i32> {
    let args = if is_bracket {
        if words.len() != 5 {
            return None;
        }
        if !matches!(words[4].parts.as_slice(), [WordPart::Literal { text, .. }] if text == "]") {
            return None;
        }
        &words[1..4]
    } else {
        if words.len() != 4 {
            return None;
        }
        &words[1..4]
    };
    let [WordPart::Literal { text: op, .. }] = args[1].parts.as_slice() else {
        return None;
    };
    if matches!(op.as_str(), "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge")
        && let (Some(a), Some(b)) = (
            word_as_i64_fast(&args[0], session),
            word_as_i64_fast(&args[2], session),
        )
    {
        let ok = match op.as_str() {
            "-eq" => a == b,
            "-ne" => a != b,
            "-lt" => a < b,
            "-le" => a <= b,
            "-gt" => a > b,
            "-ge" => a >= b,
            _ => false,
        };
        return Some(i32::from(!ok));
    }
    if !matches!(
        op.as_str(),
        "=" | "==" | "!=" | "<" | ">" | "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge"
    ) {
        return None;
    }
    let lhs = simple_word_ref(&args[0], session)?;
    let rhs = simple_word_ref(&args[2], session)?;
    match eval_binary_test(session, &lhs, op, &rhs) {
        Ok(true) => Some(0),
        Ok(false) => Some(1),
        Err(_) => None,
    }
}

fn try_run_single_stage_fast(session: &mut Session, cmd: &Command, sink: &Sink) -> Option<i32> {
    match cmd {
        Command::DoubleBracket { .. } | Command::FuncDef { .. } => {
            let code = exec_compound(session, cmd, sink);
            session.env.set_pipestatus_single(code);
            Some(code)
        }
        Command::If { redirections, .. }
        | Command::For { redirections, .. }
        | Command::While { redirections, .. }
        | Command::Group { redirections, .. }
            if redirections.is_empty() =>
        {
            let started_tx = if session.tx_depth == 0 {
                let summary = command_name(session, cmd).unwrap_or_else(|| "compound".to_string());
                session.begin_tx(summary);
                session.tx_depth += 1;
                true
            } else {
                false
            };
            let code = exec_compound(session, cmd, sink);
            if started_tx {
                session.tx_depth = session.tx_depth.saturating_sub(1);
                session.finish_tx();
            }
            session.env.set_pipestatus_single(code);
            Some(code)
        }
        Command::Simple(simple) => {
            if let Some(status) = run_alone(session, simple, sink) {
                return Some(status);
            }
            if !simple.redirections.is_empty() {
                return None;
            }
            if simple.words.is_empty() {
                let mut subst_status = None;
                for a in &simple.assignments {
                    if let [WordPart::Arith { expr, .. }] = a.value.parts.as_slice()
                        && !expr.contains(['$', '"'])
                    {
                        match eval_arith(expr, &mut session.env) {
                            Ok(val) => {
                                session.env.set_i64(&a.name, val);
                                continue;
                            }
                            Err(diag) => {
                                sink.diag(&diag);
                                session.env.set_pipestatus_single(1);
                                return Some(1);
                            }
                        }
                    }
                    let val = match expand_word_with(&a.value, session, &mut |s, src| {
                        run_cmd_subst(s, src, sink, &mut subst_status)
                    }) {
                        Ok(v) => v,
                        Err(diag) => {
                            sink.diag(&diag);
                            session.env.set_pipestatus_single(1);
                            return Some(1);
                        }
                    };
                    session.env.insert_str(&a.name, &val);
                }
                let code = subst_status.unwrap_or(0);
                session.env.set_pipestatus_single(code);
                return Some(code);
            }
            if !simple.assignments.is_empty() {
                return None;
            }
            let [WordPart::Literal { text: name, .. }] = simple.words[0].parts.as_slice() else {
                return None;
            };
            if (name == "[" || name == "test")
                && let Some(code) = try_eval_bracket_binary(session, &simple.words, name == "[")
            {
                session.env.set_pipestatus_single(code);
                return Some(code);
            }
            if name == "source" || name == "." {
                let mut subst_status = None;
                let argv = match expand_words_with(&simple.words, session, &mut |s, src| {
                    run_cmd_subst(s, src, sink, &mut subst_status)
                }) {
                    Ok(v) => v,
                    Err(diag) => {
                        sink.diag(&diag);
                        session.env.set_pipestatus_single(1);
                        return Some(1);
                    }
                };
                let code = run_source(session, argv.get(1..).unwrap_or(&[]), sink);
                session.env.set_pipestatus_single(code);
                return Some(code);
            }
            if !is_special_builtin(name)
                && let Some(body) = session.functions.get(name.as_str()).cloned()
            {
                let mut subst_status = None;
                let argv = match expand_words_with(&simple.words, session, &mut |s, src| {
                    run_cmd_subst(s, src, sink, &mut subst_status)
                }) {
                    Ok(v) => v,
                    Err(diag) => {
                        sink.diag(&diag);
                        session.env.set_pipestatus_single(1);
                        return Some(1);
                    }
                };
                let started_tx = if session.tx_depth == 0 {
                    session.begin_tx(name.clone());
                    session.tx_depth += 1;
                    true
                } else {
                    false
                };
                let code = exec_function(session, &body, argv.get(1..).unwrap_or(&[]), &[], sink);
                if started_tx {
                    session.tx_depth = session.tx_depth.saturating_sub(1);
                    session.finish_tx();
                }
                session.env.set_pipestatus_single(code);
                return Some(code);
            }
            let builtin = stage_builtin(name)?;
            let sig = builtin.signature();
            if sig.tx != TxPolicy::Skip || sig.strict_options || sig.input != InputMode::None {
                return None;
            }
            let mut subst_status = None;
            let argv = match expand_words_with(&simple.words, session, &mut |s, src| {
                run_cmd_subst(s, src, sink, &mut subst_status)
            }) {
                Ok(v) => v,
                Err(diag) => {
                    sink.diag(&diag);
                    session.env.set_pipestatus_single(1);
                    return Some(1);
                }
            };
            let rest = argv.get(1..).unwrap_or(&[]);
            if builtin.text_writes(rest).is_some() {
                return None;
            }
            let result = builtin.run(session, rest, Value::Empty);
            let reports = session.take_reports();
            for report in &reports {
                sink.diag(report);
            }
            let soft_failure = i32::from(reports.iter().any(|r| !r.code.starts_with("W_")));
            let status = match result {
                Ok(Value::Empty) => soft_failure,
                Ok(value) => {
                    let columns = session.env.get("COLUMNS");
                    sink.emit(value, columns.as_deref());
                    soft_failure
                }
                Err(diag) => {
                    if !diag.message.is_empty() {
                        sink.diag(&diag);
                    }
                    diag_status(&diag)
                }
            };
            session.env.set_pipestatus_single(status);
            Some(status)
        }
        _ => None,
    }
}

fn run_pipeline_inner(
    session: &mut Session,
    pipeline: &Pipeline,
    background: bool,
    source: &str,
    sink: &Sink,
) -> i32 {
    if !background
        && let [cmd] = pipeline.commands.as_slice()
        && let Some(status) = try_run_single_stage_fast(session, cmd, sink)
    {
        return status;
    }

    let pipefail = session.pipefail;
    let started_tx = if session.tx_depth == 0 {
        begin_pipeline_tx(session, pipeline)
    } else {
        false
    };
    if started_tx {
        session.tx_depth += 1;
    }
    let capture = match pipeline.commands.as_slice() {
        [Command::PosixFallback { .. }] if !background => EnvCapture::create(session),
        _ => None,
    };
    let mut stages = match build_stages(session, pipeline, sink, capture.as_ref()) {
        Ok(stages) => stages,
        Err(diag) => {
            sink.diag(&diag);
            if started_tx {
                session.tx_depth = session.tx_depth.saturating_sub(1);
                session.finish_tx();
            }
            return 1;
        }
    };
    if background
        && stages
            .iter()
            .any(|s| !matches!(s.kind, StageKind::External | StageKind::Assign))
    {
        match detached_stage(session, pipeline, source, sink) {
            Ok(stage) => stages = vec![stage],
            Err(diag) => {
                sink.diag(&diag);
                if started_tx {
                    session.tx_depth = session.tx_depth.saturating_sub(1);
                    session.finish_tx();
                }
                return 1;
            }
        }
    }
    let (status, tracked) = std::thread::scope(|scope| {
        let plan = Plan {
            sink,
            scope,
            background,
        };
        run_stages(session, &stages, &plan, pipefail)
    });
    if let Some(pgid) = tracked {
        session.kill.untrack(pgid);
    }
    if started_tx {
        session.tx_depth = session.tx_depth.saturating_sub(1);
        session.finish_tx();
    }
    if let Some(capture) = capture {
        capture.apply(session);
    }
    status
}

fn detached_stage<'a>(
    session: &Session,
    pipeline: &Pipeline,
    source: &str,
    sink: &Sink,
) -> Result<Stage<'a>, StructuredDiagnostic> {
    let exe = std::env::current_exe()
        .map_err(|e| StructuredDiagnostic::from_io("E_SPAWN", &e, Some(pipeline.span)))?;
    let text = pipeline.span.slice(source).to_string();
    let mut argv = vec![exe.to_string_lossy().into_owned()];
    if matches!(
        sink,
        Sink::Tty {
            mode: SurfaceMode::TernSurfaceProtocol
        }
    ) {
        argv.push("--tsp".to_string());
    }
    argv.push("--last-status".to_string());
    argv.push(session.last_status.to_string());
    if let Some(pid) = session.env.get("!") {
        argv.push("--last-bg".to_string());
        argv.push(pid);
    }
    argv.push("-c".to_string());
    argv.push(text.clone());
    Ok(Stage {
        kind: StageKind::External,
        label: text.clone(),
        argv,
        display: Some(text),
        env: Vec::new(),
        redirs: &[],
        pipe_both: false,
        stage_count: 1,
        assign_status: 0,
    })
}

fn command_name(session: &Session, cmd: &Command) -> Option<String> {
    match cmd {
        Command::Simple(simple) => command_word(&simple.words, session),
        Command::If { .. } => Some("if".to_string()),
        Command::For { .. } => Some("for".to_string()),
        Command::While { until, .. } => Some(if *until { "until" } else { "while" }.to_string()),
        Command::Group { .. } => Some("group".to_string()),
        Command::DoubleBracket { .. } => Some("[[".to_string()),
        Command::FuncDef { .. } => Some("function".to_string()),
        Command::PosixFallback { .. } => None,
    }
}

fn skips_tx(name: &str) -> bool {
    matches!(name, "[[" | "function")
        || lookup(name).is_some_and(|b| {
            let sig = b.signature();
            sig.tx == TxPolicy::Skip && sig.name == name
        })
}

fn stage_builtin(name: &str) -> Option<&'static dyn Builtin> {
    lookup(name).filter(|b| b.signature().placement == Placement::Any)
}

fn defers_to_executable(
    session: &mut Session,
    builtin: &dyn Builtin,
    argv: &[String],
    sink: &Sink,
) -> bool {
    let sig = builtin.signature();
    if !sig.strict_options {
        return false;
    }
    let Some(option) = Args::unknown_option(sig, &argv[1..]) else {
        return false;
    };
    let Some(path) = find_executable(session, &argv[0]) else {
        return false;
    };
    if session.first_fallback(&argv[0]) {
        sink.stderr_line(&format!(
            "koa: {}: '{option}' is not built in, running {}",
            argv[0],
            path.display()
        ));
    }
    true
}

fn defers_non_regular_cat(session: &Session, builtin: &dyn Builtin, argv: &[String]) -> bool {
    let sig = builtin.signature();
    if sig.name != "cat" || find_executable(session, "cat").is_none() {
        return false;
    }
    let Ok(parsed) = Args::parse(sig, &argv[1..]) else {
        return false;
    };
    if parsed.has("raw") {
        return false;
    }
    parsed.operands.iter().any(|op| {
        *op != "-"
            && std::fs::metadata(resolve_path(session, op))
                .is_ok_and(|meta| !meta.is_file() && !meta.is_dir())
    })
}

fn run_cmd_subst(
    session: &mut Session,
    src: &str,
    parent_sink: &Sink,
    last_status: &mut Option<i32>,
) -> Result<String, StructuredDiagnostic> {
    let program = session.parse(src)?;
    let mut sub = session.fork_detached();
    sub.errexit = false;
    let (tx, rx) = std::sync::mpsc::sync_channel::<Chunk>(256);
    let mut captured = Vec::new();
    let code = std::thread::scope(|scope| {
        let drain = scope.spawn(|| {
            let mut out = Vec::new();
            for chunk in rx {
                match chunk {
                    Chunk::Stdout(bytes) => out.extend_from_slice(&bytes),
                    Chunk::Batch(batch) => {
                        out.extend_from_slice(&Value::Batch(batch).into_text_bytes());
                    }
                    Chunk::Stderr(bytes) => parent_sink.stderr(bytes),
                    Chunk::Diag(diag) => parent_sink.diag(&diag),
                }
            }
            out
        });
        let sub_sink = Sink::Capture(tx);
        let code = run_program(&mut sub, &program, &sub_sink);
        drop(sub_sink);
        if let Ok(bytes) = drain.join() {
            captured = bytes;
        }
        code
    });
    for path in sub.read_files {
        if !session.read_files.contains(&path) {
            session.read_files.push(path);
        }
    }
    *last_status = Some(code);
    while captured.last() == Some(&b'\n') {
        captured.pop();
    }
    Ok(String::from_utf8_lossy(&captured).into_owned())
}

fn run_alone(session: &mut Session, simple: &SimpleCommand, sink: &Sink) -> Option<i32> {
    let name = command_word(&simple.words, session)?;
    if !is_special_builtin(&name) && session.functions.contains_key(&name) {
        return None;
    }
    let builtin = lookup(&name)?;
    if builtin.signature().placement != Placement::SoleStage {
        return None;
    }
    let mut subst_status = None;
    let args = match expand_words_with(&simple.words, session, &mut |s, cmd| {
        run_cmd_subst(s, cmd, sink, &mut subst_status)
    }) {
        Ok(args) => args,
        Err(diag) => {
            sink.diag(&diag);
            return Some(1);
        }
    };
    Some(builtin.run_alone(session, args.get(1..)?, sink))
}

fn begin_pipeline_tx(session: &mut Session, pipeline: &Pipeline) -> bool {
    let first_cmd_name = pipeline
        .commands
        .first()
        .and_then(|c| command_name(session, c));
    if !first_cmd_name.as_deref().is_some_and(skips_tx) {
        let summary = first_cmd_name.unwrap_or_else(|| "pipeline".to_string());
        session.begin_tx(summary);
        true
    } else {
        false
    }
}

fn build_stages<'a>(
    session: &mut Session,
    pipeline: &'a Pipeline,
    sink: &Sink,
    capture: Option<&EnvCapture>,
) -> Result<Vec<Stage<'a>>, StructuredDiagnostic> {
    let mut stages = Vec::with_capacity(pipeline.commands.len());
    for (idx, cmd) in pipeline.commands.iter().enumerate() {
        let pipe_both = pipeline.pipe_both.get(idx).copied().unwrap_or(false);
        let stage = match cmd {
            Command::If { redirections, .. }
            | Command::For { redirections, .. }
            | Command::While { redirections, .. }
            | Command::Group { redirections, .. } => Stage {
                kind: StageKind::Compound(cmd),
                label: command_name(session, cmd).unwrap_or_else(|| "compound".to_string()),
                argv: Vec::new(),
                display: None,
                env: Vec::new(),
                redirs: redirections,
                pipe_both,
                stage_count: 1,
                assign_status: 0,
            },
            Command::DoubleBracket { .. } | Command::FuncDef { .. } => Stage {
                kind: StageKind::Compound(cmd),
                label: command_name(session, cmd).unwrap_or_else(|| "compound".to_string()),
                argv: Vec::new(),
                display: None,
                env: Vec::new(),
                redirs: &[],
                pipe_both,
                stage_count: 1,
                assign_status: 0,
            },
            Command::PosixFallback { raw, .. } => {
                let shell = if find_executable(session, "bash").is_some() {
                    "bash"
                } else {
                    "sh"
                };
                let mut argv = match capture {
                    Some(capture) => capture.argv(shell, raw),
                    None => vec![shell.to_string(), "-c".to_string(), raw.clone()],
                };
                argv.splice(1..1, option_flags(session, shell));
                Stage {
                    kind: StageKind::External,
                    label: raw.clone(),
                    argv,
                    display: Some(format!("{shell} -c {raw}")),
                    env: capture.map(EnvCapture::env).unwrap_or_default(),
                    redirs: &[],
                    pipe_both,
                    stage_count: 1,
                    assign_status: 0,
                }
            }
            Command::Simple(simple) => {
                let mut subst_status = None;
                let argv = expand_words_with(&simple.words, session, &mut |s, cmd| {
                    run_cmd_subst(s, cmd, sink, &mut subst_status)
                })?;
                let mut env = Vec::with_capacity(simple.assignments.len());
                for a in &simple.assignments {
                    let val = expand_word_with(&a.value, session, &mut |s, cmd| {
                        run_cmd_subst(s, cmd, sink, &mut subst_status)
                    })?;
                    env.push((a.name.clone(), val));
                }
                if let Some(name) = argv.first() {
                    if name == "source" || name == "." {
                        Stage {
                            kind: StageKind::Source,
                            label: name.clone(),
                            argv,
                            display: None,
                            env,
                            redirs: &simple.redirections,
                            pipe_both,
                            stage_count: 1,
                            assign_status: 0,
                        }
                    } else if !is_special_builtin(name)
                        && let Some(body) = session.functions.get(name).cloned()
                    {
                        Stage {
                            kind: StageKind::Function(body),
                            label: name.clone(),
                            argv,
                            display: None,
                            env,
                            redirs: &simple.redirections,
                            pipe_both,
                            stage_count: 1,
                            assign_status: 0,
                        }
                    } else {
                        let builtin = stage_builtin(name)
                            .filter(|b| !defers_to_executable(session, *b, &argv, sink))
                            .filter(|b| !defers_non_regular_cat(session, *b, &argv));
                        match builtin {
                            Some(builtin) => Stage {
                                kind: StageKind::Builtin(builtin),
                                label: name.clone(),
                                argv,
                                display: None,
                                env,
                                redirs: &simple.redirections,
                                pipe_both,
                                stage_count: 1,
                                assign_status: 0,
                            },
                            None => {
                                if NETWORK_COMMANDS.contains(&name.as_str()) {
                                    session.taint = TaintLevel::UntrustedExternal;
                                }
                                Stage {
                                    kind: StageKind::External,
                                    label: name.clone(),
                                    argv,
                                    display: None,
                                    env,
                                    redirs: &simple.redirections,
                                    pipe_both,
                                    stage_count: 1,
                                    assign_status: 0,
                                }
                            }
                        }
                    }
                } else {
                    for (name, value) in env {
                        session.env.insert(name, value);
                    }
                    Stage {
                        kind: StageKind::Assign,
                        label: String::new(),
                        argv,
                        display: None,
                        env: Vec::new(),
                        redirs: &simple.redirections,
                        pipe_both,
                        stage_count: 1,
                        assign_status: subst_status.unwrap_or(0),
                    }
                }
            }
        };
        stages.push(stage);
    }
    fuse_cat_slice(session, &mut stages);
    Ok(stages)
}

fn option_flags(session: &Session, shell: &str) -> Vec<String> {
    let mut flags = Vec::new();
    if session.errexit {
        flags.push("-e".to_string());
    }
    if session.noglob {
        flags.push("-f".to_string());
    }
    if session.nounset {
        flags.push("-u".to_string());
    }
    if session.pipefail && shell == "bash" {
        flags.extend(["-o".to_string(), "pipefail".to_string()]);
    }
    if shell == "bash" {
        flags.extend(["-O".to_string(), "globstar".to_string()]);
    }
    flags
}

fn summarize(stages: &[Stage]) -> String {
    stages
        .iter()
        .map(|s| {
            s.display.clone().unwrap_or_else(|| {
                if s.argv.is_empty() {
                    s.label.clone()
                } else {
                    s.argv.join(" ")
                }
            })
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn combine_output(out_bytes: &[u8], batches: &[RecordBatch]) -> Vec<u8> {
    let mut buf = out_bytes.to_vec();
    for b in batches {
        buf.extend_from_slice(&Value::Batch(b.clone()).into_text_bytes());
    }
    buf
}

fn has_output_redirs(redirs: &[Redirection]) -> bool {
    redirs.iter().any(|r| {
        matches!(
            r.kind,
            RedirectKind::StdoutTrunc
                | RedirectKind::StdoutAppend
                | RedirectKind::StderrTrunc
                | RedirectKind::StderrAppend
                | RedirectKind::StderrToStdout
                | RedirectKind::StdoutAndStderrTrunc
        )
    })
}

fn split_lines_preserving_nl(bytes: &[u8]) -> VecDeque<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut queue = VecDeque::new();
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        if ch == '\n' {
            queue.push_back(text[start..=i].to_string());
            start = i + 1;
        }
    }
    if start < text.len() {
        queue.push_back(text[start..].to_string());
    }
    queue
}

fn write_redir_file(
    session: &mut Session,
    redir: &Redirection,
    append: bool,
    bytes: &[u8],
) -> Result<(), StructuredDiagnostic> {
    let Some(target) = &redir.target else {
        return Err(StructuredDiagnostic::new(
            "E_REDIR",
            "missing redirection target",
            Some(redir.span),
            None,
        ));
    };
    let raw = expand_word(target, &session.env, session.last_status);
    let path = session.cwd.join(raw);
    session.check_write_allowed(&path)?;
    session.record_output_target(&path);
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(!append)
        .append(append)
        .open(&path)
        .map_err(|e| StructuredDiagnostic::from_io("E_REDIR", &e, Some(redir.span)))?;
    file.write_all(bytes)
        .map_err(|e| StructuredDiagnostic::from_io("E_REDIR", &e, Some(redir.span)))?;
    session.record_mutation(path.to_string_lossy().to_string());
    Ok(())
}

fn run_inprocess_stage<F>(
    session: &mut Session,
    stage: &Stage,
    flow: &mut Flow,
    launched: &Launched,
    plan: &Plan,
    last: bool,
    body_fn: F,
) -> i32
where
    F: FnOnce(&mut Session, &Sink) -> i32,
{
    let from_file = stage
        .redirs
        .iter()
        .rev()
        .find(|r| r.kind == RedirectKind::Stdin);
    let flowed = std::mem::replace(flow, Flow::None);
    let incoming_bytes: Option<Vec<u8>> = if let Some(redir) = from_file {
        match read_redirect_file(session, redir).and_then(|f| {
            read_bounded(f, None)
                .map_err(|e| StructuredDiagnostic::from_io("E_REDIR", &e, Some(redir.span)))
        }) {
            Ok(bytes) => Some(bytes),
            Err(diag) => {
                plan.sink.diag(&diag);
                return 1;
            }
        }
    } else {
        match flowed {
            Flow::None => None,
            Flow::Value(val) => Some(val.into_text_bytes()),
            Flow::Pipe(fd) => {
                let res = match launched.pgid {
                    Some(producers) if session.interactive => {
                        read_pipe_watching(plan, fd, producers, None)
                    }
                    _ => read_pipe(fd, None),
                };
                match res {
                    Ok(bytes) => Some(bytes),
                    Err(e) => {
                        plan.sink
                            .diag(&StructuredDiagnostic::from_io("E_PIPE", &e, None));
                        return 1;
                    }
                }
            }
        }
    };

    let mut replaced_stdin = false;
    let mut prev_stdin = None;
    if let Some(bytes) = incoming_bytes {
        prev_stdin = session
            .stdin_lines
            .replace(split_lines_preserving_nl(&bytes));
        replaced_stdin = true;
    }

    let needs_capture = !last || has_output_redirs(stage.redirs);
    let status = if !needs_capture {
        body_fn(session, plan.sink)
    } else {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Chunk>(256);
        let mut out_bytes = Vec::new();
        let mut err_bytes = Vec::new();
        let mut batches: Vec<RecordBatch> = Vec::new();
        let mut diags: Vec<StructuredDiagnostic> = Vec::new();
        let code = std::thread::scope(|scope| {
            let drain = scope.spawn(|| {
                let mut ob = Vec::new();
                let mut eb = Vec::new();
                let mut bs = Vec::new();
                let mut ds = Vec::new();
                for chunk in rx {
                    match chunk {
                        Chunk::Stdout(b) => ob.extend_from_slice(&b),
                        Chunk::Stderr(b) => eb.extend_from_slice(&b),
                        Chunk::Batch(b) => bs.push(b),
                        Chunk::Diag(d) => ds.push(*d),
                    }
                }
                (ob, eb, bs, ds)
            });
            let cap_sink = Sink::Capture(tx);
            let code = body_fn(session, &cap_sink);
            drop(cap_sink);
            if let Ok((ob, eb, bs, ds)) = drain.join() {
                out_bytes = ob;
                err_bytes = eb;
                batches = bs;
                diags = ds;
            }
            code
        });

        let mut stderr_to_stdout = false;
        let mut stdout_redir: Option<(&Redirection, bool)> = None;
        let mut stderr_redir: Option<(&Redirection, bool)> = None;
        let mut both_redir: Option<&Redirection> = None;
        for r in stage.redirs {
            match r.kind {
                RedirectKind::StdoutTrunc => stdout_redir = Some((r, false)),
                RedirectKind::StdoutAppend => stdout_redir = Some((r, true)),
                RedirectKind::StderrTrunc => {
                    stderr_to_stdout = false;
                    stderr_redir = Some((r, false));
                }
                RedirectKind::StderrAppend => {
                    stderr_to_stdout = false;
                    stderr_redir = Some((r, true));
                }
                RedirectKind::StderrToStdout => {
                    stderr_to_stdout = true;
                    stderr_redir = None;
                }
                RedirectKind::StdoutAndStderrTrunc => {
                    both_redir = Some(r);
                    stdout_redir = None;
                    stderr_redir = None;
                }
                RedirectKind::Stdin => {}
            }
        }

        let mut redir_failed = false;
        if let Some(r) = both_redir {
            let mut all = combine_output(&out_bytes, &batches);
            all.extend_from_slice(&err_bytes);
            if let Err(d) = write_redir_file(session, r, false, &all) {
                plan.sink.diag(&d);
                redir_failed = true;
            }
            out_bytes.clear();
            batches.clear();
            err_bytes.clear();
        } else {
            if stderr_to_stdout {
                out_bytes.extend_from_slice(&err_bytes);
                err_bytes.clear();
            } else if let Some((r, append)) = stderr_redir {
                if let Err(d) = write_redir_file(session, r, append, &err_bytes) {
                    plan.sink.diag(&d);
                    redir_failed = true;
                }
                err_bytes.clear();
            }
            if let Some((r, append)) = stdout_redir {
                let all = combine_output(&out_bytes, &batches);
                if let Err(d) = write_redir_file(session, r, append, &all) {
                    plan.sink.diag(&d);
                    redir_failed = true;
                }
                out_bytes.clear();
                batches.clear();
            }
        }

        for d in diags {
            plan.sink.diag(&d);
        }
        if !err_bytes.is_empty() {
            if !last && stage.pipe_both {
                out_bytes.extend_from_slice(&err_bytes);
            } else {
                plan.sink.stderr(err_bytes);
            }
        }
        if !last {
            if out_bytes.is_empty() && batches.len() == 1 {
                if let Some(batch) = batches.into_iter().next() {
                    *flow = Flow::Value(Value::Batch(batch));
                }
            } else {
                for b in batches {
                    out_bytes.extend_from_slice(&Value::Batch(b).into_text_bytes());
                }
                *flow = if out_bytes.is_empty() {
                    Flow::Value(Value::Empty)
                } else {
                    Flow::Value(Value::Bytes(out_bytes))
                };
            }
        } else {
            if !out_bytes.is_empty() {
                plan.sink.stdout(out_bytes);
            }
            let columns = session.env.get("COLUMNS");
            for b in batches {
                plan.sink.emit(Value::Batch(b), columns.as_deref());
            }
        }
        if redir_failed { 1 } else { code }
    };

    if replaced_stdin {
        session.stdin_lines = prev_stdin;
    }
    status
}

fn exec_compound(session: &mut Session, cmd: &Command, sink: &Sink) -> i32 {
    match cmd {
        Command::FuncDef { name, body, .. } => {
            session
                .functions
                .insert(name.clone(), Arc::new((**body).clone()));
            0
        }
        Command::DoubleBracket { tokens, .. } => {
            let mut subst_status = None;
            match eval_double_bracket(session, tokens, &mut |s, src| {
                run_cmd_subst(s, src, sink, &mut subst_status)
            }) {
                Ok(true) => 0,
                Ok(false) => 1,
                Err(diag) => {
                    sink.diag(&diag);
                    diag_status(&diag)
                }
            }
        }
        Command::Group { body, .. } => run_program(session, body, sink),
        Command::If {
            branches,
            else_branch,
            ..
        } => {
            for (cond, body) in branches {
                session.errexit_guard += 1;
                let cond_status = run_program(session, cond, sink);
                session.errexit_guard = session.errexit_guard.saturating_sub(1);
                if session.flow_control.is_some() || session.should_exit.is_some() {
                    return cond_status;
                }
                if cond_status == 0 {
                    return run_program(session, body, sink);
                }
            }
            match else_branch {
                Some(eb) => run_program(session, eb, sink),
                None => 0,
            }
        }
        Command::For {
            var, words, body, ..
        } => {
            let items = match words {
                Some(ws) => {
                    let mut subst_status = None;
                    match expand_for_words_with(ws, session, &mut |s, src| {
                        run_cmd_subst(s, src, sink, &mut subst_status)
                    }) {
                        Ok(v) => v,
                        Err(diag) => {
                            sink.diag(&diag);
                            return diag_status(&diag);
                        }
                    }
                }
                None => session.positional().to_vec(),
            };
            let mut status = 0;
            session.loop_depth += 1;
            for item in items {
                if session.kill.is_killed() {
                    status = KILLED_STATUS;
                    break;
                }
                session.env.insert(var.clone(), item);
                status = run_program(session, body, sink);
                if session.should_exit.is_some() {
                    break;
                }
                match session.flow_control {
                    Some(FlowControl::Break(n)) => {
                        session.flow_control = (n > 1).then_some(FlowControl::Break(n - 1));
                        break;
                    }
                    Some(FlowControl::Continue(n)) => {
                        if n > 1 {
                            session.flow_control = Some(FlowControl::Continue(n - 1));
                            break;
                        }
                        session.flow_control = None;
                    }
                    Some(FlowControl::Return(_)) => break,
                    None => {}
                }
            }
            session.loop_depth = session.loop_depth.saturating_sub(1);
            status
        }
        Command::While {
            until, cond, body, ..
        } => {
            let mut status = 0;
            session.loop_depth += 1;
            loop {
                if session.kill.is_killed() {
                    status = KILLED_STATUS;
                    break;
                }
                session.errexit_guard += 1;
                let cond_status = run_program(session, cond, sink);
                session.errexit_guard = session.errexit_guard.saturating_sub(1);
                if session.should_exit.is_some() {
                    status = cond_status;
                    break;
                }
                match session.flow_control {
                    Some(FlowControl::Break(n)) => {
                        session.flow_control = (n > 1).then_some(FlowControl::Break(n - 1));
                        break;
                    }
                    Some(FlowControl::Continue(n)) => {
                        if n > 1 {
                            session.flow_control = Some(FlowControl::Continue(n - 1));
                            break;
                        }
                        session.flow_control = None;
                        continue;
                    }
                    Some(FlowControl::Return(_)) => break,
                    None => {}
                }
                let keep_going = if *until {
                    cond_status != 0
                } else {
                    cond_status == 0
                };
                if !keep_going {
                    break;
                }
                status = run_program(session, body, sink);
                if session.should_exit.is_some() {
                    break;
                }
                match session.flow_control {
                    Some(FlowControl::Break(n)) => {
                        session.flow_control = (n > 1).then_some(FlowControl::Break(n - 1));
                        break;
                    }
                    Some(FlowControl::Continue(n)) => {
                        if n > 1 {
                            session.flow_control = Some(FlowControl::Continue(n - 1));
                            break;
                        }
                        session.flow_control = None;
                    }
                    Some(FlowControl::Return(_)) => break,
                    None => {}
                }
            }
            session.loop_depth = session.loop_depth.saturating_sub(1);
            status
        }
        Command::Simple(_) | Command::PosixFallback { .. } => 0,
    }
}

fn exec_function(
    session: &mut Session,
    body: &Command,
    args: &[String],
    prefix_env: &[(String, String)],
    sink: &Sink,
) -> i32 {
    let saved_env: Vec<(String, Option<String>)> = prefix_env
        .iter()
        .map(|(k, _)| (k.clone(), session.env.get(k)))
        .collect();
    for (k, v) in prefix_env {
        session.env.insert(k.clone(), v.clone());
    }
    session.push_frame(args.to_vec());
    let mut status = exec_compound(session, body, sink);
    if let Some(FlowControl::Return(code)) = session.flow_control {
        session.flow_control = None;
        status = code;
    }
    session.pop_frame();
    for (k, prev) in saved_env {
        match prev {
            Some(v) => {
                session.env.insert(k, v);
            }
            None => {
                session.env.remove(&k);
            }
        }
    }
    status
}

fn run_stages(
    session: &mut Session,
    stages: &[Stage],
    plan: &Plan,
    pipefail: bool,
) -> (i32, Option<Pid>) {
    let mut flow = Flow::None;
    let mut launched = Launched::default();
    let mut final_status: Option<i32> = None;
    let mut last_is_launched = false;
    let mut stage_statuses: Vec<Option<i32>> = vec![None; stages.len()];
    let mut stage_pids: Vec<Option<Pid>> = vec![None; stages.len()];

    for (idx, stage) in stages.iter().enumerate() {
        let last = idx + 1 == stages.len();
        if session.kill.is_killed() {
            final_status = Some(KILLED_STATUS);
            stage_statuses[idx] = Some(KILLED_STATUS);
            break;
        }
        last_is_launched = false;
        let twin = match stage.kind {
            StageKind::Builtin(builtin) => text_twin(session, builtin, stage, &flow),
            _ => None,
        };
        match &stage.kind {
            StageKind::Assign => {
                flow = Flow::Value(Value::Empty);
                let code = match resolve_redirs(session, stage.redirs) {
                    Ok(_) => stage.assign_status,
                    Err(diag) => {
                        plan.sink.diag(&diag);
                        1
                    }
                };
                final_status = Some(code);
                stage_statuses[idx] = Some(code);
            }
            StageKind::Compound(cmd) => {
                let code = run_inprocess_stage(
                    session,
                    stage,
                    &mut flow,
                    &launched,
                    plan,
                    last,
                    |s, sink| exec_compound(s, cmd, sink),
                );
                final_status = Some(code);
                stage_statuses[idx] = Some(code);
            }
            StageKind::Function(body) => {
                let args = stage.argv.get(1..).unwrap_or(&[]);
                let env = &stage.env;
                let code = run_inprocess_stage(
                    session,
                    stage,
                    &mut flow,
                    &launched,
                    plan,
                    last,
                    |s, sink| exec_function(s, body, args, env, sink),
                );
                final_status = Some(code);
                stage_statuses[idx] = Some(code);
            }
            StageKind::Source => {
                let args = stage.argv.get(1..).unwrap_or(&[]);
                let code = run_inprocess_stage(
                    session,
                    stage,
                    &mut flow,
                    &launched,
                    plan,
                    last,
                    |s, sink| run_source(s, args, sink),
                );
                final_status = Some(code);
                stage_statuses[idx] = Some(code);
            }
            StageKind::Builtin(builtin) if twin.is_none() => {
                let builtin = *builtin;
                let input = take_builtin_input(session, builtin, stage, &mut flow, &launched, plan);
                let result = input.and_then(|value| builtin.run(session, &stage.argv[1..], value));
                let reports = session.take_reports();
                for report in &reports {
                    plan.sink.diag(report);
                }
                let soft_failure = i32::from(reports.iter().any(|r| !r.code.starts_with("W_")));
                let status = match result {
                    Ok(value) if last => match finish_builtin_output(session, stage, value) {
                        Ok(value) => {
                            let columns = stage
                                .env
                                .iter()
                                .rev()
                                .find(|(name, _)| name == "COLUMNS")
                                .map(|(_, value)| value.clone())
                                .or_else(|| session.env.get("COLUMNS"));
                            plan.sink.emit(value, columns.as_deref());
                            soft_failure
                        }
                        Err(diag) => {
                            plan.sink.diag(&diag);
                            diag_status(&diag)
                        }
                    },
                    Ok(value) => {
                        flow = Flow::Value(value);
                        soft_failure
                    }
                    Err(diag) => {
                        if !diag.message.is_empty() {
                            plan.sink.diag(&diag);
                        }
                        flow = Flow::Value(Value::Empty);
                        diag_status(&diag)
                    }
                };
                final_status = Some(status);
                stage_statuses[idx] = Some(status);
            }
            StageKind::Builtin(_) | StageKind::External => {
                let targets = twin.unwrap_or_default();
                for path in &targets {
                    session.record_output_target(path);
                }
                match launch_external(session, stage, &mut flow, plan, last, &mut launched) {
                    Ok(()) => {
                        for path in targets {
                            session.record_mutation(path.to_string_lossy().to_string());
                        }
                        last_is_launched = true;
                        final_status = None;
                        stage_pids[idx] = launched.last_pid;
                    }
                    Err(LaunchError { status, diag }) => {
                        plan.sink.diag(&diag);
                        flow = Flow::Value(Value::Empty);
                        final_status = Some(status);
                        stage_statuses[idx] = Some(status);
                    }
                }
            }
        }
    }
    drop(flow);

    let tracked = launched.tracked;
    let summary = summarize(stages);
    let Some(pgid) = launched.pgid else {
        let codes: Vec<i32> = stages
            .iter()
            .zip(&stage_statuses)
            .flat_map(|(stage, s)| std::iter::repeat_n(s.unwrap_or(0), stage.stage_count))
            .collect();
        let status = record_pipestatus(session, &codes, final_status.unwrap_or(0), pipefail);
        return (status, tracked);
    };
    if plan.background {
        let last = launched.last_pid.unwrap_or(pgid);
        session.env.set_last_background(last.as_raw());
        let id = session.add_job(
            pgid,
            launched.pids,
            launched.last_pid,
            None,
            summary,
            JobState::Running,
        );
        plan.sink.stderr_line(&format!("[{id}] {last}"));
        return (final_status.unwrap_or(0), tracked);
    }
    let watch = last_is_launched.then_some(launched.last_pid).flatten();
    let finished = finish_foreground(
        session,
        plan.sink,
        pgid,
        &launched.pids,
        watch,
        &summary,
        None,
    );
    let waited = finished.status;
    let codes: Vec<i32> = stages
        .iter()
        .zip(stage_statuses.iter().zip(&stage_pids))
        .flat_map(|(stage, (status, pid))| {
            let code = status
                .or_else(|| {
                    let pid = (*pid)?;
                    finished
                        .exits
                        .iter()
                        .find(|(p, _)| *p == pid)
                        .map(|(_, code)| *code)
                })
                .unwrap_or(waited);
            std::iter::repeat_n(code, stage.stage_count)
        })
        .collect();
    let status = record_pipestatus(session, &codes, final_status.unwrap_or(waited), pipefail);
    (status, tracked)
}

fn record_pipestatus(session: &mut Session, codes: &[i32], last: i32, pipefail: bool) -> i32 {
    if !codes.is_empty() {
        let joined = codes
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        session.env.set_pipestatus(joined);
    }
    if pipefail {
        codes
            .iter()
            .rev()
            .copied()
            .find(|&c| c != 0)
            .unwrap_or(last)
    } else {
        last
    }
}

fn text_twin(
    session: &Session,
    builtin: &dyn Builtin,
    stage: &Stage,
    flow: &Flow,
) -> Option<Vec<PathBuf>> {
    let writes = builtin.text_writes(&stage.argv[1..])?;
    let reads_table = matches!(flow, Flow::Value(Value::Batch(batch)) if !is_hashline(batch))
        && !stage.redirs.iter().any(|r| r.kind == RedirectKind::Stdin);
    if reads_table || find_executable(session, &stage.argv[0]).is_none() {
        return None;
    }
    Some(
        writes
            .iter()
            .map(|raw| resolve_path(session, raw))
            .collect(),
    )
}

fn take_builtin_input(
    session: &mut Session,
    builtin: &dyn Builtin,
    stage: &Stage,
    flow: &mut Flow,
    launched: &Launched,
    plan: &Plan,
) -> Result<Value, StructuredDiagnostic> {
    let reads = builtin.reads_input(&stage.argv[1..]);
    let bound = builtin.read_bound(&stage.argv[1..]);
    let from_file = stage
        .redirs
        .iter()
        .rev()
        .find(|r| r.kind == RedirectKind::Stdin);
    let flowed = std::mem::replace(flow, Flow::None);
    if let Some(redir) = from_file {
        let file = read_redirect_file(session, redir)?;
        if !reads {
            return Ok(Value::Empty);
        }
        return read_bounded(file, bound)
            .map(Value::Bytes)
            .map_err(|e| StructuredDiagnostic::from_io("E_REDIR", &e, Some(redir.span)));
    }
    if !reads {
        return Ok(Value::Empty);
    }
    match flowed {
        Flow::None if session.stdin_lines.is_some() => {
            if builtin.signature().name == "read" {
                Ok(Value::Empty)
            } else {
                let mut bytes = Vec::new();
                if let Some(queue) = session.stdin_lines.as_mut() {
                    while let Some(line) = queue.pop_front() {
                        bytes.extend_from_slice(line.as_bytes());
                    }
                }
                Ok(Value::Bytes(bytes))
            }
        }
        Flow::None if reads_shell_stdin(builtin, stage, plan) => {
            read_bounded(std::io::stdin().lock(), bound)
                .map(Value::Bytes)
                .map_err(|e| StructuredDiagnostic::from_io("E_STDIN", &e, None))
        }
        Flow::None => Ok(Value::Empty),
        Flow::Value(value) => Ok(value),
        Flow::Pipe(fd) => match launched.pgid {
            Some(producers) if session.interactive => {
                read_pipe_watching(plan, fd, producers, bound)
            }
            _ => read_pipe(fd, bound),
        }
        .map(Value::Bytes)
        .map_err(|e| StructuredDiagnostic::from_io("E_PIPE", &e, None)),
    }
}

fn fuse_cat_slice(session: &Session, stages: &mut Vec<Stage<'_>>) {
    let mut i = 0;
    while i + 1 < stages.len() {
        let can_fuse = matches!(stages[i].kind, StageKind::Builtin(_))
            && matches!(stages[i + 1].kind, StageKind::Builtin(_))
            && stages[i].label == "cat"
            && stages[i].redirs.is_empty()
            && stages[i].argv.len() == 2
            && !stages[i].argv[1].starts_with('-')
            && matches!(stages[i + 1].label.as_str(), "first" | "last")
            && std::fs::File::open(resolve_path(session, &stages[i].argv[1]))
                .and_then(|file| file.metadata())
                .is_ok_and(|meta| meta.is_file());
        if !can_fuse {
            i += 1;
            continue;
        }
        let target = if stages[i + 1].label == "first" {
            "head"
        } else {
            "tail"
        };
        let Some(replacement) = stage_builtin(target) else {
            i += 1;
            continue;
        };
        let n = stages[i + 1]
            .argv
            .get(1)
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(1);
        let file = stages[i].argv[1].clone();
        let next = stages.remove(i + 1);
        let shown = format!("{} | {}", stages[i].argv.join(" "), next.argv.join(" "));
        stages[i].kind = StageKind::Builtin(replacement);
        stages[i].label = target.to_string();
        stages[i].argv = vec![target.to_string(), "-n".to_string(), n.to_string(), file];
        stages[i].display = Some(shown);
        stages[i].redirs = next.redirs;
        stages[i].pipe_both = next.pipe_both;
        stages[i].stage_count += next.stage_count;
    }
}

fn reads_shell_stdin(builtin: &dyn Builtin, stage: &Stage, plan: &Plan) -> bool {
    !plan.sink.is_capture()
        && !nix::unistd::isatty(0).unwrap_or(true)
        && builtin.reads_input(&stage.argv[1..])
}

fn finish_builtin_output(
    session: &mut Session,
    stage: &Stage,
    value: Value,
) -> Result<Value, StructuredDiagnostic> {
    let mut current = value;
    for redir in stage.redirs {
        if !matches!(
            redir.kind,
            RedirectKind::StdoutTrunc
                | RedirectKind::StdoutAppend
                | RedirectKind::StdoutAndStderrTrunc
        ) {
            continue;
        }
        let Some(target) = &redir.target else {
            continue;
        };
        let raw = expand_word(target, &session.env, session.last_status);
        let path = session.cwd.join(raw);
        session.check_write_allowed(&path)?;
        let bytes = current.into_text_bytes();
        session.record_output_target(&path);
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(redir.kind != RedirectKind::StdoutAppend)
            .append(redir.kind == RedirectKind::StdoutAppend)
            .open(&path)
            .map_err(|e| StructuredDiagnostic::from_io("E_REDIR", &e, Some(redir.span)))?;
        file.write_all(&bytes)
            .map_err(|e| StructuredDiagnostic::from_io("E_REDIR", &e, Some(redir.span)))?;
        session.record_mutation(path.to_string_lossy().to_string());
        current = Value::Empty;
    }
    Ok(current)
}
