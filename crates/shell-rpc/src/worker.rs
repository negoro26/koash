use std::fs::File;
use std::net::Shutdown;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use shell_core::exec::Registry;
use shell_core::value::{Code, StructuredDiagnostic};

use crate::limits;
use crate::link::{self, Order};
use crate::protocol::{RpcResponse, diag, io_err, salvage_id};
use crate::server::{FRONT_STACK, RpcServer};

const SPILL_INTERVAL: Duration = if cfg!(test) {
    Duration::from_millis(50)
} else {
    Duration::from_secs(30)
};
const SPILL_MAX_AGE: Duration = Duration::from_secs(3600);

type Replies = Arc<Mutex<UnixStream>>;

fn take_control() -> Result<UnixStream, StructuredDiagnostic> {
    let control = std::io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map_err(io_err(Code::Stdin))?;
    let null = File::open("/dev/null").map_err(io_err(Code::Stdin))?;
    nix::unistd::dup2(null.as_raw_fd(), 0)
        .map_err(|e| StructuredDiagnostic::from_io(Code::Stdin, &std::io::Error::from(e), None))?;
    Ok(UnixStream::from(control))
}

fn answer(
    replies: &Replies,
    id: Option<&serde_json::Value>,
    result: Result<serde_json::Value, StructuredDiagnostic>,
) {
    let response = match result {
        Ok(result) => RpcResponse::Ok { id, result },
        Err(error) => RpcResponse::failed(id, error),
    };
    let mut line = serde_json::to_vec(&response).unwrap_or_default();
    line.push(b'\n');
    let socket = replies.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = link::reply(&socket, &line);
}

fn serve_channel(server: &RpcServer, stream: UnixStream) {
    let Ok(source) = stream.try_clone() else {
        return;
    };
    let server = server.clone();
    let spawned = thread::Builder::new()
        .stack_size(FRONT_STACK)
        .spawn(move || {
            let _ = server.serve_stream(source, stream);
        });
    if let Err(e) = spawned {
        eprintln!("koa: cannot start a connection thread, dropping the connection: {e}");
    }
}

fn janitor() -> Result<(), StructuredDiagnostic> {
    if let Ok(cwd) = std::env::current_dir() {
        let _ = shell_core::sweep_orphans(&cwd);
    }
    let _ = shell_core::state::spill::sweep_stale(SPILL_MAX_AGE);
    thread::Builder::new()
        .spawn(|| {
            loop {
                thread::sleep(SPILL_INTERVAL);
                let _ = shell_core::state::spill::sweep_stale(SPILL_MAX_AGE);
            }
        })
        .map(drop)
        .map_err(io_err(Code::RpcThread))
}

fn reap_when_done(
    server: RpcServer,
    control: UnixStream,
    idle_secs: u64,
) -> Result<(), StructuredDiagnostic> {
    let interval = Duration::from_secs(30).min(Duration::from_secs(idle_secs) / 4);
    thread::Builder::new()
        .spawn(move || {
            loop {
                thread::sleep(interval);
                if server.reap() {
                    let _ = control.shutdown(Shutdown::Both);
                    return;
                }
            }
        })
        .map(drop)
        .map_err(io_err(Code::RpcThread))
}

fn request_id(line: &str) -> Option<serde_json::Value> {
    salvage_id(line)
}

fn report_birth(
    server: &RpcServer,
    control: &UnixStream,
    replies: &Replies,
    reaping: &mut bool,
    idle_secs: u64,
    id: Option<&serde_json::Value>,
    born: Result<serde_json::Value, StructuredDiagnostic>,
) -> Result<(), StructuredDiagnostic> {
    let born = match born {
        Ok(born) if !std::mem::replace(reaping, true) => {
            let control = control.try_clone().map_err(io_err(Code::Stdin))?;
            reap_when_done(server.clone(), control, idle_secs)
                .map(|()| born)
                .inspect_err(|error| eprintln!("koa: the session reaper did not start: {error}"))
        }
        other => other,
    };
    answer(replies, id, born);
    Ok(())
}

fn kill_own_children() {
    let me = nix::unistd::Pid::this();
    let own_group = nix::unistd::getpgrp();
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return;
    };
    for entry in procs.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i32>().ok())
        else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let mut fields = stat
            .rsplit(')')
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .skip(1);
        let parent = fields.next().and_then(|f| f.parse::<i32>().ok());
        let group = fields.next().and_then(|f| f.parse::<i32>().ok());
        if parent != Some(me.as_raw()) {
            continue;
        }
        let victim = match group.map(nix::unistd::Pid::from_raw) {
            Some(group) if group != own_group => -group.as_raw(),
            _ => pid,
        };
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(victim),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
}

pub fn run(
    self_cap: Option<u64>,
    registry: &'static dyn Registry,
) -> Result<(), StructuredDiagnostic> {
    nix::sys::prctl::set_dumpable(false).map_err(|e| {
        StructuredDiagnostic::new(
            Code::Param,
            format!("cannot disable core dumps: {e}"),
            None,
            None,
        )
    })?;
    if let Some(memory_mb) = self_cap {
        limits::cap_worker(memory_mb)?;
    }
    let control = take_control()?;
    let replies: Replies = Arc::new(Mutex::new(
        control.try_clone().map_err(io_err(Code::Stdin))?,
    ));
    let server = RpcServer::new(registry);
    let served = serve_orders(&server, &control, &replies);
    server.shutdown(kill_own_children);
    served
}

fn serve_orders(
    server: &RpcServer,
    control: &UnixStream,
    replies: &Replies,
) -> Result<(), StructuredDiagnostic> {
    let mut reaping = false;
    while let Some((order, descriptor)) = link::receive(control).map_err(io_err(Code::RpcRead))? {
        match order {
            Order::Channel => {
                if let Some(descriptor) = descriptor {
                    serve_channel(server, UnixStream::from(descriptor));
                }
            }
            Order::Janitor => {
                let started = janitor().map(|()| serde_json::json!({}));
                if let Err(error) = &started {
                    eprintln!("koa: the janitor did not start: {error}");
                }
                answer(replies, None, started);
            }
            Order::Birth {
                sid,
                line,
                idle_secs,
            } => {
                let id = request_id(&line);
                let born = server.birth(&sid, &line, idle_secs);
                report_birth(
                    server,
                    control,
                    replies,
                    &mut reaping,
                    idle_secs,
                    id.as_ref(),
                    born,
                )?;
            }
            Order::Adopt {
                sid,
                line,
                idle_secs,
            } => {
                let id = request_id(&line);
                let born = match descriptor {
                    Some(pipe) => server.adopt(&sid, UnixStream::from(pipe), idle_secs),
                    None => Err(diag(Code::Restore, "the copy's source never arrived")),
                };
                report_birth(
                    server,
                    control,
                    replies,
                    &mut reaping,
                    idle_secs,
                    id.as_ref(),
                    born,
                )?;
            }
            Order::Handoff { token } => {
                if let Some(pipe) = descriptor {
                    server.hand_off(token, UnixStream::from(pipe));
                }
            }
            Order::Revoke { token } => server.revoke(&token),
            Order::Orphaned => server.orphan(),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_methods,
        reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
    )]
    use std::time::{Instant, SystemTime};

    use super::*;

    #[test]
    fn the_janitor_sweeps_spills_that_went_stale_after_startup() {
        janitor().unwrap();
        let path = shell_core::state::spill::write(b"old", "log").unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(2 * 3600))
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while path.exists() && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!path.exists(), "{} survived the janitor", path.display());
        let _ = std::fs::remove_file(&path);
    }
}
