use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{exec_with, mentions, new_session, processes_with_cmdline};
use crate::common::{
    KOA, REPLY_TIMEOUT, RpcClient, Scratch, Test, completed, hermetic, spawn_rpc, stream,
};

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
fn a_timeout_ends_process_substitutions_too() -> Test {
    let dir = Scratch::new("rpc-timeout-procsubst")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    for (n, command) in [
        "cat <(/bin/sleep {marker}; echo late > late)",
        "v=$(cat <(/bin/sleep {marker}))",
        "while read -r l; do :; done < <(/bin/sleep {marker})",
        "/usr/bin/diff <(/bin/sleep {marker}) <(/bin/sleep {marker})",
        "echo x > >(/bin/sleep {marker}); /bin/sleep {marker}",
    ]
    .into_iter()
    .enumerate()
    {
        let marker = format!("4{n}.{}", std::process::id());
        let command = command.replace("{marker}", &marker);
        let events = rpc.exec(&sid, &command, Some(300))?;
        assert_eq!(completed(&events)?["exit_code"], 124, "{command}");
        assert_eq!(
            processes_with_cmdline(&format!("sleep {marker}"))?,
            0,
            "{command}"
        );
        let events = rpc.exec(&sid, "echo next", None)?;
        assert_eq!(
            completed(&events)?["exit_code"],
            0,
            "after {command}: {events:?}"
        );
    }
    assert!(!dir.join("late").exists());
    Ok(())
}

#[test]
fn a_client_that_is_gone_ends_its_command_but_closing_stdin_alone_does_not() -> Test {
    let dir = Scratch::new("rpc-client-gone")?;
    let ask = |command: &str| {
        let params = json!({"session_id": "s", "auto_create": true, "command": command});
        format!("{}\n", json!({"id": 1, "method": "exec", "params": params}))
    };
    let mut server = hermetic(KOA, &dir)
        .arg("--rpc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = server.stdin.take().ok_or("stdin")?;
    stdin.write_all(ask("/bin/sleep 1; echo answered").as_bytes())?;
    drop(stdin);
    let out = server.wait_with_output()?;
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("answered"),
        "{out:?}"
    );

    let marker = format!("49.{}", std::process::id());
    let mut server = hermetic(KOA, &dir)
        .arg("--rpc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = server.stdin.take().ok_or("stdin")?;
    stdin.write_all(ask(&format!("/bin/sleep {marker}")).as_bytes())?;
    let start = Instant::now();
    while processes_with_cmdline(&format!("sleep {marker}"))? == 0 {
        assert!(start.elapsed() < REPLY_TIMEOUT, "the command never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop((stdin, server.stdout.take()));
    let start = Instant::now();
    while server.try_wait()?.is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the server outlives its client"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(processes_with_cmdline(&format!("sleep {marker}"))?, 0);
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
    let mut batch = format!(
        "{}\n",
        json!({"id": 0, "method": "exec", "params": {"session_id": "batch", "command": "true", "auto_create": true}})
    );
    for id in 1..=EXECS {
        let command = format!("echo n{id}");
        let request = json!({"id": id, "method": "exec", "params": {"session_id": "batch", "command": command}});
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
