use std::io::Read;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;

use nix::unistd::Pid;
use shell_kernel::{
    ByteSource, Endpoint, Fds, FrameKind, JobState, Session, Stream, find_executable,
    reap_background_jobs,
};
use shell_surface::SurfaceMode;
use shell_syntax::ast::{
    Assignment, Command, ListItem, ListOp, Name, Pipeline, Program, RedirectKind, Redirection,
    SimpleCommand, Word, WordPart,
};
use shell_value::{StructuredDiagnostic, TaintLevel, Value};

use crate::args::Args;
use crate::builtin::{Builtin, Placement, TxPolicy};
use crate::builtins::common::{is_hashline, resolve_path};
use crate::builtins::lookup;
use crate::env_capture::EnvCapture;
use crate::expand::{ExpandError, Expander, Failure};
use crate::redirect;
use crate::sink::{Sink, diag_status};
use crate::wiring::{
    LaunchError, Launched, Link, Plan, finish_foreground, launch_external, pipe, read_all,
    read_all_watching,
};

pub const KILLED_STATUS: i32 = 124;

pub const NETWORK_COMMANDS: [&str; 6] = ["curl", "wget", "nc", "ssh", "scp", "rsync"];

pub struct Ctx<'a> {
    pub mode: SurfaceMode,
    pub source: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Next,
    Break(u32),
    Continue(u32),
    Return,
    Exit,
}

