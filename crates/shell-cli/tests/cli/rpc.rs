#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::common::{
    HEAVY_REPLY_TIMEOUT, KillOnDrop, REPLY_TIMEOUT, RpcClient, newest_worker_of, spawn_server,
};

mod exec;
mod heavy;
mod policy;
mod redaction;
mod session;
mod socket;

fn processes_with_cmdline(needle: &str) -> Result<usize, std::io::Error> {
    let mut found = 0;
    for entry in std::fs::read_dir("/proc")? {
        let Ok(raw) = std::fs::read(entry?.path().join("cmdline")) else {
            continue;
        };
        found += String::from_utf8_lossy(&raw)
            .replace('\0', " ")
            .contains(needle) as usize;
    }
    Ok(found)
}

fn mentions(events: &[Value], needle: &str) -> bool {
    events.iter().any(|e| e.to_string().contains(needle))
}

fn serve(
    dir: &std::path::Path,
) -> Result<(KillOnDrop, std::path::PathBuf), Box<dyn std::error::Error>> {
    let sock = dir.join("koa.sock");
    Ok((spawn_server(dir, &sock)?, sock))
}

fn peer(sock: &std::path::Path) -> Result<RpcClient, Box<dyn std::error::Error>> {
    RpcClient::connect_to(sock, REPLY_TIMEOUT)
}

fn patient_peer(sock: &std::path::Path) -> Result<RpcClient, Box<dyn std::error::Error>> {
    RpcClient::connect_to(sock, HEAVY_REPLY_TIMEOUT)
}

fn exec_request(id: u64, sid: &str, command: &str) -> Value {
    json!({"id": id, "method": "exec", "params": {"session_id": sid, "command": command}})
}

fn new_session(rpc: &mut RpcClient) -> Result<String, Box<dyn std::error::Error>> {
    let created = rpc.request("session.create", json!({}))?;
    Ok(created
        .last()
        .and_then(|v| v["result"]["session_id"].as_str())
        .ok_or("session.create reply")?
        .to_string())
}

fn forked(
    rpc: &mut RpcClient,
    parent: &str,
    isolated: bool,
) -> Result<String, Box<dyn std::error::Error>> {
    let reply = rpc.request(
        "session.fork",
        json!({"session_id": parent, "isolated": isolated}),
    )?;
    Ok(reply
        .last()
        .and_then(|v| v["result"]["session_id"].as_str())
        .ok_or_else(|| format!("session.fork reply: {reply:?}"))?
        .to_string())
}

fn closed(rpc: &mut RpcClient, sid: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let reply = rpc.request("session.close", json!({"session_id": sid}))?;
    Ok(reply.last().ok_or("session.close reply")?.clone())
}

fn exec_with_policy(
    rpc: &mut RpcClient,
    sid: &str,
    command: &str,
    policy: Value,
) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    rpc.request(
        "exec",
        json!({"session_id": sid, "command": command, "policy": policy}),
    )
}

fn exec_with(
    rpc: &mut RpcClient,
    sid: &str,
    command: &str,
    extra: Value,
) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let mut params = json!({"session_id": sid, "command": command});
    if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
        params.extend(extra.clone());
    }
    rpc.request("exec", params)
}

fn blocked(events: &[Value]) -> bool {
    mentions(events, "policy_blocked")
}

fn pinned(
    rpc: &mut RpcClient,
    dir: &std::path::Path,
    sid: &str,
    policy: Value,
) -> Result<(), Box<dyn std::error::Error>> {
    let created = exec_with(
        rpc,
        sid,
        "true",
        json!({"auto_create": true, "initial_cwd": dir, "policy": policy}),
    )?;
    assert!(!blocked(&created), "{created:?}");
    Ok(())
}

const SECRET: &str = "sk-live-0123456789abcdef";

fn tainted_session(
    dir: &std::path::Path,
) -> Result<(RpcClient, String), Box<dyn std::error::Error>> {
    let (mut rpc, sid) = RpcClient::session(dir)?;
    let setup = format!("export API_TOKEN={SECRET}; curl --version >/dev/null 2>&1");
    rpc.exec(&sid, &setup, None)?;
    Ok((rpc, sid))
}

fn wait_for_worker_body(server: u32) -> Result<u32, Box<dyn std::error::Error>> {
    let deadline = Instant::now() + REPLY_TIMEOUT;
    loop {
        if let Ok(pid) = newest_worker_of(server) {
            return Ok(pid);
        }
        if Instant::now() >= deadline {
            return Err("worker body never appeared".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
