#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::common::{KOA, Run, Scratch, Test, hermetic, koa, koa_cmd};

fn feed(cwd: &Path, script: &str, input: &[u8], hold_open: bool) -> Result<Run, std::io::Error> {
    let mut child = koa_cmd(cwd, script).stdin(Stdio::piped()).spawn()?;
    let mut pipe = child.stdin.take().ok_or(std::io::ErrorKind::BrokenPipe)?;
    let bytes = input.to_vec();
    std::thread::spawn(move || {
        let _ = pipe.write_all(&bytes);
        if hold_open {
            std::thread::sleep(Duration::from_secs(20));
        }
    });
    Ok(child.wait_with_output()?.into())
}

#[test]
fn builtins_read_the_shells_stdin_but_file_operands_never_do() -> Test {
    let dir = Scratch::new("stdin")?;
    let upper = feed(&dir, "cat | /usr/bin/tr a-z A-Z", b"data\n", false)?;
    assert_eq!(upper.stdout, "DATA\n");
    let rows = feed(
        &dir,
        "from json | where a > 1 | select a | to compact",
        br#"[{"a":1},{"a":2}]"#,
        false,
    )?;
    assert_eq!(rows.stdout, "@schema:a\n2\n");
    std::fs::write(dir.join("a.txt"), "alpha\n")?;
    let start = Instant::now();
    let held = feed(
        &dir,
        "cat a.txt | first 1 | select text | to compact",
        b"",
        true,
    )?;
    assert_eq!(held.stdout, "@schema:text\nalpha\n");
    assert!(start.elapsed() < Duration::from_secs(5));
    Ok(())
}

#[test]
fn dash_c_children_stay_in_the_shells_process_group() -> Test {
    let dir = Scratch::new("pgrp")?;
    let script = dir.join("pgrp.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\nread -r _pid _comm _state _ppid pgrp _rest < /proc/self/stat\necho $pgrp\n",
    )?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
    for command in ["./pgrp.sh", "echo hi | ./pgrp.sh"] {
        let child = hermetic(KOA, &dir)
            .args(["-c", command])
            .process_group(0)
            .spawn()?;
        let pid = child.id();
        let out = child.wait_with_output()?;
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            pid.to_string(),
            "{command}"
        );
    }
    Ok(())
}

fn undo_stores(dir: &Path) -> usize {
    std::fs::read_dir(dir.join(".koa/undo")).map_or(0, Iterator::count)
}

