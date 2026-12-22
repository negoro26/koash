use std::fs::File;
use std::net::Shutdown;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use shell_core::exec::Registry;
use shell_core::value::{Code, StructuredDiagnostic};
use shell_core::{SandboxPolicy, WriteAccess, confine_process, probe_landlock_abi};

use crate::limits;
use crate::link::{self, Order};
use crate::mebibytes::Mebibytes;
use crate::protocol::{answer_line, diag, io_err, salvage_id};
use crate::server::{FRONT_STACK, RpcServer};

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
    let line = answer_line(id, result);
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

fn confine_helper() -> Result<(), StructuredDiagnostic> {
    let abi = probe_landlock_abi();
    let full = SandboxPolicy {
        dry_run: true,
        allow_network: false,
        write_access: WriteAccess::ReadOnly,
    };
    let dry_only = SandboxPolicy {
        dry_run: true,
        allow_network: true,
        write_access: WriteAccess::ReadOnly,
    };
    let policy = if full.enforceable_at(abi).is_ok() {
        full
    } else if dry_only.enforceable_at(abi).is_ok() {
        dry_only
    } else {
        return Ok(());
    };
    let ruleset = policy.ruleset_with_leaves(abi, None, &[])?;
    confine_process(ruleset.as_ref()).map(drop)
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
    self_cap: Option<Mebibytes>,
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
    if let Some(memory) = self_cap {
        limits::cap_worker(memory)?;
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
            Order::ConfineHelper => {
                let confined = confine_helper().map(|()| serde_json::json!({}));
                let failed = confined.is_err();
                if let Err(error) = &confined {
                    eprintln!("koa: the helper worker could not confine itself: {error}");
                }
                answer(replies, None, confined);
                if failed {
                    return Ok(());
                }
            }
            Order::Birth {
                sid,
                line,
                idle_secs,
                floor,
            } => {
                let id = request_id(&line);
                let born = server.birth(&sid, &line, idle_secs, floor.as_ref());
                let failed = born.is_err();
                report_birth(
                    server,
                    control,
                    replies,
                    &mut reaping,
                    idle_secs,
                    id.as_ref(),
                    born,
                )?;
                if failed {
                    return Ok(());
                }
            }
            Order::Adopt {
                sid,
                line,
                idle_secs,
                ceiling,
            } => {
                let id = request_id(&line);
                let born = match descriptor {
                    Some(pipe) => {
                        server.adopt(&sid, UnixStream::from(pipe), idle_secs, ceiling.as_ref())
                    }
                    None => Err(diag(Code::Restore, "the copy's source never arrived")),
                };
                let failed = born.is_err();
                report_birth(
                    server,
                    control,
                    replies,
                    &mut reaping,
                    idle_secs,
                    id.as_ref(),
                    born,
                )?;
                if failed {
                    return Ok(());
                }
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
