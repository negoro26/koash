use std::cell::Cell;
use std::os::fd::OwnedFd;
use std::sync::Arc;

use crate::state::budget::Lease;
use crate::value::{Code, Status, StructuredDiagnostic, TaintLevel};
use crate::{
    ExecOptions, Function, Session, Variable, find_executable, reap_background_jobs,
    reap_background_jobs_silent,
};
use shell_syntax::Span;
use shell_syntax::ast::{
    AssignValue, Assignment, Command, Compound, CompoundKind, FunctionDef, ListItem, ListOp, Name,
    Pipeline, Program, Redirection, SimpleCommand, Word, WordPart,
};

use super::builtin::{Builtin, FusedStage, Placement, Registry, TxPolicy};
use super::compound;
use super::detach;
use super::diagnostics::diag;
use super::expand::{ExpandError, Expanded, Expander, Failure, expands_quietly};
use super::formats::{self, redirects_stdin};
use super::quote::{Quote, quote};
use super::redirect;
use super::sink::{Base, Sink, Terminal};
use super::stages::run_stages;
use super::timing;
use super::traps;
use super::wiring::Plan;
use super::xtrace;
use crate::state::scope::Shown;
use crate::sys::job_signals::ending_signal;

pub use crate::Flow;

fn base_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

pub const NETWORK_COMMANDS: [&str; 6] = ["curl", "wget", "nc", "ssh", "scp", "rsync"];

pub struct Ctx<'a> {
    pub terminal: Terminal,
    pub registry: &'static dyn Registry,
    pub source: &'a str,
    cursor: Cell<(usize, u32)>,
}

impl<'a> Ctx<'a> {
    pub fn new(terminal: Terminal, registry: &'static dyn Registry, source: &'a str) -> Self {
        Self::from_line(terminal, registry, source, 1)
    }

    fn from_line(
        terminal: Terminal,
        registry: &'static dyn Registry,
        source: &'a str,
        line: u32,
    ) -> Self {
        Self {
            terminal,
            registry,
            source,
            cursor: Cell::new((0, line)),
        }
    }

    pub(crate) fn line_at(&self, offset: usize) -> u32 {
        let bytes = self.source.as_bytes();
        let (from, line) = self.cursor.get();
        let target = offset.min(bytes.len());
        let newlines = |span: &[u8]| span.iter().filter(|&&b| b == b'\n').count() as u32;
        let line = if target >= from {
            line + newlines(&bytes[from..target])
        } else {
            line - newlines(&bytes[target..from])
        };
        self.cursor.set((target, line));
        line
    }
}

pub(crate) enum Inline<'a> {
    Builtin(&'static dyn Builtin),
    Function(Arc<Function>),
    Compound(&'a Compound),
    Define(&'a FunctionDef),
}

pub(crate) enum Kind<'a> {
    Assign(Option<Status>),
    ExecRedirs,
    Inline(Inline<'a>),
    Builtin(&'static dyn Builtin),
    External(Option<String>),
    Detached(OwnedFd),
}

pub struct Stage<'a> {
    pub(crate) kind: Kind<'a>,
    pub(crate) argv: Vec<String>,
    pub(crate) env: Vec<(String, String)>,
    pub(crate) redirs: &'a [Redirection],
    pub(crate) assigns: &'a [Assignment],
    pub(crate) arrays: Vec<Assignment>,
    pub(crate) replaces: bool,
    /// The shell ends with this command, so a program may take its place: `exec`, or nothing follows.
    pub(crate) then_exit: bool,
    pub(crate) exec_options: Option<Result<ExecOptions, String>>,
    pub(crate) fused: Option<Box<dyn FusedStage>>,
    pub(crate) lease: Option<Lease>,
}

impl<'a> Stage<'a> {
    pub(crate) fn new(kind: Kind<'a>, argv: Vec<String>) -> Self {
        Self {
            kind,
            argv,
            env: Vec::new(),
            redirs: &[],
            assigns: &[],
            arrays: Vec::new(),
            replaces: false,
            then_exit: false,
            exec_options: None,
            fused: None,
            lease: None,
        }
    }

    pub fn for_builtin(builtin: &'static dyn Builtin, argv: Vec<String>) -> Self {
        Self::new(Kind::Builtin(builtin), argv)
    }

    pub fn builtin(&self) -> Option<&'static dyn Builtin> {
        match self.kind {
            Kind::Builtin(b) => Some(b),
            _ => None,
        }
    }

    pub fn is_plain_command(&self) -> bool {
        self.redirs.is_empty()
            && self.env.is_empty()
            && self.assigns.is_empty()
            && self.arrays.is_empty()
    }

    pub fn is_bare_builtin(&self) -> Option<&'static dyn Builtin> {
        (self.is_plain_command() && self.fused.is_none() && !self.then_exit)
            .then(|| self.builtin())
            .flatten()
    }

    pub fn has_redirs(&self) -> bool {
        !self.redirs.is_empty()
    }

    pub fn has_stdin_redir(&self) -> bool {
        redirects_stdin(self.redirs)
    }

    pub fn has_no_env_or_assigns(&self) -> bool {
        self.env.is_empty() && self.assigns.is_empty() && self.arrays.is_empty()
    }

    pub fn argv(&self) -> &[String] {
        &self.argv
    }

    pub fn argv_mut(&mut self) -> &mut Vec<String> {
        &mut self.argv
    }

    pub fn replace_builtin(&mut self, builtin: &'static dyn Builtin, argv: Vec<String>) {
        self.kind = Kind::Builtin(builtin);
        self.argv = argv;
    }

    pub fn set_fused(&mut self, fused: Box<dyn FusedStage>) {
        self.fused = Some(fused);
    }

    pub fn fused(&self) -> Option<&dyn FusedStage> {
        self.fused.as_deref()
    }

    pub fn label(&self) -> &str {
        let name = match self.kind {
            Kind::Detached(_) => self.argv.last(),
            _ => self.argv.first(),
        };
        name.map_or("", String::as_str)
    }

    pub(super) fn summary(&self) -> String {
        match self.kind {
            Kind::Detached(_) => self.label().to_string(),
            _ => self.argv.join(" "),
        }
    }
}

