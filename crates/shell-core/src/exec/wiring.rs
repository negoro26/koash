use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{Scope, ScopedJoinHandle};
use std::time::Duration;

use crate::state::kill::wait_ended;
use crate::sys::exec::duplicate_from;
use crate::sys::job_signals::{UntilEnding, armed_to_end, set_foreground};
use crate::value::{Code, Status, StructuredDiagnostic, Value};
use crate::{
    ChildGroup, Endpoint, ExternalSpec, Fds, JobState, Last, Session, SpawnError, Stream,
    WriteFaults, group_stopped, replace_process, resume_group, spawn_external, wait_foreground,
};
use nix::fcntl::{FcntlArg, fcntl};
use nix::unistd::Pid;
use shell_syntax::Span;
use shell_syntax::ast::Pipeline;

use super::builtin::ReadBound;
use super::detach::{self, STATE_FD};
use super::diagnostics::diag_cause;
use super::pipeline::{Ctx, Kind, Stage};
use super::sink::{Sink, write_endpoint};

const STOP_POLL: Duration = Duration::from_millis(50);
const EXEC_USAGE: &str = "usage: exec [-cl] [-a name] [command [argument ...]] [redirection ...]";

pub(crate) enum Link {
    None,
    Value(Value),
    Pipe(OwnedFd),
}

#[derive(Default)]
pub(crate) struct Launched {
    pub pgid: Option<Pid>,
    pub pids: Vec<Pid>,
    pub last_pid: Option<Pid>,
    pub tracked: Option<Tracked>,
}

#[derive(Clone, Copy)]
pub(crate) struct Tracked {
    pgid: Pid,
    outer: i32,
}

impl Tracked {
    fn begin(session: &Session, pgid: Pid) -> Self {
        session.kill.track(pgid);
        let outer = set_foreground(pgid.as_raw());
        Self { pgid, outer }
    }

    pub(crate) fn end(self, session: &Session) {
        set_foreground(self.outer);
        session.kill.untrack(self.pgid);
    }
}

fn io_error(code: Code, what: &str, e: &io::Error) -> SpawnError {
    SpawnError {
        status: Status::FAILURE,
        diag: diag_cause(code, what, e),
    }
}

pub(crate) struct Plan<'scope, 'env> {
    pub sink: &'env Sink,
    pub ctx: &'env Ctx<'env>,
    pub scope: &'scope Scope<'scope, 'env>,
    pub background: Option<&'env Pipeline>,
}

pub(crate) fn pipe() -> Result<(OwnedFd, OwnedFd), SpawnError> {
    io::pipe()
        .map(|(r, w)| (OwnedFd::from(r), OwnedFd::from(w)))
        .map_err(|e| io_error(Code::Pipe, "pipe", &e))
}

fn spawn<'scope, 'env>(
    scope: &'scope Scope<'scope, 'env>,
    work: impl FnOnce() + Send + 'scope,
) -> Result<(), SpawnError> {
    let started = std::thread::Builder::new().spawn_scoped(scope, work);
    started
        .map(drop)
        .map_err(|e| io_error(Code::Thread, "thread", &e))
}

fn feed<'scope, 'env>(
    scope: &'scope Scope<'scope, 'env>,
    bytes: Vec<u8>,
) -> Result<Option<OwnedFd>, SpawnError> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let (reader, writer) = pipe()?;
    // Nobody reads yet, so only what the pipe holds may be written here. That is not always
    // 64 KiB: a user with many open pipes gets new ones of one or two pages.
    let holds = fcntl(writer.as_raw_fd(), FcntlArg::F_GETPIPE_SZ).unwrap_or(0);
    if usize::try_from(holds).is_ok_and(|holds| bytes.len() <= holds) {
        let _ = File::from(writer).write_all(&bytes);
        return Ok(Some(reader));
    }
    spawn(scope, move || {
        let mut writer = UntilEnding(File::from(writer));
        let _ = writer.write_all(&bytes);
    })?;
    Ok(Some(reader))
}

pub(crate) type Copying<'scope> = ScopedJoinHandle<'scope, io::Result<()>>;