pub(crate) enum StageKind {
    Assign,
    ExecRedirs,
    Alone(&'static dyn Builtin),
    Builtin(&'static dyn Builtin),
    External,
    Fallback,
}

pub(crate) struct Stage<'a> {
    pub kind: StageKind,
    pub label: String,
    pub argv: Vec<String>,
    pub display: Option<String>,
    pub env: Vec<(String, String)>,
    pub redirs: &'a [Redirection],
    pub assigns: &'a [Assignment],
    pub then_exit: bool,
}

struct PipelineEnd {
    status: i32,
    fatal: bool,
}

impl PipelineEnd {
    fn of(status: i32) -> Self {
        Self {
            status,
            fatal: false,
        }
    }
}

pub fn run_program(session: &mut Session, program: &Program, sink: &Sink) -> i32 {
    session.fds.install_base(sink.base());
    for notice in reap_background_jobs(session) {
        sink.stderr_line(&notice);
    }
    let ctx = Ctx {
        mode: sink.mode(),
        source: &program.source,
    };
    run_list(session, &program.items, &ctx);
    session.fds.retire_run();
    session.last_status
}

pub(crate) fn run_substitution(session: &mut Session, items: &[ListItem], ctx: &Ctx<'_>) -> i32 {
    run_list(session, items, ctx);
    session.last_status
}

fn stop(session: &mut Session, status: i32) -> Flow {
    if !session.interactive {
        session.should_exit = Some(status);
    }
    Flow::Exit
}

pub(crate) fn run_list(session: &mut Session, items: &[ListItem], ctx: &Ctx<'_>) -> Flow {
    let mut prev_op: Option<ListOp> = None;
    for item in items {
        let skip = match prev_op {
            Some(ListOp::And) => session.last_status != 0,
            Some(ListOp::Or) => session.last_status == 0,
            _ => false,
        };
        if !skip {
            if session.kill.is_killed() {
                session.last_status = KILLED_STATUS;
                return Flow::Exit;
            }
            let background = matches!(item.op, Some(ListOp::Background));
            let end = run_pipeline(session, &item.pipeline, background, ctx);
            session.last_status = end.status;
            if end.fatal {
                return stop(session, end.status);
            }
            if session.should_exit.is_some() {
                return Flow::Exit;
            }
            if session.errexit
                && end.status != 0
                && !item.pipeline.negated
                && !matches!(item.op, Some(ListOp::And | ListOp::Or))
            {
                return stop(session, end.status);
            }
        }
        prev_op = item.op;
    }
    Flow::Next
}

fn report(session: &Session, ctx: &Ctx<'_>, diag: &StructuredDiagnostic) {
    Sink::from_fds(&session.fds, ctx.mode).diag(diag);
}

fn failure(session: &Session, ctx: &Ctx<'_>, err: &ExpandError, single: bool) -> PipelineEnd {
    let sink = Sink::from_fds(&session.fds, ctx.mode);
    match &err.failure {
        Failure::Unbound(name) => {
            sink.stderr_line(&format!("koa: {name}: unbound variable"));
            let status = if single && !session.errexit {
                session.unbound_status
            } else {
                1
            };
            PipelineEnd {
                status,
                fatal: single,
            }
        }
        Failure::Abort => {
            sink.diag(&err.diag);
            PipelineEnd {
                status: 1,
                fatal: single,
            }
        }
        Failure::Plain => {
            sink.diag(&err.diag);
            PipelineEnd::of(1)
        }
    }
}

fn run_pipeline(
    session: &mut Session,
    pipeline: &Pipeline,
    background: bool,
    ctx: &Ctx<'_>,
) -> PipelineEnd {
    if pipeline.commands.is_empty() {
        return PipelineEnd::of(i32::from(pipeline.negated));
    }
    let single = pipeline.commands.len() == 1;
    let capture = match pipeline.commands.as_slice() {
        [Command::PosixFallback { .. }] if !background => EnvCapture::create(session),
        _ => None,
    };
    let mut stages = match build_stages(
        session,
        pipeline,
        ctx,
        !background && single,
        capture.as_ref(),
    ) {
        Ok(stages) => stages,
        Err(end) => return end,
    };
    let negate = |status: i32| {
        if pipeline.negated {
            i32::from(status == 0)
        } else {
            status
        }
    };
    if let [stage] = stages.as_slice()
        && let StageKind::Alone(builtin) = stage.kind
    {
        let status = run_alone(session, builtin, stage, ctx);
        session.vars.set_pipestatus(&[status]);
        return PipelineEnd::of(negate(status));
    }

    let pipefail = session.pipefail;
    begin_pipeline_tx(session, &stages);
    if background
        && stages
            .iter()
            .any(|s| matches!(s.kind, StageKind::Builtin(_)))
    {
        match detached_stage(session, pipeline, ctx) {
            Ok(stage) => stages = vec![stage],
            Err(diag) => {
                report(session, ctx, &diag);
                session.finish_tx();
                return PipelineEnd::of(if pipeline.negated { 0 } else { 1 });
            }
        }
    }
    let sink = Sink::from_fds(&session.fds, ctx.mode);
    let captured = [1, 2].iter().any(|&fd| {
        matches!(
            session.fds.get(fd),
            Some(Endpoint::Rpc(_) | Endpoint::Buffer(_))
        )
    });
    let end = std::thread::scope(|scope| {
        let plan = Plan {
            sink: &sink,
            ctx,
            scope,
            background,
            captured,
        };
        run_stages(session, &stages, &plan, pipefail)
    });
    if let Some(pgid) = end.tracked {
        session.kill.untrack(pgid);
    }
    session.finish_tx();
    if let Some(capture) = capture {
        capture.apply(session);
    }
    if stages.iter().any(|s| s.then_exit) {
        session.should_exit = Some(end.status);
    }
    PipelineEnd {
        status: negate(end.status),
        fatal: end.fatal,
    }
}

fn detached_stage<'a>(
    session: &Session,
    pipeline: &Pipeline,
    ctx: &Ctx<'_>,
) -> Result<Stage<'a>, StructuredDiagnostic> {
    let exe = std::env::current_exe()
        .map_err(|e| StructuredDiagnostic::from_io("E_SPAWN", &e, Some(pipeline.span)))?;
    let text = pipeline.span.slice(ctx.source).to_string();
    let mut argv = vec![exe.to_string_lossy().into_owned()];
    if ctx.mode == SurfaceMode::TernSurfaceProtocol {
        argv.push("--tsp".to_string());
    }
    argv.push("--last-status".to_string());
    argv.push(session.last_status.to_string());
    if let Some(pid) = session.vars.last_background() {
        argv.push("--last-bg".to_string());
        argv.push(pid.to_string());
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
        assigns: &[],
        then_exit: false,
    })
}

fn skips_tx(name: &str) -> bool {
    lookup(name).is_some_and(|b| {
        let sig = b.signature();
        sig.tx == TxPolicy::Skip && sig.name == name
    })
}