pub(crate) type Run<T> = Result<T, Outcome>;

pub(crate) fn expand<T>(
    session: &mut Session,
    ctx: &Ctx<'_>,
    single: bool,
    f: impl FnOnce(&mut Expander) -> Expanded<T>,
) -> Run<T> {
    f(&mut Expander::new(session, ctx)).map_err(|err| failure(session, ctx, &err, single))
}

#[derive(Debug, Clone, Copy)]
pub struct Outcome {
    pub status: Status,
    pub flow: Flow,
}

impl Outcome {
    pub fn of(status: Status) -> Self {
        Self {
            status,
            flow: Flow::Next,
        }
    }
}

pub fn warn(session: &Session, program: &Program, terminal: Terminal) {
    for warning in &program.warnings {
        Sink::from_fds(&session.fds, terminal).stderr_line(&format!("koa: warning: {warning}"));
    }
}

pub fn run_program(
    session: &mut Session,
    program: &Program,
    sink: &Base,
    registry: &'static dyn Registry,
) -> Status {
    run_program_as(session, program, sink, registry, false)
}

/// Like `run_program`, for a process that ends with the program.
pub fn run_last_program(
    session: &mut Session,
    program: &Program,
    sink: &Base,
    registry: &'static dyn Registry,
) -> Status {
    run_program_as(session, program, sink, registry, true)
}

fn run_program_as(
    session: &mut Session,
    program: &Program,
    sink: &Base,
    registry: &'static dyn Registry,
    is_last: bool,
) -> Status {
    session.fds.install_base(sink.endpoints());
    session.fds.faults().clear();
    warn(session, program, sink.terminal());
    let notices = Sink::from_fds(&session.fds, sink.terminal());
    for notice in reap_background_jobs(session) {
        notices.stderr_line(&notice);
    }
    let line = session.vars.take_first_line();
    run_parsed(session, program, line, sink.terminal(), registry, is_last);
    if let Some(item) = program.items.last()
        && session.exit_requested().is_none()
        && session.traps.used()
    {
        let ctx = Ctx::new(sink.terminal(), registry, &program.source);
        traps::note_command(session, &item.pipeline, Flow::Next, &ctx);
    }
    session.fds.retire_run();
    session.end_exec();
    session.last_status
}

pub fn run_parsed(
    session: &mut Session,
    program: &Program,
    line: u32,
    terminal: Terminal,
    registry: &'static dyn Registry,
    is_last: bool,
) -> Flow {
    let ctx = Ctx::from_line(terminal, registry, &program.source, line);
    let items = &program.items;
    let mut at = 0;
    loop {
        let flow = run_from(session, &items[at..], &ctx, &mut at, is_last);
        if flow != Flow::Abort {
            return flow;
        }
        let mut end = ctx.line_at(items[at].pipeline.span.end.saturating_sub(1));
        at += 1;
        while let Some(item) = items.get(at) {
            let continues = matches!(items[at - 1].op, Some(ListOp::And | ListOp::Or));
            let line = ctx.line_at(item.pipeline.span.start);
            if !continues && line != end {
                break;
            }
            end = ctx.line_at(item.pipeline.span.end.saturating_sub(1));
            at += 1;
        }
        if at >= items.len() {
            return Flow::Next;
        }
    }
}

