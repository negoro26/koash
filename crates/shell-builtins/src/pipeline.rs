use std::io::Read;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;

use nix::unistd::Pid;
use shell_kernel::{
    ByteSource, Endpoint, Fds, Function, JobState, Session, Stream, find_executable,
    reap_background_jobs,
};
use shell_surface::SurfaceMode;
use shell_syntax::ast::{
    AssignValue, Assignment, Command, Compound, CompoundKind, FunctionDef, ListItem, ListOp, Name,
    Pipeline, Program, RedirectKind, Redirection, SimpleCommand, Word, WordPart,
};
use shell_value::{StructuredDiagnostic, TaintLevel, Value};

use crate::args::Args;
use crate::builtin::{Builtin, Placement, TxPolicy};
use crate::builtins::common::{is_hashline, resolve_path};
use crate::builtins::lookup;
use crate::compound;
use crate::detach;
use crate::expand::{ExpandError, Expander, Failure, shell_quote};
use crate::redirect::{self, RedirectError};
use crate::sink::{Sink, diag_status, is_status_only};
use crate::traps;
use crate::wiring::{
    LaunchError, Launched, Link, Plan, finish_foreground, launch_external, pipe, read_all,
    read_all_watching,
};

pub use shell_kernel::Flow;

pub const KILLED_STATUS: i32 = 124;

pub const NETWORK_COMMANDS: [&str; 6] = ["curl", "wget", "nc", "ssh", "scp", "rsync"];

pub struct Ctx<'a> {
    pub mode: SurfaceMode,
    pub source: &'a str,
}

impl<'a> Ctx<'a> {
    pub fn new(mode: SurfaceMode, source: &'a str) -> Self {
        Self { mode, source }
    }
}

