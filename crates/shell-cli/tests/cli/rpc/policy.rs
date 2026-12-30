use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{
    blocked, exec_with, exec_with_policy, forked, mentions, new_session, pinned,
    wait_for_worker_body,
};
use crate::common::{RpcClient, Scratch, Test, completed, error_code, hermetic, stream};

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
        json!({"session_id": sid, "command": "g() { echo from-g; }; g; ls; \"echo\" 'from'-\"quoted\"", "policy": {"dry_run": true}}),
    )?;
    assert!(
        !mentions(&builtin, "policy_blocked")
            && mentions(&builtin, "from-g")
            && mentions(&builtin, "from-quoted"),
        "{builtin:?}"
    );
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
fn the_dry_run_pre_check_knows_which_functions_later_commands_can_call() -> Test {
    let dir = Scratch::new("policy-functions")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    for (command, runs) in [
        ("seq() { echo mine; }; seq 3", true),
        ("{ seq() { echo mine; }; }; seq 3", true),
        ("{ seq() { echo mine; }; } | cat; seq 3", false),
        ("seq() { echo mine; } | cat; seq 3", false),
        ("{ seq() { echo mine; }; } & seq 3", false),
    ] {
        let events = exec_with(
            &mut rpc,
            &sid,
            command,
            json!({"policy": {"dry_run": true}}),
        )?;
        let blocked = mentions(&events, "policy_blocked");
        assert_eq!(!blocked, runs, "{command}: {events:?}");
        let events = rpc.exec(&sid, "unset -f seq", None)?;
        assert_eq!(completed(&events)?["exit_code"], 0);
    }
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
fn an_empty_writable_list_is_read_only_and_an_absent_one_is_unrestricted() -> Test {
    let dir = Scratch::new("rpc-read-only")?;
    let mut rpc = RpcClient::start(&dir)?;
    for (label, policy, wrote) in [
        ("empty", json!({"writable_paths": []}), 0),
        ("absent", json!({"allow_network": true}), 3),
        ("null", json!({"writable_paths": null}), 3),
    ] {
        let here = dir.join(label);
        std::fs::create_dir(&here)?;
        std::fs::write(dir.join("readable"), "still readable\n")?;
        let created = rpc.request("session.create", json!({"policy": policy}))?;
        let sid = created
            .last()
            .and_then(|v| v["result"]["session_id"].as_str())
            .ok_or_else(|| format!("{label}: {created:?}"))?
            .to_string();
        for command in ["echo x > shell", "/usr/bin/touch program", "mkdir made"] {
            rpc.exec(&sid, &format!("cd {}; {command}", here.display()), None)?;
        }
        let read = rpc.exec(
            &sid,
            &format!("/usr/bin/cat {}", dir.join("readable").display()),
            None,
        )?;
        assert_eq!(
            stream(&read, "stdout"),
            "still readable\n",
            "{label}: {read:?}"
        );
        let made = std::fs::read_dir(&here)?.filter_map(Result::ok).count();
        assert_eq!(made, wrote, "{label} wrote {made} entries");
    }
    Ok(())
}

#[test]
fn a_read_only_exec_narrows_and_a_read_only_ceiling_never_widens() -> Test {
    let dir = Scratch::new("rpc-read-only-narrow")?;
    let root = dir.join("root");
    std::fs::create_dir(&root)?;
    let mut rpc = RpcClient::start(&dir)?;
    let mut create = |policy: Value| -> Result<String, Box<dyn std::error::Error>> {
        let created = rpc.request("session.create", json!({"policy": policy}))?;
        let sid = created
            .last()
            .and_then(|v| v["result"]["session_id"].as_str());
        Ok(sid.ok_or_else(|| format!("{created:?}"))?.to_string())
    };
    let rooted = create(json!({"writable_paths": [root]}))?;
    let sealed = create(json!({"writable_paths": []}))?;
    let touch = |name: &str| format!("/usr/bin/touch {}", root.join(name).display());

    exec_with(
        &mut rpc,
        &rooted,
        &touch("narrowed"),
        json!({"policy": {"writable_paths": []}}),
    )?;
    assert!(
        !root.join("narrowed").exists(),
        "a read-only exec wrote under its root"
    );
    exec_with(
        &mut rpc,
        &rooted,
        &touch("kept"),
        json!({"policy": {"allow_network": false}}),
    )?;
    assert!(
        root.join("kept").exists(),
        "an exec that names no list lost its ceiling roots"
    );

    let wider = exec_with(
        &mut rpc,
        &sealed,
        &touch("wider"),
        json!({"policy": {"writable_paths": [root]}}),
    )?;
    assert!(blocked(&wider), "{wider:?}");
    exec_with(
        &mut rpc,
        &sealed,
        &touch("absent"),
        json!({"policy": {"allow_network": true}}),
    )?;
    let forked = forked(&mut rpc, &sealed, false)?;
    exec_with(&mut rpc, &forked, &touch("forked"), json!({}))?;
    for name in ["wider", "absent", "forked"] {
        assert!(
            !root.join(name).exists(),
            "{name} escaped a read-only ceiling"
        );
    }
    Ok(())
}

#[test]
fn a_write_limited_session_may_discard_output_but_not_touch_the_device() -> Test {
    let dir = Scratch::new("rpc-dev-null")?;
    let root = dir.join("root");
    std::fs::create_dir(&root)?;
    let mut rpc = RpcClient::start(&dir)?;
    for paths in [json!([root]), json!([])] {
        let sid = rpc.request(
            "session.create",
            json!({"policy": {"writable_paths": paths}}),
        )?[0]["result"]["session_id"]
            .as_str()
            .ok_or("session_id")?
            .to_string();
        for command in [
            "echo x > /dev/null && echo kept",
            "echo x >> /dev/null && echo kept",
            "echo x &> /dev/null; echo kept",
            "ls missing 2> /dev/null; echo kept",
            "/bin/echo x > /dev/null && echo kept",
            "{ echo x; /bin/echo y; } > /dev/null 2>&1 && echo kept",
        ] {
            let events = rpc.exec(&sid, command, None)?;
            assert_eq!(stream(&events, "stdout"), "kept\n", "{command}: {events:?}");
        }
        for command in [
            "rm /dev/null",
            "mv /dev/null /dev/gone",
            "echo x > /dev/nullx",
        ] {
            let events = rpc.exec(&sid, command, None)?;
            assert!(blocked(&events), "{command}: {events:?}");
        }
        let dry = exec_with_policy(
            &mut rpc,
            &sid,
            "echo x > /dev/null",
            json!({"dry_run": true}),
        )?;
        assert!(blocked(&dry), "{dry:?}");
    }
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

fn status_field(pid: u32, key: &str) -> Result<String, Box<dyn std::error::Error>> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix(key))
        .ok_or_else(|| format!("missing {key} in /proc/{pid}/status"))?;
    Ok(line.trim().to_string())
}

fn already_locked(server: u32) -> Result<bool, Box<dyn std::error::Error>> {
    let locked = status_field(server, "NoNewPrivs:")? == "1";
    if locked {
        eprintln!(
            "skipped: the server inherited no_new_privs, so a worker cannot show it set its own"
        );
    }
    Ok(locked)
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
    if already_locked(rpc.pid())? {
        return Ok(());
    }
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
fn the_helper_worker_cannot_gain_privileges() -> Test {
    if !shell_core::probe_landlock_abi().is_some_and(|abi| abi >= 3) {
        eprintln!("skipped: Landlock ABI < 3");
        return Ok(());
    }
    let dir = Scratch::new("rpc-helper-nnp")?;
    let rpc = RpcClient::start(&dir)?;
    if already_locked(rpc.pid())? {
        return Ok(());
    }
    let helper_pid = wait_for_worker_body(rpc.pid())?;
    assert_eq!(status_field(helper_pid, "NoNewPrivs:")?, "1");
    Ok(())
}