fn stage_builtin(name: &str, alone: bool) -> Option<(&'static dyn Builtin, bool)> {
    let builtin = lookup(name)?;
    match builtin.signature().placement {
        Placement::Any => Some((builtin, false)),
        Placement::SoleStage if alone => Some((builtin, true)),
        Placement::SoleStage => None,
    }
}

fn defers_to_executable(
    session: &mut Session,
    ctx: &Ctx<'_>,
    builtin: &dyn Builtin,
    argv: &[String],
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
        Sink::from_fds(&session.fds, ctx.mode).stderr_line(&format!(
            "koa: {}: '{option}' is not built in, running {}",
            argv[0],
            path.display()
        ));
    }
    true
}

fn is_sigil_command(words: &[Word]) -> bool {
    matches!(
        words.first().map(|w| w.parts.as_slice()),
        Some([WordPart::Literal { text, .. }]) if text.len() > 1 && text.starts_with('@')
    )
}

fn unsupported_stage(session: &Session, ctx: &Ctx<'_>, what: &str) -> PipelineEnd {
    report(
        session,
        ctx,
        &StructuredDiagnostic::new(
            "E_UNSUPPORTED",
            format!("{what} is not supported yet"),
            None,
            Some("run it explicitly with `bash -c` if you need it".to_string()),
        ),
    );
    PipelineEnd::of(2)
}

fn build_simple<'a>(
    session: &mut Session,
    ctx: &Ctx<'_>,
    simple: &'a SimpleCommand,
    alone: bool,
) -> Result<Stage<'a>, ExpandError> {
    let mut expander = Expander::new(session, ctx);
    let argv = if is_sigil_command(&simple.words) {
        let mut argv = expander.words(&simple.words[..1])?;
        for word in &simple.words[1..] {
            argv.push(expander.string(word)?);
        }
        argv
    } else {
        expander.words(&simple.words)?
    };
    let mut env = Vec::new();
    if !argv.is_empty() {
        for assignment in &simple.assignments {
            if assignment.index.is_none()
                && let shell_syntax::ast::AssignValue::Scalar(word) = &assignment.value
            {
                env.push((assignment.name.to_string(), expander.string(word)?));
            }
        }
    }
    let mut argv = argv;
    let then_exit = argv.first().is_some_and(|name| name == "exec");
    if then_exit && argv.len() > 1 {
        argv.remove(0);
    }
    let make = |kind, label: String, argv, env| Stage {
        kind,
        label,
        argv,
        display: None,
        env,
        redirs: &simple.redirections,
        assigns: &simple.assignments,
        then_exit: false,
    };
    let Some(name) = argv.first().cloned() else {
        return Ok(make(StageKind::Assign, String::new(), argv, env));
    };
    if then_exit && argv.len() == 1 {
        return Ok(make(StageKind::ExecRedirs, name, argv, env));
    }
    let builtin = stage_builtin(&name, alone)
        .filter(|(b, sole)| *sole || !defers_to_executable(session, ctx, *b, &argv));
    let mut stage = match builtin {
        Some((b, true)) => make(StageKind::Alone(b), name, argv, env),
        Some((b, false)) => make(StageKind::Builtin(b), name, argv, env),
        None => {
            if NETWORK_COMMANDS.contains(&name.as_str()) {
                session.taint = TaintLevel::UntrustedExternal;
            }
            make(StageKind::External, name, argv, env)
        }
    };
    stage.then_exit = then_exit;
    Ok(stage)
}

fn build_stages<'a>(
    session: &mut Session,
    pipeline: &'a Pipeline,
    ctx: &Ctx<'_>,
    alone: bool,
    capture: Option<&EnvCapture>,
) -> Result<Vec<Stage<'a>>, PipelineEnd> {
    let single = pipeline.commands.len() == 1;
    let mut stages = Vec::with_capacity(pipeline.commands.len());
    for cmd in &pipeline.commands {
        let stage = match cmd {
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
                    kind: StageKind::Fallback,
                    label: raw.clone(),
                    argv,
                    display: Some(format!("{shell} -c {raw}")),
                    env: capture.map(EnvCapture::env).unwrap_or_default(),
                    redirs: &[],
                    assigns: &[],
                    then_exit: false,
                }
            }
            Command::Simple(simple) => match build_simple(session, ctx, simple, alone) {
                Ok(stage) => stage,
                Err(err) => return Err(failure(session, ctx, &err, single)),
            },
            Command::Compound(_) => {
                return Err(unsupported_stage(session, ctx, "a compound command"));
            }
            Command::Function(_) => {
                return Err(unsupported_stage(session, ctx, "a function definition"));
            }
        };
        stages.push(stage);
    }
    Ok(stages)
}

