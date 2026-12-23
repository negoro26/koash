use std::fs;
use std::process::Child;
use std::time::{Duration, Instant};

use super::*;
use crate::protocol::Envelope;
use std::path::PathBuf;

impl Monitor {
    pub(super) fn with(memory_mb: u64, line_cap: usize, cgroups: Option<Cgroups>) -> Self {
        Self::quick_to_close(Self::with_server(
            limits::Server::plain(Mebibytes(memory_mb)),
            line_cap,
            cgroups,
        ))
    }

    pub(super) fn with_tombstone_cap(cap: usize) -> Self {
        Self::quick_to_close(Self::with_caps(
            limits::Server::plain(Mebibytes(1024)),
            MAX_CONTROL_REPLY,
            None,
            cap,
        ))
    }

    fn quick_to_close(self) -> Self {
        self.0.close_grace_ms.store(200, Ordering::Relaxed);
        self
    }
}

impl Worker {
    #[expect(
        clippy::disallowed_methods,
        reason = "a scratch sleep child stands in for the supervisor a running worker holds"
    )]
    pub(super) fn run_stand_in(&self, group: Option<PathBuf>) -> (Child, File) {
        let child = Command::new("sleep").arg("100").spawn().unwrap();
        let (read, write) = std::io::pipe().unwrap();
        self.life.start(Process {
            pid: Pid::from_raw(child.id() as i32),
            group,
            gate: File::from(OwnedFd::from(write)),
        });
        (child, File::from(OwnedFd::from(read)))
    }
}

#[test]
fn a_worker_that_is_already_gone_is_never_registered_live() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (worker, _control) = monitor
        .worker(
            Role::Session("late".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    assert!(monitor.claim("late").unwrap().0);
    worker.life.exited();
    assert!(monitor.settle("late", Some(&worker)).is_err());
    assert!(monitor.lookup("late").is_none());
    assert!(monitor.claim("late").unwrap().0);
}

#[test]
fn the_envelope_refuses_what_the_request_parser_refuses_with_the_same_words() {
    for line in [
        r#"{"id":1}"#,
        r#"{"method":5}"#,
        r#"{"method":"x","bogus":1}"#,
        r#"[]"#,
        r#"{"method":"x","params":"#,
        r#"{"method":"x","params":{]}"#,
        r#"{"id":1,"id":2,"method":"x"}"#,
    ] {
        let old = serde_json::from_str::<crate::protocol::RpcRequest>(line)
            .map(drop)
            .map_err(|e| e.to_string());
        let new = serde_json::from_str::<Envelope>(line)
            .map(drop)
            .map_err(|e| {
                e.to_string()
                    .replace("struct Envelope", "struct RpcRequest")
            });
        assert_eq!(new, old, "{line}");
    }
}

#[test]
fn the_workers_token_table_holds_twice_what_the_monitor_admits() {
    let handoffs = crate::handoff::Handoffs::default();
    for n in 0..MAX_OUTSTANDING * 2 {
        handoffs.put(format!("t{n}"), UnixStream::pair().unwrap().0);
    }
    for n in 0..MAX_OUTSTANDING * 2 {
        assert!(handoffs.take(&format!("t{n}")).is_ok(), "t{n} was dropped");
    }
}

#[test]
fn a_birth_result_carries_the_limits_the_session_got() {
    let monitor = Monitor::with(2048, MAX_CONTROL_REPLY, None);
    let granted = monitor.0.limits.defaults();
    let (line, ceiling) = monitor.take_ceiling_and_with_limits(
        r#"{"id":1,"result":{"session_id":"sess-1","ceiling":"opaque-token"}}"#.to_string() + "\n",
        granted,
    );
    assert_eq!(ceiling, Some(CeilingText("opaque-token".to_string())));
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(
        reply["result"]["limits"],
        serde_json::json!({"memory_mb": 2048, "idle_secs": 900, "cgroup": false})
    );
    assert_eq!(reply["result"]["session_id"], "sess-1");
    assert!(reply["result"].get("ceiling").is_none(), "{reply}");
    assert_eq!(
        monitor.take_ceiling_and_with_limits("not json\n".to_string(), granted),
        ("not json\n".to_string(), None)
    );
}

#[test]
fn an_abort_is_reported_as_a_memory_limit_only_where_the_rlimit_is_the_limit() {
    use std::os::unix::process::ExitStatusExt;
    let aborted = || Ok(ExitStatus::from_raw(6));
    assert!(describe(aborted(), Mebibytes(1024), MemoryCap::Rlimit).contains("rlimit"));
    let plain = describe(aborted(), Mebibytes(1024), MemoryCap::Group { hit: false });
    assert!(!plain.contains("limit"), "{plain}");
    let at_limit = describe(
        Ok(ExitStatus::from_raw(9)),
        Mebibytes(1024),
        MemoryCap::Group { hit: true },
    );
    assert!(at_limit.contains("1024 MiB memory limit"), "{at_limit}");
}

#[test]
fn a_session_id_is_random_and_its_group_does_not_show_it() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (one, two) = (monitor.allocate().unwrap(), monitor.allocate().unwrap());
    assert_ne!(one, two);
    assert_eq!(one.len(), "sess-".len() + 32, "{one}");
    assert_eq!(group_name(&Role::Session(one), 7), "s-7");
    assert_eq!(group_name(&Role::Helper, 7), "_helper-7");
}

