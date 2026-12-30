#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use nix::fcntl::{FcntlArg, fcntl};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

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

#[test]
fn a_signal_runs_the_exit_trap_and_leaves_no_job_behind() -> Test {
    let hold = "sh -c 'echo $$ > $0.new; mv $0.new $0; exec sleep 30'";
    let scripts = [
        format!("trap 'echo trap' EXIT; {hold} pid & wait"),
        format!("trap 'echo trap' EXIT; x=$({hold} pid)"),
        format!("x=$({hold} pid)"),
        format!("(trap 'echo job' EXIT; {hold} pid) & wait"),
    ];
    for script in scripts {
        let dir = Scratch::new("trap-term")?;
        let koa = hermetic(KOA, &dir)
            .args(["-c", &script])
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()?;
        let start = Instant::now();
        let pid = loop {
            if let Ok(pid) = std::fs::read_to_string(dir.join("pid")) {
                break pid;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{script}");
            std::thread::sleep(Duration::from_millis(20));
        };
        let group = Pid::from_raw(i32::try_from(koa.id())?);
        killpg(group, Signal::SIGTERM)?;
        let out = koa.wait_with_output()?;
        assert_eq!(out.status.signal(), Some(15), "{script}");
        let trapped = script.starts_with("trap");
        assert_eq!(out.stdout == b"trap\n", trapped, "{script}");
        let left = Path::new("/proc").join(pid.trim());
        while std::fs::read(left.join("cmdline")).is_ok_and(|line| !line.is_empty()) {
            assert!(start.elapsed() < Duration::from_secs(10), "{script}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Ok(())
}

#[test]
fn a_running_and_a_killed_koa_leave_only_the_users_files() -> Test {
    let dir = Scratch::new("undo-store")?;
    std::fs::write(dir.join("f"), "original\n")?;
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
    assert_eq!(names(&dir)?, ["f"], "while koa runs");
    doomed.kill()?;
    doomed.wait()?;
    assert_eq!(names(&dir)?, ["f"], "after koa was killed");
    Ok(())
}

fn names(dir: &Path) -> Result<Vec<String>, std::io::Error> {
    std::fs::read_dir(dir)?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect()
}

/// Linux gives a user with many open pipes new ones of one or two pages instead of sixteen.
#[test]
fn text_larger_than_a_small_pipe_reaches_a_program() -> Test {
    let mut held = Vec::new();
    let small = loop {
        let pipe = std::io::pipe()?;
        let holds = fcntl(pipe.1.as_raw_fd(), FcntlArg::F_GETPIPE_SZ)?;
        if holds <= 8192 || held.len() == 400 {
            break holds <= 8192;
        }
        let _ = fcntl(pipe.1.as_raw_fd(), FcntlArg::F_SETPIPE_SZ(1 << 20));
        held.push(pipe);
    };
    assert!(small, "could not use up the pipe budget of this user");
    let dir = Scratch::new("small-pipe")?;
    let script =
        "printf '%020000d' 1 | /usr/bin/wc -c; /usr/bin/wc -c <<< \"$(printf '%020000d' 1)\"";
    let out = hermetic("timeout", &dir)
        .args(["10", KOA, "-c", script])
        .output()?;
    drop(held);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "20000\n20001\n");
    Ok(())
}

#[test]
fn undo_works_under_an_inherited_file_size_limit() -> Test {
    let dir = Scratch::new("undo-fsize")?;
    let script = "for i in 1 2 3 4; do printf '%03000d' $i > f$i; done; rm f1 f2 f3 f4; undo; cat --raw f1 f2 f3 f4 | wc -c";
    let out = hermetic("sh", &dir)
        .args(["-c", "ulimit -f 8; exec \"$KOA\" -c \"$1\"", "sh", script])
        .output()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.lines().last(), Some("12000"), "{out:?}");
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
            "head -c 83886083 /dev/urandom > big; head -c 70000001 /dev/urandom > big2; echo small > s; sha256sum big big2 s > sum",
        ])
        .status()?;
    assert!(sum.success());
    let out = koa(
        &dir,
        "echo earlier > f; rm s big big2; undo; echo st=$?; cat --raw f; /usr/bin/sha256sum -c sum",
    )?;
    if can_reflink {
        assert!(
            out.stdout.ends_with("big: OK\nbig2: OK\ns: OK\n"),
            "{} {}",
            out.stdout,
            out.stderr
        );
    } else {
        assert!(out.stderr.contains("cannot bring back"), "{}", out.stderr);
        assert!(out.stderr.contains("/big2 (larger"), "{}", out.stderr);
        assert!(out.stdout.starts_with("st=1\nearlier\n"), "{}", out.stdout);
        assert!(out.stdout.ends_with("s: OK\n"), "{}", out.stdout);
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
fn a_command_on_stdin_answers_while_the_pipe_is_open() -> Test {
    let dir = Scratch::new("open-pipe")?;
    let mut child = hermetic(KOA, &dir).stdin(Stdio::piped()).spawn()?;
    let mut input = child.stdin.take().ok_or("no stdin")?;
    let mut output = BufReader::new(child.stdout.take().ok_or("no stdout")?);
    for want in ["1\n", "2\n"] {
        input.write_all(b"n=$((n + 1)); echo $n\n")?;
        let mut got = String::new();
        output.read_line(&mut got)?;
        assert_eq!(got, want);
    }
    drop(input);
    assert!(child.wait()?.success());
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
    let session = shell_core::Session::new(false)?;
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

#[test]
fn start_flags_combine_in_every_order() -> Test {
    let dir = Scratch::new("start-flags")?;
    std::fs::write(dir.join("s.sh"), "echo \"$0|$1\"\n")?;
    let strict = "echo \"$-|$0|$*\"; false | true; echo after";
    for args in [
        &["-euo", "pipefail", "-c", strict, "n", "a", "b"][..],
        &["-eu", "-o", "pipefail", "-c", strict, "n", "a", "b"],
        &["-c", "-euo", "pipefail", strict, "n", "a", "b"],
        &["-ceuo", "pipefail", "--", strict, "n", "a", "b"],
        &[
            "--norc",
            "-e",
            "--noprofile",
            "-uo",
            "pipefail",
            "--login",
            "-c",
            strict,
            "n",
            "a",
            "b",
        ],
        &["-oeu", "pipefail", "-lc", strict, "n", "a", "b"],
    ] {
        let out = run(&dir, KOA, args, None)?;
        let (flags, rest) = out.stdout.split_once('|').ok_or("no flags")?;
        assert!(
            flags.contains('e') && flags.contains('u'),
            "{args:?} {flags}"
        );
        assert_eq!((rest, out.code), ("n|a b\n", 1), "{args:?} {}", out.stderr);
    }
    for (args, stdout) in [
        (&["-e", "+e", "-c", "false; echo on"][..], "on\n"),
        (
            &["-o", "errexit", "+o", "errexit", "-c", "false; echo on"],
            "on\n",
        ),
        (&["-O", "nullglob", "-c", "echo x /nope*"], "x\n"),
        (
            &["-O", "nullglob", "+O", "nullglob", "-c", "echo /nope*"],
            "/nope*\n",
        ),
        (&["--noprofile", "--norc", "s.sh", "-c"], "s.sh|-c\n"),
        (&["-", "s.sh", "a"], "s.sh|a\n"),
        (&["-norc", "-noprofile", "-c", "echo hi"], "hi\n"),
        (&["--rcfile", "missing", "-c", "echo hi"], "hi\n"),
        (
            &["--init-file", "s.sh", "-ic", "echo hi", "n", "a"],
            "n|a\nhi\n",
        ),
        (&["--norc", "--rcfile", "s.sh", "-ic", "echo hi"], "hi\n"),
    ] {
        let out = run(&dir, KOA, args, None)?;
        assert_eq!((out.stdout.as_str(), out.code), (stdout, 0), "{args:?}");
    }
    let piped = run(
        &dir,
        KOA,
        &["-es", "--", "a"],
        Some("echo $1\nfalse\necho no\n"),
    )?;
    assert_eq!((piped.stdout.as_str(), piped.code), ("a\n", 1));
    Ok(())
}

#[test]
fn start_flags_koa_cannot_honour_are_refused_with_status_2() -> Test {
    let dir = Scratch::new("bad-start-flags")?;
    for (args, message) in [
        (&["--bogus", "-c", "echo hi"][..], "--bogus: invalid option"),
        (&["--bogus"], "--bogus: invalid option"),
        (&["-z", "-c", "echo hi"], "-z: invalid option"),
        (&["--posix", "-c", "echo hi"], "--posix: not supported"),
        (&["-vc", "echo hi"], "-v (verbose): not supported"),
        (&["-o", "posix", "-c", "echo hi"], "-o posix: not supported"),
        (
            &["-o", "bogus", "-c", "echo hi"],
            "-o bogus: invalid option",
        ),
        (
            &["-O", "lastpipe", "-c", "echo hi"],
            "-O lastpipe: not supported",
        ),
        (&["+B", "-c", "echo hi"], "+B (braceexpand): not supported"),
        (&["--rcfile"], "--rcfile requires a file"),
        (&["-c"], "-c requires a command string"),
        (&["-euo"], "-o requires an option name"),
    ] {
        let out = run(&dir, KOA, args, None)?;
        assert_eq!((out.stdout.as_str(), out.code), ("", 2), "{args:?}");
        assert_eq!(out.stderr, format!("koa: {message}\n"), "{args:?}");
    }
    Ok(())
}

#[test]
fn jobs_reports_a_finished_job_one_time_and_only_where_it_was_started() -> Test {
    let dir = Scratch::new("finished-jobs")?;
    let out = koa(
        &dir,
        "(exit 3) & while [ -n \"$(jobs)\" ]; do sleep 0.01; done; jobs -p; jobs -r; jobs -n; jobs",
    )?;
    assert_eq!(
        out.stdout,
        format!("[1]+  {:<27}(exit 3)\n", "Exit 3"),
        "{}",
        out.stderr
    );
    Ok(())
}