pub(crate) enum Inline<'a> {
    Builtin(&'static dyn Builtin),
    Function(Function),
    Compound(&'a Compound),
    Define(&'a FunctionDef),
}

pub(crate) enum StageKind<'a> {
    Assign,
    ExecRedirs,
    Inline(Inline<'a>),
    Builtin(&'static dyn Builtin),
    External,
    Detached,
}

pub(crate) struct Stage<'a> {
    pub kind: StageKind<'a>,
    pub label: String,
    pub argv: Vec<String>,
    pub display: Option<String>,
    pub env: Vec<(String, String)>,
    pub redirs: &'a [Redirection],
    pub assigns: &'a [Assignment],
    pub then_exit: bool,
    pub state: Option<OwnedFd>,
    pub arrays: Vec<Assignment>,
    pub word_status: Option<i32>,
    pub notice: Option<String>,
}

impl<'a> Stage<'a> {
    pub fn new(kind: StageKind<'a>, label: String, argv: Vec<String>) -> Self {
        Self {
            kind,
            label,
            argv,
            display: None,
            env: Vec::new(),
            redirs: &[],
            assigns: &[],
            then_exit: false,
            state: None,
            arrays: Vec::new(),
            word_status: None,
            notice: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Outcome {
    pub status: i32,
    pub flow: Flow,
}

impl Outcome {
    pub fn of(status: i32) -> Self {
        Self {
            status,
            flow: Flow::Next,
        }
    }
}

pub fn run_program(session: &mut Session, program: &Program, sink: &Sink) -> i32 {
    session.fds.install_base(sink.base());
    for notice in reap_background_jobs(session) {
        sink.stderr_line(&notice);
    }
    run_parsed(session, program, sink.mode());
    session.fds.retire_run();
    session.last_status
}

pub(crate) fn run_parsed(session: &mut Session, program: &Program, mode: SurfaceMode) -> Flow {
    run_list(session, &program.items, &Ctx::new(mode, &program.source))
}

pub(crate) fn run_text(
    session: &mut Session,
    text: &str,
    mode: SurfaceMode,
) -> Result<Flow, StructuredDiagnostic> {
    let program = session.parse(text)?;
    Ok(run_parsed(session, &program, mode))
}

pub(crate) fn run_substitution(session: &mut Session, items: &[ListItem], ctx: &Ctx<'_>) -> i32 {
    run_list(session, items, ctx);
    session.last_status
}

pub(crate) fn stop(session: &mut Session, status: i32) -> Flow {
    if !session.interactive {
        session.request_exit(status);
    }
    Flow::Exit
}

pub(crate) fn killed(session: &mut Session) -> bool {
    let killed = session.kill.is_killed();
    if killed {
        session.last_status = KILLED_STATUS;
    }
    killed
}

fn is_checked(pipeline: &Pipeline) -> bool {
    match pipeline.commands.as_slice() {
        [Command::Compound(c)] => matches!(
            c.kind,
            CompoundKind::Subshell(_) | CompoundKind::Arith(_) | CompoundKind::Test(_)
        ),
        [Command::Function(_)] => false,
        _ => true,
    }
}

pub(crate) fn run_list(session: &mut Session, items: &[ListItem], ctx: &Ctx<'_>) -> Flow {
    let mut prev_op: Option<ListOp> = None;
    for item in items {
        let skip = match prev_op {
            Some(ListOp::And) => session.last_status != 0,
            Some(ListOp::Or) => session.last_status == 0,
            _ => false,
        };
        prev_op = item.op;
        if skip {
            continue;
        }
        if killed(session) {
            return Flow::Exit;
        }
        let background = matches!(item.op, Some(ListOp::Background));
        let guarded = matches!(item.op, Some(ListOp::And | ListOp::Or)) || item.pipeline.negated;
        if guarded {
            session.begin_condition();
        }
        let end = run_pipeline(session, &item.pipeline, background, ctx);
        if guarded {
            session.end_condition();
        }
        session.last_status = end.status;
        if end.flow != Flow::Next {
            return end.flow;
        }
        if session.exit_requested().is_some() {
            return Flow::Exit;
        }
        if end.status != 0 && !guarded && is_checked(&item.pipeline) && !session.in_condition() {
            traps::fire_err(session, ctx.mode);
            if session.errexit_active() {
                return stop(session, end.status);
            }
        }
    }
    Flow::Next
}

pub(crate) fn report(session: &Session, ctx: &Ctx<'_>, diag: &StructuredDiagnostic) {
    Sink::from_fds(&session.fds, ctx.mode).diag(diag);
}

pub(crate) fn failure(
    session: &mut Session,
    ctx: &Ctx<'_>,
    err: &ExpandError,
    single: bool,
) -> Outcome {
    let sink = Sink::from_fds(&session.fds, ctx.mode);
    let (status, fatal) = match &err.failure {
        Failure::Unbound(name) => {
            sink.stderr_line(&format!("koa: {name}: unbound variable"));
            let status = if single && !session.errexit {
                session.unbound_status
            } else {
                1
            };
            (status, single)
        }
        Failure::Abort => {
            sink.diag(&err.diag);
            (1, single)
        }
        Failure::Plain => {
            sink.diag(&err.diag);
            (1, false)
        }
    };
    Outcome {
        status,
        flow: if fatal {
            stop(session, status)
        } else {
            Flow::Next
        },
    }
}

pub(crate) fn redirect_failure(
    session: &mut Session,
    ctx: &Ctx<'_>,
    err: RedirectError,
    single: bool,
) -> Outcome {
    match err {
        RedirectError::Open(diag) => {
            report(session, ctx, &diag);
            Outcome::of(1)
        }
        RedirectError::Expand(err) => failure(session, ctx, &err, single),
    }
}

fn begin_temporary(
    session: &mut Session,
    env: &[(String, String)],
) -> Vec<(Name, Option<shell_kernel::Variable>)> {
    let mut saved = Vec::with_capacity(env.len());
    for (name, value) in env {
        if let Some(name) = Name::parse(name) {
            saved.push((name.clone(), session.vars.get(name.as_str()).cloned()));
            let _ = session.vars.set_scalar(&name, value.clone());
            session.vars.set_exported(&name, true);
        }
    }
    saved
}

fn end_temporary(session: &mut Session, saved: Vec<(Name, Option<shell_kernel::Variable>)>) {
    for (name, previous) in saved.into_iter().rev() {
        session.vars.restore(&name, previous);
    }
}

fn flow_after(session: &mut Session) -> Flow {
    match session.take_flow() {
        Flow::Next if session.exit_requested().is_some() => Flow::Exit,
        flow => flow,
    }
}

fn spawn_failure(session: &mut Session, ctx: &Ctx<'_>, diag: &StructuredDiagnostic) -> Outcome {
    report(session, ctx, diag);
    Outcome::of(1)
}

fn run_pipeline(
    session: &mut Session,
    pipeline: &Pipeline,
    background: bool,
    ctx: &Ctx<'_>,
) -> Outcome {
    if pipeline.commands.is_empty() {
        return Outcome::of(i32::from(pipeline.negated));
    }
    let single = pipeline.commands.len() == 1;
    let negate = |status: i32| {
        if pipeline.negated {
            i32::from(status == 0)
        } else {
            status
        }
    };
    let whole_text = || pipeline.span.slice(ctx.source).to_string();
    let mut stages = if background
        && pipeline
            .commands
            .iter()
            .any(|c| !matches!(c, Command::Simple(_)))
    {
        match detach::stage(session, ctx, whole_text()) {
            Ok(stage) => vec![stage],
            Err(diag) => return spawn_failure(session, ctx, &diag),
        }
    } else {
        match build_stages(session, pipeline, ctx, !background && single) {
            Ok(stages) => stages,
            Err(end) => return end,
        }
    };
    if let [stage] = stages.as_slice()
        && let StageKind::Inline(inline) = &stage.kind
    {
        let mut end = run_inline(session, inline, stage, ctx);
        session.vars.set_pipestatus(&[end.status]);
        end.flow = match end.flow {
            Flow::Next => flow_after(session),
            flow => flow,
        };
        if end.flow == Flow::Next {
            end.status = negate(end.status);
        }
        return end;
    }

    let pipefail = session.pipefail;
    begin_pipeline_tx(session, &stages);
    if background
        && stages.iter().any(|s| {
            matches!(
                s.kind,
                StageKind::Builtin(_) | StageKind::Assign | StageKind::ExecRedirs
            )
        })
    {
        match detach::stage(session, ctx, whole_text()) {
            Ok(stage) => stages = vec![stage],
            Err(diag) => {
                session.finish_tx();
                return spawn_failure(session, ctx, &diag);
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
    if stages.iter().any(|s| s.then_exit) {
        session.request_exit(end.status);
    }
    Outcome {
        status: negate(end.status),
        flow: if end.fatal {
            stop(session, end.status)
        } else {
            flow_after(session)
        },
    }
}

fn run_inline(
    session: &mut Session,
    inline: &Inline<'_>,
    stage: &Stage<'_>,
    ctx: &Ctx<'_>,
) -> Outcome {
    match inline {
        Inline::Builtin(builtin) => around_arrays(session, ctx, stage, |session| {
            Outcome::of(run_alone(session, *builtin, stage, ctx))
        }),
        Inline::Function(function) => {
            compound::with_redirections(session, ctx, stage.redirs, |session| {
                let saved = begin_temporary(session, &stage.env);
                let end = compound::call(session, function, &stage.argv[1..], ctx.mode);
                end_temporary(session, saved);
                end
            })
        }
        Inline::Compound(c) => compound::run(session, c, ctx),
        Inline::Define(def) => {
            session.define_function(
                def.name.clone(),
                Function {
                    def: Arc::new((*def).clone()),
                    source: Arc::from(ctx.source),
                },
            );
            Outcome::of(0)
        }
    }
}

fn skips_tx(name: &str) -> bool {
    lookup(name).is_some_and(|b| {
        let sig = b.signature();
        sig.tx == TxPolicy::Skip && sig.name == name
    })
}

fn defers_to_executable(
    session: &mut Session,
    builtin: &dyn Builtin,
    argv: &[String],
) -> Option<Option<String>> {
    let sig = builtin.signature();
    if !sig.strict_options {
        return None;
    }
    let option = Args::unknown_option(sig, &argv[1..])?;
    let path = find_executable(session, &argv[0])?;
    let notice = session.first_fallback(&argv[0]).then(|| {
        format!(
            "koa: {}: '{option}' is not built in, running {}",
            argv[0],
            path.display()
        )
    });
    Some(notice)
}

fn is_sigil_command(words: &[Word]) -> bool {
    matches!(
        words.first().map(|w| w.parts.as_slice()),
        Some([WordPart::Literal { text, .. }]) if text.len() > 1 && text.starts_with('@')
    )
}

fn expand_failure(diag: StructuredDiagnostic) -> ExpandError {
    ExpandError {
        diag,
        failure: Failure::Plain,
    }
}

fn argv_text(env: &[(String, String)], argv: &[String]) -> String {
    let mut text = String::new();
    for (name, value) in env {
        text.push_str(name);
        text.push('=');
        text.push_str(&shell_quote(value));
        text.push(' ');
    }
    let words: Vec<String> = argv.iter().map(|a| shell_quote(a)).collect();
    text.push_str(&words.join(" "));
    text
}

const DECLARATION_UTILITIES: [&str; 5] = ["declare", "typeset", "local", "readonly", "export"];

fn is_declaration(words: &[Word]) -> bool {
    matches!(
        words.first().map(|w| w.parts.as_slice()),
        Some([WordPart::Literal { text, .. }]) if DECLARATION_UTILITIES.contains(&text.as_str())
    )
}

enum Shape {
    Scalar,
    Array(Assignment),
}

fn assignment_shape(word: &Word) -> Option<Shape> {
    let WordPart::Literal { text, .. } = word.parts.first()? else {
        return None;
    };
    let (head, _) = text.split_once('=')?;
    let append = head.ends_with('+');
    let name = Name::parse(head.strip_suffix('+').unwrap_or(head))?;
    match word.parts.as_slice() {
        [
            WordPart::Literal { text, .. },
            WordPart::Array { elements, .. },
        ] if text.ends_with('=') => Some(Shape::Array(Assignment {
            name,
            index: None,
            value: AssignValue::Array(elements.to_vec()),
            append,
            span: word.span,
        })),
        _ => Some(Shape::Scalar),
    }
}

fn assigns_before(builtin: &str) -> bool {
    matches!(builtin, "readonly" | "export")
}

fn apply_arrays(session: &mut Session, ctx: &Ctx<'_>, stage: &Stage<'_>) -> Result<(), Outcome> {
    let mut expander = Expander::new(session, ctx);
    for assignment in &stage.arrays {
        if let Err(err) = expander.assign(assignment) {
            return Err(failure(session, ctx, &err, false));
        }
    }
    Ok(())
}

fn around_arrays(
    session: &mut Session,
    ctx: &Ctx<'_>,
    stage: &Stage<'_>,
    run: impl FnOnce(&mut Session) -> Outcome,
) -> Outcome {
    let before = stage.argv.first().is_some_and(|n| assigns_before(n));
    if before && let Err(out) = apply_arrays(session, ctx, stage) {
        return out;
    }
    let out = run(session);
    if !before && let Err(failed) = apply_arrays(session, ctx, stage) {
        return failed;
    }
    out
}

fn peel_command(argv: &mut Vec<String>) -> bool {
    let mut bypass = false;
    while argv.first().is_some_and(|a| a == "command") {
        let rest = &argv[1..];
        if rest
            .first()
            .is_some_and(|a| a.starts_with('-') && a[1..].contains(['v', 'V']))
        {
            break;
        }
        let flags = rest
            .iter()
            .take_while(|a| matches!(a.as_str(), "-p" | "--"))
            .count();
        argv.drain(..1 + flags);
        bypass = true;
    }
    bypass
}

fn build_simple<'a>(
    session: &mut Session,
    ctx: &Ctx<'_>,
    simple: &'a SimpleCommand,
    alone: bool,
) -> Result<Stage<'a>, ExpandError> {
    let mut expander = Expander::new(session, ctx);
    let mut arrays = Vec::new();
    let (mut argv, word_status) = if is_sigil_command(&simple.words) {
        let mut argv = expander.words(&simple.words[..1])?;
        for word in &simple.words[1..] {
            argv.push(expander.string(word)?);
        }
        (argv, None)
    } else if is_declaration(&simple.words) {
        let mut argv = expander.words(&simple.words[..1])?;
        for word in &simple.words[1..] {
            match assignment_shape(word) {
                Some(Shape::Array(assignment)) => {
                    argv.push(assignment.name.to_string());
                    arrays.push(assignment);
                }
                Some(Shape::Scalar) => argv.push(expander.string(word)?),
                None => argv.extend(expander.words(std::slice::from_ref(word))?),
            }
        }
        (argv, None)
    } else {
        expander.command_words(&simple.words)?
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
    let bypass = peel_command(&mut argv);
    let then_exit = argv.first().is_some_and(|name| name == "exec");
    if then_exit && argv.len() > 1 {
        argv.remove(0);
    }
    let finish = |mut stage: Stage<'a>, env, replaces_shell: bool| {
        stage.env = env;
        stage.arrays = arrays.clone();
        stage.redirs = &simple.redirections;
        stage.assigns = &simple.assignments;
        stage.then_exit = replaces_shell;
        stage
    };
    let Some(name) = argv.first().cloned() else {
        let mut stage = Stage::new(StageKind::Assign, String::new(), argv);
        stage.word_status = word_status;
        return Ok(finish(stage, env, false));
    };
    if then_exit && argv.len() == 1 {
        return Ok(finish(
            Stage::new(StageKind::ExecRedirs, name, argv),
            env,
            false,
        ));
    }
    let function = (!then_exit && !bypass)
        .then(|| session.function(name.as_str()).cloned())
        .flatten();
    let builtin = lookup(&name);
    let sole = builtin.is_some_and(|b| b.signature().placement == Placement::SoleStage);
    if !alone && (function.is_some() || sole) {
        let text = argv_text(&env, &argv);
        let mut stage = detach::stage(session, ctx, text).map_err(expand_failure)?;
        stage.redirs = &simple.redirections;
        return Ok(stage);
    }
    let mut notice = None;
    let kind = if let Some(function) = function {
        StageKind::Inline(Inline::Function(function))
    } else {
        match builtin {
            Some(b) if sole => StageKind::Inline(Inline::Builtin(b)),
            Some(b) => match defers_to_executable(session, b, &argv) {
                None => StageKind::Builtin(b),
                Some(deferred) => {
                    notice = deferred;
                    StageKind::External
                }
            },
            None => {
                if NETWORK_COMMANDS.contains(&name.as_str()) {
                    session.taint = TaintLevel::UntrustedExternal;
                }
                StageKind::External
            }
        }
    };
    let mut stage = finish(Stage::new(kind, name, argv), env, then_exit);
    stage.notice = notice;
    Ok(stage)
}

fn build_stages<'a>(
    session: &mut Session,
    pipeline: &'a Pipeline,
    ctx: &Ctx<'_>,
    alone: bool,
) -> Result<Vec<Stage<'a>>, Outcome> {
    let single = pipeline.commands.len() == 1;
    let mut stages = Vec::with_capacity(pipeline.commands.len());
    for cmd in &pipeline.commands {
        let stage = match cmd {
            Command::Simple(simple) => match build_simple(session, ctx, simple, alone) {
                Ok(stage) => stage,
                Err(err) => return Err(failure(session, ctx, &err, single)),
            },
            Command::Compound(c) if alone => Stage::new(
                StageKind::Inline(Inline::Compound(c)),
                String::new(),
                Vec::new(),
            ),
            Command::Compound(c) => {
                let text = c.span.slice(ctx.source).to_string();
                match detach::stage(session, ctx, text) {
                    Ok(stage) => stage,
                    Err(diag) => return Err(spawn_failure(session, ctx, &diag)),
                }
            }
            Command::Function(def) if alone => Stage::new(
                StageKind::Inline(Inline::Define(def)),
                String::new(),
                Vec::new(),
            ),
            Command::Function(_) => Stage::new(StageKind::Assign, String::new(), Vec::new()),
        };
        stages.push(stage);
    }
    Ok(stages)
}

fn begin_pipeline_tx(session: &mut Session, stages: &[Stage]) {
    let first = stages.first().and_then(|s| match s.kind {
        StageKind::Assign | StageKind::ExecRedirs | StageKind::Detached => None,
        _ => s.argv.first(),
    });
    if !first.is_some_and(|name| skips_tx(name)) {
        let summary = first.cloned().unwrap_or_else(|| "pipeline".to_string());
        session.begin_tx(summary);
    }
}

fn summarize(stages: &[Stage]) -> String {
    stages
        .iter()
        .map(|s| s.display.clone().unwrap_or_else(|| s.argv.join(" ")))
        .collect::<Vec<_>>()
        .join(" | ")
}

#[derive(Clone, Copy, Default)]
struct StageOutcome {
    status: Option<i32>,
    pid: Option<Pid>,
}

struct StagesEnd {
    status: i32,
    tracked: Option<Pid>,
    fatal: bool,
}

fn run_alone(session: &mut Session, builtin: &dyn Builtin, stage: &Stage, ctx: &Ctx<'_>) -> i32 {
    let mut fds = session.fds.clone();
    if let Err(err) = redirect::apply(session, ctx, &mut fds, stage.redirs) {
        return redirect_failure(session, ctx, err, true).status;
    }
    let sink = Sink::from_fds(&fds, ctx.mode);
    let redirected = !stage.redirs.is_empty();
    let saved = redirected.then(|| std::mem::replace(&mut session.fds, fds));
    let status = builtin.run_alone(session, &stage.argv[1..], &sink);
    if let Some(saved) = saved {
        session.fds = saved;
    }
    for diag in session.take_reports().iter().filter(|d| !is_status_only(d)) {
        sink.diag(diag);
    }
    status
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

fn run_assignments(session: &mut Session, stage: &Stage, ctx: &Ctx<'_>, single: bool) -> Outcome {
    match Expander::new(session, ctx).assign_all(stage.assigns) {
        Ok(status) => Outcome::of(status.or(stage.word_status).unwrap_or(0)),
        Err(err) => failure(session, ctx, &err, single),
    }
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
    if redirected && redirects_stdin(stage.redirs) && builtin.reads_input(&stage.argv[1..]) {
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
    let mut outcomes = vec![StageOutcome::default(); stages.len()];
    let single = stages.len() == 1;

    for (idx, stage) in stages.iter().enumerate() {
        let last = idx + 1 == stages.len();
        if session.kill.is_killed() {
            final_status = Some(KILLED_STATUS);
            outcomes[idx].status = Some(KILLED_STATUS);
            break;
        }
        last_is_launched = false;
        let incoming = std::mem::replace(&mut link, Link::None);
        let reads_table = matches!(&incoming, Link::Value(Value::Batch(b)) if !is_hashline(b))
            && !redirects_stdin(stage.redirs);
        let live_input = match &incoming {
            Link::Pipe(_) => true,
            Link::None => {
                matches!(
                    ambient.get(0),
                    Some(Endpoint::Tty(Stream::In)) if !nix::unistd::isatty(0).unwrap_or(true)
                ) || matches!(ambient.get(0), Some(Endpoint::File(_)))
            }
            Link::Value(_) => false,
        };
        let twin = match stage.kind {
            StageKind::Builtin(builtin)
                if live_input
                    && stops_early(builtin, &stage.argv[1..])
                    && builtin.reads_input(&stage.argv[1..]) =>
            {
                find_executable(session, &stage.argv[0]).map(|_| Vec::new())
            }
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
                        outcomes[idx].status = Some(status);
                        continue;
                    }
                }
            }
        }

        let view_mode = plan.ctx.mode;
        if let Err(err) = redirect::apply(session, plan.ctx, &mut fds, stage.redirs) {
            let out = redirect_failure(session, plan.ctx, err, single);
            fatal |= out.flow == Flow::Exit;
            link = Link::Value(Value::Empty);
            final_status = Some(out.status);
            outcomes[idx].status = Some(out.status);
            continue;
        }

        if let Some(notice) = &stage.notice {
            Sink::from_fds(&fds, view_mode).stderr_line(notice);
        }

        match stage.kind {
            StageKind::Assign => {
                let end = run_assignments(session, stage, plan.ctx, single);
                fatal |= end.flow == Flow::Exit;
                link = Link::Value(Value::Empty);
                final_status = Some(end.status);
                outcomes[idx].status = Some(end.status);
            }
            StageKind::ExecRedirs => {
                if single {
                    session.fds = fds;
                }
                link = Link::Value(Value::Empty);
                final_status = Some(0);
                outcomes[idx].status = Some(0);
            }
            StageKind::Inline(_) => {}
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
                    let saved = begin_temporary(session, &stage.env);
                    let before = stage.argv.first().is_some_and(|n| assigns_before(n));
                    if before {
                        let _ = apply_arrays(session, plan.ctx, stage);
                    }
                    let outer_fds = std::mem::replace(&mut session.fds, fds.clone());
                    let result = builtin.run(session, &stage.argv[1..], value);
                    session.fds = outer_fds;
                    if !before {
                        let _ = apply_arrays(session, plan.ctx, stage);
                    }
                    end_temporary(session, saved);
                    result
                });
                let reports = session.take_reports();
                for report in reports.iter().filter(|r| !is_status_only(r)) {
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
                outcomes[idx].status = Some(status);
            }
            StageKind::Builtin(_) | StageKind::External | StageKind::Detached => {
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
                        outcomes[idx].pid = launched.last_pid;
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
                        outcomes[idx].status = Some(status);
                    }
                }
            }
        }
    }
    drop(link);

    let tracked = launched.tracked;
    let summary = summarize(stages);
    let Some(pgid) = launched.pgid else {
        let codes: Vec<i32> = outcomes.iter().map(|o| o.status.unwrap_or(0)).collect();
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
        if session.interactive || !session.owns_process {
            plan.sink.stderr_line(&format!("[{id}] {last}"));
        }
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
    let codes: Vec<i32> = outcomes
        .iter()
        .map(|o| {
            o.status
                .or_else(|| {
                    let pid = o.pid?;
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

/// A builtin that finishes before its input does must not buffer a live pipe: `yes | head -3` would never end.
fn stops_early(builtin: &dyn Builtin, args: &[String]) -> bool {
    let numeric = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let ok = match arg.as_str() {
            "-n" | "-c" => rest.next().is_some_and(|n| numeric(n)),
            other => other
                .strip_prefix("-n")
                .or_else(|| other.strip_prefix("-c"))
                .or_else(|| other.strip_prefix('-'))
                .is_some_and(numeric),
        };
        if !ok {
            return false;
        }
    }
    builtin.signature().name == "head"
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
