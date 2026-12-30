//! Runs the stages of one pipeline, from left to right, and collects their exit statuses.
//!
//! Every stage takes one `Route`. Programs and detached shells run as child processes at the
//! same time; koa's own commands run here, one after the other.

use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::Arc;

use nix::unistd::Pid;
use shell_syntax::ast::Pipeline;

use super::builtin::{Builtin, ReadBound};
use super::detach;
use super::diagnostics::diag_cause;
use super::formats::{Downstream, may_overwrite_files, redirects_stdin, relays, text_twin};
use super::pipeline::{
    Ctx, Kind, Outcome, Stage, apply_arrays, argv_text, begin_temporary, end_temporary, failure,
    run_assignments,
};
use super::redirect;
use super::sink::Sink;
use super::spell;
use super::wiring::{
    Copying, Launched, Link, Plan, Tracked, any_open_for_output, copy_files, finish_foreground,
    launch_external, pipe, read_fd, read_pipe_watching,
};
use crate::state::io::{Capture, own_stdin};
use crate::state::scope::Shown;
use crate::sys::exec::names_no_file;
use crate::sys::job_signals::{ending_signal, was_cut_short};
use crate::value::{Code, Status, StructuredDiagnostic, Value, is_hashline};
use crate::{ByteSource, Endpoint, Fds, Flow, JobState, Last, Session, SpawnError, Stream};

const MISSING_HANDLER: &str = "command_not_found_handle";
const MAX_MISSING_HANDLERS: u32 = 8;

pub(super) struct StagesEnd {
    pub status: Status,
    pub tracked: Option<Tracked>,
    pub fatal: bool,
    pub aborted: bool,
    pub unstarted: bool,
}

#[derive(Clone, Copy)]
enum Exit {
    Done(Status),
    Child(Pid),
}

enum Route {
    Assign,
    Redirect,
    Native(&'static dyn Builtin),
    /// A child process. The paths are files it will write, for undo.
    Program(Vec<PathBuf>),
}

/// Where a stage writes before its own redirections apply.
enum Output {
    Inherited,
    Buffer(Endpoint, Arc<Capture>),
    Pipe(OwnedFd),
}

/// A stage's descriptors once its neighbours and its own redirections are applied.
struct Wired {
    fds: Fds,
    input: Link,
    output: Output,
}

struct Runner<'r, 'scope, 'env> {
    stages: &'r [Stage<'r>],
    plan: &'r Plan<'scope, 'env>,
    ambient: Fds,
    link: Link,
    launched: Launched,
    exits: Vec<Exit>,
    copies: Vec<(usize, Copying<'scope>)>,
    /// A failure that a stage passes on to the next one instead of reporting it itself.
    inherited: Status,
    fatal: bool,
    aborted: bool,
    unstarted: bool,
}

pub(super) fn run_stages(
    session: &mut Session,
    stages: &[Stage],
    plan: &Plan,
    pipefail: bool,
) -> StagesEnd {
    let ambient = if stages.len() == 1 {
        session.fds.clone()
    } else {
        session.without_coprocs(&session.fds)
    };
    let mut runner = Runner {
        stages,
        plan,
        ambient,
        link: Link::None,
        launched: Launched::default(),
        exits: Vec::with_capacity(stages.len()),
        copies: Vec::new(),
        inherited: Status::OK,
        fatal: false,
        aborted: false,
        unstarted: false,
    };
    for at in 0..stages.len() {
        if let Some(status) = interrupted(session) {
            runner.exits.resize(stages.len(), Exit::Done(status));
            break;
        }
        runner.step(session, at);
    }
    runner.finish(session, pipefail)
}

fn interrupted(session: &Session) -> Option<Status> {
    if session.kill.is_killed() {
        Some(Status::KILLED)
    } else {
        ending_signal().map(|_| session.last_status)
    }
}

fn route(session: &Session, stage: &Stage, incoming: &Link) -> Route {
    match stage.kind {
        Kind::Assign(_) => Route::Assign,
        Kind::ExecRedirs => Route::Redirect,
        Kind::Inline(_) => unreachable!("inline stages run on the alone path"),
        Kind::External(_) | Kind::Detached(_) => Route::Program(Vec::new()),
        Kind::Builtin(builtin) => {
            let table = matches!(incoming, Link::Value(Value::Batch(b)) if !is_hashline(b))
                && !redirects_stdin(stage.redirs);
            match text_twin(session, builtin, stage, table) {
                Some(writes) => Route::Program(writes),
                None => Route::Native(builtin),
            }
        }
    }
}