pub fn run_text(
    session: &mut Session,
    text: &str,
    line: u32,
    terminal: Terminal,
    registry: &'static dyn Registry,
) -> Result<Flow, StructuredDiagnostic> {
    let program = session.parse_whole(text)?;
    warn(session, &program, terminal);
    Ok(run_parsed(
        session, &program, line, terminal, registry, false,
    ))
}

pub(crate) fn stop(session: &mut Session, status: Status) -> Flow {
    if !session.interactive() {
        session.request_exit(status);
    }
    Flow::Exit
}

pub(crate) fn killed(session: &mut Session) -> bool {
    let killed = session.kill.is_killed();
    if killed {
        session.last_status = Status::KILLED;
    }
    killed || ending_signal().is_some()
}

pub(crate) fn is_checked(pipeline: &Pipeline) -> bool {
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
    run_items(session, items, ctx, false)
}

/// Runs a list. `is_last` says that this process has nothing to do after it, so that its last
/// program may take the place of the process.
pub(super) fn run_items(
    session: &mut Session,
    items: &[ListItem],
    ctx: &Ctx<'_>,
    is_last: bool,
) -> Flow {
    run_from(session, items, ctx, &mut 0, is_last)
}

fn run_from(
    session: &mut Session,
    items: &[ListItem],
    ctx: &Ctx<'_>,
    at: &mut usize,
    is_last: bool,
) -> Flow {
    if let Err(diag) = session.enter(1) {
        report(session, ctx, &diag);
        session.last_status = Status::FAILURE;
        return stop(session, Status::FAILURE);
    }
    let flow = run_each(session, items, ctx, at, is_last);
    session.leave(1);
    flow
}

fn run_each(
    session: &mut Session,
    items: &[ListItem],
    ctx: &Ctx<'_>,
    at: &mut usize,
    is_last: bool,
) -> Flow {
    let base = *at;
    let mut prev_op: Option<ListOp> = None;
    for (index, item) in items.iter().enumerate() {
        *at = base + index;
        let skip = match prev_op {
            Some(ListOp::And) => !session.last_status.is_ok(),
            Some(ListOp::Or) => session.last_status.is_ok(),
            _ => false,
        };
        prev_op = item.op;
        if skip {
            continue;
        }
        if killed(session) {
            return Flow::Exit;
        }
        if !session.jobs.live().is_empty() && !session.interactive() {
            reap_background_jobs_silent(session);
            traps::fire_children(session, ctx.terminal, ctx.registry);
            if session.exit_requested().is_some() {
                return Flow::Exit;
            }
        }
        if !session.coprocs.is_empty() {
            session.retire_coprocs();
        }
        session
            .vars
            .set_lineno(ctx.line_at(item.pipeline.span.start));
        let announced = std::mem::take(&mut session.announced);
        let watched = traps::has_err(session) && !announced;
        if session.debug_armed() && !announced && traps::announce(session, &item.pipeline, ctx) {
            return Flow::Exit;
        }
        let background = matches!(item.op, Some(ListOp::Background));
        let guarded = matches!(item.op, Some(ListOp::And | ListOp::Or)) || item.pipeline.negated;
        if guarded {
            session.begin_condition();
        }
        let opened = session.procsubst.len();
        let is_last = is_last
            && index + 1 == items.len()
            && !background
            && !guarded
            && item.pipeline.timed.is_none()
            && session.nothing_left_to_do();
        let end = timing::measure(session, ctx.terminal, item.pipeline.timed, |s| {
            run_pipeline(s, &item.pipeline, background, ctx, is_last)
        });
        for fd in session.procsubst.drain(opened..) {
            session.fds.close(fd);
        }
        if guarded {
            session.end_condition();
        }
        session.last_status = end.status;
        traps::fire_pending(session, ctx.terminal, ctx.registry);
        if let Some(status) = session.fds.faults().take_signal() {
            if status != Status::BROKEN_PIPE {
                report(
                    session,
                    ctx,
                    &diag(Code::Stdout, "file size limit exceeded (ulimit -f)"),
                );
            }
            session.last_status = status;
            return stop(session, status);
        }
        if !end.status.is_ok() || end.flow != Flow::Next {
            traps::note_command(session, &item.pipeline, end.flow, ctx);
        }
        if end.flow != Flow::Next {
            return end.flow;
        }
        if session.exit_requested().is_some() {
            return Flow::Exit;
        }
        if !end.status.is_ok() && !guarded && is_checked(&item.pipeline) && !session.in_condition()
        {
            if watched {
                traps::fire_err(session, ctx);
            }
            if session.errexit_active() {
                return stop(session, end.status);
            }
        }
    }
    Flow::Next
}

