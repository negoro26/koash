#![expect(
    clippy::disallowed_methods,
    reason = "the fork storm test kills its own cgroup by path"
)]
use std::ffi::OsStr;
use std::path::PathBuf;

use serde_json::json;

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

    struct Cgroup(PathBuf);

    impl Cgroup {
        fn of(pid: u32) -> Option<Self> {
            let listing = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
            let path = listing.lines().find_map(|l| l.strip_prefix("0::"))?;
            let dir = PathBuf::from("/sys/fs/cgroup").join(path.trim_start_matches('/'));
            dir.join("pids.max").exists().then_some(Self(dir))
        }

        fn read(&self, file: &str) -> String {
            std::fs::read_to_string(self.0.join(file)).unwrap_or_default()
        }
    }

    impl Drop for Cgroup {
        fn drop(&mut self) {
            let _ = std::fs::write(self.0.join("cgroup.kill"), "1");
        }
    }

    #[test]
    fn a_fork_storm_hits_the_process_cap_and_leaves_the_monitor_and_other_sessions_alone() -> Test {
        let dir = Scratch::new("limits-forks")?;
        let (mut rpc, storm) = RpcClient::session_with_env(&dir, &[memory()])?;
        rpc.patient();
        let Some(cgroup) = Cgroup::of(newest_worker_of(rpc.pid())?) else {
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
