use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::process::Stdio;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::Scope;
use std::time::Duration;

use nix::unistd::Pid;
use shell_kernel::{
    ChildGroup, Endpoint, ExternalSpec, Fds, JobState, Session, SpawnError, Stream, group_stopped,
    replace_process, resume_group, spawn_external, wait_foreground,
};
use shell_value::{StructuredDiagnostic, Value};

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

pub(crate) struct LaunchError {
    pub status: i32,
    pub diag: StructuredDiagnostic,
}

impl From<SpawnError> for LaunchError {
    fn from(err: SpawnError) -> Self {
        Self {
            status: err.status,
            diag: err.diag,
        }
    }
}

fn io_error(code: &str, what: &str, e: &io::Error) -> LaunchError {
    LaunchError {
        status: 1,
        diag: StructuredDiagnostic::new(code, format!("{what}: {e}"), None, None),
    }
}

pub(crate) struct Plan<'scope, 'env> {
    pub sink: &'env Sink,
    pub ctx: &'env Ctx<'env>,
    pub scope: &'scope Scope<'scope, 'env>,
    pub background: bool,
}

pub(crate) fn pipe() -> Result<(OwnedFd, OwnedFd), LaunchError> {
    io::pipe()
        .map(|(r, w)| (OwnedFd::from(r), OwnedFd::from(w)))
        .map_err(|e| io_error("E_PIPE", "pipe", &e))
}

fn spawn_thread<'scope, 'env, F>(
    scope: &'scope Scope<'scope, 'env>,
    work: F,
) -> Result<(), LaunchError>
where
    F: FnOnce() + Send + 'scope,
{
    std::thread::Builder::new()
        .spawn_scoped(scope, work)
        .map(|_| ())
        .map_err(|e| io_error("E_THREAD", "thread", &e))
}

fn feed<'scope, 'env>(
    scope: &'scope Scope<'scope, 'env>,
    bytes: Vec<u8>,
) -> Result<Option<OwnedFd>, LaunchError> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let (reader, writer) = pipe()?;
    if bytes.len() <= FITS_PIPE_BUFFER {
        let _ = File::from(writer).write_all(&bytes);
        return Ok(Some(reader));
    }
    spawn_thread(scope, move || {
        let mut writer = File::from(writer);
        // A child that exits early closes the pipe; EPIPE just ends the feed.
        let _ = writer.write_all(&bytes);
    })?;
    Ok(Some(reader))
}