pub(crate) fn report(session: &Session, ctx: &Ctx<'_>, diag: &StructuredDiagnostic) {
    Sink::from_fds(&session.fds, ctx.terminal).diag(diag);
}

pub fn failure(session: &mut Session, ctx: &Ctx<'_>, err: &ExpandError, single: bool) -> Outcome {
    let sink = Sink::from_fds(&session.fds, ctx.terminal);
    let ending = if session.options.errexit {
        Status::FAILURE
    } else {
        session.options.unbound_status
    };
    let (status, fatal) = match &err.failure {
        Failure::Unbound(name) => {
            sink.stderr_line(&format!("koa: {name}: unbound variable"));
            (ending, single)
        }
        Failure::Fatal => {
            sink.diag(&err.diag);
            (ending, single)
        }
        Failure::Abort => {
            sink.diag(&err.diag);
            (Status::FAILURE, single)
        }
        Failure::Errexit => {
            sink.diag(&err.diag);
            (Status::FAILURE, single && session.options.errexit)
        }
        Failure::Plain | Failure::Line => {
            sink.diag(&err.diag);
            (Status::FAILURE, false)
        }
        Failure::Ended => {
            return Outcome {
                status: session.last_status,
                flow: Flow::Exit,
            };
        }
    };
    Outcome {
        status,
        flow: if fatal {
            stop(session, status)
        } else if single && matches!(err.failure, Failure::Line | Failure::Errexit) {
            Flow::Abort
        } else {
            Flow::Next
        },
    }
}