impl Wired {
    /// Makes the previous stage's output the standard input. A builtin takes it as a value instead.
    #[inline(always)]
    fn connect_input(&mut self, incoming: Link, native: bool) {
        match incoming {
            Link::None => {}
            Link::Value(_) if native => {
                self.fds.set(0, Endpoint::Null);
                self.input = incoming;
            }
            Link::Pipe(_) if native => self.input = incoming,
            Link::Value(value) => {
                let bytes = ByteSource::new(value.into_text_bytes());
                self.fds.set(0, Endpoint::Bytes(bytes));
            }
            Link::Pipe(fd) => self.fds.set(0, Endpoint::File(Arc::new(fd))),
        }
    }

    /// Opens the way to the next stage.
    fn open_output(&mut self, route: &Route) -> Result<(), SpawnError> {
        if let Route::Program(_) = route {
            let (reader, writer) = pipe()?;
            self.fds.set(1, Endpoint::File(Arc::new(writer)));
            self.output = Output::Pipe(reader);
        } else {
            let (endpoint, captured) = Endpoint::buffer();
            self.fds.set(1, endpoint.clone());
            self.output = Output::Buffer(endpoint, captured);
        }
        Ok(())
    }
}

impl<'r> Runner<'r, '_, '_> {
    fn single(&self) -> bool {
        self.stages.len() == 1
    }

    #[inline]
    fn settle(&mut self, status: Status) {
        self.link = Link::Value(Value::Empty);
        self.exits.push(Exit::Done(status));
    }

    #[inline(always)]
    fn step(&mut self, session: &mut Session, at: usize) {
        let stage = &self.stages[at];
        let last = at + 1 == self.stages.len();
        let incoming = std::mem::replace(&mut self.link, Link::None);
        let carried = std::mem::take(&mut self.inherited);
        let route = route(session, stage, &incoming);

        let mut wired = Wired {
            fds: self.ambient.clone(),
            input: Link::None,
            output: Output::Inherited,
        };
        wired.connect_input(incoming, matches!(route, Route::Native(_)));
        if !last && let Err(SpawnError { status, diag }) = wired.open_output(&route) {
            self.plan.sink.diag(&diag);
            return self.settle(status);
        }
        if let Err(err) = redirect::apply(session, self.plan.ctx, &mut wired.fds, stage.redirs) {
            let out = failure(session, self.plan.ctx, &err, self.single());
            self.fatal |= out.flow == Flow::Exit;
            return self.settle(out.status);
        }
        match route {
            Route::Assign => self.assign(session, stage),
            Route::Redirect => {
                if self.single() {
                    session.fds = wired.fds;
                }
                self.settle(Status::OK);
            }
            Route::Native(builtin) => self.native(session, at, builtin, &mut wired, carried),
            Route::Program(writes) => self.program(session, stage, &writes, wired),
        }
    }

    fn assign(&mut self, session: &mut Session, stage: &Stage) {
        let (ctx, single) = (self.plan.ctx, self.single());
        let end = isolated(session, !single, Outcome::of(Status::OK), |session| {
            run_assignments(session, stage, ctx, single)
        });
        self.fatal |= end.flow == Flow::Exit;
        self.aborted |= end.flow == Flow::Abort;
        self.settle(end.status);
    }

    // called once per command: inlined, or the large values it is handed get copied
    #[inline(always)]
    fn native(
        &mut self,
        session: &mut Session,
        at: usize,
        builtin: &'static dyn Builtin,
        wired: &mut Wired,
        carried: Status,
    ) {
        let Wired { fds, input, output } = wired;
        let (stage, plan, single) = (&self.stages[at], self.plan, self.single());
        let sink = Sink::from_fds(fds, plan.ctx.terminal);
        // a redirection may have taken descriptor 1 away from the next stage
        let piped = matches!(output, Output::Buffer(buffer, _)
            if fds.get(1).is_some_and(|e| e.same(buffer)));
        let rest = &self.stages[at + 1..];
        fds.want_text(if piped {
            Downstream {
                rest,
                ambient: &self.ambient,
                terminal: plan.ctx.terminal,
            }
            .wants_text(session, builtin, stage)
        } else {
            sink.wants_text()
        });
        let watch = self.launched.pgid.filter(|_| session.interactive());
        if piped
            && watch.is_none()
            && let Some(reader) = self.bypass(session, at, builtin, input, fds)
        {
            return self.hand_on(reader, carried);
        }

        let input = std::mem::replace(input, Link::None);
        let result = builtin_input(builtin, stage, input, fds, &self.ambient, watch, plan)
            .and_then(|value| {
                isolated(session, !single, Ok(Value::Empty), |session| {
                    run_native(session, builtin, stage, value, fds, plan.ctx, single)
                })
            });
        let reports = session.take_reports();
        if !was_cut_short() {
            for report in &reports.diags {
                sink.diag(report);
            }
        }
        self.inherited = reports.downstream;
        let mut produced = None;
        let status = match result {
            _ if was_cut_short() => session.last_status,
            Ok(value) => {
                if piped {
                    produced = Some(value);
                } else {
                    let columns = table_width(session, stage, &value);
                    sink.emit(value, columns.as_deref());
                }
                reports.status.max(carried)
            }
            Err(diag) => {
                sink.diag(&diag);
                diag.code.status()
            }
        };
        let status = sink.settle(stage.label(), builtin.signature().write_error, status);
        self.exits.push(Exit::Done(status));
        if let Output::Buffer(_, written) = output {
            let mut bytes =
                written.finish(|| session.kill.is_killed() || ending_signal().is_some());
            if !bytes.is_empty() {
                bytes.extend(produced.map(Value::into_text_bytes).unwrap_or_default());
                produced = Some(Value::Bytes(bytes));
            }
        }
        if !matches!(output, Output::Inherited) {
            self.link = Link::Value(produced.unwrap_or(Value::Empty));
        }
    }

