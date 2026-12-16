use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const KOA: &str = env!("CARGO_BIN_EXE_koa");

type Test = Result<(), Box<dyn Error>>;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let dir = std::env::temp_dir().join(format!("koa-native-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("empty-path"))?;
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

fn koa(cwd: &Path, script: &str) -> Result<Output, Box<dyn Error>> {
    Ok(Command::new(KOA)
        .args(["-c", script])
        .current_dir(cwd)
        .env("PATH", cwd.join("empty-path"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?)
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn unexported_variables_stay_out_of_children() -> Test {
    let dir = Scratch::new("export")?;
    let out = koa(
        dir.path(),
        "X=1; export Y=2; Z=3; export Z; /bin/sh -c 'echo x=${X-unset} y=${Y-unset} z=${Z-unset}'",
    )?;
    assert_eq!(stdout(&out), "x=unset y=2 z=3\n");
    Ok(())
}

#[test]
fn a_temporary_assignment_reaches_only_its_command() -> Test {
    let dir = Scratch::new("temp-env")?;
    let out = koa(
        dir.path(),
        "T=once /bin/sh -c 'echo in=${T-unset}'; /bin/sh -c 'echo after=${T-unset}'; echo shell=$T",
    )?;
    assert_eq!(stdout(&out), "in=once\nafter=unset\nshell=\n");
    Ok(())
}

#[test]
fn redirections_apply_left_to_right() -> Test {
    let dir = Scratch::new("order")?;
    let both = "/bin/sh -c 'echo out; echo err >&2'";
    let out = koa(dir.path(), &format!("{both} 2>&1 >first"))?;
    assert_eq!(stdout(&out), "err\n");
    assert_eq!(std::fs::read_to_string(dir.path().join("first"))?, "out\n");

    let out = koa(dir.path(), &format!("{both} >second 2>&1"))?;
    assert_eq!(stdout(&out), "");
    let combined = std::fs::read_to_string(dir.path().join("second"))?;
    assert!(combined.contains("out\n") && combined.contains("err\n"));
    Ok(())
}

#[test]
fn builtin_diagnostics_follow_stderr_redirections() -> Test {
    let dir = Scratch::new("builtin-err")?;
    let out = koa(dir.path(), "cat missing-file 2>errors; echo status=$?")?;
    assert_eq!(stdout(&out), "status=1\n");
    assert!(!std::fs::read_to_string(dir.path().join("errors"))?.is_empty());
    assert!(out.stderr.is_empty());
    Ok(())
}

fn fields(dir: &Path, setup: &str) -> Result<String, Box<dyn Error>> {
    let out = koa(dir, &format!("{setup}; /usr/bin/printf '[%s]' \"$@\""))?;
    Ok(stdout(&out))
}

#[test]
fn unquoted_expansions_split_on_the_default_ifs() -> Test {
    let dir = Scratch::new("ifs-default")?;
    assert_eq!(
        fields(dir.path(), "v='  a  b   c '; set -- $v")?,
        "[a][b][c]"
    );
    assert_eq!(fields(dir.path(), "v='a  b'; set -- \"$v\"")?, "[a  b]");
    Ok(())
}

#[test]
fn a_custom_ifs_keeps_empty_fields_between_delimiters() -> Test {
    let dir = Scratch::new("ifs-custom")?;
    assert_eq!(
        fields(dir.path(), "IFS=:; v=a:b::c:; set -- $v")?,
        "[a][b][][c]"
    );
    assert_eq!(
        fields(dir.path(), "IFS=': '; v='a : b'; set -- $v")?,
        "[a][b]"
    );
    Ok(())
}

#[test]
fn a_null_ifs_disables_splitting() -> Test {
    let dir = Scratch::new("ifs-null")?;
    assert_eq!(fields(dir.path(), "IFS=; v='a b'; set -- $v")?, "[a b]");
    Ok(())
}

#[test]
fn quoted_at_keeps_each_parameter_as_its_own_field() -> Test {
    let dir = Scratch::new("at")?;
    assert_eq!(
        fields(dir.path(), "set -- 'a b' '' c; set -- \"$@\"")?,
        "[a b][][c]"
    );
    assert_eq!(
        fields(dir.path(), "set -- 'a b' c; set -- $@")?,
        "[a][b][c]"
    );
    assert_eq!(fields(dir.path(), "set --; set -- \"$@\" x")?, "[x]");
    Ok(())
}

#[test]
fn unquoted_empty_expansions_vanish_and_quoted_ones_stay() -> Test {
    let dir = Scratch::new("empty")?;
    assert_eq!(fields(dir.path(), "e=; set -- $e x \"$e\" ''")?, "[x][][]");
    Ok(())
}

#[test]
fn star_joins_on_the_first_ifs_character() -> Test {
    let dir = Scratch::new("star")?;
    let out = koa(
        dir.path(),
        "set -- a b c; IFS=-; echo \"$*\"; IFS=; echo \"$*\"",
    )?;
    assert_eq!(stdout(&out), "a-b-c\nabc\n");
    Ok(())
}

#[test]
fn pipestatus_holds_the_first_status_when_read_as_a_scalar() -> Test {
    let dir = Scratch::new("pipestatus")?;
    let out = koa(
        dir.path(),
        "/bin/sh -c 'exit 3' | /bin/sh -c 'exit 2' | /bin/true; echo $PIPESTATUS",
    )?;
    assert_eq!(stdout(&out), "3\n");
    Ok(())
}

#[test]
fn exit_status_is_the_last_commands() -> Test {
    let dir = Scratch::new("status")?;
    let out = koa(dir.path(), "exit 7")?;
    assert_eq!(out.status.code(), Some(7));
    Ok(())
}
