#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and koa is spawned directly"
)]
use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::common::{KOA, Scratch, Test, koa_cmd};

const LINES: usize = 400_000;

fn numbers(dir: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let text: String = (1..=LINES).map(|n| format!("{n}\n")).collect();
    fs::write(dir.join("f"), &text)?;
    Ok(text)
}

fn run(dir: &Path, script: &str) -> Result<(String, String), Box<dyn std::error::Error>> {
    let mut child = koa_cmd(dir, script)
        .stdin(Stdio::null())
        .stdout(fs::File::create(dir.join("stdout"))?)
        .stderr(fs::File::create(dir.join("stderr"))?)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait()?.is_none() {
        if Instant::now() > deadline {
            child.kill()?;
            child.wait()?;
            return Err(format!("{script}: still running after 30 s").into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let status = child.wait()?;
    assert_eq!(status.signal(), None, "{script}");
    Ok((
        fs::read_to_string(dir.join("stdout"))?,
        fs::read_to_string(dir.join("stderr"))?,
    ))
}

#[test]
fn a_big_cat_keeps_output_statuses_and_errors() -> Test {
    let dir = Scratch::new("stream-status")?;
    numbers(&dir)?;
    for (script, out, err) in [
        ("cat f | wc -l; echo ${PIPESTATUS[*]}", "400000\n0 0\n", ""),
        (
            "cat f f | cat | wc -l; echo ${PIPESTATUS[*]}",
            "800000\n0 0 0\n",
            "",
        ),
        (
            "cat f | head -c 5; echo ${PIPESTATUS[*]}",
            "1\n2\n30 0\n",
            "",
        ),
        ("cat f | true; echo ${PIPESTATUS[*]}", "0 0\n", ""),
        ("cat f | false; echo ${PIPESTATUS[*]}", "0 1\n", ""),
        ("cat f | (read a; read b; echo $a $b)", "1 2\n", ""),
        (
            "cat f nope f | wc -l; echo ${PIPESTATUS[*]}",
            "800000\n1 0\n",
            "nope: No such file or directory",
        ),
        (
            "cat f . | wc -l; echo ${PIPESTATUS[*]}",
            "400000\n1 0\n",
            ".: Is a directory",
        ),
        (
            "cat f | nosuchcmd; echo ${PIPESTATUS[*]}",
            "0 127\n",
            "nosuchcmd: command not found",
        ),
    ] {
        let (stdout, stderr) = run(&dir, script)?;
        assert_eq!(stdout, out, "{script}");
        assert!(stderr.contains(err), "{script}: {stderr}");
        assert_eq!(stderr.is_empty(), err.is_empty(), "{script}: {stderr}");
    }
    Ok(())
}

#[test]
fn a_big_cat_never_reads_a_file_the_pipeline_is_changing() -> Test {
    let dir = Scratch::new("stream-same-file")?;
    for (script, lines) in [
        ("cat f | head -n 5 > f", 5),
        ("cat f | cat > f", LINES),
        ("cat f | cat >> f", 2 * LINES),
        ("{ cat f | cat; } >> f", 2 * LINES),
        ("exec 3>>f; cat f | cat >&3", 2 * LINES),
        ("cat f | tee f >/dev/null", LINES),
        (&format!("{KOA} -c 'cat f | cat | cat' >> f"), 2 * LINES),
    ] {
        numbers(&dir)?;
        fs::write(dir.join("script"), script)?;
        run(&dir, &format!("ulimit -f 20000; exec {KOA} script"))?;
        let after = fs::read_to_string(dir.join("f"))?;
        assert_eq!(after.lines().count(), lines, "{script}");
    }
    Ok(())
}

#[test]
fn undo_restores_what_a_streaming_pipeline_overwrote() -> Test {
    let dir = Scratch::new("stream-undo")?;
    let before = numbers(&dir)?;
    run(&dir, "cat f | head -n 5 > f; undo")?;
    assert_eq!(fs::read_to_string(dir.join("f"))?, before);
    Ok(())
}

#[test]
fn a_cat_in_the_middle_lets_the_producer_stop() -> Test {
    let dir = Scratch::new("stream-stop")?;
    let (stdout, stderr) = run(&dir, "yes | cat | head -n 2; echo ${PIPESTATUS[*]}")?;
    assert_eq!(stdout, "y\ny\n141 0 0\n");
    assert_eq!(stderr, "");
    Ok(())
}

#[test]
fn a_big_cat_needs_little_memory() -> Test {
    let dir = Scratch::new("stream-memory")?;
    fs::write(dir.join("big"), "0123456\n".repeat(16 << 20))?;
    for (script, out) in [
        ("cat big | wc -l", "16777216\n"),
        ("/bin/cat big | cat | wc -l", "16777216\n"),
        ("cat big | head -c 3", "012"),
    ] {
        let script = format!(
            "{script}; while read -r k v _; do [ $k = VmHWM: ] && echo \"$v\" >&2; done < /proc/$$/status"
        );
        let (stdout, stderr) = run(&dir, &script)?;
        assert_eq!(stdout, out, "{script}");
        let peak: u64 = stderr.trim().parse()?;
        assert!(peak < 64 * 1024, "{script}: peak {peak} KB");
    }
    Ok(())
}
