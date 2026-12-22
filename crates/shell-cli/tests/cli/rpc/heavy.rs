use serde_json::{Value, json};

use super::{exec_request, mentions, patient_peer, serve};
use crate::common::{RpcClient, Scratch, Test, completed, newest_worker_of, stream};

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
