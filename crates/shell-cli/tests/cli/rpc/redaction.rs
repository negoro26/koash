use serde_json::json;

use super::{SECRET, exec_with, exec_with_policy, mentions, tainted_session};
use crate::common::{RpcClient, Scratch, Test, completed, koa, stream};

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
fn nothing_is_masked_before_the_taint_or_outside_rpc() -> Test {
    let dir = Scratch::new("rpc-clean-secret")?;
    let (mut rpc, sid) = RpcClient::session(&dir)?;
    let show = format!("export API_TOKEN={SECRET}; echo $API_TOKEN");
    let clean = rpc.exec(&sid, &show, None)?;
    assert_eq!(stream(&clean, "stdout"), format!("{SECRET}\n"), "{clean:?}");
    let local = koa(&dir, &format!("curl --version >/dev/null 2>&1; {show}"))?;
    assert_eq!(local.stdout, format!("{SECRET}\n"), "{}", local.stderr);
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
