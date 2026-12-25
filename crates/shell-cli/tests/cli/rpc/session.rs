use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{
    SECRET, closed, forked, mentions, new_session, processes_with_cmdline, tainted_session,
    wait_for_worker_body,
};
use crate::common::{
    KOA, KillOnDrop, REPLY_TIMEOUT, RpcClient, Scratch, Test, children_of, completed, error_code,
    hermetic, newest_worker_of, stream,
};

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
fn process_spawned_names_the_worker_that_belongs_to_the_session() -> Test {
    let dir = Scratch::new("rpc-worker-pid")?;
    let (mut rpc, one) = RpcClient::session(&dir)?;
    let two = new_session(&mut rpc)?;
    let mut pids = vec![u64::from(rpc.pid())];
    for sid in [&one, &two] {
        let events = rpc.exec(sid, "echo $$", None)?;
        let pid = events
            .iter()
            .find(|e| e["event"] == "process_spawned")
            .and_then(|e| e["pid"].as_u64())
            .ok_or_else(|| format!("no process_spawned: {events:?}"))?;
        assert_eq!(stream(&events, "stdout"), format!("{pid}\n"), "{events:?}");
        assert!(!pids.contains(&pid), "{pid} is shared: {pids:?}");
        pids.push(pid);
    }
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
    const FORKS: usize = 3;
    let dir = Scratch::new("rpc-fork-refused-fds")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    rpc.patient();
    rpc.exec(&sid, "printf -v big %067108864d 0; big=$big$big", None)?;
    let worker = newest_worker_of(rpc.pid())?;
    let before = fd_table_size(worker)?;
    for _ in 0..FORKS {
        let reply = rpc.request("session.fork", json!({"session_id": sid}))?;
        assert_eq!(error_code(&reply), Some("E_SNAPSHOT"), "{reply:?}");
    }
    assert_eq!(
        fd_table_size(worker)?,
        before,
        "refused forks left descriptors behind"
    );
    Ok(())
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
fn undo_in_a_session_adds_nothing_to_the_directory_confined_or_not() -> Test {
    let dir = Scratch::new("rpc-undo")?;
    let mut rpc = RpcClient::start(&dir)?;
    for params in [json!({}), json!({"policy": {"writable_paths": [&*dir]}})] {
        let created = rpc.request("session.create", params)?;
        let sid = created[0]["result"]["session_id"]
            .as_str()
            .ok_or("no session")?
            .to_owned();
        let command = "mkdir d; echo a > d/f; echo b > d/f; undo > /dev/null; cat --raw d/f; /usr/bin/find .; rm d/f; rmdir d && ls -A";
        let events = rpc.exec(&sid, command, None)?;
        assert_eq!(
            stream(&events, "stdout"),
            "a\n.\n./d\n./d/f\n",
            "{events:?}"
        );
        let events = rpc.exec(&sid, "undo > /dev/null; cat --raw d/f; rm -r d", None)?;
        assert_eq!(stream(&events, "stdout"), "a\n", "{events:?}");
        assert_eq!(std::fs::read_dir(&*dir)?.count(), 0);
    }
    Ok(())
}

#[test]
fn a_confined_session_undoes_its_changes_and_still_writes_nowhere_else() -> Test {
    let dir = Scratch::new("rpc-undo-confined")?;
    let (work, locked) = (dir.join("work"), dir.join("work/closed"));
    std::fs::create_dir_all(&locked)?;
    std::fs::write(work.join("f"), "one\n")?;
    std::fs::write(locked.join("f"), "two\n")?;
    std::fs::write(dir.join("outside"), "mine\n")?;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555))?;
    let mut rpc = RpcClient::start(&dir)?;
    let created = rpc.request(
        "session.create",
        json!({"policy": {"writable_paths": [work]}}),
    )?;
    let sid = created[0]["result"]["session_id"]
        .as_str()
        .ok_or("no session")?
        .to_owned();
    for file in ["work/f", "work/closed/f"] {
        let command = format!(
            "cat --raw {file}; echo new > {file}; cat --raw {file}; undo > /dev/null; cat --raw {file}"
        );
        let events = rpc.exec(&sid, &command, None)?;
        let before = std::fs::read_to_string(dir.join(file))?;
        assert_eq!(
            stream(&events, "stdout"),
            format!("{before}new\n{before}"),
            "{events:?}"
        );
    }
    for command in [
        "echo new > outside",
        "rm outside",
        "echo new > fresh",
        "/usr/bin/cp work/f outside",
        "/usr/bin/touch fresh",
        "/usr/bin/mkdir .koa",
    ] {
        let _ = rpc.exec(&sid, command, None)?;
        assert_eq!(
            std::fs::read_to_string(dir.join("outside"))?,
            "mine\n",
            "{command}"
        );
        assert_eq!(std::fs::read_dir(&*dir)?.count(), 2, "{command}");
    }
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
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
fn an_exit_trap_does_not_keep_a_signalled_session_alive() -> Test {
    let dir = Scratch::new("rpc-exit-trap")?;
    let (mut rpc, doomed) = RpcClient::session(&dir)?;
    let sent = rpc.exec(
        &doomed,
        "trap 'touch ran' EXIT; kill -TERM $$; touch after",
        None,
    )?;
    assert_eq!(error_code(&sent), Some("E_SESSION_LOST"), "{sent:?}");
    assert!(!dir.join("ran").exists() && !dir.join("after").exists());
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
fn a_session_in_a_directory_that_is_not_utf8_forks_restores_and_starts_children_there() -> Test {
    use std::os::unix::ffi::OsStrExt;
    let dir = Scratch::new("rpc-fork-bytes")?;
    let (mut rpc, parent) = RpcClient::session(&dir)?;
    let odd = dir.join(std::ffi::OsStr::from_bytes(b"odd\xff"));
    std::fs::create_dir(&odd)?;
    std::fs::write(odd.join("here"), "")?;
    std::os::unix::fs::symlink(&odd, dir.join("lnk"))?;
    let children = "cd -P lnk; (/bin/ls); for i in 1; do /bin/ls; done | /bin/cat; pushd / >/dev/null; popd >/dev/null; /bin/ls";
    let seen = rpc.exec(&parent, children, None)?;
    assert_eq!(stream(&seen, "stdout"), "here\nhere\nhere\n", "{seen:?}");
    let forked = rpc.request("session.fork", json!({"session_id": parent}))?;
    let saved = rpc.request("session.snapshot", json!({"session_id": parent}))?;
    let snapshot = &saved.last().ok_or("no snapshot")?["result"]["snapshot"];
    let restored = rpc.request("session.restore", json!({"snapshot": snapshot}))?;
    for reply in [&forked, &restored] {
        let sid = reply
            .last()
            .and_then(|r| r["result"]["session_id"].as_str())
            .ok_or_else(|| format!("{reply:?}"))?;
        let there = rpc.exec(sid, "/bin/ls", None)?;
        assert_eq!(stream(&there, "stdout"), "here\n", "{there:?}");
    }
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

fn kill_pid(pid: u32) {
    let _ = nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(pid as i32),
        nix::sys::signal::Signal::SIGKILL,
    );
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
    let mut rpc = RpcClient::start_with_env(
        &dir,
        &[
            ("KOA_SWEEP_SECS", "1".as_ref()),
            ("XDG_RUNTIME_DIR", xdg.as_os_str()),
        ],
    )?;
    rpc.request("session.schemas", json!({}))?;
    let helper_pid = wait_for_worker_body(rpc.pid())?;
    kill_pid(helper_pid);
    let wait_dead = Instant::now() + REPLY_TIMEOUT;
    while std::path::Path::new(&format!("/proc/{helper_pid}")).exists()
        && Instant::now() < wait_dead
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::write(dead_leaf.join("spill-old.log"), b"old")?;
    std::fs::write(dead_leaf.join("lease.lock"), b"")?;
    let deadline = Instant::now() + Duration::from_secs(6);
    while dead_leaf.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if dead_leaf.exists() {
        let sh = |c: &str| String::from_utf8_lossy(&std::process::Command::new("/bin/sh").args(["-c", c]).output().unwrap().stdout).into_owned();
        panic!("DIAG leaf: {} server: {} kids: {} locks: {}", sh(&format!("ls -la --time-style=full-iso {} | tr '\\n' '~'; date +%T.%N", dead_leaf.display())), rpc.pid(), sh(&format!("ps -o pid=,ppid=,stat=,etimes=,wchan:20=,args= --ppid {} -p {} | tr '\\n' '~'; for t in /proc/{}/task/*; do printf '%s:%s ' \"$(cat $t/comm)\" \"$(cat $t/wchan)\"; done", rpc.pid(), rpc.pid(), rpc.pid())), sh(&format!("i=$(stat -c %i {}/lease.lock 2>/dev/null); grep \":$i \" /proc/locks", dead_leaf.display())));
    }
    Ok(())
}