#[test]
fn a_reborn_session_never_shares_the_group_its_dead_worker_is_still_leaving() {
    let role = Role::Session("job-1".to_string());
    assert_ne!(group_name(&role, 1), group_name(&role, 2));
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test owns its scratch directories under the temp dir; no agent names them"
)]
fn a_clean_exit_reaps_the_helper_group_before_leaving() {
    let own = std::env::temp_dir().join(format!("koa-leave-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&own);
    fs::create_dir_all(&own).unwrap();
    fs::create_dir(own.join("helper")).unwrap();
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, Some(Cgroups::at(own.clone())));
    let (helper, control) = monitor
        .worker(Role::Helper, None, monitor.0.limits.defaults())
        .unwrap();
    let watched = Arc::clone(&helper);
    let owner = monitor.clone();
    let helper_dir = own.join("helper");
    thread::spawn(move || {
        while matches!(link::receive(&control), Ok(Some(_))) {}
        thread::sleep(Duration::from_millis(300));
        let _ = fs::remove_dir(helper_dir);
        watched.life.exited();
        owner.retire(&watched);
        watched.life.end("exited with status 0".to_string());
    });
    *lock(&monitor.0.helper) = Some(Arc::clone(&helper));
    let started = Instant::now();
    monitor.leave();
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(300),
        "the exit path returned after {elapsed:?}, before the helper was reaped"
    );
    assert!(helper.life.gone());
    assert!(!own.exists(), "the server left its own group behind");
}

#[test]
fn a_stalled_worker_process_is_killed_not_only_dismissed() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (worker, _control) = monitor
        .worker(
            Role::Session("stalled-proc".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    let (mut child, _gate) = worker.run_stand_in(None);
    worker.stall();
    let deadline = Instant::now() + Duration::from_secs(2);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("stalled worker process is still alive");
        }
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.signal(), Some(Signal::SIGKILL as i32));
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test creates a scratch cgroup.kill file under the temp dir; no agent names it"
)]
fn terminating_a_worker_writes_cgroup_kill() {
    let dir = std::env::temp_dir().join(format!("koa-terminate-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let kill_file = dir.join("cgroup.kill");
    fs::write(&kill_file, "0").unwrap();
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (worker, _control) = monitor
        .worker(
            Role::Session("grp-term".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    let (mut child, _gate) = worker.run_stand_in(Some(dir.clone()));
    worker.life.terminate();
    child.wait().unwrap();
    assert_eq!(fs::read_to_string(&kill_file).unwrap(), "1");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_new_create_never_receives_a_dead_clients_id_or_its_floor() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (first, _control) = monitor
        .worker(
            Role::Session("sess-1".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    let token = CeilingText(r#"{"allow_network":false,"writable_paths":[],"dry_run":true}"#.into());
    let _ = first.ceiling.set(token.clone());
    assert!(monitor.claim("sess-1").unwrap().0);
    assert!(monitor.settle("sess-1", Some(&first)).is_ok());
    monitor.retire(&first);
    let (claimed, floor) = monitor.claim("sess-1").unwrap();
    assert!(claimed);
    assert_eq!(floor, Some(token));
    assert!(monitor.settle("sess-1", None).is_ok());
    let allocated = monitor.allocate().unwrap();
    assert_ne!(allocated, "sess-1");
}

#[test]
fn a_full_tombstone_table_refuses_a_new_restricted_session() {
    let monitor = Monitor::with_tombstone_cap(1);
    let token = CeilingText(r#"{"allow_network":false,"writable_paths":[],"dry_run":true}"#.into());
    let (one, _control) = monitor
        .worker(
            Role::Session("one".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    let _ = one.ceiling.set(token.clone());
    assert!(monitor.claim("one").unwrap().0);
    assert!(monitor.settle("one", Some(&one)).is_ok());
    monitor.retire(&one);

    let (two, _control) = monitor
        .worker(
            Role::Session("two".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    let _ = two.ceiling.set(token.clone());
    assert!(monitor.claim("two").unwrap().0);
    let refused = monitor.settle("two", Some(&two)).unwrap_err();
    assert_eq!(refused.code, Code::SessionLimit);
    assert!(
        refused.message.contains("tombstone") && refused.message.contains("ceiling"),
        "{refused:?}"
    );
    assert!(monitor.lookup("two").is_none());

    let (free, _control) = monitor
        .worker(
            Role::Session("free".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    assert!(monitor.claim("free").unwrap().0);
    assert!(monitor.settle("free", Some(&free)).is_ok());

    let (claimed, floor) = monitor.claim("one").unwrap();
    assert!(claimed);
    assert_eq!(floor, Some(token.clone()));
    let (reborn, _control) = monitor
        .worker(
            Role::Session("one".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    let _ = reborn.ceiling.set(token.clone());
    assert!(monitor.settle("one", Some(&reborn)).is_ok());
    monitor.retire(&reborn);
    assert_eq!(lock(&monitor.0.table).ended.get("one"), Some(&token));
    assert_eq!(lock(&monitor.0.table).ended.len(), 1);
}

#[test]
fn an_id_is_free_as_soon_as_its_worker_is_dead_and_keeps_its_ceiling() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let defaults = monitor.0.limits.defaults();
    let start = |role| monitor.worker(role, None, defaults).unwrap();
    let (first, control) = start(Role::Session("again".to_string()));
    let token = CeilingText(r#"{"allow_network":false,"writable_paths":[],"dry_run":true}"#.into());
    let _ = first.ceiling.set(token.clone());
    monitor.settle("again", Some(&first)).unwrap();
    assert!(monitor.lookup("again").is_some());
    let (helper, helper_control) = start(Role::Helper);
    *lock(&monitor.0.helper) = Some(helper);

    drop((control, helper_control));

    assert!(!first.life.gone(), "its supervisor has not been reaped yet");
    assert!(monitor.lookup("again").is_none());
    let (claimed, floor) = monitor.claim("again").unwrap();
    assert!(claimed);
    assert_eq!(floor, Some(token));
    assert!(lock(&monitor.0.helper).as_ref().is_some_and(|h| h.gone()));
}
