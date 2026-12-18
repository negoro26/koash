#![expect(
    clippy::disallowed_methods,
    reason = "the fork storm test kills its own cgroup by path"
)]
use std::ffi::OsStr;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use crate::common::{RpcClient, Scratch, Test, completed, error_code, newest_worker_of, stream};

fn memory() -> (&'static str, &'static OsStr) {
    ("KOA_SESSION_MEMORY_MB", OsStr::new("1024"))
}

fn new_session(rpc: &mut RpcClient) -> Result<String, Box<dyn std::error::Error>> {
    let created = rpc.request("session.create", json!({}))?;
    Ok(created
        .last()
        .and_then(|v| v["result"]["session_id"].as_str())
        .ok_or("session.create reply")?
        .to_string())
}

fn answers(rpc: &mut RpcClient, sid: &str) -> Test {
    let reply = rpc.exec(sid, "echo alive", None)?;
    assert_eq!(stream(&reply, "stdout"), "alive\n", "{sid}: {reply:?}");
    Ok(())
}

#[test]
fn a_session_sees_no_cap_and_neither_do_its_children() -> Test {
    let dir = Scratch::new("limits-children")?;
    let (mut rpc, sid) = RpcClient::session_with_env(&dir, &[memory()])?;
    let own = rpc.exec(&sid, "ulimit -v; ulimit -d", None)?;
    assert_eq!(stream(&own, "stdout"), "unlimited\nunlimited\n", "{own:?}");
    let child = rpc.exec(
        &sid,
        "/usr/bin/cat /proc/self/limits | /usr/bin/grep -E 'Max (address space|data size)'",
        None,
    )?;
    let text = stream(&child, "stdout");
    assert_eq!(text.matches("unlimited").count(), 4, "{text}");
    Ok(())
}

#[test]
fn a_memory_limit_below_what_a_worker_needs_is_refused_at_startup() -> Test {
    let dir = Scratch::new("limits-refused")?;
    let mut server = crate::common::hermetic(crate::common::KOA, &dir)
        .arg("--rpc")
        .env("KOA_SESSION_MEMORY_MB", "16")
        .stdin(std::process::Stdio::null())
        .output()?;
    assert!(!server.status.success());
    let stderr = String::from_utf8_lossy(&std::mem::take(&mut server.stderr)).into_owned();
    assert!(stderr.contains("KOA_SESSION_MEMORY_MB=16"), "{stderr}");
    Ok(())
}

fn limits_line(pid: u32, name: &str) -> Result<String, Box<dyn std::error::Error>> {
    let limits = std::fs::read_to_string(format!("/proc/{pid}/limits"))?;
    limits
        .lines()
        .find(|line| line.starts_with(name))
        .map(|line| {
            line[name.len()..]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string()
        })
        .ok_or_else(|| format!("no {name} line").into())
}

fn created(rpc: &mut RpcClient) -> Result<Value, Box<dyn std::error::Error>> {
    let reply = rpc.request("session.create", json!({}))?;
    Ok(reply.last().ok_or("no reply")?["result"].clone())
}

#[test]
fn every_new_session_says_what_limits_it_got() -> Test {
    let dir = Scratch::new("limits-result")?;
    let mut rpc = RpcClient::start_with_env(&dir, &[memory()])?;
    let made = created(&mut rpc)?;
    let limits = &made["limits"];
    assert_eq!(limits["memory_mb"], 1024, "{made}");
    assert!(limits["cgroup"].is_boolean(), "{made}");
    let sid = made["session_id"].as_str().ok_or("session_id")?.to_string();
    let forked = rpc.request("session.fork", json!({"session_id": sid}))?;
    assert_eq!(forked.last().ok_or("fork")?["result"]["limits"], *limits);
    let snapshot = rpc.request("session.snapshot", json!({"session_id": sid}))?;
    let snapshot = snapshot.last().ok_or("snapshot")?["result"]["snapshot"]
        .as_str()
        .ok_or("snapshot text")?
        .to_string();
    let restored = rpc.request("session.restore", json!({"snapshot": snapshot}))?;
    assert_eq!(
        restored.last().ok_or("restore")?["result"]["limits"],
        *limits
    );
    Ok(())
}

#[test]
fn the_rlimit_cap_is_the_fallback_and_a_cgroup_is_the_limit_where_there_is_one() -> Test {
    for (cgroups, expect_cap) in [("off", true), ("on", false)] {
        let dir = Scratch::new("limits-mechanism")?;
        let env = [memory(), ("KOA_SESSION_CGROUPS", OsStr::new(cgroups))];
        let mut rpc = RpcClient::start_with_env(&dir, &env)?;
        let made = created(&mut rpc)?;
        let has_cgroup = made["limits"]["cgroup"] == true;
        let worker = newest_worker_of(rpc.pid())?;
        let data = limits_line(worker, "Max data size")?;
        let capped = data == "1073741824";
        if cgroups == "off" {
            assert!(!has_cgroup, "{made}");
        }
        assert_eq!(
            capped,
            expect_cap && !has_cgroup,
            "{cgroups}: data {data}, {made}"
        );
        assert_eq!(limits_line(worker, "Max core file size")?, "0", "{cgroups}");
    }
    Ok(())
}

