use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const KOA: &str = env!("CARGO_BIN_EXE_koa");

type Test = Result<(), Box<dyn Error>>;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let dir = std::env::temp_dir().join(format!("koa-core-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("empty-path"))?;
        std::fs::create_dir_all(dir.join("d"))?;
        std::fs::write(dir.join("f.txt"), "content\n")?;
        std::fs::write(dir.join("empty.txt"), "")?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(cwd: &Path, exe: &str, script: &str, isolated_path: bool) -> Result<Output, Box<dyn Error>> {
    let mut cmd = Command::new(exe);
    cmd.args(["-c", script])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if isolated_path {
        cmd.env("PATH", cwd.join("empty-path"));
    }
    Ok(cmd.output()?)
}

fn koa(cwd: &Path, script: &str) -> Result<Output, Box<dyn Error>> {
    run(cwd, KOA, script, true)
}

fn bash(cwd: &Path, script: &str) -> Result<Output, Box<dyn Error>> {
    run(cwd, "bash", script, false)
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

fn same(dir: &Path, script: &str) -> Result<Output, Box<dyn Error>> {
    let got = koa(dir, script)?;
    let want = bash(dir, script)?;
    assert_eq!(
        code(&got),
        code(&want),
        "status for `{script}`: koa {}, bash {}",
        code(&got),
        code(&want)
    );
    assert_eq!(
        stdout(&got),
        stdout(&want),
        "stdout for `{script}`: koa {:?}, bash {:?}",
        stdout(&got),
        stdout(&want)
    );
    Ok(got)
}

fn all_match(dir: &Path, scripts: &[&str]) -> Result<(), Box<dyn Error>> {
    for script in scripts {
        same(dir, script)?;
    }
    Ok(())
}

#[test]
fn truth_statuses_match_bash() -> Test {
    let dir = Scratch::new("truth")?;
    all_match(
        dir.path(),
        &[
            "true",
            "false",
            ":",
            ": a b",
            "true a",
            "false a",
            "! false",
            "! true",
            "false || echo recovered",
            "true && echo yes",
            "false; echo after",
            "true; true; false; echo $?",
        ],
    )?;
    Ok(())
}

#[test]
fn truth_commands_are_silent() -> Test {
    let dir = Scratch::new("truth-silent")?;
    for script in ["true", "false", ":", "! false", "false || true"] {
        let out = same(dir.path(), script)?;
        assert!(
            stderr(&out).is_empty(),
            "`{script}` printed {:?}",
            stderr(&out)
        );
    }
    Ok(())
}

#[test]
fn bracket_file_operations_match_bash() -> Test {
    let dir = Scratch::new("test-files")?;
    all_match(
        dir.path(),
        &[
            "[ -f f.txt ]",
            "[ -f missing ]",
            "[ -d d ]",
            "[ -d f.txt ]",
            "[ -s f.txt ]",
            "[ -s empty.txt ]",
            "[ -e f.txt ]",
            "[ -e missing ]",
            "[ ! -e missing ]",
            "[ ! -f f.txt ]",
            "[ -f f.txt -a -d d ]",
            "[ -f missing -o -d d ]",
            "[ -f missing -a -d d ]",
            "cd /; [ -d etc ] && [ -f etc/hostname ]",
        ],
    )?;
    Ok(())
}

#[test]
fn bracket_string_and_integer_operations_match_bash() -> Test {
    let dir = Scratch::new("test-ops")?;
    all_match(
        dir.path(),
        &[
            "[ \"a\" = \"a\" ]",
            "[ \"a\" = \"b\" ]",
            "[ \"a\" != \"b\" ]",
            "[ 5 -gt 3 ]",
            "[ 5 -lt 3 ]",
            "[ 5 -eq 5 ]",
            "[ 5 -ne 5 ]",
            "[ 2 -le 2 ]",
            "[ 3 -ge 4 ]",
            "[ -z \"\" ]",
            "[ -n \"\" ]",
            "[ \"\" ]",
            "[ \"x\" ]",
            "v=x; [ -v v ]",
            "[ -v nope ]",
            "[ x = x -a y = y ]",
            "[ x = y -o x = x ]",
        ],
    )?;
    Ok(())
}

#[test]
fn option_tests_match_bash() -> Test {
    let dir = Scratch::new("test-options")?;
    all_match(
        dir.path(),
        &[
            "set -e; [ -o errexit ]",
            "set -e; [ -o pipefail ]",
            "[ -o bogus ]",
        ],
    )?;
    Ok(())
}

#[test]
fn test_builtin_form_matches_bash() -> Test {
    let dir = Scratch::new("test-form")?;
    all_match(
        dir.path(),
        &[
            "test -f f.txt",
            "test ! -f f.txt",
            "test",
            "test a = b",
            "test a = a",
            "test 1 -eq 1",
            "x=1; test -v x",
        ],
    )?;
    Ok(())
}

#[test]
fn test_errors_are_status_two_with_a_message() -> Test {
    let dir = Scratch::new("test-errors")?;
    for script in [
        "[ 1 -eq x ]",
        "[ a b ]",
        "[ -f f.txt",
        "[",
        "[ x = y -a ]",
        "test 1 -eq x",
    ] {
        let out = same(dir.path(), script)?;
        assert_eq!(code(&out), 2, "`{script}` must exit 2");
        assert!(
            !stderr(&out).is_empty(),
            "`{script}` must explain itself on stderr"
        );
    }
    let out = same(dir.path(), "[ -f f.txt")?;
    assert!(
        stderr(&out).contains("missing"),
        "stderr was {:?}",
        stderr(&out)
    );
    Ok(())
}

#[test]
fn printf_formats_match_bash() -> Test {
    let dir = Scratch::new("printf")?;
    all_match(
        dir.path(),
        &[
            "printf '%s|%d|%5.2f\\n' text 42 3.14159",
            "printf '[%5.2f]\\n' 12.3456",
            "printf '%s\\n' one two three",
            "printf '%b\\n' 'tab\\there'",
            "printf '[%3d][%-3d][%04d]\\n' 7 7 42",
            "printf '%s %s\\n' '*' '$HOME'",
            "printf '%d\\n' 007",
            "printf '%d-%d\\n' 1 2 3 4",
            "printf -- '%s\\n' -x",
            "printf \"%s\" -v x",
            "printf '\\n'",
            "printf '%s\\n'",
            "printf '%8s|%-8s|\\n' right left",
        ],
    )?;
    Ok(())
}

#[test]
fn printf_v_assigns_instead_of_printing() -> Test {
    let dir = Scratch::new("printf-v")?;
    all_match(
        dir.path(),
        &[
            "printf -v msg '%s=%d' answer 42; printf '%s\\n' \"$msg\"",
            "printf -v num '%5.2f' 3.5; printf '[%s]\\n' \"$num\"",
            "printf -vx '%s' a; printf '[%s]\\n' \"$x\"",
            "printf -v msg '%s=%d' answer 42",
        ],
    )?;
    Ok(())
}

#[test]
fn printf_number_errors_report_and_fail() -> Test {
    let dir = Scratch::new("printf-err")?;
    let out = same(dir.path(), "printf '%d' x")?;
    assert_eq!(code(&out), 1);
    assert_eq!(stdout(&out), "0");
    assert!(
        stderr(&out).contains("koa: printf: x: invalid number"),
        "stderr was {:?}",
        stderr(&out)
    );
    let out = same(dir.path(), "printf '%d' 5.9; printf '[%s]' \"$?\"")?;
    assert!(
        stderr(&out).contains("koa: printf: 5.9: invalid number"),
        "stderr was {:?}",
        stderr(&out)
    );
    let out = same(dir.path(), "printf -v n '%d' y; echo \"[$n]\"")?;
    assert_eq!(stdout(&out), "[0]\n");
    assert!(
        stderr(&out).contains("koa: printf: y: invalid number"),
        "stderr was {:?}",
        stderr(&out)
    );
    Ok(())
}

#[test]
fn let_statuses_match_bash() -> Test {
    let dir = Scratch::new("let")?;
    all_match(
        dir.path(),
        &[
            "let x=5; echo $x",
            "let x=0",
            "let x=5",
            "let \"3>2\"",
            "let \"x=1, y=2\"; echo $y",
            "let \"x=2, y=0\"",
            "let \"x=4\" \"x++\"; echo $x",
            "x=7; let \"y=x*2\"; echo $y",
            "let \"z=-1\"; echo $z",
            "let \"x=2+3\"; echo $x",
        ],
    )?;
    Ok(())
}

#[test]
fn let_errors_match_bash() -> Test {
    let dir = Scratch::new("let-errors")?;
    for script in ["let", "let \"1/0\"", "let \"x=1 y=2\"", "let \"2+\""] {
        let out = same(dir.path(), script)?;
        assert_eq!(code(&out), 1, "`{script}` must exit 1");
        assert!(
            !stderr(&out).is_empty(),
            "`{script}` must explain itself on stderr"
        );
    }
    Ok(())
}