pub(super) fn begin_temporary(
    session: &mut Session,
    env: &[(String, String)],
) -> Vec<(Name, Option<Variable>)> {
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

pub(super) fn end_temporary(session: &mut Session, saved: Vec<(Name, Option<Variable>)>) {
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

pub(crate) fn run_pipeline(
    session: &mut Session,
    pipeline: &Pipeline,
    background: bool,
    ctx: &Ctx<'_>,
    is_last: bool,
) -> Outcome {
    if pipeline.commands.is_empty() {
        return Outcome::of(Status::from_success(!pipeline.negated));
    }
    let single = pipeline.commands.len() == 1;
    let negate = |status: Status| {
        if pipeline.negated {
            status.negated()
        } else {
            status
        }
    };
    let whole = |session: &mut Session| {
        let text = detach::source_text(ctx, pipeline.span, &pipeline.commands);
        let mut commands = pipeline.commands.iter();
        let shown = Shown {
            announced: commands.all(|command| matches!(command, Command::Simple(_))),
            traced: false,
        };
        let deeper = match pipeline.commands.as_slice() {
            [command] => 1 - opens_subshell(command),
            _ => 1,
        };
        session.vars.shift_level(deeper);
        let stage = match pipeline.commands.as_slice() {
            [Command::Compound(_)] => detach::subshell(session, ctx, text, shown),
            _ => detach::stage(session, ctx, text, shown),
        };
        session.vars.shift_level(-deeper);
        stage
    };
    let expands_in_child = background
        && !pipeline
            .commands
            .iter()
            .all(|command| starts_directly(session, ctx, command));
    let built = if expands_in_child {
        None
    } else {
        match build_stages(session, pipeline, ctx, !background && single) {
            Ok(stages) => Some(stages),
            Err(_) if background => None,
            Err(err) => return failure(session, ctx, &err, single),
        }
    };
    let whole_background = built.is_none();
    let mut stages = built.unwrap_or(Stages::Many(Vec::new()));
    if whole_background
        || background
            && stages.as_slice().iter().any(|s| {
                matches!(
                    s.kind,
                    Kind::Builtin(_) | Kind::Assign(_) | Kind::ExecRedirs
                )
            })
    {
        match whole(session) {
            Ok(stage) => stages = Stages::One(stage),
            Err(diag) => return failure(session, ctx, &ExpandError::from(diag), false),
        }
    }
    if let [stage] = stages.as_mut_slice() {
        stage.then_exit |= is_last && matches!(stage.kind, Kind::External(_));
    }
    let alone = match stages.as_slice() {
        [stage] => match &stage.kind {
            Kind::Inline(inline @ (Inline::Function(_) | Inline::Compound(_))) => {
                let label = stage.argv.first().map_or("compound", String::as_str);
                Some(session.in_tx(label, |s| run_inline(s, inline, stage, ctx, is_last)))
            }
            Kind::Inline(inline) => Some(run_inline(session, inline, stage, ctx, is_last)),
            Kind::Assign(_) if stage.redirs.is_empty() => {
                Some(run_assignments(session, stage, ctx, true))
            }
            _ => None,
        },
        _ => None,
    };
    if let Some(mut end) = alone {
        session.vars.set_pipestatus(&[end.status]);
        if end.flow == Flow::Next {
            end.flow = flow_after(session);
        }
        if end.flow == Flow::Next {
            end.status = negate(end.status);
        }
        return end;
    }

    if !session.sandbox().dry_run {
        formats::use_system_text(session, stages.as_mut_slice(), ctx.terminal);
    }
    if stages.as_slice().len() >= 2 {
        ctx.registry.fuse(stages.as_mut_slice());
    }
    begin_tx(session, stages.as_slice());
    let pipefail = session.options.pipefail;
    let sink = Sink::from_fds(&session.fds, ctx.terminal);
    let end = std::thread::scope(|scope| {
        let plan = Plan {
            sink: &sink,
            ctx,
            scope,
            background: background.then_some(pipeline),
        };
        run_stages(session, stages.as_slice(), &plan, pipefail)
    });
    if !background {
        session.note_children(match stages.as_slice() {
            [stage] => usize::from(matches!(stage.kind, Kind::External(_) | Kind::Detached(_))),
            stages => stages.len(),
        });
    }
    if let Some(tracked) = end.tracked {
        tracked.end(session);
    }
    session.finish_tx();
    let survives = end.unstarted && (session.options.execfail || session.interactive());
    if stages.as_slice().iter().any(|s| s.then_exit) && !survives {
        session.request_exit(end.status);
    }
    Outcome {
        status: negate(end.status),
        flow: if end.fatal {
            stop(session, end.status)
        } else if end.aborted {
            Flow::Abort
        } else {
            flow_after(session)
        },
    }
}

pub(crate) fn run_apart(session: &mut Session, items: &[ListItem], span: Span, ctx: &Ctx<'_>) {
    let sink = Sink::from_fds(&session.fds, ctx.terminal);
    let stage = match detach::list_stage(session, ctx, items, span) {
        Ok(stage) => stage,
        Err(diag) => {
            sink.diag(&diag);
            session.last_status = Status::FAILURE;
            return;
        }
    };
    let end = std::thread::scope(|scope| {
        let plan = Plan {
            sink: &sink,
            ctx,
            scope,
            background: None,
        };
        run_stages(session, std::slice::from_ref(&stage), &plan, false)
    });
    if let Some(tracked) = end.tracked {
        tracked.end(session);
    }
    session.last_status = end.status;
}

fn run_inline(
    session: &mut Session,
    inline: &Inline<'_>,
    stage: &Stage<'_>,
    ctx: &Ctx<'_>,
    is_last: bool,
) -> Outcome {
    match inline {
        Inline::Builtin(builtin) => {
            compound::with_redirections(session, ctx, stage.redirs, |session| {
                let saved = begin_temporary(session, &stage.env);
                let sink = Sink::from_fds(&session.fds, ctx.terminal);
                let status = builtin.run_alone(session, &stage.argv[1..], &sink, ctx.registry);
                let status = sink.settle(stage.label(), builtin.signature().write_error, status);
                end_temporary(session, saved);
                for diag in &session.take_reports().diags {
                    sink.diag(diag);
                }
                Outcome::of(status)
            })
        }
        Inline::Function(function) => {
            compound::with_redirections(session, ctx, stage.redirs, |session| {
                let saved = begin_temporary(session, &stage.env);
                let end = compound::call(
                    session,
                    function,
                    &stage.argv[1..],
                    ctx.terminal,
                    ctx.registry,
                    is_last,
                );
                end_temporary(session, saved);
                let last = stage.argv.last().map_or("", String::as_str);
                session.vars.set_last_arg(last);
                end
            })
        }
        Inline::Compound(c) => compound::run(session, c, ctx, is_last),
        Inline::Define(def) => {
            let defined = session.define_function(
                def.name.clone(),
                Function {
                    def: Arc::new((*def).clone()),
                    source: Arc::from(ctx.source),
                    file: session.vars.file().cloned(),
                    exported: false,
                    readonly: false,
                },
            );
            if !defined {
                Sink::from_fds(&session.fds, ctx.terminal)
                    .stderr_line(&format!("koa: {}: readonly function", def.name));
            }
            Outcome::of(Status::from_success(defined))
        }
    }
}

pub(super) fn argv_text(env: &[(String, String)], argv: &[String]) -> String {
    let mut text = String::new();
    for (name, value) in env {
        text.push_str(&format!("{name}={} ", quote(value, Quote::Single)));
    }
    let words: Vec<String> = argv.iter().map(|a| quote(a, Quote::Single)).collect();
    text.push_str(&words.join(" "));
    text
}

fn defers_to_executable(
    session: &mut Session,
    builtin: &dyn Builtin,
    argv: &mut Vec<String>,
) -> Option<Option<String>> {
    let sig = builtin.signature();
    let unaccepted = (!sig.takes_arguments).then(|| argv.get(1)).flatten();
    if !sig.strict_options && unaccepted.is_none() {
        return None;
    }
    if let Some(raw) = builtin.raw_option(session, &argv[1..]) {
        if session.sandbox().dry_run {
            argv.insert(1, raw.to_string());
            return None;
        }
        if find_executable(session, &argv[0]).is_some() {
            return Some(None);
        }
    }
    let option = match unaccepted {
        Some(argument) => argument.clone(),
        None => builtin.unsupported_option(&argv[1..])?,
    };
    let path = find_executable(session, &argv[0])?;
    if !session.interactive() {
        return Some(None);
    }
    Some(session.first_fallback(&argv[0]).then(|| {
        format!(
            "koa: {}: '{option}' is not built in, running {}",
            argv[0],
            path.display()
        )
    }))
}

fn is_declaration(words: &[Word]) -> bool {
    matches!(
        words.first().map(|w| w.parts.as_slice()),
        Some([WordPart::Literal { text, .. }])
            if ["declare", "typeset", "local", "readonly", "export"].contains(&text.as_str())
    )
}

fn is_assignment_word(word: &Word) -> bool {
    matches!(
        word.parts.first(),
        Some(WordPart::Literal { text, .. }) if text.split_once('=').is_some_and(|(head, _)| {
            Name::parse(head.strip_suffix('+').unwrap_or(head)).is_some()
        })
    )
}

fn array_assignment(word: &Word) -> Option<Assignment> {
    let [
        WordPart::Literal { text, .. },
        WordPart::Array { elements, .. },
    ] = word.parts.as_slice()
    else {
        return None;
    };
    let head = text.strip_suffix('=')?;
    let append = head.ends_with('+');
    Some(Assignment {
        name: Name::parse(head.strip_suffix('+').unwrap_or(head))?,
        index: None,
        value: AssignValue::Array(elements.to_vec()),
        append,
        span: word.span,
    })
}

pub(super) fn apply_arrays(
    session: &mut Session,
    ctx: &Ctx<'_>,
    stage: &Stage<'_>,
    locked: &[bool],
    single: bool,
) {
    for (assignment, locked) in stage.arrays.iter().zip(locked) {
        let sealed = !locked && session.vars.lift_readonly(&assignment.name);
        if let Err(err) = Expander::new(session, ctx).assign(assignment) {
            let out = failure(session, ctx, &err, single);
            session.report_status(out.status);
            session.request_flow(out.flow);
            return;
        }
        if sealed {
            session.vars.set_readonly(&assignment.name);
        }
    }
}

fn peel_command(argv: &mut Vec<String>) -> bool {
    let mut bypass = false;
    while argv.first().is_some_and(|a| a == "command") {
        let mut flags = 0;
        for word in &argv[1..] {
            match word.strip_prefix('-') {
                None | Some("") => break,
                Some("-") => {
                    flags += 1;
                    break;
                }
                Some(given) if given.bytes().all(|flag| flag == b'p') => flags += 1,
                Some(_) => return bypass,
            }
        }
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
    session.command = simple.span;
    let mut expander = Expander::new(session, ctx);
    let mut arrays = Vec::new();
    let (mut argv, word_status) = if is_declaration(&simple.words) {
        let mut argv = expander.words(&simple.words[..1])?;
        for word in &simple.words[1..] {
            match array_assignment(word) {
                Some(assignment) => {
                    argv.push(assignment.name.to_string());
                    arrays.push(assignment);
                }
                None if is_assignment_word(word) => argv.push(expander.string(word)?),
                None => argv.extend(expander.words(std::slice::from_ref(word))?),
            }
        }
        (argv, None)
    } else {
        expander.command_words(&simple.words)?
    };
    let lease = expander.take_lease();
    let mut env = Vec::new();
    if !argv.is_empty() {
        let mut saved = Vec::new();
        let mut expanded = Ok(());
        for assignment in &simple.assignments {
            if assignment.index.is_none()
                && let AssignValue::Scalar(word) = &assignment.value
            {
                match Expander::new(session, ctx).string(word) {
                    Ok(value) => {
                        let pair = (assignment.name.to_string(), value);
                        saved.extend(begin_temporary(session, std::slice::from_ref(&pair)));
                        env.push(pair);
                    }
                    Err(err) => {
                        expanded = Err(err);
                        break;
                    }
                }
            }
        }
        end_temporary(session, saved);
        expanded?;
    }
    let traced = if session.options.xtrace {
        let shown = std::mem::take(&mut session.trace_shown);
        (!shown && !argv.is_empty()).then(|| argv.clone())
    } else {
        None
    };
    let bypass = peel_command(&mut argv);
    let replaces = argv.first().is_some_and(|name| name == "exec");
    let mut bare_exec = false;
    let mut exec_options = None;
    if replaces {
        match ExecOptions::parse(&argv[1..]) {
            Ok((options, used)) => {
                bare_exec = argv.len() == 1 + used;
                argv.drain(..if bare_exec { used } else { 1 + used });
                exec_options = (used > 0).then_some(Ok(options));
            }
            Err(message) => exec_options = Some(Err(message)),
        }
    }
    let kind = if argv.is_empty() {
        Kind::Assign(word_status)
    } else if bare_exec {
        Kind::ExecRedirs
    } else {
        let name = argv[0].as_str();
        let function = (!replaces && !bypass)
            .then(|| session.function(name).cloned())
            .flatten();
        let builtin = if replaces || function.is_some() {
            None
        } else {
            ctx.registry.lookup(name)
        };
        let sole = builtin.is_some_and(|b| b.signature().placement == Placement::SoleStage);
        if !alone && (function.is_some() || sole) {
            if let Some(argv) = &traced {
                xtrace::command(session, ctx, &env, argv);
            }
            let shown = Shown {
                announced: true,
                traced: traced.is_some(),
            };
            session.vars.shift_level(1);
            let stage = detach::stage(session, ctx, argv_text(&env, &argv), shown);
            session.vars.shift_level(-1);
            let mut stage = stage?;
            stage.redirs = &simple.redirections;
            return Ok(stage);
        }
        match (function, builtin) {
            (Some(function), _) => Kind::Inline(Inline::Function(function)),
            (None, Some(b)) if sole => Kind::Inline(Inline::Builtin(b)),
            (None, Some(b)) => match defers_to_executable(session, b, &mut argv) {
                None => Kind::Builtin(b),
                Some(notice) => Kind::External(notice),
            },
            (None, None) => {
                if NETWORK_COMMANDS.contains(&base_name(name)) {
                    session.taint = TaintLevel::UntrustedExternal;
                }
                Kind::External(None)
            }
        }
    };
    if let Some(argv) = traced {
        xtrace::command(session, ctx, &env, &argv);
    }
    if alone && !matches!(kind, Kind::Inline(Inline::Function(_))) {
        let last = argv.last().map_or("", String::as_str);
        session.vars.set_last_arg(last);
    }
    let mut stage = Stage::new(kind, argv);
    stage.replaces = replaces;
    stage.then_exit = replaces && alone && !bare_exec && !matches!(exec_options, Some(Err(_)));
    stage.exec_options = exec_options;
    stage.env = env;
    stage.arrays = arrays;
    stage.redirs = &simple.redirections;
    stage.assigns = &simple.assignments;
    stage.lease = Some(lease);
    Ok(stage)
}

enum Stages<'a> {
    One(Stage<'a>),
    Many(Vec<Stage<'a>>),
}

impl<'a> Stages<'a> {
    fn as_slice(&self) -> &[Stage<'a>] {
        match self {
            Stages::One(stage) => std::slice::from_ref(stage),
            Stages::Many(stages) => stages,
        }
    }

    fn as_mut_slice(&mut self) -> &mut [Stage<'a>] {
        match self {
            Stages::One(stage) => std::slice::from_mut(stage),
            Stages::Many(stages) => stages,
        }
    }
}

fn build_stage<'a>(
    session: &mut Session,
    command: &'a Command,
    ctx: &Ctx<'_>,
    alone: bool,
) -> Result<Stage<'a>, ExpandError> {
    match command {
        Command::Simple(simple)
            if !alone && redirect::opens_fifo(session, ctx, &simple.redirections) =>
        {
            let text = detach::source_text(ctx, simple.span, std::slice::from_ref(command));
            session.vars.shift_level(1);
            let stage = detach::stage(session, ctx, text, Shown::default());
            session.vars.shift_level(-1);
            stage.map_err(Into::into)
        }
        Command::Simple(simple) => build_simple(session, ctx, simple, alone),
        Command::Compound(Compound {
            kind: CompoundKind::Subshell(items),
            redirections,
            span,
        }) if detach::wants_process(session, ctx, *span) => {
            session.vars.shift_level(1);
            let stage = detach::list_stage(session, ctx, items, detach::list_span(ctx, items));
            session.vars.shift_level(-1);
            let mut stage = stage?;
            stage.redirs = redirections;
            Ok(stage)
        }
        Command::Compound(c) if alone => {
            Ok(Stage::new(Kind::Inline(Inline::Compound(c)), Vec::new()))
        }
        Command::Compound(c) => {
            let text = detach::source_text(ctx, c.span, std::slice::from_ref(command));
            let deeper = 1 - opens_subshell(command);
            session.vars.shift_level(deeper);
            let stage = detach::subshell(session, ctx, text, Shown::default());
            session.vars.shift_level(-deeper);
            stage.map_err(Into::into)
        }
        Command::Function(def) if alone => {
            Ok(Stage::new(Kind::Inline(Inline::Define(def)), Vec::new()))
        }
        Command::Function(_) => Ok(Stage::new(Kind::Assign(None), Vec::new())),
    }
}

fn opens_subshell(command: &Command) -> i32 {
    let subshell =
        matches!(command, Command::Compound(c) if matches!(c.kind, CompoundKind::Subshell(_)));
    i32::from(subshell)
}

fn build_stages<'a>(
    session: &mut Session,
    pipeline: &'a Pipeline,
    ctx: &Ctx<'_>,
    alone: bool,
) -> Result<Stages<'a>, ExpandError> {
    if let [command] = pipeline.commands.as_slice() {
        return build_stage(session, command, ctx, alone).map(Stages::One);
    }
    pipeline
        .commands
        .iter()
        .map(|command| {
            build_stage(session, command, ctx, alone).or_else(|err| {
                if matches!(err.failure, Failure::Ended) {
                    return Err(err);
                }
                let status = failure(session, ctx, &err, false).status;
                Ok(Stage::new(Kind::Assign(Some(status)), Vec::new()))
            })
        })
        .collect::<Result<_, _>>()
        .map(Stages::Many)
}

