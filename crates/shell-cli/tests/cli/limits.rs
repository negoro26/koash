#![expect(
    clippy::disallowed_methods,
    reason = "the fork storm test kills its own cgroup by path; the orphan tests stop their own sleepers"
)]
use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use crate::common::{
    RpcClient, Scratch, Test, children_of, completed, error_code, kill, newest_supervisor_of,
    stream,
};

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
fn a_session_carries_its_memory_cap_and_cannot_lift_it() -> Test {
    for mode in ["off", "inherit"] {
        let dir = Scratch::new("limits-carried")?;
        let mut rpc = RpcClient::start_with_env(&dir, &cgroup_mode(mode))?;
        let made = created(&mut rpc)?;
        let sid = made["session_id"].as_str().ok_or("session_id")?.to_string();
        let has_cgroup = made["limits"]["cgroup"] == true;
        let shown = if has_cgroup { "unlimited" } else { "1048576" };
        let own = rpc.exec(&sid, "ulimit -d", None)?;
        assert_eq!(
            stream(&own, "stdout"),
            format!("{shown}\n"),
            "{mode}: {own:?}"
        );
        let child = rpc.exec(
            &sid,
            "/usr/bin/cat /proc/self/limits | /usr/bin/grep 'Max data size'",
            None,
        )?;
        let text = stream(&child, "stdout");
        let expected = if has_cgroup {
            "unlimited"
        } else {
            "1073741824"
        };
        assert_eq!(
            text.matches(expected).count(),
            2,
            "{mode}: the child does not carry the cap: {text}"
        );
        if !has_cgroup {
            let raised = rpc.exec(&sid, "ulimit -d unlimited", None)?;
            assert!(
                stream(&raised, "stderr").contains("cannot modify limit"),
                "{mode}: the session raised its own cap: {raised:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn the_fallback_memory_cap_reaches_the_processes_of_a_session() -> Test {
    let dir = Scratch::new("limits-data-bomb")?;
    let env = [memory(), ("KOA_SESSION_CGROUPS", OsStr::new("off"))];
    let (mut rpc, sid) = RpcClient::session_with_env(&dir, &env)?;
    rpc.patient();
    let bomb = rpc.exec(
        &sid,
        "/usr/bin/python3 -c 'b = bytearray(3*1024**3); print(len(b))'",
        None,
    )?;
    assert!(
        completed(&bomb).is_ok_and(|done| done["exit_code"] != 0),
        "a 3 GiB allocation succeeded in a 1 GiB session: {bomb:?}"
    );
    answers(&mut rpc, &sid)?;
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
    assert_eq!(limits["idle_secs"], 900, "{made}");
    assert!(limits["cgroup"].is_boolean(), "{made}");
    let sid = made["session_id"].as_str().ok_or("session_id")?.to_string();
    let forked = rpc.request("session.fork", json!({"session_id": sid}))?;
    let fork_limits = &forked.last().ok_or("fork")?["result"]["limits"];
    assert_eq!(fork_limits["memory_mb"], 1024, "{forked:?}");
    assert_eq!(fork_limits["idle_secs"], 300, "{forked:?}");
    assert_eq!(fork_limits["cgroup"], limits["cgroup"], "{forked:?}");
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

fn cgroup_mode(mode: &str) -> Vec<(&'static str, &'static OsStr)> {
    let mut env = vec![memory()];
    if mode == "off" {
        env.push(("KOA_SESSION_CGROUPS", OsStr::new("off")));
    }
    env
}

fn own_core_limit(pid: u32) -> Result<String, Box<dyn std::error::Error>> {
    limits_line(pid, "Max core file size")
}

#[test]
fn the_rlimit_cap_is_the_fallback_and_a_cgroup_is_the_limit_where_there_is_one() -> Test {
    for mode in ["off", "inherit"] {
        let dir = Scratch::new("limits-mechanism")?;
        let mut rpc = RpcClient::start_with_env(&dir, &cgroup_mode(mode))?;
        let made = created(&mut rpc)?;
        let sid = made["session_id"].as_str().ok_or("session_id")?.to_string();
        let has_cgroup = made["limits"]["cgroup"] == true;
        let worker = worker_of(&mut rpc, &sid)?;
        let data = limits_line(worker, "Max data size")?;
        let capped = data == "1073741824";
        if mode == "off" {
            assert!(!has_cgroup, "{made}");
        }
        assert_eq!(capped, !has_cgroup, "{mode}: data {data}, {made}");
        let server_core = own_core_limit(rpc.pid())?;
        if matches!(server_core.as_str(), "0" | "unlimited") {
            let child = rpc.exec(&sid, "ulimit -c", None)?;
            assert_eq!(stream(&child, "stdout").trim(), server_core, "{mode}");
        }
        let root = std::fs::metadata("/proc/self")?.uid() == 0;
        if !root {
            assert!(
                std::fs::read_dir(format!("/proc/{worker}/fd")).is_err(),
                "{mode}: the worker can be dumped and inspected"
            );
        }
    }
    Ok(())
}

fn sleeper_pids(seconds: u64) -> Vec<u32> {
    let wanted = format!("sleep\0{seconds}\0");
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let line = std::fs::read(entry.path().join("cmdline")).ok()?;
            String::from_utf8_lossy(&line)
                .contains(&wanted)
                .then_some(pid)
        })
        .collect()
}

fn unique_seconds(slot: u64) -> u64 {
    20_000 + u64::from(std::process::id() % 5000) * 8 + slot
}

fn wait_until(what: &str, patience: Duration, mut done: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + patience;
    while !done() {
        assert!(std::time::Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn stop_sleepers(seconds: u64) {
    for pid in sleeper_pids(seconds) {
        kill(pid);
    }
}

#[test]
fn a_killed_worker_takes_its_background_jobs_with_it() -> Test {
    for mode in ["off", "inherit"] {
        let dir = Scratch::new("limits-orphans")?;
        let mut rpc = RpcClient::start_with_env(&dir, &cgroup_mode(mode))?;
        let made = created(&mut rpc)?;
        let sid = made["session_id"].as_str().ok_or("session_id")?.to_string();
        let seconds = |slot| unique_seconds(slot);
        let scripts = [
            format!("/usr/bin/sleep {} &", seconds(0)),
            format!("(/usr/bin/sleep {} &)", seconds(1)),
            format!("/usr/bin/sleep {} | /usr/bin/cat &", seconds(2)),
            format!(
                "( ( /usr/bin/sleep {} </dev/null >/dev/null 2>&1 & ) & )",
                seconds(3)
            ),
            format!(
                "/usr/bin/setsid /usr/bin/sleep {} </dev/null >/dev/null 2>&1 &",
                seconds(4)
            ),
        ];
        for script in &scripts {
            rpc.exec(&sid, script, None)?;
        }
        for slot in 0..5 {
            wait_until(
                "a background job never started",
                Duration::from_secs(5),
                || !sleeper_pids(seconds(slot)).is_empty(),
            );
        }
        let lost = rpc.exec(&sid, "kill -9 $$", None)?;
        assert_eq!(error_code(&lost), Some("E_SESSION_LOST"), "{lost:?}");
        for slot in 0..5 {
            wait_until(
                &format!("{mode}: job {slot} outlived its worker"),
                Duration::from_secs(5),
                || sleeper_pids(seconds(slot)).is_empty(),
            );
        }
        for slot in 0..5 {
            stop_sleepers(seconds(slot));
        }
    }
    Ok(())
}

#[test]
fn a_detached_job_of_a_live_session_outlives_the_loss_of_another_session() -> Test {
    for mode in ["off", "inherit"] {
        let dir = Scratch::new("limits-neighbours")?;
        let mut rpc = RpcClient::start_with_env(&dir, &cgroup_mode(mode))?;
        let mine = new_session(&mut rpc)?;
        let other = new_session(&mut rpc)?;
        let seconds = unique_seconds(6);
        rpc.exec(
            &mine,
            &format!("(/usr/bin/sleep {seconds} </dev/null >/dev/null 2>&1 &)"),
            None,
        )?;
        wait_until("the job never started", Duration::from_secs(5), || {
            !sleeper_pids(seconds).is_empty()
        });
        let lost = rpc.exec(&other, "kill -9 $$", None)?;
        assert_eq!(error_code(&lost), Some("E_SESSION_LOST"), "{lost:?}");
        std::thread::sleep(Duration::from_millis(500));
        let survived = !sleeper_pids(seconds).is_empty();
        answers(&mut rpc, &mine)?;
        stop_sleepers(seconds);
        assert!(
            survived,
            "{mode}: the loss of one session killed another's job"
        );
    }
    Ok(())
}

fn zombies_of(parent: u32) -> Vec<u32> {
    children_of(parent)
        .unwrap_or_default()
        .into_iter()
        .filter(|pid| {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .and_then(|stat| {
                    stat.rsplit_once(')')
                        .and_then(|(_, rest)| rest.split_whitespace().next().map(str::to_string))
                })
                .as_deref()
                == Some("Z")
        })
        .collect()
}

#[test]
fn orphans_of_a_live_session_are_reaped_and_leave_no_zombies() -> Test {
    for mode in ["off", "inherit"] {
        let dir = Scratch::new("limits-zombies")?;
        let (mut rpc, sid) = RpcClient::session_with_env(&dir, &cgroup_mode(mode))?;
        let supervisor = newest_supervisor_of(rpc.pid())?;
        rpc.exec(
            &sid,
            "for i in 1 2 3 4 5 6 7 8; do (/usr/bin/true &); done; /usr/bin/sleep 0.3",
            None,
        )?;
        wait_until(
            &format!("{mode}: zombies piled up under the supervisor"),
            Duration::from_secs(5),
            || zombies_of(supervisor).is_empty() && zombies_of(rpc.pid()).is_empty(),
        );
        answers(&mut rpc, &sid)?;
    }
    Ok(())
}

#[test]
fn a_session_id_can_be_used_again_the_moment_its_worker_is_lost() -> Test {
    for mode in ["off", "inherit"] {
        let dir = Scratch::new("limits-reuse")?;
        let mut rpc = RpcClient::start_with_env(&dir, &cgroup_mode(mode))?;
        let seconds = unique_seconds(5);
        for round in 0..6 {
            let born = rpc.request(
                "exec",
                json!({"session_id": "again", "command": format!("/usr/bin/sleep {seconds} & echo up"), "auto_create": true}),
            )?;
            assert_eq!(
                stream(&born, "stdout"),
                "up\n",
                "{mode} round {round}: {born:?}"
            );
            let lost = rpc.exec("again", "kill -9 $$", None)?;
            assert_eq!(error_code(&lost), Some("E_SESSION_LOST"), "{lost:?}");
        }
        stop_sleepers(seconds);
    }
    Ok(())
}

#[test]
fn client_session_ids_that_look_like_the_servers_own_groups_get_ordinary_sessions() -> Test {
    let dir = Scratch::new("limits-names")?;
    let mut rpc = RpcClient::start_with_env(&dir, &[memory()])?;
    for sid in ["helper", "monitor", "koash-1-2", "x-1"] {
        let reply = rpc.request(
            "exec",
            json!({"session_id": sid, "command": "echo mine", "auto_create": true}),
        )?;
        assert_eq!(stream(&reply, "stdout"), "mine\n", "{sid}: {reply:?}");
    }
    for sid in ["helper", "monitor", "koash-1-2", "x-1"] {
        answers(&mut rpc, sid)?;
    }
    let fresh = new_session(&mut rpc)?;
    let fork = rpc.request("session.fork", json!({"session_id": fresh}))?;
    assert!(
        fork.last().is_some_and(|f| f["result"].is_object()),
        "{fork:?}"
    );
    Ok(())
}

#[test]
fn a_session_group_is_ours_lightly_weighted_and_gone_with_its_worker() -> Test {
    let dir = Scratch::new("limits-group")?;
    let mut rpc = RpcClient::start_with_env(&dir, &[memory()])?;
    let Some((sid, group)) = grouped_session(&mut rpc)? else {
        return Ok(());
    };
    assert!(
        group.leaf().starts_with("s-") && !group.leaf().contains(&sid),
        "the group is not a session group, or shows the session id: {}",
        group.leaf()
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

fn worker_of(rpc: &mut RpcClient, sid: &str) -> Result<u32, Box<dyn std::error::Error>> {
    let events = rpc.exec(sid, "echo $$", None)?;
    Ok(stream(&events, "stdout").trim().parse()?)
}

struct SessionGroup(PathBuf);

fn grouped_session(
    rpc: &mut RpcClient,
) -> Result<Option<(String, SessionGroup)>, Box<dyn std::error::Error>> {
    let made = created(rpc)?;
    let sid = made["session_id"].as_str().ok_or("session_id")?.to_string();
    let group = SessionGroup::of(worker_of(rpc, &sid)?, rpc.pid());
    assert_eq!(
        made["limits"]["cgroup"],
        group.is_some(),
        "the server's answer about a cgroup does not match where the worker is"
    );
    if group.is_none() {
        eprintln!("skipped: this server has no cgroups");
    }
    Ok(group.map(|group| (sid, group)))
}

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
        let koash_group =
            leaf.starts_with("s-") && own != cgroup_dir(server)? && own.join("pids.max").exists();
        koash_group.then(|| Self(own))
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.0.join(file)).unwrap_or_default()
    }
}

impl Drop for SessionGroup {
    fn drop(&mut self) {
        if self.leaf().starts_with("s-") {
            let _ = std::fs::write(self.0.join("cgroup.kill"), "1");
        }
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
        let mut rpc = RpcClient::start_with_env(&dir, &[memory()])?;
        rpc.patient();
        let Some((storm, cgroup)) = grouped_session(&mut rpc)? else {
            return Ok(());
        };
        let witness = new_session(&mut rpc)?;
        let events = rpc.exec(
            &storm,
            "p=(); for i in $(seq 1100); do /usr/bin/sleep 300 & p+=($!); done; kill \"${p[@]}\"; wait",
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
