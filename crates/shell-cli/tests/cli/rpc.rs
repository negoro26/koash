#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::common::{
    HEAVY_REPLY_TIMEOUT, KOA, KillOnDrop, REPLY_TIMEOUT, RpcClient, Scratch, Test, children_of,
    completed, error_code, hermetic, koa_args, koa_with, newest_worker_of, server_run, spawn_rpc,
    spawn_server, stream, wait_socket,
};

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

#[test]
fn external_output_arrives_inside_protocol_messages() -> Test {
    let dir = Scratch::new("rpc-leak")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let events = rpc.exec(&sid, "/bin/echo LEAKED", None)?;
    assert_eq!(stream(&events, "stdout"), "LEAKED\n", "{events:?}");
    Ok(())
}

#[test]
fn files_written_inside_a_session_keep_the_bytes_that_json_cannot_carry() -> Test {
    let dir = Scratch::new("rpc-bytes")?;
    let source = b"a\r\nb\xff\xfe\n\x00z\r\nlast";
    std::fs::write(dir.join("f"), source)?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let events = rpc.exec(
        &sid,
        "cat f > g; cat f | cat > h; cat f | /usr/bin/cat > i; head -n 9 f > j; tail -n 9 f > k",
        None,
    )?;
    assert_eq!(completed(&events)?["exit_code"], 0, "{events:?}");
    for name in ["g", "h", "i", "j", "k"] {
        assert_eq!(std::fs::read(dir.join(name))?, source, "{name}");
    }
    Ok(())
}

#[test]
fn a_timeout_kills_the_whole_process_group_and_frees_the_session() -> Test {
    let dir = Scratch::new("rpc-timeout")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    for (n, (command, timeout_ms)) in [
        ("/bin/sleep {marker}", 200),
        ("/bin/sh -c '/bin/sleep {marker} & echo started'", 500),
    ]
    .into_iter()
    .enumerate()
    {
        let marker = format!("3{n}.{}", std::process::id());
        let start = Instant::now();
        let events = rpc.exec(
            &sid,
            &command.replace("{marker}", &marker),
            Some(timeout_ms),
        )?;
        assert!(start.elapsed() < Duration::from_secs(3), "{command}");
        assert_eq!(completed(&events)?["exit_code"], 124, "{events:?}");
        let next = rpc.exec(&sid, "echo next", None)?;
        assert_eq!(stream(&next, "stdout"), "next\n", "{next:?}");
        assert_eq!(processes_with_cmdline(&format!("sleep {marker}"))?, 0);
    }
    Ok(())
}

#[test]
fn a_server_with_policy_variables_in_its_environment_still_runs_its_detached_children() -> Test {
    let dir = Scratch::new("rpc-env-policy")?;
    let mut rpc = RpcClient::start_with_env(&dir, &[("KOA_DRY_RUN", "1".as_ref())])?;
    let sid = new_session(&mut rpc)?;
    let out = rpc.exec(&sid, "cat <(echo detached)", None)?;
    assert_eq!(stream(&out, "stdout"), "detached\n", "{out:?}");
    Ok(())
}