/// Reads on a helper thread: a producer stopped by Ctrl-Z would leave an inline read blocked.
pub(crate) fn read_all_watching(plan: &Plan, fd: OwnedFd, producers: Pid) -> io::Result<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().spawn_scoped(plan.scope, move || {
        let _ = tx.send(read_all(fd));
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
) -> Result<(), LaunchError> {
    spawn_thread(scope, move || {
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

pub(crate) fn read_all(fd: OwnedFd) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::from(fd).read_to_end(&mut bytes)?;
    Ok(bytes)
}

enum ChildFd {
    Inherit,
    Null,
    Owned(OwnedFd),
}

impl ChildFd {
    fn into_stdio(self) -> Stdio {
        match self {
            ChildFd::Inherit => Stdio::inherit(),
            ChildFd::Null => Stdio::null(),
            ChildFd::Owned(fd) => Stdio::from(fd),
        }
    }
}

fn child_fd(
    number: u32,
    endpoint: &Endpoint,
    plan: &Plan,
    shared: &mut Vec<(Endpoint, OwnedFd)>,
) -> Result<ChildFd, LaunchError> {
    let dup_err = |e| io_error("E_PIPE", "dup", &e);
    Ok(match endpoint {
        Endpoint::Closed | Endpoint::Null => ChildFd::Null,
        Endpoint::Tty(Stream::In) if plan.background => ChildFd::Null,
        Endpoint::Tty(stream) if stream.fd() == number => ChildFd::Inherit,
        Endpoint::Tty(Stream::In) => {
            ChildFd::Owned(io::stdin().as_fd().try_clone_to_owned().map_err(dup_err)?)
        }
        Endpoint::Tty(Stream::Out) => {
            ChildFd::Owned(io::stdout().as_fd().try_clone_to_owned().map_err(dup_err)?)
        }
        Endpoint::Tty(Stream::Err) => {
            ChildFd::Owned(io::stderr().as_fd().try_clone_to_owned().map_err(dup_err)?)
        }
        Endpoint::File(fd) => ChildFd::Owned(fd.try_clone().map_err(dup_err)?),
        Endpoint::Bytes(source) => match feed(plan.scope, source.take_rest())? {
            Some(reader) => ChildFd::Owned(reader),
            None => ChildFd::Null,
        },
        Endpoint::Rpc(_) | Endpoint::Buffer(_) if plan.background => ChildFd::Null,
        Endpoint::Rpc(_) | Endpoint::Buffer(_) => {
            if let Some((_, fd)) = shared.iter().find(|(e, _)| e.same(endpoint)) {
                return Ok(ChildFd::Owned(fd.try_clone().map_err(dup_err)?));
            }
            let (reader, writer) = pipe()?;
            drain(plan.scope, endpoint.clone(), reader)?;
            let copy = writer.try_clone().map_err(dup_err)?;
            shared.push((endpoint.clone(), copy));
            ChildFd::Owned(writer)
        }
    })
}

pub(crate) fn launch_external(
    session: &mut Session,
    stage: &Stage,
    fds: &Fds,
    plan: &Plan,
    launched: &mut Launched,
) -> Result<(), LaunchError> {
    let mut shared = Vec::new();
    let mut std_fds = Vec::with_capacity(3);
    for number in 0..3 {
        let endpoint = fds.get(number).unwrap_or(&Endpoint::Closed);
        std_fds.push(child_fd(number, endpoint, plan, &mut shared)?);
    }
    let mut extra_fds = Vec::new();
    for (number, endpoint) in fds.iter().filter(|(n, _)| *n >= 3) {
        match child_fd(number, endpoint, plan, &mut shared)? {
            ChildFd::Owned(fd) => extra_fds.push((number as i32, fd)),
            ChildFd::Inherit | ChildFd::Null => {}
        }
    }
    if let Kind::Detached(state) = &stage.kind {
        let copy = state
            .try_clone()
            .map_err(|e| io_error("E_PIPE", "dup", &e))?;
        extra_fds.push((STATE_FD, copy));
    }
    let [stdin, stdout, stderr]: [ChildFd; 3] = std_fds
        .try_into()
        .map_err(|_| io_error("E_PIPE", "descriptors", &io::Error::other("three expected")))?;

    // Groups serve the terminal, the kill switch and background jobs; a foreground `koa -c` stays in the shell's group.
    let captured = [1, 2].iter().any(|&fd| {
        matches!(
            session.fds.get(fd),
            Some(Endpoint::Rpc(_) | Endpoint::Buffer(_))
        )
    });
    let grouped = session.interactive || captured || plan.background;
    let group = match (grouped, launched.pgid) {
        (false, _) => ChildGroup::Shared,
        (true, None) => ChildGroup::Leader,
        (true, Some(pgid)) => ChildGroup::Join(pgid),
    };

    let spec = ExternalSpec {
        argv: &stage.argv,
        env: &stage.env,
        stdin: stdin.into_stdio(),
        stdout: stdout.into_stdio(),
        stderr: stderr.into_stdio(),
        extra_fds,
        group,
        claim_terminal: !plan.background && session.interactive && launched.pgid.is_none(),
    };
    if stage.then_exit && session.owns_process && !plan.background {
        return Err(replace_process(session, spec).into());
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
    pub status: i32,
    pub exits: Vec<(Pid, i32)>,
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
        .and_then(|job| job.last_status);
    let last_status = outcome.watched.or(prior);
    let Some(stopped) = outcome.stopped else {
        if let Some(id) = existing_job {
            session.remove_job(id);
        }
        return Finished {
            status: last_status.unwrap_or(0),
            exits: outcome.exits,
        };
    };
    let id = match existing_job {
        Some(id) => {
            if let Some(job) = session.jobs.iter_mut().find(|j| j.id == id) {
                job.state = JobState::Stopped;
                job.pids = stopped.alive;
                job.last_status = last_status;
            }
            id
        }
        None => session.add_job(
            pgid,
            stopped.alive,
            watch,
            last_status,
            summary.to_string(),
            JobState::Stopped,
        ),
    };
    sink.stderr_line(&format!("\n[{id}]+ Stopped                 {summary}"));
    Finished {
        status: 128 + stopped.signal,
        exits: outcome.exits,
    }
}
