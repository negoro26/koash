use shell_core::WriteAccess;

use super::*;

fn exec_params(session_id: &str) -> ExecParams {
    serde_json::from_value(serde_json::json!({"session_id": session_id, "command": "true"}))
        .unwrap()
}

fn session_in(server: &RpcServer) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let sid = format!("sess-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    server.register_as(&sid, new_session(None, None, None).unwrap(), false);
    sid
}

fn reaches_ready_within(server: &RpcServer, sid: &str, wait: Duration) -> bool {
    let (done_tx, done_rx) = mpsc::channel();
    let (server, sid) = (server.clone(), sid.to_string());
    thread::spawn(move || {
        let _ = done_tx.send(server.with_session(&sid, |_| Ok(())).is_ok());
    });
    done_rx.recv_timeout(wait).unwrap_or(false)
}

#[test]
fn dropping_a_queued_job_releases_its_session() {
    let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
    let sid = session_in(&server);
    let ticket = server.reserve(&exec_params(&sid)).unwrap();
    assert!(!reaches_ready_within(
        &server,
        &sid,
        Duration::from_millis(100)
    ));
    drop(ticket);
    assert!(reaches_ready_within(&server, &sid, Duration::from_secs(5)));
}

fn admit_run(server: &RpcServer, sid: &str) -> (Box<Session>, Lease) {
    let params = exec_params(sid);
    let admission = admit(&server.sessions, &params, shell_syntax::parse("true"));
    match admission {
        Admission::Run { session, lease, .. } => (session, lease),
        _ => panic!("the session was not admitted"),
    }
}

#[test]
fn a_worker_that_is_shutting_down_takes_no_more_work_and_creates_no_session() {
    let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
    let sid = session_in(&server);
    let (running, lease) = admit_run(&server, &sid);
    let kill = running.kill.clone();
    let sweeps = std::sync::atomic::AtomicU32::new(0);
    let finisher = thread::spawn({
        let server = server.clone();
        move || {
            while !lock(&server.sessions).closing {
                thread::sleep(Duration::from_millis(5));
            }
            lease.finish(running);
        }
    });
    server.shutdown(|| {
        sweeps.fetch_add(1, Ordering::SeqCst);
    });
    finisher.join().unwrap();
    assert!(kill.is_killed());
    assert_eq!(sweeps.load(Ordering::SeqCst), 2);
    let mut fresh = exec_params("never-created");
    fresh.auto_create = true;
    let refused = server.reserve(&fresh).err().unwrap();
    assert_eq!(refused.code, Code::SessionLost);
    let admission = admit(
        &server.sessions,
        &exec_params(&sid),
        shell_syntax::parse("true"),
    );
    assert!(matches!(admission, Admission::Reject(ref d) if d.code == Code::SessionLost));
}

#[test]
fn a_watchdog_that_wakes_after_its_run_ended_cannot_kill_the_next_run() {
    let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
    let sid = session_in(&server);
    let (first, stale) = admit_run(&server, &sid);
    assert_eq!(stale.finish(first), Phase::Running);
    let (_second, next) = admit_run(&server, &sid);
    let (_done_tx, done_rx) = mpsc::channel();
    let mut killed = false;
    assert!(!watch(&stale, 0, &done_rx, || killed = true));
    assert!(!killed);
    assert!(!next.advance(Phase::Killing, Phase::Abandoned, || ()));
    assert!(next.advance(Phase::Running, Phase::Killing, || ()));
}

#[test]
fn a_run_that_ends_in_the_grace_period_finishes_as_killed_and_is_not_abandoned() {
    let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
    let sid = session_in(&server);
    let (session, lease) = admit_run(&server, &sid);
    let (done_tx, done_rx) = mpsc::channel();
    assert!(!watch(&lease, 0, &done_rx, || done_tx.send(()).unwrap()));
    assert_eq!(lease.finish(session), Phase::Killing);
}

#[test]
fn a_run_that_outlives_the_grace_period_is_abandoned_and_its_session_reusable() {
    let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
    let sid = session_in(&server);
    let (session, lease) = admit_run(&server, &sid);
    let (_done_tx, done_rx) = mpsc::channel();
    assert!(watch(&lease, 0, &done_rx, || ()));
    assert!(matches!(
        server.reserve(&exec_params(&sid)),
        Err(diag) if diag.code == Code::SessionBusy
    ));
    assert_eq!(lease.finish(session), Phase::Abandoned);
    assert!(reaches_ready_within(&server, &sid, Duration::from_secs(5)));
}

#[test]
fn an_expired_session_is_not_recreated_by_the_worker() {
    let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
    let sid = "expired".to_string();
    let mut session = new_session(
        None,
        Some(&SandboxPolicy {
            allow_network: false,
            write_access: WriteAccess::ReadOnly,
            dry_run: true,
        }),
        None,
    )
    .unwrap();
    session.idle_ttl = Duration::ZERO;
    server.register_as(&sid, session, false);
    assert!(server.reap());
    let mut request = exec_params(&sid);
    request.auto_create = true;
    request.policy = Some(SandboxPolicy::default());
    let err = server.reserve(&request).err().unwrap();
    assert_eq!(err.code, Code::SessionNotFound);
    assert!(lock(&server.sessions).entry.is_none());
}

#[test]
fn a_fork_image_that_names_a_wider_ceiling_changes_nothing() {
    let server = RpcServer::new(&shell_core::exec::EMPTY_REGISTRY);
    let parent = new_session(
        None,
        Some(&SandboxPolicy {
            allow_network: false,
            write_access: WriteAccess::ReadOnly,
            dry_run: true,
        }),
        None,
    )
    .unwrap();
    let mut raw = serde_json::to_value(parent.fork_image(false)).unwrap();
    raw["ceiling"] = serde_json::json!({
        "allow_network": true,
        "writable_paths": null,
        "dry_run": false,
    });
    let forged: shell_core::ForkImage = serde_json::from_value(raw).unwrap();
    let (near, far) = UnixStream::pair().unwrap();
    handoff::send(near, Ok(forged), MAX_FORK_IMAGE).unwrap();
    let ceiling = format_ceiling_text(parent.ceiling()).unwrap();
    let child = RpcServer::adopt_session(far, 300, Some(&ceiling)).unwrap();
    let reply = server.register_as("child", child, false);
    assert_eq!(reply["session_id"], "child");
    server
        .with_session("child", |child| {
            assert!(child.ceiling().policy().dry_run);
            assert!(!child.ceiling().policy().allow_network);
            assert_eq!(child.ceiling().policy().write_access, WriteAccess::ReadOnly);
            Ok(())
        })
        .unwrap();
}