    /// A stage that only copies files or its input need not run at all: the next stage can read
    /// from the source while it is produced.
    fn bypass(
        &mut self,
        session: &mut Session,
        at: usize,
        builtin: &dyn Builtin,
        input: &mut Link,
        fds: &Fds,
    ) -> Option<OwnedFd> {
        let stage = &self.stages[at];
        if stage.is_bare_builtin().is_none() || may_overwrite_files(&self.stages[at + 1..]) {
            return None;
        }
        match std::mem::replace(input, Link::None) {
            Link::Pipe(fd) if relays(stage) => return Some(fd),
            other => *input = other,
        }
        if let Some(files) = builtin.output_files(session, &stage.argv[1..], fds.wants_text())
            && !any_open_for_output(&files, &self.ambient)
            && let Ok((reader, copying)) = copy_files(self.plan, files)
        {
            self.copies.push((at, copying));
            return Some(reader);
        }
        None
    }

    /// The next stage reads directly from `reader`; this one is done.
    fn hand_on(&mut self, reader: OwnedFd, status: Status) {
        self.settle(status);
        self.link = Link::Pipe(reader);
    }

    fn program(
        &mut self,
        session: &mut Session,
        stage: &Stage,
        writes: &[PathBuf],
        Wired { fds, output, .. }: Wired,
    ) {
        let sink = Sink::from_fds(&fds, self.plan.ctx.terminal);
        if let Kind::External(Some(notice)) = &stage.kind {
            sink.stderr_line(notice);
        }
        for path in writes {
            session.record_output_target(path);
        }
        let handler = match missing_handler(session, self.plan.ctx, stage) {
            Ok(handler) => handler,
            Err(diag) => {
                sink.diag(&diag);
                return self.settle(diag.code.status());
            }
        };
        let stage = handler.as_ref().unwrap_or(stage);
        match launch_external(session, stage, &fds, self.plan, &mut self.launched) {
            Ok(()) => {
                for path in writes {
                    session.record_mutation(path.to_string_lossy().to_string());
                }
                if let Some(pid) = self.launched.last_pid {
                    self.exits.push(Exit::Child(pid));
                }
                self.link = Link::None;
            }
            Err(SpawnError { status, diag }) => {
                self.unstarted = true;
                sink.diag(&diag);
                self.settle(status);
            }
        }
        if let Output::Pipe(reader) = output {
            self.link = Link::Pipe(reader);
        }
    }

    fn finish(mut self, session: &mut Session, pipefail: bool) -> StagesEnd {
        // closes the pipe of a pipeline that was cut short, so that its writer ends
        self.link = Link::None;
        let tracked = self.launched.tracked;
        let last_done = match self.exits.last() {
            Some(Exit::Done(status)) => Some(*status),
            _ => None,
        };
        if self.plan.background.is_some() && self.launched.pgid.is_none() {
            self.launch_ended(session, last_done.unwrap_or(Status::OK));
        }
        let status = match (self.plan.background, self.launched.pgid) {
            (Some(pipeline), Some(pgid)) => {
                self.leave_running(session, pipeline, pgid);
                last_done.unwrap_or(Status::OK)
            }
            _ => self.wait(session, last_done, pipefail),
        };
        StagesEnd {
            status,
            tracked,
            fatal: self.fatal,
            aborted: self.aborted,
            unstarted: self.unstarted,
        }
    }