#[test]
fn a_session_stays_busy_until_a_detached_child_releases_it() -> Test {
    let dir = Scratch::new("rpc-busy")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let timed_out = rpc.exec(
        &sid,
        "/bin/sh -c '/usr/bin/setsid -f /bin/sleep 3; exec /bin/sleep 10'",
        Some(1000),
    )?;
    assert!(mentions(&timed_out, "\"exit_code\":124"), "{timed_out:?}");
    let busy = rpc.exec(&sid, "echo too-soon", None)?;
    assert!(mentions(&busy, "E_SESSION_BUSY"), "{busy:?}");
    let deadline = Instant::now() + Duration::from_secs(8);
    while !mentions(&rpc.exec(&sid, "echo back", None)?, "back") {
        assert!(Instant::now() < deadline, "session never became ready");
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

#[test]
fn pipelined_execs_on_one_session_all_complete_in_order() -> Test {
    const EXECS: u64 = 200;
    let dir = Scratch::new("rpc-pipelined")?;
    let mut child = spawn_rpc(&dir, &[])?;
    let mut stdin = child.0.stdin.take().ok_or("rpc stdin")?;
    let stdout = child.0.stdout.take().ok_or("rpc stdout")?;
    let (tx, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut batch = format!("{}\n", json!({"id": 0, "method": "session.create"}));
    for id in 1..=EXECS {
        let command = format!("echo n{id}");
        let request = json!({"id": id, "method": "exec", "params": {"session_id": "sess-1", "command": command}});
        batch.push_str(&format!("{request}\n"));
    }
    stdin.write_all(batch.as_bytes())?;
    let mut done = Vec::new();
    let mut output = String::new();
    while done.len() < EXECS as usize + 1 {
        let line = lines.recv_timeout(Duration::from_secs(20))?;
        let event: Value = serde_json::from_str(&line)?;
        assert!(event.get("error").is_none(), "{line}");
        if event["event"] == "completed" {
            assert_eq!(event["exit_code"], 0, "{line}");
            done.push(event["id"].as_u64().ok_or("completed id")?);
        } else if event.get("result").is_some() {
            done.push(event["id"].as_u64().ok_or("reply id")?);
        }
        output.push_str(event["stdout"].as_str().unwrap_or_default());
    }
    assert_eq!(done, (0..=EXECS).collect::<Vec<_>>());
    let expected: String = (1..=EXECS).map(|id| format!("n{id}\n")).collect();
    assert_eq!(output, expected);
    Ok(())
}

#[test]
fn dry_run_blocks_every_construct_that_would_mutate() -> Test {
    let dir = Scratch::new("rpc-policy")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    for command in [
        "rm victim.txt $(true)",
        "f() { rm victim.txt; }",
        "for i in 1; do rm victim.txt; done",
        "if true; then rm victim.txt; fi",
        "echo $(rm victim.txt)",
        "{ rm victim.txt; } 2>/dev/null",
        "while rm victim.txt; do break; done",
        "case x in x) rm victim.txt;; esac",
        "(rm victim.txt)",
        "x=$(rm victim.txt)",
    ] {
        std::fs::write(dir.join("victim.txt"), "keep me\n")?;
        let events = rpc.request(
            "exec",
            json!({"session_id": sid, "command": command, "policy": {"dry_run": true}}),
        )?;
        assert!(
            mentions(&events, "policy_blocked"),
            "`{command}`: {events:?}"
        );
        assert!(
            dir.join("victim.txt").exists(),
            "`{command}` removed the victim"
        );
    }
    let free = rpc.exec(&sid, "echo got-$(echo sub)", None)?;
    assert!(
        !mentions(&free, "policy_blocked") && mentions(&free, "got-sub"),
        "{free:?}"
    );
    let builtin = rpc.request(
        "exec",
        json!({"session_id": sid, "command": "g() { echo from-g; }; g; ls", "policy": {"dry_run": true}}),
    )?;
    assert!(
        !mentions(&builtin, "policy_blocked") && mentions(&builtin, "from-g"),
        "{builtin:?}"
    );
    Ok(())
}

#[test]
fn a_child_cannot_read_the_protocol_stdin_and_exit_ends_only_its_exec() -> Test {
    let dir = Scratch::new("rpc-stdin")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let first = rpc.exec(&sid, "/usr/bin/head -n 1", None)?;
    assert!(mentions(&first, "\"completed\""), "{first:?}");
    let second = rpc.exec(&sid, "echo still-alive", None)?;
    assert_eq!(stream(&second, "stdout"), "still-alive\n", "{second:?}");
    rpc.exec(&sid, "exit 0", None)?;
    let after = rpc.exec(&sid, "/bin/false; echo st=$?", None)?;
    assert_eq!(stream(&after, "stdout"), "st=1\n", "{after:?}");
    Ok(())
}

#[test]
fn a_builtin_loop_into_a_closed_pipe_ends_the_exec_with_the_producers_status_141() -> Test {
    let dir = Scratch::new("rpc-broken-pipe")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    for command in [
        "while true; do echo x; done | head -1; echo ${PIPESTATUS[@]}",
        "for i in $(seq 100000); do echo $i; done | head -1; echo ${PIPESTATUS[@]}",
        "while true; do echo x >&2; done 2>&1 | head -1; echo ${PIPESTATUS[@]}",
    ] {
        let start = Instant::now();
        let events = rpc.exec(&sid, command, Some(8000))?;
        assert!(start.elapsed() < Duration::from_secs(4), "{command}");
        let out = stream(&events, "stdout");
        assert!(out.ends_with("141 0\n"), "{command}: {events:?}");
        assert_eq!(completed(&events)?["exit_code"], 0, "{command}: {events:?}");
    }
    let next = rpc.exec(&sid, "echo next", None)?;
    assert_eq!(stream(&next, "stdout"), "next\n", "{next:?}");
    Ok(())
}

#[test]
fn a_builtin_that_cannot_write_its_redirect_fails_the_exec_step_and_names_the_error() -> Test {
    let dir = Scratch::new("rpc-write-error")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let events = rpc.exec(&sid, "echo x > /dev/full; echo st=$?", None)?;
    assert_eq!(stream(&events, "stdout"), "st=1\n", "{events:?}");
    assert!(
        mentions(&events, "echo: write error: No space left on device"),
        "{events:?}"
    );
    Ok(())
}

#[test]
fn rm_r_refuses_the_workspace_root_of_an_isolated_fork() -> Test {
    let dir = Scratch::new("rpc-workspace-root")?;
    std::fs::write(dir.join("keep.txt"), "precious")?;
    let (mut rpc, parent) = RpcClient::session(&dir)?;
    let fork = rpc.request(
        "session.fork",
        json!({"session_id": parent, "isolated": true}),
    )?;
    let sid = fork
        .last()
        .and_then(|v| v["result"]["session_id"].as_str())
        .ok_or("fork session_id")?
        .to_string();
    for root in [dir.display().to_string(), format!("{}/", dir.display())] {
        let events = rpc.exec(&sid, &format!("rm -r '{root}'"), None)?;
        assert_eq!(completed(&events)?["exit_code"], 1, "{root}: {events:?}");
        let stderr = stream(&events, "stderr");
        assert!(
            stderr.contains("E_RM") && stderr.contains("workspace root"),
            "{stderr}"
        );
        assert!(!stderr.contains("filesystem root"), "{stderr}");
        assert_eq!(std::fs::read_to_string(dir.join("keep.txt"))?, "precious");
    }
    Ok(())
}

#[test]
fn help_and_schemas_list_pipeline_commands_and_leave_out_shell_control() -> Test {
    let dir = Scratch::new("rpc-catalog")?;
    let helped = crate::common::koa(&dir, "help | select command | to compact")?.stdout;
    let mut rpc = RpcClient::start(&dir)?;
    let reply = rpc.request("session.schemas", json!({}))?;
    let schemas: Vec<&str> = reply
        .last()
        .and_then(|v| v["result"]["schemas"].as_array())
        .ok_or("schemas")?
        .iter()
        .filter_map(|s| s["name"].as_str())
        .collect();
    let helped: Vec<&str> = helped.lines().skip(1).collect();
    for (source, names) in [("help", helped), ("session.schemas", schemas)] {
        for known in ["ls", "cat", "undo"] {
            assert!(names.contains(&known), "{source} lacks `{known}`");
        }
        for hidden in ["unset", "exit", "jobs", "fg", "bg"] {
            assert!(!names.contains(&hidden), "{source} lists `{hidden}`");
        }
    }
    Ok(())
}

#[test]
fn a_fallback_is_silent_over_rpc_and_still_runs_the_external() -> Test {
    let dir = Scratch::new("rpc-fallback")?;
    std::fs::write(dir.join("a"), "")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let events = rpc.exec(&sid, "ls -X .", None)?;
    assert!(
        !stream(&events, "stderr").contains("is not built in"),
        "{events:?}"
    );
    assert_eq!(stream(&events, "stdout"), "a\n", "{events:?}");
    assert!(events.iter().all(|e| e["records"].is_null()), "{events:?}");
    assert_eq!(completed(&events)?["exit_code"], 0, "{events:?}");
    Ok(())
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

#[test]
fn a_client_hangup_after_exec_does_not_leave_the_session_busy() -> Test {
    let dir = Scratch::new("rpc-hangup")?;
    let (_server, sock) = serve(&dir)?;
    let mut first = peer(&sock)?;
    let sid = first.create_session()?;
    first.call(2, exec_request(2, &sid, "echo warmup"))?;
    first.send(&exec_request(3, &sid, "echo bye"))?;
    drop(first);

    let mut second = peer(&sock)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    for id in 10.. {
        let events = second.call(id, exec_request(id, &sid, "echo from-b"))?;
        if mentions(&events, "from-b") {
            return Ok(());
        }
        assert!(
            Instant::now() < deadline,
            "the abandoned exec left the session busy: {events:?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

#[test]
fn a_queued_exec_on_one_connection_never_delays_another_connections_session() -> Test {
    let dir = Scratch::new("rpc-cross-connection")?;
    let (_server, sock) = serve(&dir)?;
    let mut a = peer(&sock)?;
    let mut b = peer(&sock)?;
    let running = a.create_session()?;
    let idle = b.create_session()?;
    a.send(&exec_request(2, &running, "sleep 2"))?;
    a.send(&exec_request(3, &running, "echo queued"))?;
    a.until_mentions("process_spawned")?;
    let start = Instant::now();
    let snapshot = b.call(
        4,
        json!({"id": 4, "method": "session.snapshot", "params": {"session_id": idle}}),
    )?;
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "an idle session waited {:?} behind another connection's queue",
        start.elapsed()
    );
    assert!(
        snapshot
            .last()
            .is_some_and(|e| e.to_string().contains("snapshot")),
        "{snapshot:?}"
    );
    let rest = a.until_done(2)?;
    assert!(
        rest.last().is_some_and(|e| e["event"] == "completed"),
        "{rest:?}"
    );
    let queued = a.until_done(3)?;
    assert!(mentions(&queued, "queued"), "{queued:?}");
    Ok(())
}

fn new_session(rpc: &mut RpcClient) -> Result<String, Box<dyn std::error::Error>> {
    let created = rpc.request("session.create", json!({}))?;
    Ok(created
        .last()
        .and_then(|v| v["result"]["session_id"].as_str())
        .ok_or("session.create reply")?
        .to_string())
}

#[test]
fn a_worker_that_dies_answers_its_pending_request_and_leaves_other_sessions_alone() -> Test {
    let dir = Scratch::new("rpc-worker-lost")?;
    let (mut rpc, doomed) = RpcClient::session(&dir)?;
    let other = new_session(&mut rpc)?;
    let lost = rpc.exec(&doomed, "kill -9 $$", None)?;
    assert_eq!(error_code(&lost), Some("E_SESSION_LOST"), "{lost:?}");
    let gone = rpc.exec(&doomed, "true", None)?;
    assert_eq!(error_code(&gone), Some("E_SESSION_NOT_FOUND"), "{gone:?}");
    let alive = rpc.exec(&other, "echo alive", None)?;
    assert_eq!(stream(&alive, "stdout"), "alive\n", "{alive:?}");
    Ok(())
}

#[test]
fn a_fork_pipelined_behind_an_exec_sees_what_the_exec_did() -> Test {
    let dir = Scratch::new("rpc-fork-pipelined")?;
    let (mut rpc, parent) = RpcClient::session(&dir)?;
    let setup = format!("export API_TOKEN={SECRET}; curl --version >/dev/null 2>&1; kept=yes");
    let replies = rpc.pipeline(&[
        ("exec", json!({"session_id": parent, "command": setup})),
        ("session.fork", json!({"session_id": parent})),
    ])?;
    let child = replies[1]
        .last()
        .and_then(|v| v["result"]["session_id"].as_str())
        .ok_or_else(|| format!("session.fork reply: {replies:?}"))?
        .to_string();
    let seen = rpc.exec(&child, "echo $kept $API_TOKEN", None)?;
    assert!(
        !mentions(&seen, SECRET),
        "the fork missed the taint: {seen:?}"
    );
    assert_eq!(stream(&seen, "stdout"), "yes [REDACTED]\n", "{seen:?}");
    Ok(())
}

const QUIET: Duration = Duration::from_millis(700);

fn leaks_a_copy(lines: &[String]) -> bool {
    lines
        .iter()
        .any(|l| l.contains(SECRET) || l.contains("seen_secrets") || l.contains("\"image\""))
}

fn secret_session() -> Result<(RpcClient, String, Scratch), Box<dyn std::error::Error>> {
    let dir = Scratch::new("rpc-copy-leak")?;
    let (mut rpc, sid) = tainted_session(&dir)?;
    rpc.exec(&sid, "kept=yes", None)?;
    Ok((rpc, sid, dir))
}

#[test]
fn a_fork_never_puts_the_session_copy_on_the_clients_stream() -> Test {
    let (mut rpc, sid, _dir) = secret_session()?;
    let big = format!(
        r#"{{"id":1,"method":"exec","params":{{"session_id":"{sid}","command":"seq 1 40000"}}}}"#
    );
    let fork = format!(r#"{{"id":1,"method":"session.fork","params":{{"session_id":"{sid}"}}}}"#);
    rpc.send_raw(&format!("{big}\n{fork}\n"))?;
    let lines = rpc.collect(QUIET);
    assert!(!leaks_a_copy(&lines), "{:.600?}", lines);
    assert!(
        lines.iter().any(|l| l.contains(r#""event":"completed""#)),
        "the exec lost its completion: {:.600?}",
        lines
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("sess-") && l.contains(r#""result""#)),
        "the fork was not answered: {:.600?}",
        lines
    );
    Ok(())
}

#[test]
fn a_request_the_monitor_skips_but_the_worker_rejects_cannot_make_a_fork_leak() -> Test {
    let (mut rpc, sid, _dir) = secret_session()?;
    let poisoned = format!(
        r#"{{"id":5,"method":"exec","params":{{"session_id":"{sid}","command":"true","timeout_ms":1e999}}}}"#
    );
    let fork = format!(r#"{{"id":5,"method":"session.fork","params":{{"session_id":"{sid}"}}}}"#);
    rpc.send_raw(&format!("{poisoned}\n{fork}\n"))?;
    let lines = rpc.collect(QUIET);
    assert!(!leaks_a_copy(&lines), "{:.600?}", lines);
    assert!(
        lines
            .iter()
            .any(|l| l.contains(r#""id":5"#) && l.contains("E_RPC_PARSE")),
        "the rejected request was not answered with its id: {:.600?}",
        lines
    );
    Ok(())
}

#[test]
fn an_id_less_fork_behind_a_rejected_request_cannot_leak() -> Test {
    let (mut rpc, sid, _dir) = secret_session()?;
    let poisoned = format!(
        r#"{{"id":5,"method":"exec","params":{{"session_id":"{sid}","command":"true","timeout_ms":1e999}}}}"#
    );
    let fork = format!(r#"{{"method":"session.fork","params":{{"session_id":"{sid}"}}}}"#);
    rpc.send_raw(&format!("{poisoned}\n{fork}\n"))?;
    let lines = rpc.collect(QUIET);
    assert!(!leaks_a_copy(&lines), "{:.600?}", lines);
    Ok(())
}

#[test]
fn an_id_less_fork_alone_answers_with_the_new_session() -> Test {
    let (mut rpc, sid, _dir) = secret_session()?;
    rpc.send_raw(&format!(
        r#"{{"method":"session.fork","params":{{"session_id":"{sid}"}}}}"#
    ))?;
    rpc.send_raw("\n")?;
    let lines = rpc.collect(QUIET);
    assert!(!leaks_a_copy(&lines), "{:.600?}", lines);
    assert!(
        lines
            .iter()
            .any(|l| l.contains("sess-") && l.contains("result")),
        "{:.600?}",
        lines
    );
    Ok(())
}

fn fd_table_size(pid: u32) -> Result<usize, Box<dyn std::error::Error>> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    let size = status
        .lines()
        .find_map(|line| line.strip_prefix("FDSize:"))
        .ok_or("no FDSize")?;
    Ok(size.trim().parse()?)
}

#[test]
fn refused_forks_leave_nothing_behind_in_the_session_worker() -> Test {
    use std::os::unix::ffi::OsStrExt;
    let dir = Scratch::new("rpc-fork-refused-fds")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let odd = dir.join(std::ffi::OsStr::from_bytes(b"odd\xff"));
    std::fs::create_dir(&odd)?;
    std::os::unix::fs::symlink(&odd, dir.join("lnk"))?;
    rpc.exec(&sid, "cd -P lnk", None)?;
    let worker = newest_worker_of(rpc.pid())?;
    let before = fd_table_size(worker)?;
    let mut wire = String::new();
    for id in 1..=300 {
        wire.push_str(&format!(
            r#"{{"id":{id},"method":"session.fork","params":{{"session_id":"{sid}"}}}}"#
        ));
        wire.push('\n');
    }
    rpc.send_raw(&wire)?;
    let lines = rpc.collect(Duration::from_millis(1500));
    let refused = lines.iter().filter(|l| l.contains("E_SNAPSHOT")).count();
    assert_eq!(refused, 300, "{:.600?}", lines);
    assert_eq!(
        fd_table_size(worker)?,
        before,
        "refused forks left descriptors behind"
    );
    Ok(())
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

#[test]
fn closing_a_session_ends_its_worker_and_retires_its_id() -> Test {
    let dir = Scratch::new("rpc-close")?;
    let (mut rpc, parent) = RpcClient::session(&dir)?;
    let child = forked(&mut rpc, &parent, false)?;
    let before = children_of(rpc.pid())?.len();
    let reply = closed(&mut rpc, &child)?;
    assert_eq!(reply["result"]["closed"], json!([child]), "{reply}");
    assert_eq!(
        children_of(rpc.pid())?.len(),
        before - 1,
        "worker still alive"
    );
    for (method, params) in [
        ("exec", json!({"session_id": child, "command": "true"})),
        ("session.snapshot", json!({"session_id": child})),
        ("session.fork", json!({"session_id": child})),
        ("session.close", json!({"session_id": child})),
    ] {
        let events = rpc.request(method, params)?;
        assert_eq!(
            error_code(&events),
            Some("E_SESSION_NOT_FOUND"),
            "{method}: {events:?}"
        );
    }
    let alive = rpc.exec(&parent, "echo alive", None)?;
    assert_eq!(stream(&alive, "stdout"), "alive\n", "{alive:?}");
    Ok(())
}

#[test]
fn closing_a_session_that_never_existed_is_not_found() -> Test {
    let dir = Scratch::new("rpc-close-unknown")?;
    let mut rpc = RpcClient::start(&dir)?;
    let reply = closed(&mut rpc, "sess-404")?;
    assert_eq!(reply["error"]["code"], "E_SESSION_NOT_FOUND", "{reply}");
    let reply = rpc.request("session.close", json!({}))?;
    assert_eq!(error_code(&reply), Some("E_RPC_PARAMS"), "{reply:?}");
    Ok(())
}

#[test]
fn closing_a_parent_closes_its_isolated_forks_and_leaves_plain_forks_running() -> Test {
    let dir = Scratch::new("rpc-close-isolated")?;
    let (mut rpc, parent) = RpcClient::session(&dir)?;
    let isolated = forked(&mut rpc, &parent, true)?;
    let grandchild = forked(&mut rpc, &isolated, true)?;
    let plain = forked(&mut rpc, &parent, false)?;
    let reply = closed(&mut rpc, &parent)?;
    let mut ended: Vec<String> = serde_json::from_value(reply["result"]["closed"].clone())?;
    ended.sort();
    let mut expected = vec![parent.clone(), isolated.clone(), grandchild.clone()];
    expected.sort();
    assert_eq!(ended, expected, "{reply}");
    for gone in [&parent, &isolated, &grandchild] {
        let events = rpc.exec(gone, "true", None)?;
        assert_eq!(
            error_code(&events),
            Some("E_SESSION_NOT_FOUND"),
            "{gone}: {events:?}"
        );
    }
    let alive = rpc.exec(&plain, "echo alive", None)?;
    assert_eq!(stream(&alive, "stdout"), "alive\n", "{alive:?}");
    Ok(())
}

fn eventually(what: &str, mut done: impl FnMut() -> bool) -> Test {
    let end = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn start_exec(rpc: &mut RpcClient, sid: &str, command: &str) -> Test {
    let request =
        json!({"id": 9001, "method": "exec", "params": {"session_id": sid, "command": command}});
    rpc.send_raw(&format!("{request}\n"))
}

fn unique_sleep() -> (u32, String) {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let seconds = 100_000 + (std::process::id() % 100_000) * 16 + n;
    (seconds, format!("sleep {seconds} "))
}

#[test]
fn closing_a_busy_session_ends_the_processes_it_started() -> Test {
    let dir = Scratch::new("rpc-close-busy")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let (seconds, needle) = unique_sleep();
    start_exec(
        &mut rpc,
        &sid,
        &format!("sleep {seconds} & sleep {seconds}"),
    )?;
    eventually("both sleeps start", || {
        processes_with_cmdline(&needle).is_ok_and(|n| n == 2)
    })?;
    let reply = closed(&mut rpc, &sid)?;
    assert_eq!(reply["result"]["closed"], json!([sid]), "{reply}");
    eventually("the sleeps outlived their session", || {
        processes_with_cmdline(&needle).is_ok_and(|n| n == 0)
    })
}

#[test]
fn commands_queued_behind_a_running_one_never_start_once_the_session_closes() -> Test {
    let dir = Scratch::new("rpc-close-queued")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let (seconds, needle) = unique_sleep();
    let line = |id: u64, method: &str, params: Value| {
        format!(
            "{}\n",
            json!({"id": id, "method": method, "params": params})
        )
    };
    let exec = |id| {
        line(
            id,
            "exec",
            json!({"session_id": sid, "command": format!("sleep {seconds}")}),
        )
    };
    let queued: String = (1..=8).map(exec).collect();
    let wire = queued + &line(9, "session.close", json!({"session_id": sid}));
    rpc.send_raw(&wire)?;
    let replies = rpc.collect(Duration::from_millis(1500));
    assert!(
        replies.iter().any(|l| l.contains("\"closed\"")),
        "{replies:?}"
    );
    eventually("a queued command started after its session closed", || {
        processes_with_cmdline(&needle).is_ok_and(|n| n == 0)
    })?;
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(processes_with_cmdline(&needle)?, 0);
    Ok(())
}

#[test]
fn a_request_running_when_its_session_closes_is_answered() -> Test {
    let dir = Scratch::new("rpc-close-inflight")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let (_, needle) = unique_sleep();
    start_exec(&mut rpc, &sid, &needle)?;
    eventually("the sleep starts", || {
        processes_with_cmdline(&needle).is_ok_and(|n| n == 1)
    })?;
    let mut events = rpc.request("session.close", json!({"session_id": sid}))?;
    events.extend(
        rpc.collect(Duration::from_millis(500))
            .iter()
            .map(|line| serde_json::from_str::<Value>(line))
            .collect::<Result<Vec<_>, _>>()?,
    );
    let answered = events.iter().any(|e| {
        e["id"] == 9001 && (e["event"] == "completed" || e["error"]["code"] == "E_SESSION_LOST")
    });
    assert!(answered, "{events:?}");
    Ok(())
}

#[test]
fn closing_a_session_removes_its_undo_store() -> Test {
    let dir = Scratch::new("rpc-close-undo")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    rpc.exec(&sid, "echo a > f; rm f", None)?;
    let undo = dir.join(".koa").join("undo");
    let stores = || std::fs::read_dir(&undo).map_or(0, Iterator::count);
    assert!(stores() > 0, "the exec left no undo store to clean");
    closed(&mut rpc, &sid)?;
    eventually("the undo store outlived its session", || stores() == 0)
}

#[test]
fn a_client_cannot_send_the_workers_private_fork_method() -> Test {
    let dir = Scratch::new("rpc-private-method")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let reply = rpc.request(
        "worker.fork",
        json!({"session_id": sid, "isolated": false, "token": "copy-1"}),
    )?;
    assert_eq!(error_code(&reply), Some("E_RPC_METHOD"), "{reply:?}");
    let alive = rpc.exec(&sid, "echo alive", None)?;
    assert_eq!(stream(&alive, "stdout"), "alive\n", "{alive:?}");
    Ok(())
}

#[test]
fn a_pending_copy_pipe_is_not_inherited_by_the_sessions_children() -> Test {
    let dir = Scratch::new("rpc-handoff-cloexec")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let replies = rpc.pipeline(&[
        (
            "exec",
            json!({"session_id": sid, "command": "sleep 1; /usr/bin/ls -l /proc/self/fd"}),
        ),
        ("session.fork", json!({"session_id": sid})),
    ])?;
    let listing = stream(&replies[0], "stdout");
    assert!(listing.contains("0 ->"), "{listing}");
    assert!(
        !listing.contains("socket:"),
        "a child holds a socket: {listing}"
    );
    Ok(())
}

#[test]
fn a_request_followed_by_blank_lines_runs_at_once() -> Test {
    let dir = Scratch::new("rpc-blank-lines")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    rpc.send_raw(&format!(
        r#"{{"id":9,"method":"exec","params":{{"session_id":"{sid}","command":"echo now"}}}}"#
    ))?;
    rpc.send_raw("\n\n")?;
    let lines = rpc.collect(Duration::from_millis(1000));
    assert!(lines.iter().any(|l| l.contains("now")), "{lines:?}");
    Ok(())
}

#[test]
fn a_policy_error_that_echoes_a_huge_path_is_still_the_policy_error() -> Test {
    let dir = Scratch::new("rpc-huge-path")?;
    let mut rpc = RpcClient::start(&dir)?;
    let path = format!("/nonexistent/{}", "a".repeat(100 * 1024));
    let reply = rpc.request(
        "session.create",
        json!({"policy": {"writable_paths": [path]}}),
    )?;
    assert_eq!(error_code(&reply), Some("E_POLICY"), "{:.300?}", reply);
    let message = reply.last().ok_or("no reply")?["error"]["message"]
        .as_str()
        .ok_or("no message")?
        .len();
    assert!(message < 4096, "{message}");
    Ok(())
}

#[test]
fn a_signal_to_the_shell_pid_ends_at_most_its_own_session() -> Test {
    let dir = Scratch::new("rpc-signal-self")?;
    let (mut rpc, doomed) = RpcClient::session(&dir)?;
    let other = new_session(&mut rpc)?;
    let sent = rpc.exec(&doomed, "trap 'echo caught' USR1; kill -USR1 $$", None)?;
    assert!(
        error_code(&sent) == Some("E_SESSION_LOST") || completed(&sent).is_ok(),
        "{sent:?}"
    );
    let alive = rpc.exec(&other, "echo alive", None)?;
    assert_eq!(stream(&alive, "stdout"), "alive\n", "{alive:?}");
    let fresh = new_session(&mut rpc)?;
    let again = rpc.exec(&fresh, "echo alive", None)?;
    assert_eq!(stream(&again, "stdout"), "alive\n", "{again:?}");
    Ok(())
}

#[test]
fn a_self_signal_with_a_trap_runs_the_trap_over_rpc() -> Test {
    let dir = Scratch::new("rpc-trap-self")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let sent = rpc.exec(&sid, "trap 'echo got' INT; kill -INT $$; echo done", None)?;
    assert_eq!(stream(&sent, "stdout"), "got\ndone\n", "{sent:?}");
    let alive = rpc.exec(&sid, "echo alive", None)?;
    assert_eq!(stream(&alive, "stdout"), "alive\n", "{alive:?}");
    Ok(())
}

#[test]
fn a_server_whose_stderr_nobody_reads_still_answers_a_refused_birth() -> Test {
    let dir = Scratch::new("rpc-stderr-pipe")?;
    let mut server = KillOnDrop(
        hermetic(KOA, &dir)
            .arg("--rpc")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let mut stdin = server.0.stdin.take().ok_or("stdin")?;
    let stdout = server.0.stdout.take().ok_or("stdout")?;
    let (lines, answers) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = lines.send(line);
        }
    });
    let path = format!("/nonexistent/{}", "a".repeat(100 * 1024));
    for id in 1..=4 {
        let request = json!({"id": id, "method": "session.create", "params": {"policy": {"writable_paths": [path]}}});
        writeln!(stdin, "{request}")?;
        stdin.flush()?;
        let reply = answers
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| format!("request {id} was never answered"))?;
        assert!(reply.contains("E_POLICY"), "{:.200}", reply);
    }
    Ok(())
}

#[test]
fn a_session_that_lowered_a_limit_still_forks() -> Test {
    let dir = Scratch::new("rpc-fork-ulimit")?;
    let (mut rpc, parent) = RpcClient::session(&dir)?;
    rpc.exec(&parent, "ulimit -n 256", None)?;
    let forked = rpc.request("session.fork", json!({"session_id": parent}))?;
    let child = forked
        .last()
        .and_then(|v| v["result"]["session_id"].as_str())
        .ok_or_else(|| format!("session.fork reply: {forked:?}"))?
        .to_string();
    let seen = rpc.exec(&child, "ulimit -n", None)?;
    assert_eq!(stream(&seen, "stdout"), "256\n", "{seen:?}");
    Ok(())
}

#[test]
fn a_session_in_a_directory_that_is_not_utf8_refuses_a_fork_and_keeps_running() -> Test {
    let dir = Scratch::new("rpc-fork-bytes")?;
    let (mut rpc, parent) = RpcClient::session(&dir)?;
    use std::os::unix::ffi::OsStrExt;
    let odd = dir.join(std::ffi::OsStr::from_bytes(b"odd\xff"));
    std::fs::create_dir(&odd)?;
    std::os::unix::fs::symlink(&odd, dir.join("lnk"))?;
    let entered = rpc.exec(&parent, "cd -P lnk", None)?;
    assert_eq!(completed(&entered)?["exit_code"], 0, "{entered:?}");
    let forked = rpc.request("session.fork", json!({"session_id": parent}))?;
    let reply = forked.last().ok_or("no reply")?;
    assert_eq!(reply["error"]["code"], "E_SNAPSHOT", "{reply}");
    assert!(
        reply["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("UTF-8")),
        "{reply}"
    );
    let alive = rpc.exec(&parent, "echo alive", None)?;
    assert_eq!(stream(&alive, "stdout"), "alive\n", "{alive:?}");
    Ok(())
}

#[test]
fn writing_through_proc_self_never_reaches_the_protocol_streams() -> Test {
    let dir = Scratch::new("rpc-proc-self")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let other = new_session(&mut rpc)?;
    let written = rpc.exec(
        &sid,
        "echo injected > /proc/self/fd/1; echo injected > /proc/self/fd/0; echo injected > /proc/self/fd/2",
        None,
    )?;
    assert!(completed(&written).is_ok(), "{written:?}");
    let alive = rpc.exec(&other, "echo alive", None)?;
    assert_eq!(stream(&alive, "stdout"), "alive\n", "{alive:?}");
    Ok(())
}

#[test]
fn a_fork_starts_from_the_parents_state_and_never_shares_it_afterwards() -> Test {
    let dir = Scratch::new("rpc-fork-state")?;
    let (mut rpc, parent) = RpcClient::session(&dir)?;
    std::fs::create_dir(dir.join("sub"))?;
    rpc.exec(&parent, "x=before; cd sub; f() { echo from-f; }", None)?;
    let forked = rpc.request("session.fork", json!({"session_id": parent}))?;
    let child = forked
        .last()
        .and_then(|v| v["result"]["session_id"].as_str())
        .ok_or("session.fork reply")?
        .to_string();
    let seen = rpc.exec(&child, "echo $x $PWD; f", None)?;
    assert_eq!(
        stream(&seen, "stdout"),
        format!("before {}\nfrom-f\n", dir.join("sub").display()),
        "{seen:?}"
    );
    rpc.exec(&child, "x=child", None)?;
    rpc.exec(&parent, "x=parent", None)?;
    let (child_x, parent_x) = (
        rpc.exec(&child, "echo $x", None)?,
        rpc.exec(&parent, "echo $x", None)?,
    );
    assert_eq!(stream(&child_x, "stdout"), "child\n", "{child_x:?}");
    assert_eq!(stream(&parent_x, "stdout"), "parent\n", "{parent_x:?}");
    Ok(())
}

fn mode_of(dir: &std::path::Path, name: &str) -> Result<u32, Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::metadata(dir.join(name))?.permissions().mode() & 0o777)
}

#[test]
fn umask_belongs_to_one_session_and_never_leaks_into_another() -> Test {
    let dir = Scratch::new("rpc-umask")?;
    let (mut rpc, first) = RpcClient::session(&dir)?;
    let second = new_session(&mut rpc)?;
    let shown = rpc.exec(&second, "umask", None)?;
    let inherited = u32::from_str_radix(stream(&shown, "stdout").trim(), 8)?;
    let create =
        "echo x > r_FILE; mkdir d_FILE; /usr/bin/touch t_FILE; echo x | tee w_FILE > /dev/null";
    let run = |rpc: &mut RpcClient, sid: &str, tag: &str| {
        rpc.exec(sid, &create.replace("FILE", tag), None)
    };
    run(&mut rpc, &second, "before")?;
    rpc.exec(&first, "umask 077", None)?;
    run(&mut rpc, &first, "tight")?;
    run(&mut rpc, &second, "after")?;
    rpc.exec(&first, "umask 000", None)?;
    run(&mut rpc, &first, "loose")?;
    run(&mut rpc, &second, "again")?;
    for (tag, mask) in [
        ("before", inherited),
        ("tight", 0o077),
        ("after", inherited),
        ("loose", 0o000),
        ("again", inherited),
    ] {
        for prefix in ["r", "t", "w"] {
            let name = format!("{prefix}_{tag}");
            assert_eq!(mode_of(&dir, &name)?, 0o666 & !mask, "{name}");
        }
        assert_eq!(
            mode_of(&dir, &format!("d_{tag}"))?,
            0o777 & !mask,
            "d_{tag}"
        );
    }
    Ok(())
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

#[test]
fn cd_inside_a_session_never_widens_a_relative_writable_root() -> Test {
    let home = Scratch::new("rpc-root-home")?;
    let outside = Scratch::new("rpc-root-outside")?;
    let (mut rpc, sid) = RpcClient::session(&home)?;
    let policy = json!({"writable_paths": ["."]});
    exec_with_policy(&mut rpc, &sid, "cd /", policy.clone())?;
    let target = outside.join("escaped");
    let events = exec_with_policy(
        &mut rpc,
        &sid,
        &format!("echo x > {}", target.display()),
        policy.clone(),
    )?;
    assert!(mentions(&events, "policy_blocked"), "{events:?}");
    assert!(!target.exists(), "the write left the session root");
    let moved = exec_with_policy(
        &mut rpc,
        &sid,
        &format!("/usr/bin/touch {}", target.display()),
        policy,
    )?;
    assert_ne!(completed(&moved)?["exit_code"], 0, "{moved:?}");
    assert!(!target.exists(), "an external child left the session root");
    Ok(())
}

#[test]
fn a_relative_writable_root_stays_the_creation_directory_after_cd_into_it() -> Test {
    let home = Scratch::new("rpc-root-inside")?;
    std::fs::create_dir(home.join("sub"))?;
    let (mut rpc, sid) = RpcClient::session(&home)?;
    let policy = json!({"writable_paths": ["."]});
    exec_with_policy(&mut rpc, &sid, "cd sub", policy.clone())?;
    let events = exec_with_policy(
        &mut rpc,
        &sid,
        "echo x > inner; /usr/bin/touch inner2",
        policy.clone(),
    )?;
    assert!(!mentions(&events, "policy_blocked"), "{events:?}");
    assert!(home.join("sub/inner").exists() && home.join("sub/inner2").exists());
    let up = exec_with_policy(&mut rpc, &sid, "echo x > ../top", policy)?;
    assert!(!mentions(&up, "policy_blocked"), "{up:?}");
    assert!(home.join("top").exists());
    Ok(())
}

#[test]
fn the_writable_root_itself_and_dotdot_inside_it_resolve_under_confinement() -> Test {
    let home = Scratch::new("rpc-root-self")?;
    std::fs::create_dir_all(home.join("tree/deep"))?;
    std::fs::write(home.join("tree/deep/leaf"), "leaf\n")?;
    let (mut rpc, sid) = RpcClient::session(&home)?;
    let policy = json!({"writable_paths": [home.display().to_string()]});
    let root = home.display();
    for command in [
        format!("mkdir -p {root}"),
        format!("mkdir -p {root}/x/../y"),
        format!("mkdir -p {root}/p/q/../../r"),
        "cd tree".to_string(),
        format!("cp -rp . {root}"),
        format!("cp -r . {root}/."),
    ] {
        let events = exec_with_policy(&mut rpc, &sid, &command, policy.clone())?;
        let done = completed(&events)?;
        assert!(
            done["exit_code"] == 0 && stream(&events, "stderr").is_empty(),
            "`{command}`: {events:?}"
        );
    }
    for made in ["x", "y", "p/q", "r", "deep/leaf"] {
        assert!(home.join(made).exists(), "{made} was not created");
    }
    let escape = exec_with_policy(
        &mut rpc,
        &sid,
        &format!("mkdir -p {root}/x/../../escaped-by-dotdot"),
        policy,
    )?;
    assert_ne!(completed(&escape)?["exit_code"], 0, "{escape:?}");
    assert!(!home.join("../escaped-by-dotdot").exists());
    Ok(())
}

#[test]
fn a_confined_external_cannot_issue_ioctls_on_a_device_it_opens() -> Test {
    if !shell_core::probe_landlock_abi().is_some_and(|abi| abi >= 5) {
        return Ok(());
    }
    let dir = Scratch::new("rpc-ioctl-dev")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let command =
        "python3 -c 'import os, termios; termios.tcgetattr(os.open(\"/dev/ptmx\", os.O_RDONLY))'";
    let free = rpc.exec(&sid, command, None)?;
    assert_eq!(completed(&free)?["exit_code"], 0, "{free:?}");
    let policy = json!({"writable_paths": [dir.display().to_string()]});
    let confined = exec_with_policy(&mut rpc, &sid, command, policy)?;
    assert_ne!(completed(&confined)?["exit_code"], 0, "{confined:?}");
    assert!(
        stream(&confined, "stderr").contains("Permission denied"),
        "{confined:?}"
    );
    Ok(())
}

#[test]
fn a_confined_external_gets_enotty_on_dev_null_not_eacces() -> Test {
    if !shell_core::probe_landlock_abi().is_some_and(|abi| abi >= 5) {
        return Ok(());
    }
    let dir = Scratch::new("rpc-ioctl-null")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let command = "python3 -c 'import os, termios\ntry:\n  termios.tcgetattr(os.open(\"/dev/null\", os.O_RDONLY))\nexcept termios.error as e:\n  print(e.args[0])'";
    let policy = json!({"writable_paths": [dir.display().to_string()]});
    let confined = exec_with_policy(&mut rpc, &sid, command, policy)?;
    assert_eq!(stream(&confined, "stdout"), "25\n", "{confined:?}");
    Ok(())
}

#[test]
fn a_descriptor_opened_under_one_policy_is_not_writable_under_another() -> Test {
    let dir = Scratch::new("rpc-fd-epoch")?;
    std::fs::create_dir_all(dir.join("A"))?;
    std::fs::create_dir_all(dir.join("B"))?;
    let roots_a = json!({"writable_paths": [dir.join("A").display().to_string()]});
    let roots_b = json!({"writable_paths": [dir.join("B").display().to_string()]});
    let dry = json!({"dry_run": true});
    let attempts = [
        ("echo x >&3", dry.clone()),
        ("echo x > /dev/fd/3", dry.clone()),
        ("echo x >&3", roots_b.clone()),
        ("sh -c 'echo x >&3'", roots_b),
    ];
    for (command, policy) in attempts {
        let (mut rpc, sid) = RpcClient::session(&dir)?;
        let opened = exec_with_policy(&mut rpc, &sid, "exec 3>A/f", roots_a.clone())?;
        assert_eq!(completed(&opened)?["exit_code"], 0, "{opened:?}");
        let events = exec_with_policy(&mut rpc, &sid, command, policy)?;
        assert_eq!(
            std::fs::read(dir.join("A/f"))?,
            b"",
            "`{command}` wrote through a descriptor from another policy: {events:?}"
        );
    }
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    exec_with_policy(&mut rpc, &sid, "exec 3>A/g", roots_a.clone())?;
    let same = exec_with_policy(&mut rpc, &sid, "echo kept >&3", roots_a)?;
    assert_eq!(completed(&same)?["exit_code"], 0, "{same:?}");
    assert_eq!(std::fs::read_to_string(dir.join("A/g"))?, "kept\n");
    Ok(())
}

#[test]
fn builtins_that_would_need_a_program_under_dry_run_are_refused_before_anything_runs() -> Test {
    let dir = Scratch::new("rpc-dry-defer")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    rpc.exec(&sid, "x=--bogus-option", None)?;
    let dry = json!({"dry_run": true});
    for command in ["echo a | uniq", "echo a | tee", "ls $x"] {
        let events = exec_with_policy(&mut rpc, &sid, command, dry.clone())?;
        assert!(
            mentions(&events, "policy_blocked"),
            "`{command}`: {events:?}"
        );
        assert_ne!(
            completed(&events)?["exit_code"],
            126,
            "`{command}`: {events:?}"
        );
    }
    for (command, out) in [("cat /dev/null", ""), ("cat <(echo hi)", "hi\n")] {
        let events = exec_with_policy(&mut rpc, &sid, command, dry.clone())?;
        assert!(
            !mentions(&events, "policy_blocked"),
            "`{command}`: {events:?}"
        );
        assert_eq!(
            completed(&events)?["exit_code"],
            0,
            "`{command}`: {events:?}"
        );
        assert_eq!(stream(&events, "stdout"), out, "`{command}`: {events:?}");
    }
    Ok(())
}

#[test]
fn cat_of_a_device_fifo_or_descriptor_path_under_dry_run_is_refused_and_the_session_survives()
-> Test {
    let dir = Scratch::new("rpc-dry-cat")?;
    let fifo = dir.join("pipe");
    assert!(hermetic("mkfifo", &dir).arg(&fifo).status()?.success());
    let dry = json!({"dry_run": true});
    for command in [
        "cat /dev/zero".to_string(),
        "cat /dev/urandom".to_string(),
        format!("cat {}", fifo.display()),
        "cat /dev/stdin".to_string(),
        "cat /dev/fd/0".to_string(),
        "cat /proc/self/fd/0".to_string(),
    ] {
        let (mut rpc, sid) = RpcClient::session(&dir)?;
        let start = Instant::now();
        let events = exec_with_policy(&mut rpc, &sid, &command, dry.clone())?;
        assert!(
            mentions(&events, "policy_blocked") && start.elapsed() < Duration::from_secs(5),
            "`{command}`: {events:?}"
        );
        let next = rpc.exec(&sid, "echo alive", None)?;
        assert_eq!(stream(&next, "stdout"), "alive\n", "`{command}`: {next:?}");
    }
    Ok(())
}

#[test]
fn a_device_named_only_at_run_time_is_refused_by_the_native_cat_under_dry_run() -> Test {
    let dir = Scratch::new("rpc-dry-cat-late")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let start = Instant::now();
    let events = exec_with_policy(
        &mut rpc,
        &sid,
        "x=/dev/zero; cat $x",
        json!({"dry_run": true}),
    )?;
    assert!(start.elapsed() < Duration::from_secs(5), "{events:?}");
    assert_ne!(completed(&events)?["exit_code"], 0, "{events:?}");
    assert!(mentions(&events, "E_CAT"), "{events:?}");
    let next = rpc.exec(&sid, "echo alive", None)?;
    assert_eq!(stream(&next, "stdout"), "alive\n", "{next:?}");
    Ok(())
}

#[test]
fn a_native_cat_of_a_process_substitution_over_the_capture_limit_fails_under_dry_run() -> Test {
    let dir = Scratch::new("rpc-dry-cat-cap")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let events = exec_with_policy(
        &mut rpc,
        &sid,
        "cat <(s=x; for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do s=$s$s; done; for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do echo $s; done)",
        json!({"dry_run": true}),
    )?;
    assert_ne!(completed(&events)?["exit_code"], 0, "{events:?}");
    assert!(mentions(&events, "E_CAT"), "{events:?}");
    let next = rpc.exec(&sid, "echo alive", None)?;
    assert_eq!(stream(&next, "stdout"), "alive\n", "{next:?}");
    Ok(())
}

#[test]
fn the_policy_pre_check_never_writes_through_a_descriptor_opened_under_another_policy() -> Test {
    let dir = Scratch::new("rpc-precheck-fd")?;
    std::fs::create_dir_all(dir.join("A"))?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let opened = rpc.exec(&sid, "exec 2>A/log", None)?;
    assert_eq!(completed(&opened)?["exit_code"], 0, "{opened:?}");
    let events = exec_with_policy(&mut rpc, &sid, "echo ${a[-5]}", json!({"dry_run": true}))?;
    assert_eq!(
        std::fs::read(dir.join("A/log"))?,
        b"",
        "the pre-check wrote through a stale descriptor: {events:?}"
    );
    Ok(())
}

#[test]
fn koa_children_of_a_confined_exec_run_and_stay_confined() -> Test {
    let dir = Scratch::new("rpc-koa-child")?;
    std::fs::create_dir_all(dir.join("A"))?;
    std::fs::create_dir_all(dir.join("B"))?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let dry = json!({"dry_run": true});
    for (command, out) in [
        ("{ echo from-child; } | cat", "from-child\n"),
        ("echo piped | { read v; echo got-$v; }", "got-piped\n"),
        ("cat --raw <(echo hi)", "hi\n"),
    ] {
        let events = exec_with_policy(&mut rpc, &sid, command, dry.clone())?;
        assert!(
            !mentions(&events, "policy_blocked"),
            "`{command}`: {events:?}"
        );
        assert_eq!(
            completed(&events)?["exit_code"],
            0,
            "`{command}`: {events:?}"
        );
        assert_eq!(stream(&events, "stdout"), out, "`{command}`: {events:?}");
    }
    let roots = json!({"writable_paths": [dir.join("A").display().to_string()]});
    let inside = exec_with_policy(&mut rpc, &sid, "{ echo in > A/in; } | cat", roots.clone())?;
    assert_eq!(completed(&inside)?["exit_code"], 0, "{inside:?}");
    assert_eq!(std::fs::read_to_string(dir.join("A/in"))?, "in\n");
    let outside = exec_with_policy(&mut rpc, &sid, "{ sh -c 'echo out > B/out'; } | cat", roots)?;
    assert!(!dir.join("B/out").exists(), "{outside:?}");
    Ok(())
}

#[test]
fn ulimit_belongs_to_one_session_and_never_changes_the_server_or_another_session() -> Test {
    let dir = Scratch::new("rpc-ulimit")?;
    std::fs::write(dir.join("f"), "x")?;
    let (mut rpc, first) = RpcClient::session(&dir)?;
    let second = new_session(&mut rpc)?;
    let printed = |events: &[Value]| stream(events, "stdout").trim().to_string();
    let original = printed(&rpc.exec(&second, "ulimit -n", None)?);
    assert_ne!(original, "8");

    rpc.exec(&first, "ulimit -n 8", None)?;
    assert_eq!(printed(&rpc.exec(&first, "ulimit -n", None)?), "8");
    assert_eq!(
        printed(&rpc.exec(&first, "sh -c 'ulimit -n'", None)?),
        "8",
        "the session's own children must see its limit"
    );

    assert_eq!(printed(&rpc.exec(&second, "ulimit -n", None)?), original);
    assert_eq!(
        printed(&rpc.exec(&second, "sh -c 'ulimit -n'", None)?),
        original
    );
    let many = (3..10).map(|fd| format!("exec {fd}<f")).collect::<Vec<_>>();
    let opens = format!("sh -c '{}; echo ok'", many.join("; "));
    assert_eq!(printed(&rpc.exec(&second, &opens, None)?), "ok");
    assert_ne!(printed(&rpc.exec(&first, &opens, None)?), "ok");
    Ok(())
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

fn record_rows(events: &[Value]) -> usize {
    events
        .iter()
        .filter_map(|e| e["records"].as_array())
        .map(Vec::len)
        .sum()
}

#[test]
fn an_output_limit_spills_everything_and_sends_only_what_fits() -> Test {
    let dir = Scratch::new("rpc-limit")?;
    for n in 1..=10 {
        std::fs::write(dir.join(format!("f{n:02}")), "")?;
    }
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let all = exec_with(&mut rpc, &sid, "ls", json!({}))?;
    assert_eq!(record_rows(&all), 10, "{all:?}");
    assert_eq!(completed(&all)?["truncated"], false);
    assert!(completed(&all)?.get("spill_uri").is_none());

    let cut = exec_with(&mut rpc, &sid, "ls", json!({"max_output_bytes": 300}))?;
    let sent = record_rows(&cut);
    assert!((1..10).contains(&sent), "{sent} rows: {cut:?}");
    let done = completed(&cut)?;
    assert_eq!(done["truncated"], true, "{cut:?}");
    let uri = done["spill_uri"].as_str().ok_or("spill_uri")?;
    let spilled = std::fs::read_to_string(uri.trim_start_matches("spill://"))?;
    assert_eq!(spilled.lines().count(), 10, "{spilled}");

    let text = exec_with(
        &mut rpc,
        &sid,
        "echo 0123456789",
        json!({"max_output_bytes": 4}),
    )?;
    assert_eq!(stream(&text, "stdout"), "0123", "{text:?}");
    let done = completed(&text)?;
    assert_eq!(done["truncated"], true, "{text:?}");
    let uri = done["spill_uri"].as_str().ok_or("spill_uri")?;
    assert!(uri.ends_with(".log"), "{uri}");
    assert_eq!(
        std::fs::read_to_string(uri.trim_start_matches("spill://"))?,
        "0123456789\n"
    );
    Ok(())
}

#[test]
fn a_stream_rule_stops_output_where_it_matches_and_fails_the_exec() -> Test {
    let dir = Scratch::new("rpc-rules")?;
    for n in 1..=10 {
        std::fs::write(dir.join(format!("f{n:02}")), "")?;
    }
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let rule = json!({"stream_rules": [{"name": "stop", "pattern": "f05"}]});
    let rows = exec_with(&mut rpc, &sid, "ls", rule.clone())?;
    assert!(mentions(&rows, "rule_triggered"), "{rows:?}");
    assert_eq!(record_rows(&rows), 4, "{rows:?}");
    assert_eq!(completed(&rows)?["exit_code"], 1, "{rows:?}");

    let lines = exec_with(&mut rpc, &sid, "echo a; echo f05; echo b", rule)?;
    assert!(mentions(&lines, "rule_triggered"), "{lines:?}");
    assert_eq!(stream(&lines, "stdout"), "", "{lines:?}");
    assert_eq!(completed(&lines)?["exit_code"], 1, "{lines:?}");

    let keep =
        json!({"stream_rules": [{"name": "note", "pattern": "f05", "abort_on_match": false}]});
    let rows = exec_with(&mut rpc, &sid, "ls", keep)?;
    assert!(mentions(&rows, "rule_triggered"), "{rows:?}");
    assert_eq!(record_rows(&rows), 10, "{rows:?}");
    assert_eq!(completed(&rows)?["exit_code"], 0, "{rows:?}");
    Ok(())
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

#[test]
fn an_exec_without_a_policy_inherits_the_ceiling_and_can_only_narrow_it() -> Test {
    let dir = Scratch::new("rpc-ceiling")?;
    let inside = dir.join("box");
    std::fs::create_dir(&inside)?;
    let outside = dir.join("outside");
    let mut rpc = RpcClient::start(&dir)?;
    pinned(
        &mut rpc,
        &dir,
        "pinned",
        json!({"writable_paths": [inside]}),
    )?;
    let write_outside = format!("echo x > {}", outside.display());
    for (label, extra) in [
        ("no policy", json!({})),
        ("empty policy", json!({"policy": {}})),
        (
            "wider roots",
            json!({"policy": {"writable_paths": [dir.to_path_buf()]}}),
        ),
        (
            "relative escape",
            json!({"policy": {"writable_paths": [inside.join("..")]}}),
        ),
    ] {
        let events = exec_with(&mut rpc, "pinned", &write_outside, extra)?;
        assert!(blocked(&events), "{label}: {events:?}");
        assert!(!outside.exists(), "{label} wrote outside the ceiling");
    }
    let external = exec_with(
        &mut rpc,
        "pinned",
        &format!("/usr/bin/touch {}", outside.display()),
        json!({}),
    )?;
    assert_ne!(completed(&external)?["exit_code"], 0, "{external:?}");
    assert!(!outside.exists(), "an external child left the ceiling");
    let kept = exec_with(&mut rpc, "pinned", "echo x > box/ok", json!({}))?;
    assert!(!blocked(&kept), "{kept:?}");
    assert!(inside.join("ok").exists());
    let narrowed = exec_with(
        &mut rpc,
        "pinned",
        "echo x > box/no",
        json!({"policy": {"dry_run": true}}),
    )?;
    assert!(blocked(&narrowed), "{narrowed:?}");
    assert!(!inside.join("no").exists());
    let deeper = exec_with(
        &mut rpc,
        "pinned",
        "echo x > box/elsewhere",
        json!({"policy": {"writable_paths": [inside.join("deep")]}}),
    )?;
    assert!(blocked(&deeper), "{deeper:?}");
    assert!(!inside.join("elsewhere").exists());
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

#[test]
fn a_session_created_with_a_policy_and_its_forks_keep_that_ceiling() -> Test {
    let dir = Scratch::new("rpc-ceiling-create")?;
    let outside = dir.join("outside");
    let mut rpc = RpcClient::start(&dir)?;
    let created = rpc.request("session.create", json!({"policy": {"dry_run": true}}))?;
    let sid = created
        .last()
        .and_then(|v| v["result"]["session_id"].as_str())
        .ok_or("session.create reply")?
        .to_string();
    let forked = rpc.request("session.fork", json!({"session_id": sid}))?;
    let child = forked
        .last()
        .and_then(|v| v["result"]["session_id"].as_str())
        .ok_or("session.fork reply")?
        .to_string();
    for session in [&sid, &child] {
        for extra in [json!({}), json!({"policy": {"dry_run": false}})] {
            let events = exec_with(
                &mut rpc,
                session,
                &format!("echo x > {}", outside.display()),
                extra,
            )?;
            assert!(blocked(&events), "{session}: {events:?}");
            assert!(!outside.exists());
        }
    }
    Ok(())
}

#[test]
fn unknown_fields_in_params_or_policy_are_errors_and_nothing_runs() -> Test {
    let dir = Scratch::new("rpc-unknown")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    for (label, extra) in [
        ("policy typo", json!({"policy": {"dry-run": true}})),
        (
            "policy path typo",
            json!({"policy": {"writable_path": [dir.to_path_buf()]}}),
        ),
        ("param typo", json!({"policies": {"dry_run": true}})),
    ] {
        let events = exec_with(&mut rpc, &sid, "echo x > ran", extra)?;
        assert!(mentions(&events, "E_RPC_PARAMS"), "{label}: {events:?}");
        assert!(!dir.join("ran").exists(), "{label} still ran");
    }
    let fork = rpc.request("session.fork", json!({"session_id": sid, "isolatd": true}))?;
    assert!(mentions(&fork, "E_RPC_PARAMS"), "{fork:?}");
    Ok(())
}

#[test]
fn attach_never_runs_locally_when_a_policy_variable_is_set_and_the_server_is_gone() -> Test {
    let dir = Scratch::new("attach-closed")?;
    let dead = dir.join("none.sock");
    for (var, value) in [
        ("KOA_DRY_RUN", "1"),
        ("KOA_WRITABLE_PATHS", "/nonexistent"),
        ("KOA_ALLOW_NETWORK", "0"),
        ("KOA_TIMEOUT_MS", "5000"),
        ("KOA_MAX_OUTPUT_BYTES", "100"),
    ] {
        let run = koa_with(
            &dir,
            "echo x > f",
            &[("KOA_SOCK", dead.as_os_str()), (var, value.as_ref())],
        )?;
        assert_eq!(run.code, 2, "{var}: {}", run.stderr);
        assert!(!dir.join("f").exists(), "{var} ran the command unconfined");
        let unset = koa_with(&dir, "echo x > f", &[(var, value.as_ref())])?;
        assert_eq!(unset.code, 2, "{var} without a socket: {}", unset.stderr);
        assert!(
            !dir.join("f").exists(),
            "{var} without a socket ran locally"
        );
    }
    let plain = koa_with(&dir, "echo fallback", &[("KOA_SOCK", dead.as_os_str())])?;
    assert_eq!((plain.code, plain.stdout.as_str()), (0, "fallback\n"));
    Ok(())
}

#[test]
fn attach_rejects_unparsable_policy_values_even_with_a_live_server() -> Test {
    let dir = Scratch::new("attach-strict")?;
    let (_server, sock) = serve(&dir)?;
    wait_socket(&sock, REPLY_TIMEOUT)?;
    for (var, value) in [
        ("KOA_DRY_RUN", "y"),
        ("KOA_ALLOW_NETWORK", "deny"),
        ("KOA_TIMEOUT_MS", "30s"),
        ("KOA_MAX_OUTPUT_BYTES", "1M"),
    ] {
        let run = koa_with(
            &dir,
            "echo x > f",
            &[("KOA_SOCK", sock.as_os_str()), (var, value.as_ref())],
        )?;
        assert_eq!(run.code, 2, "{var}={value}: {}", run.stderr);
        assert!(run.stderr.contains(var), "{var}: {}", run.stderr);
        assert!(!dir.join("f").exists(), "{var}={value} ran the command");
    }
    Ok(())
}

#[test]
fn attach_to_a_busy_session_with_a_policy_fails_instead_of_running_locally() -> Test {
    let dir = Scratch::new("attach-busy")?;
    let (_server, sock) = serve(&dir)?;
    let mut holder = peer(&sock)?;
    holder.send(&json!({"id": 1, "method": "exec", "params": {
        "session_id": "held", "command": "sleep 3", "auto_create": true}}))?;
    holder.until_mentions("process_spawned")?;
    let held = std::ffi::OsStr::new("held");
    let run = koa_with(
        &dir,
        "echo x > f",
        &[
            ("KOA_SOCK", sock.as_os_str()),
            ("KOA_SESSION", held),
            ("KOA_DRY_RUN", "1".as_ref()),
        ],
    )?;
    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(
        !dir.join("f").exists(),
        "a busy session ran the command unconfined"
    );
    let run = koa_with(
        &dir,
        "echo local",
        &[("KOA_SOCK", sock.as_os_str()), ("KOA_SESSION", held)],
    )?;
    assert_eq!(
        (run.code, run.stdout.as_str()),
        (0, "local\n"),
        "{}",
        run.stderr
    );
    Ok(())
}

fn fake_server(
    sock: &std::path::Path,
    reply: &'static str,
) -> Result<std::thread::JoinHandle<()>, Box<dyn std::error::Error>> {
    let listener = std::os::unix::net::UnixListener::bind(sock)?;
    Ok(std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut line = String::new();
            let _ = BufReader::new(stream.try_clone().unwrap_or_else(|_| unreachable!()))
                .read_line(&mut line);
            let _ = stream.write_all(reply.as_bytes());
        }
    }))
}

#[test]
fn a_completed_event_without_an_exit_code_is_an_error_for_the_client() -> Test {
    let dir = Scratch::new("attach-exit")?;
    let sock = dir.join("fake.sock");
    let server = fake_server(&sock, "{\"event\":\"completed\",\"id\":1}\n")?;
    let run = koa_with(&dir, "echo x", &[("KOA_SOCK", sock.as_os_str())])?;
    server.join().map_err(|_| "fake server panicked")?;
    assert_ne!(run.code, 0, "{}", run.stderr);
    assert!(run.stderr.contains("exit_code"), "{}", run.stderr);
    Ok(())
}

#[test]
fn a_server_that_dies_after_accepting_the_command_never_causes_a_second_local_run() -> Test {
    let dir = Scratch::new("attach-double")?;
    let sock = dir.join("fake.sock");
    let spawned = "{\"event\":\"process_spawned\",\"id\":1,\"pid\":1,\"argv\":[],\"cwd\":\"/\"}\n";
    let server = fake_server(&sock, spawned)?;
    let run = koa_with(&dir, "echo x > marker", &[("KOA_SOCK", sock.as_os_str())])?;
    server.join().map_err(|_| "fake server panicked")?;
    assert_ne!(run.code, 0, "{}", run.stderr);
    assert!(
        !dir.join("marker").exists(),
        "the command ran a second time locally"
    );
    Ok(())
}

#[test]
fn a_server_never_unlinks_a_non_socket_at_its_path() -> Test {
    let dir = Scratch::new("sock-file")?;
    let sock = dir.join("koa.sock");
    std::fs::write(&sock, "precious")?;
    let run = server_run(&dir, &sock)?;
    assert!(
        run.code != 0 && run.code != 124,
        "{} {}",
        run.code,
        run.stderr
    );
    assert_eq!(std::fs::read_to_string(&sock)?, "precious");
    Ok(())
}

#[test]
fn a_stale_socket_file_is_replaced() -> Test {
    let dir = Scratch::new("sock-stale")?;
    let sock = dir.join("koa.sock");
    drop(std::os::unix::net::UnixListener::bind(&sock)?);
    let (_server, sock) = serve(&dir)?;
    peer(&sock)?.create_session()?;
    Ok(())
}

#[test]
fn a_shared_directory_is_refused_for_the_socket() -> Test {
    use std::os::unix::fs::PermissionsExt;
    let shared = Scratch::new("sock-shared")?;
    std::fs::set_permissions(&*shared, std::fs::Permissions::from_mode(0o755))?;
    let run = server_run(&shared, &shared.join("koa.sock"))?;
    assert!(
        run.code != 0 && run.code != 124,
        "{} {}",
        run.code,
        run.stderr
    );
    assert!(!shared.join("koa.sock").exists());
    Ok(())
}

#[test]
fn a_confined_command_cannot_attach_to_the_socket_of_the_server_that_runs_it() -> Test {
    let dir = Scratch::new("sock-confined")?;
    let boxed = dir.join("box");
    std::fs::create_dir(&boxed)?;
    let (_server, sock) = serve(&dir)?;
    let abi = peer(&sock)?.call(1, json!({"id": 1, "method": "session.create"}))?;
    let abi = abi.last().ok_or("session.create reply")?;
    if abi["result"]["landlock_abi"].as_u64().unwrap_or(0) < 9 {
        eprintln!("skipped: the kernel has no Landlock unix socket scope (ABI 9)");
        return Ok(());
    }
    let escaped = dir.join("escaped");
    let nested = format!(
        "/usr/bin/env KOA_SESSION=x KOA_SOCK={} {KOA} -c 'touch {}'",
        sock.display(),
        escaped.display()
    );
    let run = koa_with(
        &dir,
        &nested,
        &[
            ("KOA_SOCK", sock.as_os_str()),
            ("KOA_WRITABLE_PATHS", boxed.as_os_str()),
        ],
    )?;
    assert!(
        !escaped.exists(),
        "the confined command escaped: {}",
        run.stderr
    );
    Ok(())
}

#[test]
fn admitting_a_large_exec_never_holds_the_registry_against_other_sessions() -> Test {
    let dir = Scratch::new("rpc-admission")?;
    let (_server, sock) = serve(&dir)?;
    let mut a = peer(&sock)?;
    let mut b = peer(&sock)?;
    let busy = a.create_session()?;
    let idle = b.create_session()?;
    a.send(&json!({"id": 2, "method": "exec", "params": {
        "session_id": busy,
        "command": "echo {1..1000000}",
        "policy": {"dry_run": true},
    }}))?;
    std::thread::sleep(Duration::from_millis(50));
    let start = Instant::now();
    let snapshot = b.call(
        3,
        json!({"id": 3, "method": "session.snapshot", "params": {"session_id": idle}}),
    )?;
    assert!(
        start.elapsed() < Duration::from_millis(400),
        "another session waited {:?} while a request was being admitted",
        start.elapsed()
    );
    assert!(
        snapshot
            .last()
            .is_some_and(|e| e.to_string().contains("snapshot")),
        "{snapshot:?}"
    );
    Ok(())
}

#[test]
fn a_confined_child_never_receives_the_socket_path() -> Test {
    let dir = Scratch::new("rpc-sock-env")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let shown =
        |policy: Value, rpc: &mut RpcClient| -> Result<String, Box<dyn std::error::Error>> {
            let events = exec_with_policy(rpc, &sid, "KOA_SOCK=/run/leak /usr/bin/env", policy)?;
            Ok(stream(&events, "stdout"))
        };
    assert!(shown(json!({"allow_network": false}), &mut rpc)?.contains("PATH="));
    assert!(!shown(json!({"allow_network": false}), &mut rpc)?.contains("KOA_SOCK"));
    assert!(shown(json!({}), &mut rpc)?.contains("KOA_SOCK=/run/leak"));
    Ok(())
}

#[test]
fn an_invocation_that_cannot_attach_refuses_to_run_when_a_policy_variable_is_set() -> Test {
    let dir = Scratch::new("attach-unattachable")?;
    std::fs::write(dir.join("s.sh"), "echo x > f\n")?;
    let cases: [(&[&str], &str); 10] = [
        (&["-e", "-c", "echo x > f"], ""),
        (&["-u", "-c", "echo x > f"], ""),
        (&["-f", "-c", "echo x > f"], ""),
        (&["-o", "pipefail", "-c", "echo x > f"], ""),
        (&["-c", "echo x > f", "name"], ""),
        (&["-c", "echo x > f", "name", "arg"], ""),
        (&["--tsp", "-c", "echo x > f"], ""),
        (&["s.sh"], ""),
        (&["-s"], "echo x > f\n"),
        (&[], "echo x > f\n"),
    ];
    for (args, stdin) in cases {
        let run = koa_args(&dir, args, stdin, &[("KOA_DRY_RUN", "1".as_ref())])?;
        assert_eq!(run.code, 2, "{args:?}: {}", run.stderr);
        assert!(
            run.stderr.contains("KOA_DRY_RUN"),
            "{args:?}: {}",
            run.stderr
        );
        assert!(!dir.join("f").exists(), "{args:?} ran unconfined");
    }
    let free = koa_args(&dir, &["-e", "-c", "echo ok"], "", &[])?;
    assert_eq!((free.code, free.stdout.as_str()), (0, "ok\n"));
    let parse_only = koa_args(&dir, &["-n", "s.sh"], "", &[("KOA_DRY_RUN", "1".as_ref())])?;
    assert_eq!(parse_only.code, 0, "{}", parse_only.stderr);
    Ok(())
}

#[test]
fn a_policy_variable_that_is_set_but_empty_or_unusable_is_an_error() -> Test {
    use std::os::unix::ffi::OsStrExt;
    let dir = Scratch::new("attach-empty")?;
    let (_server, sock) = serve(&dir)?;
    wait_socket(&sock, REPLY_TIMEOUT)?;
    let not_utf8 = std::ffi::OsStr::from_bytes(b"\xff");
    for (var, value) in [
        ("KOA_DRY_RUN", std::ffi::OsStr::new("")),
        ("KOA_ALLOW_NETWORK", std::ffi::OsStr::new("")),
        ("KOA_TIMEOUT_MS", std::ffi::OsStr::new("")),
        ("KOA_MAX_OUTPUT_BYTES", std::ffi::OsStr::new("")),
        ("KOA_WRITABLE_PATHS", std::ffi::OsStr::new("")),
        ("KOA_WRITABLE_PATHS", std::ffi::OsStr::new(":")),
        ("KOA_WRITABLE_PATHS", std::ffi::OsStr::new("::")),
        ("KOA_DRY_RUN", not_utf8),
    ] {
        for socket in [Some(sock.as_os_str()), None] {
            let mut env = vec![(var, value)];
            if let Some(socket) = socket {
                env.push(("KOA_SOCK", socket));
            }
            let run = koa_with(&dir, "echo x > f", &env)?;
            assert_eq!(run.code, 2, "{var}={value:?} {socket:?}: {}", run.stderr);
            assert!(run.stderr.contains(var), "{var}: {}", run.stderr);
            assert!(!dir.join("f").exists(), "{var}={value:?} ran the command");
        }
    }
    Ok(())
}

fn snapshot_of(rpc: &mut RpcClient, sid: &str) -> Result<String, Box<dyn std::error::Error>> {
    let reply = rpc.request("session.snapshot", json!({"session_id": sid}))?;
    Ok(reply
        .last()
        .and_then(|v| v["result"]["snapshot"].as_str())
        .ok_or("snapshot reply")?
        .to_string())
}

#[test]
fn restoring_a_snapshot_with_a_policy_pins_the_ceiling() -> Test {
    let dir = Scratch::new("rpc-restore")?;
    let outside = dir.join("outside");
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let snapshot = snapshot_of(&mut rpc, &sid)?;
    let restored = rpc.request(
        "session.restore",
        json!({"snapshot": snapshot, "policy": {"dry_run": true}}),
    )?;
    let pinned_id = restored
        .last()
        .and_then(|v| v["result"]["session_id"].as_str())
        .ok_or_else(|| format!("session.restore reply: {restored:?}"))?
        .to_string();
    for extra in [json!({}), json!({"policy": {"dry_run": false}})] {
        let events = exec_with(
            &mut rpc,
            &pinned_id,
            &format!("echo x > {}", outside.display()),
            extra,
        )?;
        assert!(blocked(&events), "{events:?}");
        assert!(!outside.exists());
    }
    let again = snapshot_of(&mut rpc, &sid)?;
    let unpinned = rpc.request("session.restore", json!({"snapshot": again}))?;
    assert!(mentions(&unpinned, "session_id"), "{unpinned:?}");
    Ok(())
}

#[test]
fn a_new_session_never_takes_over_an_id_a_client_already_holds() -> Test {
    let dir = Scratch::new("rpc-id-reuse")?;
    let (_server, sock) = serve(&dir)?;
    let mut squatter = peer(&sock)?;
    squatter.send(&json!({"id": 1, "method": "exec", "params": {
        "session_id": "sess-1", "command": "sleep 1; echo old", "auto_create": true}}))?;
    squatter.until_mentions("process_spawned")?;
    let mut victim = peer(&sock)?;
    let created = victim.call(
        1,
        json!({"id": 1, "method": "session.create", "params": {"policy": {"dry_run": true}}}),
    )?;
    let created = created.last().ok_or("session.create reply")?;
    let sid = created["result"]["session_id"]
        .as_str()
        .ok_or("session id")?;
    assert_ne!(sid, "sess-1", "a client-held id was handed out again");
    let old = squatter.until_done(1)?;
    assert!(mentions(&old, "old"), "{old:?}");
    let events = victim.call(
        2,
        json!({"id": 2, "method": "exec", "params": {"session_id": sid, "command": "echo x > f"}}),
    )?;
    assert!(
        mentions(&events, "policy_blocked"),
        "the pinned session lost its ceiling: {events:?}"
    );
    assert!(!dir.join("f").exists());
    Ok(())
}

#[test]
fn a_writable_root_that_cannot_be_resolved_is_refused() -> Test {
    let dir = Scratch::new("rpc-unresolved-root")?;
    let inside = dir.join("box");
    std::fs::create_dir(&inside)?;
    let outside = Scratch::new("rpc-unresolved-outside")?;
    let mut rpc = RpcClient::start(&dir)?;
    for (label, cwd, root) in [
        ("absolute origin", dir.to_path_buf(), "missing/.."),
        ("relative origin", ".".into(), "missing/.."),
    ] {
        let sid = format!("fresh-{label}");
        let created = exec_with(
            &mut rpc,
            &sid,
            &format!("echo x > {}", outside.join("escaped").display()),
            json!({"auto_create": true, "initial_cwd": cwd, "policy": {"writable_paths": [root]}}),
        )?;
        assert!(
            !outside.join("escaped").exists(),
            "{label}: wrote outside the root: {created:?}"
        );
        assert!(mentions(&created, "E_POLICY"), "{label}: {created:?}");
        let again = exec_with(&mut rpc, &sid, "true", json!({}))?;
        assert!(
            mentions(&again, "E_SESSION_NOT_FOUND"),
            "{label} left a session behind: {again:?}"
        );
    }
    pinned(&mut rpc, &dir, "boxed", json!({"writable_paths": [inside]}))?;
    let narrowed = exec_with(
        &mut rpc,
        "boxed",
        "echo x > box/ok",
        json!({"policy": {"writable_paths": ["box/missing/.."]}}),
    )?;
    assert!(blocked(&narrowed), "{narrowed:?}");
    Ok(())
}

#[test]
fn a_path_is_claimed_by_one_server_even_after_its_socket_file_is_removed() -> Test {
    let dir = Scratch::new("sock-claim")?;
    let (_server, sock) = serve(&dir)?;
    wait_socket(&sock, REPLY_TIMEOUT)?;
    std::fs::remove_file(&sock)?;
    let run = server_run(&dir, &sock)?;
    assert!(
        run.code != 0 && run.code != 124,
        "a second server claimed the path of a running one: {} {}",
        run.code,
        run.stderr
    );
    Ok(())
}

#[test]
fn a_server_survives_running_out_of_descriptors() -> Test {
    let dir = Scratch::new("rpc-emfile")?;
    let sock = dir.join("koa.sock");
    let server = KillOnDrop(
        hermetic("sh", &dir)
            .arg("-c")
            .arg(format!(
                "ulimit -n 40; exec {KOA} --socket {}",
                sock.display()
            ))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    wait_socket(&sock, REPLY_TIMEOUT)?;
    let held: Vec<UnixStream> = (0..60)
        .filter_map(|_| UnixStream::connect(&sock).ok())
        .collect();
    std::thread::sleep(Duration::from_millis(300));
    drop(held);
    std::thread::sleep(Duration::from_millis(300));
    let mut server = server;
    assert!(
        server.0.try_wait()?.is_none(),
        "the server exited when it ran out of descriptors"
    );
    peer(&sock)?.create_session()?;
    Ok(())
}

#[test]
fn connections_beyond_the_cap_are_closed_and_the_cap_frees_up() -> Test {
    const CAP: usize = 64;
    let dir = Scratch::new("rpc-cap")?;
    let (_server, sock) = serve(&dir)?;
    let mut held = Vec::new();
    for n in 0..CAP {
        let mut client = peer(&sock)?;
        client
            .create_session()
            .map_err(|e| format!("connection {n}: {e}"))?;
        held.push(client);
    }
    let mut extra = peer(&sock)?;
    let _ = extra.send(&json!({"id": 1, "method": "session.create"}));
    let line = extra.read_line();
    assert!(
        line.is_none(),
        "connection {} was served: {line:?}",
        CAP + 1
    );
    held.pop();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut again = peer(&sock)?;
        if again.create_session().is_ok() {
            return Ok(());
        }
        assert!(Instant::now() < deadline, "the cap never freed up");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn attach_refuses_a_socket_served_by_another_user() -> Test {
    let other = std::path::Path::new("/run/dbus/system_bus_socket");
    if !other.exists() {
        eprintln!(
            "skipped: no socket owned by another user at {}",
            other.display()
        );
        return Ok(());
    }
    let dir = Scratch::new("attach-peer")?;
    let run = koa_with(
        &dir,
        "echo x > f",
        &[
            ("KOA_SOCK", other.as_os_str()),
            ("KOA_DRY_RUN", "1".as_ref()),
        ],
    )?;
    assert_eq!(run.code, 2, "{}", run.stderr);
    assert!(run.stderr.contains("uid"), "{}", run.stderr);
    Ok(())
}

#[test]
fn a_secret_is_redacted_before_the_output_is_cut_and_before_it_spills() -> Test {
    let dir = Scratch::new("rpc-cut-secret")?;
    let (mut rpc, sid) = tainted_session(&dir)?;
    let cut = exec_with(
        &mut rpc,
        &sid,
        "echo $API_TOKEN",
        json!({"max_output_bytes": 8}),
    )?;
    assert!(!mentions(&cut, "sk-live"), "{cut:?}");
    let spill = completed(&cut)?["spill_uri"].as_str().ok_or("spill_uri")?;
    let spilled = std::fs::read_to_string(spill.trim_start_matches("spill://"))?;
    assert_eq!(spilled, "[REDACTED]\n");

    let rows = exec_with(&mut rpc, &sid, "env", json!({"max_output_bytes": 100}))?;
    let spill = completed(&rows)?["spill_uri"].as_str().ok_or("spill_uri")?;
    let spilled = std::fs::read_to_string(spill.trim_start_matches("spill://"))?;
    assert!(!spilled.contains(SECRET), "{spilled}");
    assert!(spilled.contains("[REDACTED]"), "{spilled}");
    Ok(())
}

#[test]
fn a_spill_is_private_to_its_owner() -> Test {
    use std::os::unix::fs::MetadataExt;
    let dir = Scratch::new("rpc-spill-mode")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let events = exec_with(
        &mut rpc,
        &sid,
        "echo 0123456789",
        json!({"max_output_bytes": 4}),
    )?;
    let uri = completed(&events)?["spill_uri"]
        .as_str()
        .ok_or("spill_uri")?;
    let path = std::path::Path::new(uri.trim_start_matches("spill://"));
    assert_eq!(std::fs::metadata(path)?.mode() & 0o777, 0o600, "{uri}");
    let parent = std::fs::metadata(path.parent().ok_or("parent")?)?;
    assert_eq!(parent.mode() & 0o777, 0o700, "{uri}");
    assert_eq!(parent.uid(), std::fs::metadata(path)?.uid());
    let umask_zero = exec_with(
        &mut rpc,
        &sid,
        "umask 0; echo 0123456789",
        json!({"max_output_bytes": 4}),
    )?;
    let uri = completed(&umask_zero)?["spill_uri"]
        .as_str()
        .ok_or("spill_uri")?;
    let path = std::path::Path::new(uri.trim_start_matches("spill://"));
    assert_eq!(std::fs::metadata(path)?.mode() & 0o777, 0o600, "{uri}");
    Ok(())
}

fn tainted_session_with(
    dir: &std::path::Path,
    exports: &str,
) -> Result<(RpcClient, String), Box<dyn std::error::Error>> {
    let (mut rpc, sid) = RpcClient::session(dir)?;
    rpc.exec(
        &sid,
        &format!("{exports}; curl --version >/dev/null 2>&1"),
        None,
    )?;
    Ok((rpc, sid))
}

#[test]
fn a_policy_blocked_reason_does_not_echo_a_secret() -> Test {
    let dir = Scratch::new("rpc-secret-blocked")?;
    let (mut rpc, sid) = tainted_session(&dir)?;
    let policy = json!({"writable_paths": [dir.join("only-here").to_string_lossy()]});
    let blocked = exec_with_policy(&mut rpc, &sid, "touch \"$API_TOKEN\"", policy.clone())?;
    assert!(mentions(&blocked, "policy_blocked"), "{blocked:?}");
    assert!(!mentions(&blocked, SECRET), "{blocked:?}");
    let redirected = exec_with_policy(&mut rpc, &sid, ": > \"$API_TOKEN\"", policy)?;
    assert!(mentions(&redirected, "policy_blocked"), "{redirected:?}");
    assert!(!mentions(&redirected, SECRET), "{redirected:?}");
    Ok(())
}

#[test]
fn a_short_row_secret_ending_in_a_newline_keeps_the_row_framing() -> Test {
    let dir = Scratch::new("rpc-secret-framing")?;
    let (mut rpc, sid) = tainted_session_with(&dir, "export ROW_KEY=$'zqx\\nwvu\\ncte\\nvrk\\n'")?;
    for format in ["text", "compact"] {
        let table = exec_with(
            &mut rpc,
            &sid,
            "printf '%safter\\n' \"$ROW_KEY\" | from lines",
            json!({"format": format}),
        )?;
        let out = stream(
            &table,
            if format == "text" {
                "stdout"
            } else {
                "compact"
            },
        );
        assert!(!out.contains("wvu"), "{format}: {out:?}");
        assert!(out.contains("[REDACTED]\nafter\n"), "{format}: {out:?}");
    }
    Ok(())
}

#[test]
fn a_secret_ending_in_a_newline_leaves_the_next_output_on_its_own_row() -> Test {
    let dir = Scratch::new("rpc-secret-bytes-framing")?;
    let (mut rpc, sid) = tainted_session_with(&dir, "export K_KEY=$'zqx\\nwvu\\ncte\\nvrk\\n'")?;
    for format in ["text", "compact"] {
        let bytes = exec_with(
            &mut rpc,
            &sid,
            "printf '%s' \"$K_KEY\"; echo after",
            json!({"format": format}),
        )?;
        assert_eq!(stream(&bytes, "stdout"), "[REDACTED]\nafter\n", "{format}");
    }
    Ok(())
}

#[test]
fn a_secret_starting_with_a_newline_keeps_the_row_before_it() -> Test {
    let dir = Scratch::new("rpc-secret-lead")?;
    let (mut rpc, sid) = tainted_session_with(&dir, "export L_KEY=$'\\nzqx\\nwvu\\ncte\\nvrk'")?;
    for format in ["text", "compact"] {
        let table = exec_with(
            &mut rpc,
            &sid,
            "printf '%s\\n' \"$L_KEY\" | from lines | where line != \"\"",
            json!({"format": format}),
        )?;
        let out = stream(
            &table,
            if format == "text" {
                "stdout"
            } else {
                "compact"
            },
        );
        assert!(!out.contains("wvu"), "{format}: {out:?}");
        assert!(out.contains("\n[REDACTED]\n"), "{format}: {out:?}");
    }
    Ok(())
}

#[test]
fn the_short_lines_of_a_mixed_secret_are_masked_in_text_and_compact() -> Test {
    let dir = Scratch::new("rpc-secret-mixed")?;
    let (mut rpc, sid) = tainted_session_with(&dir, "export M_KEY=$'usr\\nLongPassword123\\nok'")?;
    for format in ["text", "compact"] {
        let table = exec_with(
            &mut rpc,
            &sid,
            "printf '%s\\n' \"$M_KEY\" | from lines",
            json!({"format": format}),
        )?;
        let out = stream(
            &table,
            if format == "text" {
                "stdout"
            } else {
                "compact"
            },
        );
        assert!(!out.contains("usr"), "{format}: {out:?}");
        assert!(out.contains("[REDACTED]"), "{format}: {out:?}");
    }
    Ok(())
}

#[test]
fn a_secret_that_parses_as_a_number_is_redacted() -> Test {
    let dir = Scratch::new("rpc-secret-number")?;
    let (mut rpc, sid) = tainted_session_with(&dir, "export DB_PASSWORD=48151623")?;
    for format in ["json", "text", "compact"] {
        let table = exec_with(
            &mut rpc,
            &sid,
            "printf 'a\\n%s\\n' \"$DB_PASSWORD\" | from csv",
            json!({"format": format}),
        )?;
        assert!(!mentions(&table, "48151623"), "{format}: {table:?}");
    }
    Ok(())
}

#[test]
fn a_secret_unset_before_the_taint_is_still_redacted_from_the_server_environment() -> Test {
    let dir = Scratch::new("rpc-process-env")?;
    let (mut rpc, sid) =
        RpcClient::session_with_env(&dir, &[("API_TOKEN", std::ffi::OsStr::new(SECRET))])?;
    rpc.exec(&sid, "unset API_TOKEN", None)?;
    rpc.exec(&sid, "curl --version >/dev/null 2>&1", None)?;
    let monitor = rpc.pid();
    let environ = rpc.exec(&sid, &format!("cat /proc/{monitor}/environ"), None)?;
    assert!(mentions(&environ, "API_TOKEN="), "{environ:?}");
    assert!(!mentions(&environ, SECRET), "{environ:?}");
    Ok(())
}

#[test]
fn server_environment_secrets_with_odd_names_or_bytes_are_redacted() -> Test {
    use std::os::unix::ffi::OsStrExt;
    let dir = Scratch::new("rpc-process-env-odd")?;
    let (mut rpc, sid) = RpcClient::session_with_env(
        &dir,
        &[
            ("my-svc_TOKEN", std::ffi::OsStr::new("svc-secret-value")),
            (
                "RAW_TOKEN",
                std::ffi::OsStr::from_bytes(b"\xffraw-secret-bytes"),
            ),
        ],
    )?;
    rpc.exec(&sid, "curl --version >/dev/null 2>&1", None)?;
    let monitor = rpc.pid();
    let out = rpc.exec(
        &sid,
        &format!("cat /proc/{monitor}/environ; /usr/bin/printenv my-svc_TOKEN"),
        None,
    )?;
    assert!(mentions(&out, "RAW_TOKEN="), "{out:?}");
    assert!(!mentions(&out, "svc-secret-value"), "{out:?}");
    assert!(!mentions(&out, "raw-secret-bytes"), "{out:?}");
    Ok(())
}

#[test]
fn the_remembered_secrets_are_bounded_and_the_oldest_are_forgotten_first() -> Test {
    let dir = Scratch::new("rpc-secret-bound")?;
    let (mut rpc, sid) = tainted_session(&dir)?;
    let loop_over = |body: &str| format!("i=0; while [ $i -lt 300 ]; do {body}; i=$((i+1)); done");
    rpc.exec(&sid, &loop_over("export A${i}_TOKEN=aaaa-value-$i"), None)?;
    rpc.exec(
        &sid,
        &loop_over("unset A${i}_TOKEN; export B${i}_TOKEN=bbbb-value-$i"),
        None,
    )?;
    rpc.exec(&sid, &loop_over("unset B${i}_TOKEN"), None)?;
    let out = rpc.exec(&sid, "echo aaaa-value-0 bbbb-value-299", None)?;
    assert_eq!(
        stream(&out, "stdout"),
        "aaaa-value-0 [REDACTED]\n",
        "{out:?}"
    );
    Ok(())
}

#[test]
fn invalid_utf8_on_stdio_is_a_protocol_error_and_not_an_exit() -> Test {
    let dir = Scratch::new("rpc-utf8")?;
    let mut child = spawn_rpc(&dir, &[])?;
    let mut stdin = child.0.stdin.take().ok_or("stdin")?;
    let mut lines = BufReader::new(child.0.stdout.take().ok_or("stdout")?).lines();
    stdin.write_all(b"\xff\xfe{\n")?;
    stdin.write_all(b"{\"id\":7,\"method\":\"session.create\"}\n")?;
    stdin.flush()?;

    let refused: Value = serde_json::from_str(&lines.next().ok_or("no reply")??)?;
    assert_eq!(refused["error"]["code"], "E_RPC_PARSE", "{refused}");
    let created: Value = serde_json::from_str(&lines.next().ok_or("server exited")??)?;
    assert_eq!(created["id"], 7, "{created}");
    assert!(created["result"]["session_id"].is_string(), "{created}");
    Ok(())
}

#[test]
fn a_reborn_session_id_keeps_the_ceiling_it_died_with() -> Test {
    let dir = Scratch::new("rpc-rebirth-ceiling")?;
    let allowed = dir.join("allowed");
    let outside = dir.join("outside");
    std::fs::create_dir(&allowed)?;
    std::fs::create_dir(&outside)?;
    let target = outside.join("escaped");
    let mut rpc = RpcClient::start(&dir)?;

    let created = rpc.request(
        "exec",
        json!({
            "session_id": "job-1",
            "command": "true",
            "auto_create": true,
            "policy": { "writable_paths": [allowed] },
        }),
    )?;
    assert!(
        !created.iter().any(|v| v.get("error").is_some()),
        "{created:?}"
    );
    let killed = rpc.request(
        "exec",
        json!({ "session_id": "job-1", "command": "kill -9 $$" }),
    )?;
    assert!(
        killed.last().and_then(|v| v["error"]["code"].as_str()) == Some("E_SESSION_LOST"),
        "{killed:?}"
    );

    let wider = rpc.request(
        "exec",
        json!({
            "session_id": "job-1",
            "command": "true",
            "auto_create": true,
            "policy": { "allow_network": true, "writable_paths": [outside] },
        }),
    )?;
    let wider_msg = wider
        .last()
        .and_then(|v| v["error"]["message"].as_str())
        .unwrap_or_default();
    assert!(
        wider_msg.contains("outside the session's policy"),
        "{wider:?}"
    );

    let reborn = rpc.request(
        "exec",
        json!({
            "session_id": "job-1",
            "command": format!("touch {}", target.display()),
            "auto_create": true,
        }),
    )?;
    assert!(blocked(&reborn), "{reborn:?}");
    assert!(!target.exists());

    let closed = rpc.request("session.close", json!({ "session_id": "job-1" }))?;
    assert!(
        !closed.iter().any(|v| v.get("error").is_some()),
        "{closed:?}"
    );

    let after_close_wider = rpc.request(
        "exec",
        json!({
            "session_id": "job-1",
            "command": "true",
            "auto_create": true,
            "policy": { "allow_network": true, "writable_paths": [outside] },
        }),
    )?;
    let after_close_msg = after_close_wider
        .last()
        .and_then(|v| v["error"]["message"].as_str())
        .unwrap_or_default();
    assert!(
        after_close_msg.contains("outside the session's policy"),
        "{after_close_wider:?}"
    );

    let after_close = rpc.request(
        "exec",
        json!({
            "session_id": "job-1",
            "command": format!("touch {}", target.display()),
            "auto_create": true,
        }),
    )?;
    assert!(blocked(&after_close), "{after_close:?}");
    assert!(!target.exists());
    Ok(())
}

mod heavy {
    use super::*;

    #[test]
    fn a_brace_bomb_fails_only_its_own_request() -> Test {
        let dir = Scratch::new("rpc-brace-bomb")?;
        let (mut rpc, sid) = RpcClient::session(&dir)?;
        rpc.patient();
        let bomb = rpc.exec(&sid, "echo {1..1000000}{1..1000000}", None)?;
        assert_eq!(completed(&bomb)?["exit_code"], 1, "{bomb:?}");
        assert!(stream(&bomb, "stderr").contains("E_EXPANSION"), "{bomb:?}");
        assert_eq!(stream(&bomb, "stdout"), "");

        let next = rpc.exec(&sid, "echo {1..3}", None)?;
        assert_eq!(stream(&next, "stdout"), "1 2 3\n", "{next:?}");
        assert_eq!(completed(&next)?["exit_code"], 0, "{next:?}");
        Ok(())
    }

    fn rss_kib(pid: u32, field: &str) -> Result<u64, Box<dyn std::error::Error>> {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
        let line = status
            .lines()
            .find_map(|l| l.strip_prefix(field))
            .ok_or("status field")?;
        Ok(line
            .trim_start_matches(':')
            .trim()
            .trim_end_matches(" kB")
            .parse()?)
    }

    #[test]
    fn an_oversize_frame_is_refused_without_buffering_it() -> Test {
        let dir = Scratch::new("rpc-frame-cap")?;
        let (server, sock) = serve(&dir)?;
        let mut peer = patient_peer(&sock)?;
        let sid = peer.create_session()?;
        let before = rss_kib(server.0.id(), "VmHWM")?;

        let chunk = vec![b'a'; 1 << 20];
        for _ in 0..64 {
            peer.send_raw_bytes(&chunk)?;
        }
        peer.send_raw("\n")?;
        let line = peer.read_line().ok_or("connection closed")?;
        let refused: Value = serde_json::from_str(&line)?;
        assert_eq!(refused["error"]["code"], "E_RPC_FRAME", "{refused}");

        let after = rss_kib(server.0.id(), "VmHWM")?;
        assert!(
            after.saturating_sub(before) < 40 * 1024,
            "server grew {} KiB for a 64 MiB frame",
            after.saturating_sub(before)
        );

        let events = peer.call(2, exec_request(2, &sid, "echo still-here"))?;
        assert!(mentions(&events, "still-here"), "{events:?}");
        Ok(())
    }

    fn growth_while(
        command: &str,
        dir: &std::path::Path,
    ) -> Result<(Vec<Value>, u64), Box<dyn std::error::Error>> {
        let (server, sock) = serve(dir)?;
        let mut peer = patient_peer(&sock)?;
        let sid = peer.create_session()?;
        let worker = newest_worker_of(server.0.id())?;
        let before = rss_kib(worker, "VmHWM")?;
        let events = peer.call(2, exec_request(2, &sid, command))?;
        let after = rss_kib(worker, "VmHWM")?;
        let again = peer.call(3, exec_request(3, &sid, "echo still-here"))?;
        assert!(mentions(&again, "still-here"), "{again:?}");
        Ok((events, after.saturating_sub(before)))
    }

    fn assert_refused_under(command: &str, dir: &std::path::Path, limit_kib: u64) -> Test {
        let (events, grew) = growth_while(command, dir)?;
        let text = events.iter().map(ToString::to_string).collect::<String>();
        assert!(text.contains("E_EXPANSION"), "{:.300}", text);
        assert!(grew < limit_kib, "worker grew {grew} KiB before refusing");
        Ok(())
    }

    fn assert_refused_cheaply(command: &str, dir: &std::path::Path) -> Test {
        assert_refused_under(command, dir, 300 * 1024)
    }

    #[test]
    fn a_padded_brace_sequence_is_charged_its_width_before_it_is_built() -> Test {
        let dir = Scratch::new("rpc-padded-brace")?;
        let zeros = "0".repeat(800);
        assert_refused_cheaply(&format!("echo {{{zeros}1..100000}} | wc -c"), &dir)
    }

    #[test]
    fn one_command_has_one_brace_budget_across_all_its_words() -> Test {
        let dir = Scratch::new("rpc-brace-words")?;
        for each in ["{1..200000} ".repeat(30), "{1..4194304} ".repeat(3)] {
            assert_refused_cheaply(&format!("echo {each}| wc -c"), &dir)?;
        }
        Ok(())
    }

    #[test]
    fn one_command_has_one_glob_budget_across_brace_words() -> Test {
        let dir = Scratch::new("rpc-brace-glob")?;
        for n in 0..3000 {
            std::fs::write(dir.join(format!("f{n}")), "")?;
        }
        let words = "f*".to_string() + &"{,}".repeat(11);
        assert_refused_cheaply(&format!("echo {words} | wc -c"), &dir)
    }

    #[test]
    fn a_quoted_part_repeated_by_a_brace_is_charged_for_every_copy() -> Test {
        let dir = Scratch::new("rpc-brace-quoted")?;
        let big = "x".repeat(1 << 20);
        assert_refused_under(&format!("echo {{1..500}}'{big}' | wc -c"), &dir, 64 * 1024)
    }

    #[test]
    fn a_variable_repeated_by_a_brace_is_charged_for_its_value() -> Test {
        let dir = Scratch::new("rpc-brace-variable")?;
        assert_refused_under(
            "x=$(printf '%01048576d' 1); echo {1..500}$x | wc -c",
            &dir,
            64 * 1024,
        )
    }

    #[test]
    fn the_stages_of_one_pipeline_share_one_expansion_budget() -> Test {
        let dir = Scratch::new("rpc-pipeline-budget")?;
        let word = "\"".to_string() + &"$x".repeat(32) + "\"";
        let stages = vec![format!("echo {word}"); 20].join(" | ");
        let setup = "x=$(printf '%01048576d' 1)";
        assert_refused_under(&format!("{setup}; {stages} | wc -c"), &dir, 700 * 1024)
    }

    #[test]
    fn nested_command_substitutions_share_one_expansion_budget() -> Test {
        let dir = Scratch::new("rpc-subst-budget")?;
        let sixteen_mib = "\"".to_string() + &"$x".repeat(16) + "\"";
        let mut command = "true".to_string();
        for _ in 0..30 {
            command = format!("true {sixteen_mib} $({command})");
        }
        let setup = "x=$(printf '%01048576d' 1)";
        assert_refused_under(&format!("{setup}; {command}"), &dir, 700 * 1024)
    }

    #[test]
    fn printf_precision_and_total_output_are_bounded_without_aborting_the_server() -> Test {
        let dir = Scratch::new("rpc-printf-bounds")?;
        let wide = "%1073741824s".repeat(8);
        for command in [
            "printf '%.*f' 99999999999 1".to_string(),
            "printf '%.*d' 99999999999 1".to_string(),
            format!("printf '{wide}' a b c d e f g h | wc -c"),
        ] {
            let (events, grew) = growth_while(&command, &dir)?;
            let text = events.iter().map(ToString::to_string).collect::<String>();
            assert!(
                text.contains("over the limit"),
                "`{command}`: {:.300}",
                text
            );
            assert!(grew < 400 * 1024, "`{command}` grew {grew} KiB");
        }
        Ok(())
    }

    #[test]
    fn a_policy_pre_check_that_cannot_expand_a_word_blocks_the_exec() -> Test {
        let dir = Scratch::new("rpc-precheck-overrun")?;
        let (mut rpc, sid) = RpcClient::session(&dir)?;
        rpc.patient();
        for command in [
            "rm victim.txt {1..1000000}{1..1000000}",
            "echo x > {1..1000000}{1..1000000}",
        ] {
            std::fs::write(dir.join("victim.txt"), "keep me\n")?;
            let events = rpc.request(
                "exec",
                json!({"session_id": sid, "command": command, "policy": {"dry_run": true}}),
            )?;
            assert!(
                mentions(&events, "policy_blocked"),
                "`{command}`: {events:?}"
            );
        }
        Ok(())
    }
}

fn status_field(pid: u32, key: &str) -> Result<String, Box<dyn std::error::Error>> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix(key))
        .ok_or_else(|| format!("missing {key} in /proc/{pid}/status"))?;
    Ok(line.trim().to_string())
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

fn kill_pid(pid: u32) {
    let _ = nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(pid as i32),
        nix::sys::signal::Signal::SIGKILL,
    );
}

#[test]
fn a_restricted_workers_process_cannot_gain_privileges() -> Test {
    if !shell_core::probe_landlock_abi().is_some_and(|abi| abi >= 3) {
        eprintln!("skipped: Landlock ABI < 3");
        return Ok(());
    }
    let dir = Scratch::new("rpc-no-new-privs")?;
    let allowed = dir.join("allowed");
    std::fs::create_dir(&allowed)?;
    let mut rpc = RpcClient::start(&dir)?;
    let created = rpc.request(
        "session.create",
        json!({"policy": {"writable_paths": [allowed]}}),
    )?;
    assert!(
        created[0]["result"]["session_id"].is_string(),
        "{created:?}"
    );
    let worker = wait_for_worker_body(rpc.pid())?;
    assert_eq!(status_field(worker, "NoNewPrivs:")?, "1");
    Ok(())
}

#[test]
fn a_restricted_session_still_spills_and_keeps_undo() -> Test {
    if !shell_core::probe_landlock_abi().is_some_and(|abi| abi >= 3) {
        eprintln!("skipped: Landlock ABI < 3");
        return Ok(());
    }
    let dir = Scratch::new("rpc-restricted-spill-undo")?;
    let allowed = dir.join("allowed");
    std::fs::create_dir(&allowed)?;
    let file = allowed.join("note.txt");
    let mut rpc = RpcClient::start_with_env(&dir, &[("XDG_RUNTIME_DIR", "".as_ref())])?;
    let created = rpc.request(
        "session.create",
        json!({"policy": {"writable_paths": [allowed]}}),
    )?;
    let sid = created[0]["result"]["session_id"]
        .as_str()
        .ok_or("session_id")?
        .to_string();

    let spilled = exec_with(
        &mut rpc,
        &sid,
        "echo 01234567890123456789",
        json!({"max_output_bytes": 4}),
    )?;
    let done = completed(&spilled)?;
    let uri = done["spill_uri"].as_str().ok_or("spill_uri")?;
    let spill_path = std::path::Path::new(uri.trim_start_matches("spill://"));
    assert!(spill_path.exists(), "{uri} missing");
    assert!(
        spill_path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('w')),
        "expected per-worker spill leaf: {uri}"
    );

    let wrote = rpc.exec(&sid, &format!("echo hello > {}", file.display()), None)?;
    assert!(completed(&wrote).is_ok(), "{wrote:?}");
    let changed = rpc.exec(&sid, &format!("echo world > {}", file.display()), None)?;
    assert!(completed(&changed).is_ok(), "{changed:?}");
    let undone = rpc.exec(&sid, "undo", None)?;
    assert!(completed(&undone).is_ok(), "{undone:?}");
    assert_eq!(std::fs::read_to_string(&file)?, "hello\n");
    Ok(())
}

#[test]
fn a_restricted_session_cannot_kill_the_monitor() -> Test {
    let dir = Scratch::new("rpc-scope-monitor")?;
    let allowed = dir.join("allowed");
    std::fs::create_dir(&allowed)?;
    let mut rpc = RpcClient::start(&dir)?;
    let created = rpc.request(
        "session.create",
        json!({"policy": {"writable_paths": [allowed]}}),
    )?;
    let abi = created[0]["result"]["landlock_abi"].as_i64().unwrap_or(0);
    if abi < 6 {
        eprintln!("skipped: Landlock ABI {abi} < 6");
        return Ok(());
    }
    assert_eq!(created[0]["result"]["signal_scope"], true, "{created:?}");
    let sid = created[0]["result"]["session_id"]
        .as_str()
        .ok_or("session_id")?
        .to_string();
    let other = new_session(&mut rpc)?;
    let _ = rpc.exec(&sid, "kill -9 $PPID", None)?;
    let alive = rpc.exec(&other, "echo still-here", None)?;
    assert_eq!(stream(&alive, "stdout"), "still-here\n", "{alive:?}");
    assert!(std::path::Path::new(&format!("/proc/{}", rpc.pid())).exists());
    Ok(())
}

#[test]
fn a_restricted_session_cannot_signal_another_sessions_worker() -> Test {
    let dir = Scratch::new("rpc-scope-sibling")?;
    let allowed = dir.join("allowed");
    std::fs::create_dir(&allowed)?;
    let mut rpc = RpcClient::start(&dir)?;
    let created = rpc.request(
        "session.create",
        json!({"policy": {"writable_paths": [allowed]}}),
    )?;
    let abi = created[0]["result"]["landlock_abi"].as_i64().unwrap_or(0);
    if abi < 6 {
        eprintln!("skipped: Landlock ABI {abi} < 6");
        return Ok(());
    }
    let sid = created[0]["result"]["session_id"]
        .as_str()
        .ok_or("session_id")?
        .to_string();
    let other = new_session(&mut rpc)?;
    let other_worker = wait_for_worker_body(rpc.pid())?;
    let _ = rpc.exec(&sid, &format!("kill -9 {other_worker}"), None)?;
    let alive = rpc.exec(&other, "echo sibling-alive", None)?;
    assert_eq!(stream(&alive, "stdout"), "sibling-alive\n", "{alive:?}");
    Ok(())
}

#[test]
fn a_restricted_session_still_signals_its_own_jobs() -> Test {
    if !shell_core::probe_landlock_abi().is_some_and(|abi| abi >= 3) {
        eprintln!("skipped: Landlock ABI < 3");
        return Ok(());
    }
    let dir = Scratch::new("rpc-scope-own-jobs")?;
    let allowed = dir.join("allowed");
    std::fs::create_dir(&allowed)?;
    let mut rpc = RpcClient::start(&dir)?;
    let created = rpc.request(
        "session.create",
        json!({"policy": {"writable_paths": [allowed]}}),
    )?;
    let sid = created[0]["result"]["session_id"]
        .as_str()
        .ok_or("session_id")?
        .to_string();
    let killed = rpc.exec(&sid, "sleep 100 & kill %1; wait %1; echo done", None)?;
    assert_eq!(stream(&killed, "stdout"), "done\n", "{killed:?}");
    Ok(())
}

#[test]
fn landlock_abi_max_caps_signal_scope() -> Test {
    if !shell_core::probe_landlock_abi().is_some_and(|abi| abi >= 3) {
        eprintln!("skipped: Landlock ABI < 3");
        return Ok(());
    }
    let dir = Scratch::new("rpc-abi-max")?;
    let allowed = dir.join("allowed");
    std::fs::create_dir(&allowed)?;
    let mut rpc = RpcClient::start_with_env(&dir, &[("KOA_LANDLOCK_ABI_MAX", "5".as_ref())])?;
    let created = rpc.request(
        "session.create",
        json!({"policy": {"writable_paths": [allowed]}}),
    )?;
    assert!(
        created[0]["result"]["landlock_abi"].as_i64().unwrap_or(99) <= 5,
        "{created:?}"
    );
    assert_eq!(created[0]["result"]["signal_scope"], false, "{created:?}");
    Ok(())
}

#[test]
fn a_client_id_named_helper_does_not_break_the_helper() -> Test {
    let dir = Scratch::new("rpc-helper-name")?;
    let mut rpc = RpcClient::start(&dir)?;
    let helper_pid = wait_for_worker_body(rpc.pid())?;
    let created = rpc.request(
        "exec",
        json!({"session_id": "helper", "command": "echo ok", "auto_create": true}),
    )?;
    assert_eq!(stream(&created, "stdout"), "ok\n", "{created:?}");
    kill_pid(helper_pid);
    let deadline = Instant::now() + REPLY_TIMEOUT;
    while std::path::Path::new(&format!("/proc/{helper_pid}")).exists() && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    let schemas = rpc.request("session.schemas", json!({}))?;
    assert!(schemas[0]["result"]["schemas"].is_array(), "{schemas:?}");
    Ok(())
}

#[test]
fn stale_spill_leaves_are_swept_while_the_helper_is_dead() -> Test {
    let dir = Scratch::new("rpc-sweep-dead-helper")?;
    let xdg = dir.join("xdg");
    let dead_leaf = xdg.join("koa/w999999-dead");
    std::fs::create_dir_all(&dead_leaf)?;
    let rpc = RpcClient::start_with_env(
        &dir,
        &[
            ("KOA_SWEEP_SECS", "1".as_ref()),
            ("XDG_RUNTIME_DIR", xdg.as_os_str()),
        ],
    )?;
    let helper_pid = wait_for_worker_body(rpc.pid())?;
    kill_pid(helper_pid);
    let wait_dead = Instant::now() + REPLY_TIMEOUT;
    while std::path::Path::new(&format!("/proc/{helper_pid}")).exists()
        && Instant::now() < wait_dead
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::write(dead_leaf.join("lease.lock"), b"")?;
    std::fs::write(dead_leaf.join("spill-old.log"), b"old")?;
    let deadline = Instant::now() + Duration::from_secs(6);
    while dead_leaf.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!dead_leaf.exists(), "{} was not swept", dead_leaf.display());
    Ok(())
}

#[test]
fn the_helper_worker_cannot_gain_privileges() -> Test {
    if !shell_core::probe_landlock_abi().is_some_and(|abi| abi >= 3) {
        eprintln!("skipped: Landlock ABI < 3");
        return Ok(());
    }
    let dir = Scratch::new("rpc-helper-nnp")?;
    let rpc = RpcClient::start(&dir)?;
    let helper_pid = wait_for_worker_body(rpc.pid())?;
    assert_eq!(status_field(helper_pid, "NoNewPrivs:")?, "1");
    Ok(())
}