fn begin_pipeline_tx(session: &mut Session, stages: &[Stage]) {
    let first = stages.first().and_then(|s| match s.kind {
        StageKind::Assign | StageKind::ExecRedirs | StageKind::Fallback => None,
        _ => s.argv.first(),
    });
    if !first.is_some_and(|name| skips_tx(name)) {
        let summary = first.cloned().unwrap_or_else(|| "pipeline".to_string());
        session.begin_tx(summary);
    }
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
    flags
}

fn summarize(stages: &[Stage]) -> String {
    stages
        .iter()
        .map(|s| s.display.clone().unwrap_or_else(|| s.argv.join(" ")))
        .collect::<Vec<_>>()
        .join(" | ")
}

struct StagesEnd {
    status: i32,
    tracked: Option<Pid>,
    fatal: bool,
}

fn run_alone(session: &mut Session, builtin: &dyn Builtin, stage: &Stage, ctx: &Ctx<'_>) -> i32 {
    let mut fds = session.fds.clone();
    if let Err(diag) = redirect::apply(session, ctx, &mut fds, stage.redirs) {
        report(session, ctx, &diag);
        return 1;
    }
    let sink = Sink::from_fds(&fds, ctx.mode);
    builtin.run_alone(session, &stage.argv[1..], &sink)
}

fn redirects_stdin(redirs: &[Redirection]) -> bool {
    redirs.iter().any(|r| {
        r.fd.unwrap_or_else(|| r.kind.default_fd()) == 0
            && !matches!(
                r.kind,
                RedirectKind::Write
                    | RedirectKind::Append
                    | RedirectKind::Clobber
                    | RedirectKind::DupWrite
            )
    })
}

enum Input {
    Ambient,
    Value(Value),
    Pipe(OwnedFd),
}

fn run_assignments(
    session: &mut Session,
    stage: &Stage,
    ctx: &Ctx<'_>,
    single: bool,
) -> PipelineEnd {
    let mut expander = Expander::new(session, ctx);
    for assignment in stage.assigns {
        if let Err(err) = expander.assign(assignment) {
            return failure(session, ctx, &err, single);
        }
    }
    PipelineEnd::of(expander.subst_status.unwrap_or(0))
}

fn read_endpoint(endpoint: &Endpoint) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    match endpoint {
        Endpoint::Tty(Stream::In) => {
            std::io::stdin().lock().read_to_end(&mut bytes)?;
        }
        Endpoint::File(fd) => {
            std::fs::File::from(fd.try_clone()?).read_to_end(&mut bytes)?;
        }
        Endpoint::Bytes(source) => bytes = source.take_rest(),
        _ => {}
    }
    Ok(bytes)
}

fn builtin_input(
    builtin: &dyn Builtin,
    stage: &Stage,
    input: Input,
    fds: &Fds,
    ambient: &Fds,
    watch: Option<Pid>,
    plan: &Plan,
) -> Result<Value, StructuredDiagnostic> {
    let stdin = fds.get(0).unwrap_or(&Endpoint::Closed);
    let redirected = !ambient.get(0).is_some_and(|e| e.same(stdin));
    let io_err = |e: std::io::Error| StructuredDiagnostic::from_io("E_STDIN", &e, None);
    if redirected && redirects_stdin(stage.redirs) {
        return read_endpoint(stdin).map(Value::Bytes).map_err(io_err);
    }
    match input {
        Input::Value(value) => Ok(value),
        Input::Pipe(fd) => match watch {
            Some(producers) => read_all_watching(plan, fd, producers),
            None => read_all(fd),
        }
        .map(Value::Bytes)
        .map_err(|e| StructuredDiagnostic::from_io("E_PIPE", &e, None)),
        Input::Ambient => {
            let readable = match stdin {
                Endpoint::Tty(Stream::In) => !nix::unistd::isatty(0).unwrap_or(true),
                Endpoint::File(_) | Endpoint::Bytes(_) => true,
                _ => false,
            };
            if readable && builtin.reads_input(&stage.argv[1..]) {
                read_endpoint(stdin).map(Value::Bytes).map_err(io_err)
            } else {
                Ok(Value::Empty)
            }
        }
    }
}

