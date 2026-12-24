use std::ffi::OsStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::json;

use crate::common::{
    REPLY_TIMEOUT, RpcClient, Scratch, Test, children_of, kill, newest_supervisor_of, signal,
    spawn_server_with_env,
};

fn no_cgroups() -> (&'static str, &'static OsStr) {
    ("KOA_SESSION_CGROUPS", OsStr::new("off"))
}

fn shapes(base: u64) -> [String; 4] {
    [
        format!("/usr/bin/sleep {base} &"),
        format!("(/usr/bin/sleep {} </dev/null >/dev/null 2>&1 &)", base + 1),
        format!(
            "/usr/bin/setsid /usr/bin/sleep {} </dev/null >/dev/null 2>&1 &",
            base + 2
        ),
        format!(
            "( ( /usr/bin/sleep {} </dev/null >/dev/null 2>&1 & ) & )",
            base + 3
        ),
    ]
}

fn unique_base() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let slot = NEXT.fetch_add(4, Ordering::Relaxed);
    62_000 + u64::from(std::process::id() % 300) * 100 + slot
}

fn sleepers(base: u64, offsets: &[usize]) -> Vec<usize> {
    let wanted: Vec<String> = offsets
        .iter()
        .map(|&offset| format!("sleep\0{}\0", base + offset as u64))
        .collect();
    let mut counts = vec![0; wanted.len()];
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return counts;
    };
    for entry in entries.flatten() {
        let Ok(line) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let line = String::from_utf8_lossy(&line);
        for (count, sleep) in counts.iter_mut().zip(&wanted) {
            *count += usize::from(line.contains(sleep));
        }
    }
    counts
}