#[test]
fn undo_snapshots_vanish_with_the_process_and_the_next_koa_sweeps_a_killed_ones() -> Test {
    let dir = Scratch::new("undo-store")?;
    std::fs::write(dir.join("f"), "original\n")?;
    koa(&dir, "echo changed > f")?;
    assert_eq!(undo_stores(&dir), 0);
    let mut doomed = hermetic(KOA, &dir)
        .args(["-c", "echo killed > f; sleep 5"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    while std::fs::read_to_string(dir.join("f"))? != "killed\n" {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "koa never performed the edit"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    doomed.kill()?;
    doomed.wait()?;
    assert_ne!(undo_stores(&dir), 0, "a killed koa leaves its store behind");
    koa(&dir, "true")?;
    assert_eq!(
        undo_stores(&dir),
        0,
        "the next koa must sweep the stale store"
    );
    Ok(())
}

#[test]
fn hashline_builtins_print_the_columns_help_lists_for_them() -> Test {
    let dir = Scratch::new("hashline-columns")?;
    std::fs::write(dir.join("a.txt"), "alpha\nbeta\n")?;
    for (name, script) in [
        ("cat", "cat a.txt"),
        ("head", "head -n 1 a.txt"),
        ("tail", "tail -n 1 a.txt"),
        ("grep", "grep alpha a.txt"),
    ] {
        let printed = koa(&dir, &format!("{script} | to compact"))?.stdout;
        let header = printed
            .lines()
            .next()
            .and_then(|h| h.strip_prefix("@schema:"));
        let listed = koa(&dir, &format!("help {name} | select columns | to compact"))?.stdout;
        let header = header.ok_or("no table printed")?.replace('|', ", ");
        assert_eq!(listed.lines().nth(1), Some(header.as_str()), "{name}");
    }
    Ok(())
}

#[test]
fn a_file_over_the_copy_budget_is_undoable_exactly_when_the_filesystem_can_reflink() -> Test {
    let base =
        std::env::var_os("KOA_TEST_REFLINK_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let dir = base.join(format!("koa-cli-{}-reflink", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let _cleanup = Scratch(dir.clone());
    let fs_type = std::fs::metadata(&dir)?.dev();
    let stat = hermetic("stat", &dir)
        .args(["-f", "-c", "%t"])
        .arg(&dir)
        .output()?;
    let f_type = u64::from_str_radix(String::from_utf8_lossy(&stat.stdout).trim(), 16)?;
    let can_reflink = matches!(f_type, 0x9123_683E | 0x5846_5342);
    assert!(
        can_reflink || std::env::var_os("KOA_TEST_REFLINK_DIR").is_none(),
        "KOA_TEST_REFLINK_DIR must be btrfs or XFS, found {f_type:#x} on dev {fs_type}"
    );
    let sum = hermetic("sh", &dir)
        .args([
            "-c",
            "head -c 83886080 /dev/urandom > big; sha256sum big > sum",
        ])
        .status()?;
    assert!(sum.success());
    let out = koa(
        &dir,
        "echo earlier > f; rm big; undo; echo st=$?; cat --raw f; /usr/bin/sha256sum -c sum",
    )?;
    if can_reflink {
        assert_eq!(
            out.stdout.lines().last(),
            Some("big: OK"),
            "{} {}",
            out.stdout,
            out.stderr
        );
    } else {
        assert!(out.stderr.contains("E_TX_OPAQUE"), "{}", out.stderr);
        assert!(out.stdout.starts_with("st=1\nearlier\n"), "{}", out.stdout);
        assert!(
            !dir.join("big").exists(),
            "a refused undo must not restore half-way"
        );
    }
    Ok(())
}

fn run(
    dir: &Path,
    program: &str,
    args: &[&str],
    stdin: Option<&str>,
) -> Result<Run, std::io::Error> {
    let mut cmd = hermetic(program, dir);
    cmd.args(args);
    if stdin.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn()?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(text.as_bytes())?;
    }
    Ok(child.wait_with_output()?.into())
}

#[test]
fn script_file_modes_set_name_and_arguments() -> Test {
    let dir = Scratch::new("modes")?;
    std::fs::write(dir.join("show.sh"), "echo \"$0|$1|$2|$#\"\n")?;
    let file = run(&dir, KOA, &["show.sh", "a", "b c"], None)?;
    assert_eq!(file.stdout, "show.sh|a|b c|2\n");
    let command = run(
        &dir,
        KOA,
        &["-c", "echo \"$0|$1|$2|$#\"", "name", "x", "y z"],
        None,
    )?;
    assert_eq!(command.stdout, "name|x|y z|2\n");
    let piped = run(&dir, KOA, &["-s", "p", "q"], Some("echo \"$1$2\"\n"))?;
    assert_eq!(piped.stdout, "pq\n");
    std::fs::write(
        dir.join("shebang.sh"),
        format!("#!{KOA}\necho shebang-$1\n"),
    )?;
    std::fs::set_permissions(
        dir.join("shebang.sh"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    let executed = run(&dir, "./shebang.sh", &["z"], None)?;
    assert_eq!(executed.stdout, "shebang-z\n");
    Ok(())
}

#[test]
fn stdin_scripts_run_command_by_command_and_syntax_errors_name_their_location() -> Test {
    let dir = Scratch::new("syntax")?;
    let ran = run(
        &dir,
        KOA,
        &[],
        Some("alias hi='echo ALIASED'\nhi there\nif true; then\n  echo multi\nfi\n"),
    )?;
    assert_eq!(ran.stdout, "ALIASED there\nmulti\n");
    let broken = run(
        &dir,
        KOA,
        &[],
        Some("echo before\nif true; then\n  echo x\nfi fi\necho after\n"),
    )?;
    assert_eq!((broken.stdout.as_str(), broken.code), ("before\n", 2));
    assert!(
        broken.stderr.starts_with("stdin:4:4: "),
        "{}",
        broken.stderr
    );
    std::fs::write(
        dir.join("bad.sh"),
        "echo ran\nif true; then\n  echo x\nfi fi\n",
    )?;
    let file = run(&dir, KOA, &["bad.sh"], None)?;
    assert_eq!(
        (file.stdout.as_str(), file.code),
        ("", 2),
        "the file is parsed before anything runs"
    );
    assert!(
        file.stderr
            .starts_with("bad.sh:4:4: unexpected `fi` (E_UNEXPECTED_TOKEN)"),
        "{}",
        file.stderr
    );
    Ok(())
}

fn non_utf8() -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(vec![b'a', 0xff, b'b'])
}

#[test]
fn non_utf8_argv_is_a_diagnostic_not_an_abort() -> Test {
    let dir = Scratch::new("argv")?;
    let script = dir.join("s.sh");
    std::fs::write(&script, "echo \"$1\"\n")?;
    let flag: Run = hermetic(KOA, &dir).arg(non_utf8()).output()?.into();
    assert_eq!(flag.code, 127, "{}", flag.stderr);
    assert!(flag.stderr.starts_with("koa: "), "{}", flag.stderr);
    let option: Run = hermetic(KOA, &dir)
        .args(["-o"])
        .arg(non_utf8())
        .output()?
        .into();
    assert_eq!(option.code, 2, "{}", option.stderr);
    assert!(
        option.stderr.contains("not valid UTF-8"),
        "{}",
        option.stderr
    );
    let command: Run = hermetic(KOA, &dir)
        .arg("-c")
        .arg(non_utf8())
        .output()?
        .into();
    assert_eq!(command.code, 2, "{}", command.stderr);
    let param: Run = hermetic(KOA, &dir)
        .arg(&script)
        .arg(non_utf8())
        .output()?
        .into();
    assert_eq!(param.code, 2, "{}", param.stderr);
    assert!(param.stderr.contains("argument 1"), "{}", param.stderr);
    assert!(param.stderr.contains("not valid UTF-8"), "{}", param.stderr);
    let ok: Run = hermetic(KOA, &dir).arg(&script).arg("é").output()?.into();
    assert_eq!(ok.stdout, "é\n");
    Ok(())
}

#[test]
fn last_argument_starts_as_the_invoking_path() -> Test {
    let dir = Scratch::new("lastarg")?;
    let run = koa(&dir, "echo \"$_\"; /bin/sh -c 'echo $_'")?;
    assert_eq!(run.stdout, format!("{KOA}\n/bin/sh\n"));
    Ok(())
}

#[test]
fn a_state_handoff_without_a_sandbox_policy_is_refused_not_read_as_unrestricted() -> Test {
    let dir = Scratch::new("handoff-nosandbox")?;
    let session = shell_kernel::Session::new(false)?;
    let run_with = |file: &str| -> Result<Run, std::io::Error> {
        Ok(hermetic("bash", &dir)
            .args([
                "-c",
                &format!("exec 63<{file}; exec \"$0\" --state-fd 63 -c 'echo reached'"),
                KOA,
            ])
            .output()?
            .into())
    };
    session
        .snapshot()
        .write_to(std::fs::File::create(dir.join("client.json"))?)?;
    session
        .handoff()
        .write_to(std::fs::File::create(dir.join("handoff.json"))?)?;
    let forged = run_with("client.json")?;
    assert!(
        forged.code != 0 && !forged.stdout.contains("reached"),
        "{}: {}",
        forged.stdout,
        forged.stderr
    );
    let genuine = run_with("handoff.json")?;
    assert_eq!(
        (genuine.stdout.as_str(), genuine.code),
        ("reached\n", 0),
        "{}",
        genuine.stderr
    );
    Ok(())
}

fn exit_after_reader_closes(
    flags: &[&str],
    script: &str,
    watch_stderr: bool,
) -> Result<Option<i32>, Box<dyn std::error::Error>> {
    let dir = Scratch::new("broken-pipe")?;
    let mut child = crate::common::KillOnDrop(
        hermetic(KOA, &dir)
            .args(flags)
            .args(["-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let mut reader: Box<dyn std::io::Read> = if watch_stderr {
        Box::new(child.0.stderr.take().ok_or("stderr")?)
    } else {
        Box::new(child.0.stdout.take().ok_or("stdout")?)
    };
    let mut first = [0u8; 1];
    reader.read_exact(&mut first)?;
    drop(reader);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(status) = child.0.try_wait()? {
            return Ok(status.code());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err("koa kept writing into a closed pipe".into())
}

#[test]
fn every_builtin_output_path_ends_the_shell_with_141_when_its_reader_closes() -> Test {
    let rows = "echo '[{\"a\":1},{\"a\":2}]' | from json";
    let cases: [(&[&str], String, bool); 7] = [
        (&[], "while true; do echo x; done".into(), false),
        (&[], "while true; do printf 'x\\n'; done".into(), false),
        (&[], format!("while true; do {rows}; done"), false),
        (&[], format!("while true; do {rows} | to json; done"), false),
        (
            &[],
            format!("while true; do {rows} | to compact; done"),
            false,
        ),
        (&["--tsp"], format!("while true; do {rows}; done"), false),
        (&[], "while true; do echo x >&2; done".into(), true),
    ];
    for (flags, script, watch_stderr) in cases {
        let code = exit_after_reader_closes(flags, &script, watch_stderr)?;
        assert_eq!(code, Some(141), "{script}");
    }
    Ok(())
}

#[test]
fn a_builtin_reports_every_write_error_and_fails_with_status_1() -> Test {
    let dir = Scratch::new("write-error")?;
    let rows = "echo '[{\"a\":1}]' | from json";
    for script in [
        "echo x > /dev/full".to_string(),
        "printf %s x > /dev/full".to_string(),
        format!("{rows} > /dev/full"),
        format!("{rows} | to json > /dev/full"),
        format!("{rows} | to compact > /dev/full"),
        "echo x >&-".to_string(),
    ] {
        let run = koa(&dir, &format!("{script}; echo st=$?"))?;
        assert_eq!(run.stdout, "st=1\n", "{script}");
        assert!(
            run.stderr.contains("write error: "),
            "{script}: {}",
            run.stderr
        );
    }
    let full = koa(&dir, "echo x > /dev/full")?;
    assert!(
        full.stderr
            .contains("echo: write error: No space left on device"),
        "{}",
        full.stderr
    );
    Ok(())
}

#[test]
fn output_that_cannot_reach_the_shells_stdout_fails_the_command_in_every_surface_mode() -> Test {
    let dir = Scratch::new("write-error-stdout")?;
    let rows = "echo '[{\"a\":1}]' | from json";
    for flags in [&[][..], &["--tsp"][..]] {
        for script in ["echo x", rows] {
            let out = hermetic(KOA, &dir)
                .args(flags)
                .args(["-c", &format!("{script}; echo st=$? >&2")])
                .stdout(std::fs::File::options().write(true).open("/dev/full")?)
                .output()?;
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(stderr.contains("st=1"), "{flags:?} {script}: {stderr}");
            assert!(
                stderr.contains("write error: "),
                "{flags:?} {script}: {stderr}"
            );
        }
    }
    Ok(())
}