#[test]
fn a_killed_worker_takes_its_background_jobs_with_it() -> Test {
    for cgroups in ["on", "off"] {
        let dir = Scratch::new("limits-orphans")?;
        let env = [memory(), ("KOA_SESSION_CGROUPS", OsStr::new(cgroups))];
        let mut rpc = RpcClient::start_with_env(&dir, &env)?;
        let made = created(&mut rpc)?;
        let sid = made["session_id"].as_str().ok_or("session_id")?.to_string();
        if cgroups == "on" && made["limits"]["cgroup"] != true {
            eprintln!("skipped: this server has no per-session cgroups");
            continue;
        }
        let mut jobs = Vec::new();
        for script in [
            "/usr/bin/sleep 300 & echo $!",
            "(/usr/bin/sleep 301 & echo $!)",
            "/usr/bin/sleep 302 | /usr/bin/cat & echo $!",
        ] {
            let started = rpc.exec(&sid, script, None)?;
            jobs.push(stream(&started, "stdout").trim().parse::<u32>()?);
        }
        let lost = rpc.exec(&sid, "kill -9 $$", None)?;
        assert_eq!(error_code(&lost), Some("E_SESSION_LOST"), "{lost:?}");
        let end = std::time::Instant::now() + Duration::from_secs(5);
        for job in jobs {
            while std::path::Path::new(&format!("/proc/{job}")).exists() {
                assert!(
                    std::time::Instant::now() < end,
                    "cgroups {cgroups}: the job {job} outlived its worker"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    Ok(())
}

#[test]
fn a_session_group_is_ours_lightly_weighted_and_gone_with_its_worker() -> Test {
    let dir = Scratch::new("limits-group")?;
    let mut rpc = RpcClient::start_with_env(&dir, &[memory()])?;
    let made = created(&mut rpc)?;
    let sid = made["session_id"].as_str().ok_or("session_id")?.to_string();
    let Some(group) = SessionGroup::of(newest_worker_of(rpc.pid())?, rpc.pid()) else {
        eprintln!("skipped: no per-session cgroup was created for this worker");
        return Ok(());
    };
    assert_eq!(
        group.leaf(),
        sid,
        "the group is not named after its session"
    );
    assert_eq!(group.read("memory.max").trim(), "1073741824");
    assert_eq!(group.read("memory.swap.max").trim(), "0");
    assert_eq!(group.read("memory.oom.group").trim(), "1");
    assert_eq!(group.read("pids.max").trim(), "1024");
    let weight = group.read("cpu.weight");
    assert!(
        weight.is_empty() || weight.trim() == "10",
        "cpu.weight {weight}"
    );
    let _ = rpc.exec(&sid, "kill -9 $$", None)?;
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while group.path().exists() {
        assert!(
            std::time::Instant::now() < end,
            "the group outlived its worker"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

struct SessionGroup(PathBuf);

fn cgroup_dir(pid: u32) -> Option<PathBuf> {
    let listing = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let path = listing.lines().find_map(|l| l.strip_prefix("0::"))?;
    Some(PathBuf::from("/sys/fs/cgroup").join(path.trim_start_matches('/')))
}

impl SessionGroup {
    fn leaf(&self) -> String {
        self.0
            .file_name()
            .map(|leaf| leaf.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn of(worker: u32, server: u32) -> Option<Self> {
        let own = cgroup_dir(worker)?;
        let leaf = own.file_name()?.to_str()?;
        let koash_group = leaf.starts_with("sess-")
            && own != cgroup_dir(server)?
            && own.join("pids.max").exists();
        koash_group.then_some(Self(own))
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.0.join(file)).unwrap_or_default()
    }
}

impl Drop for SessionGroup {
    fn drop(&mut self) {
        let _ = std::fs::write(self.0.join("cgroup.kill"), "1");
    }
}

mod heavy {
    use super::*;

    fn bomb(command: &str) -> Test {
        let dir = Scratch::new("limits-bomb")?;
        let (mut rpc, bomb) = RpcClient::session_with_env(&dir, &[memory()])?;
        rpc.patient();
        let witness = new_session(&mut rpc)?;
        let events = rpc.exec(&bomb, command, None)?;
        let refused = completed(&events).is_ok_and(|done| done["exit_code"] != 0);
        assert!(
            error_code(&events) == Some("E_SESSION_LOST") || refused,
            "the bomb ended without an error: {events:?}"
        );
        answers(&mut rpc, &witness)?;
        let fresh = new_session(&mut rpc)?;
        answers(&mut rpc, &fresh)
    }

    #[test]
    fn a_doubling_variable_ends_only_its_own_session() -> Test {
        bomb("x=a; for i in $(seq 40); do x=$x$x; done")
    }

    #[test]
    fn an_endless_command_substitution_ends_only_its_own_session() -> Test {
        bomb("x=$(cat /dev/zero)")
    }

    #[test]
    fn mapfile_over_an_endless_stream_ends_only_its_own_session() -> Test {
        bomb("mapfile -t a < <(yes)")
    }

    #[test]
    fn head_of_an_endless_line_ends_only_its_own_session() -> Test {
        bomb("head /dev/zero")
    }

    #[test]
    fn a_fork_storm_hits_the_process_cap_and_leaves_the_monitor_and_other_sessions_alone() -> Test {
        let dir = Scratch::new("limits-forks")?;
        let (mut rpc, storm) = RpcClient::session_with_env(&dir, &[memory()])?;
        rpc.patient();
        let Some(cgroup) = SessionGroup::of(newest_worker_of(rpc.pid())?, rpc.pid()) else {
            eprintln!("skipped: no per-session cgroup was created for this worker");
            return Ok(());
        };
        let witness = new_session(&mut rpc)?;
        let events = rpc.exec(
            &storm,
            "for i in $(seq 3000); do /usr/bin/sleep 5 & done; wait",
            None,
        )?;
        assert!(completed(&events).is_ok(), "{:.400?}", events.last());
        let events = cgroup.read("pids.events");
        assert!(
            events
                .lines()
                .any(|l| l.strip_prefix("max ").is_some_and(|n| n.trim() != "0")),
            "the cap never engaged: {events}"
        );
        answers(&mut rpc, &witness)?;
        let fresh = new_session(&mut rpc)?;
        answers(&mut rpc, &fresh)
    }
}