pub(crate) fn copy_files<'scope>(
    plan: &Plan<'scope, '_>,
    files: Vec<File>,
) -> io::Result<(OwnedFd, Copying<'scope>)> {
    let (reader, mut writer) = io::pipe()?;
    let watched = armed_to_end();
    let copying = std::thread::Builder::new().spawn_scoped(plan.scope, move || {
        for mut file in files {
            let copied = if watched {
                io::copy(&mut UntilEnding(file), &mut UntilEnding(&mut writer))
            } else {
                io::copy(&mut file, &mut writer)
            };
            match copied {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => break,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    })?;
    Ok((OwnedFd::from(reader), copying))
}

pub(crate) fn any_open_for_output(files: &[File], fds: &Fds) -> bool {
    let id = |file: &File| file.metadata().map(|m| (m.dev(), m.ino())).ok();
    fds.iter().filter(|(fd, _)| *fd != 0).any(|(_, endpoint)| {
        let owned = match endpoint {
            Endpoint::File(fd) => fd.try_clone(),
            Endpoint::Tty(Stream::Out) => io::stdout().as_fd().try_clone_to_owned(),
            Endpoint::Tty(Stream::Err) => io::stderr().as_fd().try_clone_to_owned(),
            _ => return false,
        };
        let Some(output) = owned.ok().and_then(|fd| id(&File::from(fd))) else {
            return true;
        };
        files
            .iter()
            .any(|file| id(file).is_none_or(|input| input == output))
    })
}

pub(crate) fn read_pipe_watching(
    plan: &Plan,
    fd: OwnedFd,
    producers: Pid,
    bound: Option<ReadBound>,
) -> io::Result<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().spawn_scoped(plan.scope, move || {
        let _ = tx.send(read_fd(File::from(fd), bound));
    })?;
    loop {
        match rx.recv_timeout(STOP_POLL) {
            Ok(result) => return result,
            Err(RecvTimeoutError::Timeout) => {
                if group_stopped(producers) {
                    resume_group(producers);
                    plan.sink
                        .stderr_line("koa: pipelines with builtin stages cannot be suspended yet");
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("pipe reader thread failed"));
            }
        }
    }
}

fn drain_loop(endpoint: Endpoint, fd: OwnedFd) {
    let mut reader = UntilEnding(File::from(fd));
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let _ = write_endpoint(&endpoint, buf[..n].to_vec(), &WriteFaults::default());
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

pub(crate) fn read_fd(reader: impl Read + AsFd, bound: Option<ReadBound>) -> io::Result<Vec<u8>> {
    if armed_to_end() {
        read_bounded(UntilEnding(reader), bound)
    } else {
        read_bounded(reader, bound)
    }
}

fn read_bounded(mut reader: impl Read, bound: Option<ReadBound>) -> io::Result<Vec<u8>> {
    match bound {
        Some(bound) => bound.read(reader),
        None => {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            Ok(bytes)
        }
    }
}

fn child_fd(
    endpoint: &Endpoint,
    plan: Option<&Plan>,
    shared: &mut Vec<(Endpoint, OwnedFd)>,
) -> Result<Option<OwnedFd>, SpawnError> {
    let dup_err = |e| io_error(Code::Pipe, "dup", &e);
    let background = plan.is_some_and(|p| p.background.is_some());
    Ok(match endpoint {
        Endpoint::Closed | Endpoint::Null => None,
        Endpoint::Tty(Stream::In) if plan.is_none() || background => None,
        Endpoint::Tty(Stream::In) => {
            Some(io::stdin().as_fd().try_clone_to_owned().map_err(dup_err)?)
        }
        Endpoint::Tty(Stream::Out) => {
            Some(io::stdout().as_fd().try_clone_to_owned().map_err(dup_err)?)
        }
        Endpoint::Tty(Stream::Err) => {
            Some(io::stderr().as_fd().try_clone_to_owned().map_err(dup_err)?)
        }
        Endpoint::File(fd) => Some(fd.try_clone().map_err(dup_err)?),
        Endpoint::Bytes(source) => match plan {
            Some(plan) => feed(plan.scope, source.take_rest())?,
            None => None,
        },
        Endpoint::Rpc(_) if background => None,
        Endpoint::Rpc(_) | Endpoint::Buffer(_) => {
            if let Some((_, fd)) = shared.iter().find(|(e, _)| e.same(endpoint)) {
                return Ok(Some(fd.try_clone().map_err(dup_err)?));
            }
            let (reader, writer) = pipe()?;
            let target = endpoint.clone();
            match plan {
                Some(plan) if !background => {
                    spawn(plan.scope, move || drain_loop(target, reader))?;
                }
                // nothing here waits for the writer, so the capture has to
                _ => {
                    let writer = match endpoint {
                        Endpoint::Buffer(capture) => Some(capture.writer()),
                        _ => None,
                    };
                    std::thread::spawn(move || {
                        drain_loop(target, reader);
                        drop(writer);
                    });
                }
            }
            shared.push((endpoint.clone(), writer.try_clone().map_err(dup_err)?));
            Some(writer)
        }
    })
}

const FIRST_SUBSTITUTION_FD: i32 = 63;

pub(crate) fn spawn_procsubst(
    session: &mut Session,
    ctx: &Ctx<'_>,
    output: bool,
    span: Span,
) -> Result<String, StructuredDiagnostic> {
    let fail = |what: &str, e: &dyn std::fmt::Display| diag_cause(Code::Procsubst, what, e);
    let whole = span.slice(ctx.source);
    let body = whole
        .get(2..)
        .and_then(|rest| rest.strip_suffix(')'))
        .ok_or_else(|| fail("process substitution", &"malformed body"))?;
    let argv = detach::argv(ctx, body.to_string())?;
    session.vars.shift_level(1);
    let state = session.trace_deeper(|s| detach::state_file(&s.handoff_with_jobs()));
    session.vars.shift_level(-1);
    let state = state?;
    let (reader, writer) = pipe().map_err(|e| fail("pipe", &e.diag.message))?;
    let mut shared = Vec::new();
    let mut stdio = |fds: &Fds, num: u32| -> Result<Stdio, StructuredDiagnostic> {
        let Some(endpoint) = fds.get(num) else {
            return Ok(Stdio::null());
        };
        child_fd(endpoint, None, &mut shared)
            .map(|fd| fd.map_or_else(Stdio::null, Stdio::from))
            .map_err(|e| fail("process substitution", &e.diag.message))
    };
    let (stdin, stdout, kept) = if output {
        let stdout = stdio(&session.fds, 1)?;
        (Stdio::from(reader), stdout, writer)
    } else {
        (Stdio::null(), Stdio::from(writer), reader)
    };
    let stderr = stdio(&session.fds, 2)?;
    // a session of a server ends its commands group by group
    let own_group = !session.owns_process;
    let spec = ExternalSpec {
        argv: &argv,
        env: &[],
        stdin,
        stdout,
        stderr,
        extra_fds: vec![(STATE_FD, state)],
        group: if own_group {
            ChildGroup::Leader
        } else {
            ChildGroup::Shared
        },
        claim_terminal: false,
        ignore_interrupts: false,
        koa_child: true,
        exec_options: None,
    };
    let mut child = spawn_external(session, spec).map_err(|e| e.diag)?;
    drop(shared);
    let tracked = own_group.then(|| (session.kill.clone(), Pid::from_raw(child.id() as i32)));
    if let Some((kill, pid)) = &tracked {
        kill.track(*pid);
    }
    std::thread::spawn(move || {
        if let Some((kill, pid)) = tracked {
            wait_ended(pid);
            kill.untrack(pid);
        }
        let _ = child.wait();
    });
    session.mark_opaque(body.to_string());
    let mut lowest = FIRST_SUBSTITUTION_FD;
    let number = loop {
        let copy =
            duplicate_from(kept.as_fd(), lowest).map_err(|e| fail("process substitution", &e))?;
        let number = copy.as_raw_fd() as u32;
        if session.fds.get(number).is_none() {
            session.fds.set(number, Endpoint::File(Arc::new(copy)));
            session.procsubst.push(number);
            break number;
        }
        lowest = copy.as_raw_fd() + 1;
    };
    Ok(format!("/dev/fd/{number}"))
}

/// Whether the endpoint works without a thread of this process.
fn outlives_exec(endpoint: &Endpoint) -> bool {
    matches!(
        endpoint,
        Endpoint::File(_) | Endpoint::Tty(_) | Endpoint::Null | Endpoint::Closed
    )
}

pub(crate) fn launch_external(
    session: &mut Session,
    stage: &Stage,
    fds: &Fds,
    plan: &Plan,
    launched: &mut Launched,
) -> Result<(), SpawnError> {
    let exec_options = match &stage.exec_options {
        Some(Err(message)) => {
            return Err(SpawnError {
                status: Status::USAGE,
                diag: StructuredDiagnostic::new(
                    Code::Args,
                    message.clone(),
                    None,
                    Some(EXEC_USAGE.to_string()),
                ),
            });
        }
        Some(Ok(options)) => Some(options),
        None => None,
    };
    let background = plan.background.is_some();
    let mut shared = Vec::new();
    let mut std_fd = |number: u32| -> Result<Stdio, SpawnError> {
        let endpoint = fds.get(number).unwrap_or(&Endpoint::Closed);
        Ok(match endpoint {
            Endpoint::Tty(stream) if stream.fd() == number && !(number == 0 && background) => {
                Stdio::inherit()
            }
            _ => child_fd(endpoint, Some(plan), &mut shared)?.map_or_else(Stdio::null, Stdio::from),
        })
    };
    let (stdin, stdout, stderr) = (std_fd(0)?, std_fd(1)?, std_fd(2)?);
    let mut extra_fds = Vec::new();
    for (number, endpoint) in fds.iter() {
        if number >= 3
            && !session.is_coproc_end(endpoint)
            && let Some(fd) = child_fd(endpoint, Some(plan), &mut shared)?
        {
            extra_fds.push((number as i32, fd));
        }
    }
    if let Kind::Detached(state) = &stage.kind {
        let copy = state
            .try_clone()
            .map_err(|e| io_error(Code::Pipe, "dup", &e))?;
        extra_fds.push((STATE_FD, copy));
    }

    let captured = [1, 2].iter().any(|&fd| {
        matches!(
            session.fds.get(fd),
            Some(Endpoint::Rpc(_) | Endpoint::Buffer(_))
        )
    });
    let grouped = session.interactive()
        || captured
        || (background && (session.options.monitor || !session.owns_process));
    let group = match (grouped, launched.pgid) {
        (false, _) => ChildGroup::Shared,
        (true, None) => ChildGroup::Leader,
        (true, Some(pgid)) => ChildGroup::Join(pgid),
    };
    let spec = ExternalSpec {
        argv: &stage.argv,
        env: &stage.env,
        stdin,
        stdout,
        stderr,
        extra_fds,
        group,
        claim_terminal: !background && session.interactive() && launched.pgid.is_none(),
        ignore_interrupts: background && !grouped,
        koa_child: matches!(stage.kind, Kind::Detached(_)),
        exec_options,
    };
    let replaces = stage.then_exit && fds.iter().all(|(_, e)| outlives_exec(e));
    if replaces && session.owns_process && !background {
        return Err(replace_process(session, spec));
    }
    let child = spawn_external(session, spec)?;
    drop(shared);
    if matches!(stage.kind, Kind::External(_) | Kind::Detached(_)) {
        session.mark_opaque(stage.label().to_string());
    }

    let pid = Pid::from_raw(child.id() as i32);
    let pgid = *launched
        .pgid
        .get_or_insert(if grouped { pid } else { session.shell_pgid });
    launched.pids.push(pid);
    launched.last_pid = Some(pid);
    if grouped && !background {
        launched
            .tracked
            .get_or_insert_with(|| Tracked::begin(session, pgid));
    }
    Ok(())
}

pub struct Finished {
    pub status: Status,
    pub exits: Vec<(Pid, Status)>,
}

pub fn finish_foreground(
    session: &mut Session,
    sink: &Sink,
    pgid: Pid,
    pids: &[Pid],
    watch: Option<Pid>,
    summary: &str,
    existing_job: Option<usize>,
) -> Finished {
    let outcome = wait_foreground(pids, watch, pgid != session.shell_pgid);
    session.restore_terminal();
    let prior = existing_job
        .and_then(|id| session.jobs.live().iter().find(|j| j.id == id))
        .and_then(|job| job.last.status());
    if outcome.ended {
        return Finished {
            status: session.last_status,
            exits: Vec::new(),
        };
    }
    let last_status = outcome.watched.or(prior);
    let Some(stopped) = outcome.stopped else {
        if let Some(id) = existing_job {
            session.remove_job(id);
        }
        return Finished {
            status: last_status.unwrap_or(Status::OK),
            exits: outcome.exits,
        };
    };
    let last = Last::new(watch, last_status);
    let id = match existing_job {
        Some(id) => {
            if let Some(job) = session.jobs.live_mut().iter_mut().find(|j| j.id == id) {
                job.state = JobState::Stopped;
                job.pids = stopped.alive;
                job.last = last;
            }
            id
        }
        None => session.add_job(
            pgid,
            stopped.alive,
            last,
            summary.to_string(),
            JobState::Stopped,
        ),
    };
    sink.stderr_line(&format!("\n[{id}]+ Stopped                 {summary}"));
    Finished {
        status: Status::signaled(stopped.signal),
        exits: outcome.exits,
    }
}