fn run_stages(session: &mut Session, stages: &[Stage], plan: &Plan, pipefail: bool) -> StagesEnd {
    let ambient = session.fds.clone();
    let mut link = Link::None;
    let mut launched = Launched::default();
    let mut final_status: Option<i32> = None;
    let mut last_is_launched = false;
    let mut fatal = false;
    let mut stage_statuses: Vec<Option<i32>> = vec![None; stages.len()];
    let mut stage_pids: Vec<Option<Pid>> = vec![None; stages.len()];
    let single = stages.len() == 1;

    for (idx, stage) in stages.iter().enumerate() {
        let last = idx + 1 == stages.len();
        if session.kill.is_killed() {
            final_status = Some(KILLED_STATUS);
            stage_statuses[idx] = Some(KILLED_STATUS);
            break;
        }
        last_is_launched = false;
        let incoming = std::mem::replace(&mut link, Link::None);
        let reads_table = matches!(&incoming, Link::Value(Value::Batch(b)) if !is_hashline(b))
            && !redirects_stdin(stage.redirs);
        let twin = match stage.kind {
            StageKind::Builtin(builtin) => text_twin(session, builtin, stage, reads_table),
            _ => None,
        };
        let native = matches!(stage.kind, StageKind::Builtin(_)) && twin.is_none();

        let mut fds = ambient.clone();
        let input = match incoming {
            Link::None => Input::Ambient,
            Link::Value(value) if native => Input::Value(value),
            Link::Value(value) => {
                fds.set(0, Endpoint::Bytes(ByteSource::new(value.into_text_bytes())));
                Input::Ambient
            }
            Link::Pipe(fd) if native => Input::Pipe(fd),
            Link::Pipe(fd) => {
                fds.set(0, Endpoint::File(Arc::new(fd)));
                Input::Ambient
            }
        };

        let mut next_pipe: Option<OwnedFd> = None;
        let mut marker: Option<Endpoint> = None;
        if !last {
            if native || matches!(stage.kind, StageKind::Assign | StageKind::ExecRedirs) {
                let (endpoint, _) = Endpoint::buffer();
                fds.set(1, endpoint.clone());
                marker = Some(endpoint);
            } else {
                match pipe() {
                    Ok((reader, writer)) => {
                        fds.set(1, Endpoint::File(Arc::new(writer)));
                        next_pipe = Some(reader);
                    }
                    Err(LaunchError { status, diag }) => {
                        plan.sink.diag(&diag);
                        link = Link::Value(Value::Empty);
                        final_status = Some(status);
                        stage_statuses[idx] = Some(status);
                        continue;
                    }
                }
            }
        }

        let view_mode = plan.ctx.mode;
        if let Err(diag) = redirect::apply(session, plan.ctx, &mut fds, stage.redirs) {
            Sink::from_fds(&fds, view_mode).diag(&diag);
            link = Link::Value(Value::Empty);
            final_status = Some(1);
            stage_statuses[idx] = Some(1);
            continue;
        }

        match stage.kind {
            StageKind::Assign => {
                let end = run_assignments(session, stage, plan.ctx, single);
                fatal |= end.fatal;
                link = Link::Value(Value::Empty);
                final_status = Some(end.status);
                stage_statuses[idx] = Some(end.status);
            }
            StageKind::ExecRedirs => {
                if single {
                    session.fds = fds;
                }
                link = Link::Value(Value::Empty);
                final_status = Some(0);
                stage_statuses[idx] = Some(0);
            }
            StageKind::Alone(_) => {}
            StageKind::Builtin(builtin) if native => {
                let sink = Sink::from_fds(&fds, view_mode);
                let result = builtin_input(
                    builtin,
                    stage,
                    input,
                    &fds,
                    &ambient,
                    launched.pgid.filter(|_| session.interactive),
                    plan,
                )
                .and_then(|value| {
                    let scoped_env = !stage.env.is_empty();
                    if scoped_env {
                        session.vars.push_frame(FrameKind::Isolated);
                        for (name, value) in &stage.env {
                            if let Some(name) = Name::parse(name) {
                                let _ = session.vars.set_scalar(&name, value.clone());
                                session.vars.set_exported(&name, true);
                            }
                        }
                    }
                    let result = builtin.run(session, &stage.argv[1..], value);
                    if scoped_env {
                        session.vars.pop_frame();
                    }
                    result
                });
                let reports = session.take_reports();
                for report in &reports {
                    sink.diag(report);
                }
                let soft_failure = i32::from(reports.iter().any(|r| !r.code.starts_with("W_")));
                let to_link = marker
                    .as_ref()
                    .is_some_and(|m| fds.get(1).is_some_and(|e| e.same(m)));
                let status = match result {
                    Ok(value) if to_link => {
                        link = Link::Value(value);
                        soft_failure
                    }
                    Ok(value) => {
                        let columns = stage
                            .env
                            .iter()
                            .rev()
                            .find(|(name, _)| name == "COLUMNS")
                            .map(|(_, value)| value.clone())
                            .or_else(|| session.vars.get_scalar("COLUMNS").map(str::to_string));
                        sink.emit(value, columns.as_deref());
                        soft_failure
                    }
                    Err(diag) => {
                        sink.diag(&diag);
                        link = Link::Value(Value::Empty);
                        diag_status(&diag)
                    }
                };
                final_status = Some(status);
                stage_statuses[idx] = Some(status);
            }
            StageKind::Builtin(_) | StageKind::External | StageKind::Fallback => {
                let targets = twin.unwrap_or_default();
                for path in &targets {
                    session.record_output_target(path);
                }
                match launch_external(session, stage, &fds, plan, &mut launched) {
                    Ok(()) => {
                        for path in targets {
                            session.record_mutation(path.to_string_lossy().to_string());
                        }
                        last_is_launched = true;
                        final_status = None;
                        stage_pids[idx] = launched.last_pid;
                        link = match next_pipe {
                            Some(reader) => Link::Pipe(reader),
                            None if last => Link::None,
                            None => Link::Value(Value::Empty),
                        };
                    }
                    Err(LaunchError { status, diag }) => {
                        Sink::from_fds(&fds, view_mode).diag(&diag);
                        link = Link::Value(Value::Empty);
                        final_status = Some(status);
                        stage_statuses[idx] = Some(status);
                    }
                }
            }
        }
    }
    drop(link);

    let tracked = launched.tracked;
    let summary = summarize(stages);
    let Some(pgid) = launched.pgid else {
        let codes: Vec<i32> = stage_statuses.iter().map(|s| s.unwrap_or(0)).collect();
        let status = record_pipestatus(session, &codes, final_status.unwrap_or(0), pipefail);
        return StagesEnd {
            status,
            tracked,
            fatal,
        };
    };
    if plan.background {
        let last = launched.last_pid.unwrap_or(pgid);
        session.vars.set_last_background(last.as_raw());
        let id = session.add_job(
            pgid,
            launched.pids,
            launched.last_pid,
            None,
            summary,
            JobState::Running,
        );
        plan.sink.stderr_line(&format!("[{id}] {last}"));
        return StagesEnd {
            status: final_status.unwrap_or(0),
            tracked,
            fatal,
        };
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
    let codes: Vec<i32> = stage_statuses
        .iter()
        .zip(&stage_pids)
        .map(|(status, pid)| {
            status
                .or_else(|| {
                    let pid = (*pid)?;
                    finished
                        .exits
                        .iter()
                        .find(|(p, _)| *p == pid)
                        .map(|(_, code)| *code)
                })
                .unwrap_or(waited)
        })
        .collect();
    let status = record_pipestatus(session, &codes, final_status.unwrap_or(waited), pipefail);
    StagesEnd {
        status,
        tracked,
        fatal,
    }
}

fn record_pipestatus(session: &mut Session, codes: &[i32], last: i32, pipefail: bool) -> i32 {
    if !codes.is_empty() {
        session.vars.set_pipestatus(codes);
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
    reads_table: bool,
) -> Option<Vec<PathBuf>> {
    let writes = builtin.text_writes(&stage.argv[1..])?;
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