    /// A background pipeline in which nothing started still needs a process, so that
    /// `wait $!` can report its status.
    fn launch_ended(&mut self, session: &mut Session, status: Status) {
        let text = format!("exit {status}");
        let ended = detach::stage(session, self.plan.ctx, text, Shown::default())
            .map_err(|diag| SpawnError { status, diag })
            .and_then(|stage| {
                let launched = &mut self.launched;
                launch_external(session, &stage, &self.ambient, self.plan, launched)
            });
        if let Err(SpawnError { diag, .. }) = ended {
            self.plan.sink.diag(&diag);
        }
    }

    fn leave_running(&mut self, session: &mut Session, pipeline: &Pipeline, pgid: Pid) {
        let last = self.launched.last_pid.unwrap_or(pgid);
        session.vars.set_last_background(Some(last.as_raw()));
        let id = session.add_job(
            pgid,
            std::mem::take(&mut self.launched.pids),
            self.launched.last_pid.map_or(Last::None, Last::Live),
            spell::pipeline(self.plan.ctx, pipeline),
            JobState::Running,
        );
        if let Some(job) = session.jobs.live_mut().last_mut() {
            job.processes = pipeline.commands.len();
        }
        if session.shell() == 0 && (session.interactive() || !session.owns_process) {
            self.plan.sink.stderr_line(&format!("[{id}] {last}"));
        }
    }

    fn wait(&mut self, session: &mut Session, last_done: Option<Status>, pipefail: bool) -> Status {
        let finished = self.launched.pgid.map(|pgid| {
            let summary = self
                .stages
                .iter()
                .map(Stage::summary)
                .collect::<Vec<_>>()
                .join(" | ");
            let watch = self.launched.last_pid.filter(|_| last_done.is_none());
            let pids = &self.launched.pids;
            finish_foreground(session, self.plan.sink, pgid, pids, watch, &summary, None)
        });
        settle_copies(
            std::mem::take(&mut self.copies),
            &mut self.exits,
            self.stages,
            self.plan.sink,
        );
        let ended = finished.as_ref().map_or(Status::OK, |f| f.status);
        let codes: Vec<Status> = self
            .exits
            .iter()
            .map(|exit| match exit {
                Exit::Done(status) => *status,
                Exit::Child(pid) => finished
                    .iter()
                    .flat_map(|f| &f.exits)
                    .find(|(p, _)| p == pid)
                    .map_or(ended, |(_, code)| *code),
            })
            .collect();
        record_pipestatus(session, &codes, last_done.unwrap_or(ended), pipefail)
    }
}

/// `COLUMNS` limits the width of a printed table; the command's own value wins.
fn table_width(session: &Session, stage: &Stage, value: &Value) -> Option<String> {
    if !matches!(value, Value::Batch(_)) {
        return None;
    }
    let own = stage.env.iter().rev().find(|(name, _)| name == "COLUMNS");
    own.map(|(_, value)| value.clone())
        .or_else(|| session.vars.get_scalar("COLUMNS").map(str::to_string))
}

fn missing_handler<'a>(
    session: &mut Session,
    ctx: &Ctx<'_>,
    stage: &Stage<'a>,
) -> Result<Option<Stage<'a>>, StructuredDiagnostic> {
    if !matches!(stage.kind, Kind::External(_))
        || stage.replaces
        || session.function(MISSING_HANDLER).is_none()
        || session.missing_handlers >= MAX_MISSING_HANDLERS
        || session.sandbox().dry_run
        || !names_no_file(session, stage.label(), &stage.env)
    {
        return Ok(None);
    }
    let mut argv = vec![MISSING_HANDLER.to_string()];
    argv.extend_from_slice(&stage.argv);
    let conditions = std::mem::take(&mut session.condition_depth);
    session.missing_handlers += 1;
    let shown = Shown {
        announced: true,
        traced: session.options.xtrace,
    };
    let handler = detach::subshell(session, ctx, argv_text(&stage.env, &argv), shown);
    session.missing_handlers -= 1;
    session.condition_depth = conditions;
    handler.map(Some)
}

fn isolated<T>(
    session: &mut Session,
    active: bool,
    placeholder: T,
    body: impl FnOnce(&mut Session) -> T,
) -> T {
    if !active {
        return body(session);
    }
    let mut out = placeholder;
    let kept = session.last_status;
    session.scoped(|session| {
        out = body(session);
        kept
    });
    out
}

fn record_pipestatus(
    session: &mut Session,
    codes: &[Status],
    last: Status,
    pipefail: bool,
) -> Status {
    if !codes.is_empty() {
        session.vars.set_pipestatus(codes);
    }
    if pipefail {
        codes
            .iter()
            .rev()
            .copied()
            .find(|c| !c.is_ok())
            .unwrap_or(last)
    } else {
        last
    }
}