fn starts_directly(session: &Session, ctx: &Ctx<'_>, command: &Command) -> bool {
    let Command::Simple(simple) = command else {
        return false;
    };
    let name = match simple.words.first().map(|word| word.parts.as_slice()) {
        Some([WordPart::Literal { text, .. }]) => text,
        _ => return false,
    };
    let quiet = |a: &Assignment| {
        a.index.is_none()
            && !a.append
            && matches!(&a.value, AssignValue::Scalar(word) if expands_quietly(word))
    };
    simple.assignments.iter().all(quiet)
        && ctx.registry.lookup(name).is_none()
        && session.function(name).is_none()
        && find_executable(session, name).is_some()
        && simple.words.iter().all(expands_quietly)
}

fn begin_tx(session: &mut Session, stages: &[Stage]) {
    let Some(first) = stages.first() else { return };
    let summary = match &first.kind {
        Kind::Builtin(b) if b.signature().tx == TxPolicy::Skip => return,
        Kind::Builtin(_) | Kind::External(_) => first.label(),
        _ => "pipeline",
    };
    session.begin_tx(summary);
}

pub(super) fn run_assignments(
    session: &mut Session,
    stage: &Stage,
    ctx: &Ctx<'_>,
    single: bool,
) -> Outcome {
    let word_status = match stage.kind {
        Kind::Assign(status) => status,
        _ => None,
    };
    match Expander::new(session, ctx).assign_all(stage.assigns) {
        Ok(status) => Outcome::of(status.or(word_status).unwrap_or(Status::OK)),
        Err(err) => failure(session, ctx, &err, single),
    }
}
