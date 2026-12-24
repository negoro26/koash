use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{blocked, exec_request, exec_with_policy, mentions, new_session, peer, serve};
use crate::common::{
    KOA, KillOnDrop, REPLY_TIMEOUT, RpcClient, Scratch, Test, completed, hermetic, koa_args,
    koa_with, server_run, spawn_server_with_env, stream, wait_socket,
};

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
fn an_attached_command_writes_freely_unless_a_variable_limits_it() -> Test {
    let dir = Scratch::new("attach-write-access")?;
    let boxed = dir.join("box");
    std::fs::create_dir(&boxed)?;
    let (_server, sock) = serve(&dir)?;
    wait_socket(&sock, REPLY_TIMEOUT)?;
    let attached = |session: &str, limit: &[(&str, &std::ffi::OsStr)], script: &str| {
        let mut env = vec![
            ("KOA_SOCK", sock.as_os_str()),
            ("KOA_SESSION", session.as_ref()),
        ];
        env.extend_from_slice(limit);
        koa_with(&dir, script, &env)
    };
    let limit = [("KOA_WRITABLE_PATHS", boxed.as_os_str())];
    attached("free", &[], "MARK=kept; /usr/bin/touch free box/free")?;
    let limited = attached("limited", &limit, "/usr/bin/touch limited box/limited")?;
    assert!(dir.join("free").exists() && boxed.join("free").exists());
    assert!(boxed.join("limited").exists(), "{}", limited.stderr);
    assert!(!dir.join("limited").exists(), "the limit did not hold");
    let again = attached("free", &[], "echo $MARK")?;
    assert_eq!(
        again.stdout, "kept\n",
        "the command never reached the server"
    );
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
fn a_confined_command_reaches_no_koa_socket_where_the_kernel_leaves_it_open() -> Test {
    let dir = Scratch::new("sock-confined-old-abi")?;
    let boxed = dir.join("box");
    std::fs::create_dir(&boxed)?;
    let old_abi = [("KOA_LANDLOCK_ABI_MAX", "8".as_ref())];
    let sock = dir.join("koa.sock");
    let _server = spawn_server_with_env(&dir, &sock, &old_abi)?;
    let mut inside = peer(&sock)?;
    let mut elsewhere = RpcClient::start_with_env(&dir, &old_abi)?;
    let narrow = json!({"writable_paths": [boxed]});
    let attach = |session: &str, script: &str| {
        format!(
            "/usr/bin/env KOA_SESSION={session} KOA_SOCK={} {KOA} -c '{script}'",
            sock.display()
        )
    };
    let done = boxed.join("done");
    for (index, rpc) in [&mut inside, &mut elsewhere].into_iter().enumerate() {
        let created = rpc.request("session.create", json!({"policy": narrow}))?;
        let caged = created[0]["result"]["session_id"]
            .as_str()
            .ok_or("session.create reply")?
            .to_string();
        let free = new_session(rpc)?;
        for (sid, policy) in [(&caged, None), (&free, Some(narrow.clone()))] {
            let escaped = dir.join(format!("escaped-{index}"));
            let nested = attach("x", &format!("touch {}", escaped.display()));
            let orphan = format!(
                "/bin/sh -c \"/usr/bin/setsid {nested}; : > {}\" & /bin/sleep 0.1",
                done.display()
            );
            for command in [&nested, &orphan] {
                rpc.request(
                    "exec",
                    json!({"session_id": sid, "command": command, "policy": policy}),
                )?;
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while !done.exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(done.exists(), "the orphan did not run");
            std::fs::remove_file(&done)?;
            assert!(!escaped.exists(), "a confined command escaped");
        }
    }
    Ok(())
}

#[test]
fn a_command_of_an_unlimited_session_can_still_attach_to_its_server() -> Test {
    let dir = Scratch::new("sock-unconfined")?;
    let (_server, sock) = serve(&dir)?;
    let mut rpc = peer(&sock)?;
    let free = new_session(&mut rpc)?;
    let nested = format!(
        "/usr/bin/env KOA_SESSION=shared KOA_SOCK={} {KOA} -c kept=yes",
        sock.display()
    );
    rpc.exec(&free, &nested, None)?;
    let seen = rpc.exec("shared", "echo kept=$kept", None)?;
    assert!(mentions(&seen, "kept=yes"), "{seen:?}");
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

#[test]
fn policies_hold_over_a_socket_and_an_exec_policy_ends_with_its_exec() -> Test {
    let dir = Scratch::new("sock-policy")?;
    let boxed = dir.join("box");
    std::fs::create_dir(&boxed)?;
    let (_server, sock) = serve(&dir)?;
    let mut rpc = peer(&sock)?;
    let limit = json!({"writable_paths": [boxed]});
    let created = rpc.request("session.create", json!({"policy": limit}))?;
    let sid = created
        .last()
        .and_then(|v| v["result"]["session_id"].as_str())
        .ok_or("session.create reply")?
        .to_string();
    rpc.exec(&sid, "echo x > box/in", None)?;
    assert!(boxed.join("in").exists());
    let builtin = rpc.exec(&sid, "echo x > builtin", None)?;
    assert!(blocked(&builtin), "{builtin:?}");
    let program = rpc.exec(&sid, "/usr/bin/touch program", None)?;
    assert_ne!(completed(&program)?["exit_code"], 0, "{program:?}");
    let wider = json!({"writable_paths": [dir.to_path_buf()]});
    let widened = exec_with_policy(&mut rpc, &sid, "echo x > wider", wider)?;
    assert!(blocked(&widened), "{widened:?}");
    for name in ["builtin", "program", "wider"] {
        assert!(!dir.join(name).exists(), "{name} left the ceiling");
    }

    let free = rpc.create_session()?;
    let limited = exec_with_policy(&mut rpc, &free, "echo x > limited", limit)?;
    assert!(blocked(&limited), "{limited:?}");
    rpc.exec(&free, "/usr/bin/touch free", None)?;
    assert!(
        dir.join("free").exists(),
        "the exec policy outlived its exec"
    );
    assert!(!dir.join("limited").exists());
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
