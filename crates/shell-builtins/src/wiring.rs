use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::process::Stdio;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::Scope;
use std::time::Duration;

use nix::unistd::Pid;
use shell_kernel::{
    ChildGroup, Endpoint, ExternalSpec, Fds, JobState, Last, Session, SpawnError, Stream,
    group_stopped, replace_process, resume_group, spawn_external, wait_foreground,
};
use shell_value::{Code, Status, StructuredDiagnostic, Value};

use crate::builtin::ReadBound;
use crate::detach::STATE_FD;
use crate::pipeline::{Ctx, Kind, Stage};
use crate::sink::{Sink, write_endpoint};

const STOP_POLL: Duration = Duration::from_millis(50);
const FITS_PIPE_BUFFER: usize = 32 * 1024;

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
    pub tracked: Option<Pid>,
}

fn io_error(code: Code, what: &str, e: &io::Error) -> SpawnError {
    SpawnError {
        status: Status::FAILURE,
        diag: StructuredDiagnostic::new(code, format!("{what}: {e}"), None, None),
    }
}

pub(crate) struct Plan<'scope, 'env> {
    pub sink: &'env Sink,
    pub ctx: &'env Ctx<'env>,
    pub scope: &'scope Scope<'scope, 'env>,
    pub background: bool,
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
    if bytes.len() <= FITS_PIPE_BUFFER {
        let _ = File::from(writer).write_all(&bytes);
        return Ok(Some(reader));
    }
    spawn(scope, move || {
        let mut writer = File::from(writer);
        // A child that exits early closes the pipe; EPIPE just ends the feed.
        let _ = writer.write_all(&bytes);
    })?;
    Ok(Some(reader))
}

/// Reads on a helper thread: a producer stopped by Ctrl-Z would leave an inline read blocked.
pub(crate) fn read_pipe_watching(
    plan: &Plan,
    fd: OwnedFd,
    producers: Pid,
    bound: Option<ReadBound>,
) -> io::Result<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().spawn_scoped(plan.scope, move || {
        let _ = tx.send(read_bounded(File::from(fd), bound));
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

fn drain<'scope, 'env>(
    scope: &'scope Scope<'scope, 'env>,
    endpoint: Endpoint,
    fd: OwnedFd,
) -> Result<(), SpawnError> {
    spawn(scope, move || {
        let mut reader = File::from(fd);
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let _ = write_endpoint(&endpoint, buf[..n].to_vec());
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    })
}

pub(crate) fn read_bounded(mut reader: impl Read, bound: Option<ReadBound>) -> io::Result<Vec<u8>> {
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
    plan: &Plan,
    shared: &mut Vec<(Endpoint, OwnedFd)>,
) -> Result<Option<OwnedFd>, SpawnError> {
    let dup_err = |e| io_error(Code::Pipe, "dup", &e);
    Ok(match endpoint {
        Endpoint::Closed | Endpoint::Null => None,
        Endpoint::Tty(Stream::In) if plan.background => None,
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
        Endpoint::Bytes(source) => feed(plan.scope, source.take_rest())?,
        Endpoint::Rpc(_) | Endpoint::Buffer(_) if plan.background => None,
        Endpoint::Rpc(_) | Endpoint::Buffer(_) => {
            if let Some((_, fd)) = shared.iter().find(|(e, _)| e.same(endpoint)) {
                return Ok(Some(fd.try_clone().map_err(dup_err)?));
            }
            let (reader, writer) = pipe()?;
            drain(plan.scope, endpoint.clone(), reader)?;
            shared.push((endpoint.clone(), writer.try_clone().map_err(dup_err)?));
            Some(writer)
        }
    })
}

pub(crate) fn launch_external(
    session: &mut Session,
    stage: &Stage,
    fds: &Fds,
    plan: &Plan,
    launched: &mut Launched,
) -> Result<(), SpawnError> {
    let mut shared = Vec::new();
    let mut std_fd = |number: u32| -> Result<Stdio, SpawnError> {
        let endpoint = fds.get(number).unwrap_or(&Endpoint::Closed);
        Ok(match endpoint {
            Endpoint::Tty(stream) if stream.fd() == number && !(number == 0 && plan.background) => {
                Stdio::inherit()
            }
            _ => child_fd(endpoint, plan, &mut shared)?.map_or_else(Stdio::null, Stdio::from),
        })
    };
    let (stdin, stdout, stderr) = (std_fd(0)?, std_fd(1)?, std_fd(2)?);
    let mut extra_fds = Vec::new();
    for (number, endpoint) in fds.iter().filter(|(n, _)| *n >= 3) {
        if let Some(fd) = child_fd(endpoint, plan, &mut shared)? {
            extra_fds.push((number as i32, fd));
        }
    }
    if let Kind::Detached(state) = &stage.kind {
        let copy = state
            .try_clone()
            .map_err(|e| io_error(Code::Pipe, "dup", &e))?;
        extra_fds.push((STATE_FD, copy));
    }

    // Groups serve the terminal, the kill switch and background jobs; a foreground `koa -c` stays in the shell's group.
    let captured = [1, 2].iter().any(|&fd| {
        matches!(
            session.fds.get(fd),
            Some(Endpoint::Rpc(_) | Endpoint::Buffer(_))
        )
    });
    let grouped = session.interactive() || captured || plan.background;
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
        claim_terminal: !plan.background && session.interactive() && launched.pgid.is_none(),
        koa_child: matches!(stage.kind, Kind::Detached(_)),
    };
    if stage.then_exit && session.owns_process && !plan.background {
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
    if grouped && !plan.background {
        session.kill.track(pgid);
        launched.tracked = Some(pgid);
    }
    Ok(())
}

pub(crate) struct Finished {
    pub status: Status,
    pub exits: Vec<(Pid, Status)>,
}

pub(crate) fn finish_foreground(
    session: &mut Session,
    sink: &Sink,
    pgid: Pid,
    pids: &[Pid],
    watch: Option<Pid>,
    summary: &str,
    existing_job: Option<usize>,
) -> Finished {
    let outcome = wait_foreground(pgid, pids, watch);
    session.restore_terminal();
    let prior = existing_job
        .and_then(|id| session.jobs.iter().find(|j| j.id == id))
        .and_then(|job| job.last.status());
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
            if let Some(job) = session.jobs.iter_mut().find(|j| j.id == id) {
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