fn wait_until(what: &str, patience: Duration, mut done: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + patience;
    while !done() {
        assert!(std::time::Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn start(rpc: &mut RpcClient, sid: &str, base: u64, offsets: &[usize]) -> Test {
    let all = shapes(base);
    for &offset in offsets {
        rpc.exec(sid, &all[offset], None)?;
    }
    wait_until("every shape is running", Duration::from_secs(10), || {
        sleepers(base, offsets).iter().all(|&count| count == 1)
    });
    Ok(())
}

fn all_gone(base: u64, offsets: &[usize]) -> bool {
    sleepers(base, offsets).iter().all(|&count| count == 0)
}

fn ended_by_close(rpc: &mut RpcClient, sid: &str) -> Test {
    let reply = rpc.request("session.close", json!({"session_id": sid}))?;
    let reply = reply.last().ok_or("session.close reply")?;
    assert_eq!(reply["result"]["closed"], json!([sid]), "{reply}");
    Ok(())
}

fn worker_body_of(server: u32) -> Result<u32, Box<dyn std::error::Error>> {
    let supervisor = newest_supervisor_of(server)?;
    for pid in children_of(supervisor)? {
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline"))?;
        if String::from_utf8_lossy(&cmdline).contains("worker-body") {
            return Ok(pid);
        }
    }
    Err("the supervisor has no worker body".into())
}

#[test]
fn session_close_kills_every_shape_it_started() -> Test {
    let dir = Scratch::new("session-end-close")?;
    let (mut rpc, sid) = RpcClient::session_with_env(&dir, &[no_cgroups()])?;
    let base = unique_base();
    start(&mut rpc, &sid, base, &[0, 1, 2, 3])?;
    ended_by_close(&mut rpc, &sid)?;
    wait_until(
        "every shape outlived its session",
        Duration::from_secs(10),
        || all_gone(base, &[0, 1, 2, 3]),
    );
    Ok(())
}

#[test]
fn idle_expiry_kills_every_shape_it_started() -> Test {
    let dir = Scratch::new("session-end-idle")?;
    let env = [no_cgroups(), ("KOA_SESSION_IDLE_SECS", OsStr::new("1"))];
    let (mut rpc, sid) = RpcClient::session_with_env(&dir, &env)?;
    let base = unique_base();
    start(&mut rpc, &sid, base, &[0, 1, 2, 3])?;
    rpc.exec(&sid, "true", None)?;
    wait_until(
        "every shape outlived the idle session",
        Duration::from_secs(15),
        || all_gone(base, &[0, 1, 2, 3]),
    );
    Ok(())
}

#[test]
fn killing_the_worker_kills_every_shape_it_started() -> Test {
    let dir = Scratch::new("session-end-worker")?;
    let (mut rpc, sid) = RpcClient::session_with_env(&dir, &[no_cgroups()])?;
    let base = unique_base();
    start(&mut rpc, &sid, base, &[0, 1, 2, 3])?;
    kill(worker_body_of(rpc.pid())?);
    wait_until(
        "every shape outlived its worker",
        Duration::from_secs(10),
        || all_gone(base, &[0, 1, 2, 3]),
    );
    Ok(())
}

#[test]
fn terminating_the_server_kills_every_shape_of_every_session() -> Test {
    for sig in ["TERM", "INT"] {
        let dir = Scratch::new("session-end-term")?;
        let (mut rpc, sid) = RpcClient::session_with_env(&dir, &[no_cgroups()])?;
        let base = unique_base();
        start(&mut rpc, &sid, base, &[0, 1, 2, 3])?;
        signal(rpc.pid(), sig);
        let status = rpc.exit_status(Duration::from_secs(10))?;
        assert_eq!(status, 0, "the monitor exited {status} on SIG{sig}");
        wait_until(
            "every shape outlived the server",
            Duration::from_secs(10),
            || all_gone(base, &[0, 1, 2, 3]),
        );
    }
    Ok(())
}

#[test]
fn terminating_a_socket_server_kills_every_shape_and_its_workers() -> Test {
    let dir = Scratch::new("session-end-socket")?;
    let sock = dir.join("koa.sock");
    let server = spawn_server_with_env(&dir, &sock, &[no_cgroups()])?;
    let mut rpc = RpcClient::connect_to(&sock, REPLY_TIMEOUT)?;
    let sid = rpc.create_session()?;
    let base = unique_base();
    start(&mut rpc, &sid, base, &[0, 1, 2, 3])?;
    let pid = server.0.id();
    let workers = [newest_supervisor_of(pid)?, worker_body_of(pid)?];
    signal(pid, "TERM");
    wait_until(
        "a worker or a shape outlived the server",
        Duration::from_secs(10),
        || {
            all_gone(base, &[0, 1, 2, 3])
                && workers
                    .iter()
                    .all(|worker| !std::path::Path::new(&format!("/proc/{worker}")).exists())
        },
    );
    Ok(())
}

#[test]
fn a_stopped_supervisor_does_not_hold_its_slot_forever() -> Test {
    let dir = Scratch::new("session-end-stopped")?;
    let env = [no_cgroups(), ("KOA_MAX_SESSIONS", OsStr::new("1"))];
    let (mut rpc, sid) = RpcClient::session_with_env(&dir, &env)?;
    let base = unique_base();
    start(&mut rpc, &sid, base, &[0])?;
    let supervisor = newest_supervisor_of(rpc.pid())?;
    signal(supervisor, "STOP");
    let closed = rpc.request("session.close", json!({"session_id": sid}))?;
    assert_eq!(
        closed.last().map(|reply| &reply["result"]["closed"]),
        Some(&json!([sid])),
        "{closed:?}"
    );
    let made = rpc.request("session.create", json!({}))?;
    assert!(
        made.last()
            .is_some_and(|reply| reply["result"]["session_id"].is_string()),
        "the closed session still holds its slot: {made:?}"
    );
    wait_until(
        "the session's processes outlived it",
        Duration::from_secs(10),
        || all_gone(base, &[0]),
    );
    wait_until(
        "the stopped supervisor never left",
        Duration::from_secs(15),
        || !std::path::Path::new(&format!("/proc/{supervisor}")).exists(),
    );
    Ok(())
}

#[test]
fn stdin_eof_kills_every_shape_before_the_monitor_leaves() -> Test {
    let dir = Scratch::new("session-end-eof")?;
    let (mut rpc, sid) = RpcClient::session_with_env(&dir, &[no_cgroups()])?;
    let base = unique_base();
    start(&mut rpc, &sid, base, &[0, 1, 2, 3])?;
    rpc.close_stdin();
    wait_until(
        "every shape outlived the closed stdin",
        Duration::from_secs(10),
        || all_gone(base, &[0, 1, 2, 3]),
    );
    Ok(())
}

#[test]
fn closing_an_idle_session_returns_quickly() -> Test {
    let dir = Scratch::new("session-close-latency")?;
    let mut rpc = RpcClient::start_with_env(&dir, &[no_cgroups()])?;
    let mut latencies = Vec::new();
    for _ in 0..10 {
        let created = rpc.request("session.create", json!({}))?;
        let sid = created
            .last()
            .and_then(|reply| reply["result"]["session_id"].as_str())
            .ok_or("session.create reply")?
            .to_string();
        let started = std::time::Instant::now();
        let closed = rpc.request("session.close", json!({"session_id": sid}))?;
        latencies.push(started.elapsed());
        assert_eq!(
            closed.last().map(|reply| &reply["result"]["closed"]),
            Some(&json!([sid])),
            "{closed:?}"
        );
    }
    latencies.sort();
    let median = latencies[latencies.len() / 2];
    assert!(
        median < Duration::from_millis(20),
        "the median session.close took {median:?}; the monitor waits on a supervisor poll instead of the supervisor's exit"
    );
    Ok(())
}

#[test]
fn a_close_loop_does_not_stack_escalation_threads() -> Test {
    let dir = Scratch::new("session-close-threads")?;
    let mut rpc = RpcClient::start_with_env(&dir, &[no_cgroups()])?;
    let pid = rpc.pid();
    let threads = || {
        std::fs::read_dir(format!("/proc/{pid}/task"))
            .map(|entries| entries.count())
            .unwrap_or(0)
    };
    let baseline = threads();
    for _ in 0..300 {
        let created = rpc.request("session.create", json!({}))?;
        let sid = created
            .last()
            .and_then(|reply| reply["result"]["session_id"].as_str())
            .ok_or("session.create reply")?
            .to_string();
        rpc.request("session.close", json!({"session_id": sid}))?;
    }
    let stacked = threads().saturating_sub(baseline);
    assert!(
        stacked < 50,
        "{stacked} threads stacked up over 300 create/close cycles; the escalation thread sleeps the whole grace after its session ended instead of waking on the supervisor's exit"
    );
    Ok(())
}