pub fn read_endpoint(endpoint: &Endpoint, bound: Option<ReadBound>) -> std::io::Result<Vec<u8>> {
    match endpoint {
        Endpoint::Tty(Stream::In) => read_fd(own_stdin()?, bound),
        Endpoint::File(fd) => read_fd(std::fs::File::from(fd.try_clone()?), bound),
        Endpoint::Bytes(source) => Ok(source.take_rest()),
        _ => Ok(Vec::new()),
    }
}

fn builtin_input(
    builtin: &dyn Builtin,
    stage: &Stage,
    input: Link,
    fds: &mut Fds,
    ambient: &Fds,
    watch: Option<Pid>,
    plan: &Plan,
) -> Result<Value, StructuredDiagnostic> {
    let args = &stage.argv[1..];
    let stdin = fds.get(0).cloned().unwrap_or(Endpoint::Closed);
    let redirected = !ambient.get(0).is_some_and(|e| e.same(&stdin));
    let io_err = |e: std::io::Error| StructuredDiagnostic::from_io(Code::Stdin, &e, None);
    let reads = builtin.reads_input(args);
    let bound = builtin.read_bound(args);
    let stream = builtin.streams_stdin(args, fds.wants_text()) && bound.is_none();
    if redirected && redirects_stdin(stage.redirs) && reads {
        if stream && matches!(stdin, Endpoint::File(_) | Endpoint::Tty(Stream::In)) {
            return Ok(Value::Empty);
        }
        return read_endpoint(&stdin, bound)
            .map(Value::Bytes)
            .map_err(io_err);
    }
    match input {
        Link::Value(value) => Ok(value),
        // `read`, `mapfile` and the like take what they need from descriptor 0 themselves
        Link::Pipe(fd) if !reads => {
            if !redirects_stdin(stage.redirs) {
                fds.set(0, Endpoint::File(Arc::new(fd)));
            }
            Ok(Value::Empty)
        }
        Link::Pipe(fd) => {
            if stream && watch.is_none() {
                fds.set(0, Endpoint::File(Arc::new(fd)));
                return Ok(Value::Empty);
            }
            match watch {
                Some(producers) => read_pipe_watching(plan, fd, producers, bound),
                None => read_fd(std::fs::File::from(fd), bound),
            }
            .map(Value::Bytes)
            .map_err(|e| StructuredDiagnostic::from_io(Code::Pipe, &e, None))
        }
        Link::None => {
            if (is_live(&stdin) || matches!(stdin, Endpoint::Bytes(_))) && reads {
                if stream && matches!(stdin, Endpoint::File(_) | Endpoint::Tty(Stream::In)) {
                    return Ok(Value::Empty);
                }
                read_endpoint(&stdin, bound)
                    .map(Value::Bytes)
                    .map_err(io_err)
            } else {
                Ok(Value::Empty)
            }
        }
    }
}

fn is_live(stdin: &Endpoint) -> bool {
    match stdin {
        Endpoint::Tty(Stream::In) => !nix::unistd::isatty(0).unwrap_or(true),
        Endpoint::File(_) => true,
        _ => false,
    }
}

fn run_native(
    session: &mut Session,
    builtin: &dyn Builtin,
    stage: &Stage,
    value: Value,
    fds: &Fds,
    ctx: &Ctx<'_>,
    single: bool,
) -> Result<Value, StructuredDiagnostic> {
    let saved = begin_temporary(session, &stage.env);
    let locked: Vec<bool> = stage
        .arrays
        .iter()
        .map(|assignment| session.vars.is_readonly(&assignment.name))
        .collect();
    let outer = std::mem::replace(&mut session.fds, fds.clone());
    let args = &stage.argv[1..];
    let result = match &stage.fused {
        Some(fused) => fused.run(session, args, value),
        None => builtin.run(session, args, value),
    };
    apply_arrays(session, ctx, stage, &locked, single);
    session.fds = outer;
    end_temporary(session, saved);
    result
}

fn settle_copies(
    copies: Vec<(usize, Copying<'_>)>,
    exits: &mut [Exit],
    stages: &[Stage],
    sink: &Sink,
) {
    for (idx, copying) in copies {
        let result = copying
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("copy thread failed")));
        if let Err(e) = result {
            let diag = diag_cause(Code::Read, stages[idx].label(), &e);
            sink.diag(&diag);
            exits[idx] = Exit::Done(diag.code.status());
        }
    }
}
