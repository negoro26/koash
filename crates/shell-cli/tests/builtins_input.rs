#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const KOA: &str = env!("CARGO_BIN_EXE_koa");
const BASH: &str = "bash";

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("koa-input-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        Self(dir.canonicalize().expect("canonical scratch dir"))
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn q(&self, rel: &str) -> String {
        format!("'{}'", self.path(rel).display())
    }

    fn write(&self, rel: &str, content: &[u8]) -> PathBuf {
        let p = self.path(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).expect("parent dir");
        }
        std::fs::write(&p, content).expect("write fixture");
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: i32,
    stdout: String,
}

fn run_shell(cwd: &Path, shell: &str, script: &str, stdin: Option<&[u8]>) -> Run {
    let mut cmd = Command::new(shell);
    cmd.arg("-c")
        .arg(script)
        .current_dir(cwd)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("CDPATH");
    let mut child = cmd.spawn().expect("spawn shell");
    if let Some(bytes) = stdin {
        let mut pipe = child.stdin.take().expect("stdin pipe");
        pipe.write_all(bytes).expect("feed stdin");
    }
    let out = child.wait_with_output().expect("collect output");
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
    }
}

/// Runs `script` under koa and bash and requires identical stdout and exit
/// status. stderr is not compared: koa prefixes its diagnostics with `koa:`
/// and the two shells word operand errors differently.
fn same(s: &Scratch, script: &str, stdin: Option<&[u8]>) {
    let koa = run_shell(&s.0, KOA, script, stdin);
    let bash = run_shell(&s.0, BASH, script, stdin);
    assert_eq!(
        koa.stdout, bash.stdout,
        "koa stdout differs from bash for {script:?}"
    );
    assert_eq!(
        koa.code, bash.code,
        "koa status {} differs from bash {} for {script:?}",
        koa.code, bash.code
    );
}

fn koa_out(s: &Scratch, script: &str, stdin: Option<&[u8]>, stdout: &str, code: i32) {
    let koa = run_shell(&s.0, KOA, script, stdin);
    assert_eq!(koa.stdout, stdout, "koa stdout for {script:?}");
    assert_eq!(koa.code, code, "koa status for {script:?}");
}

#[test]
fn read_from_a_here_string_splits_on_ifs_with_the_last_name_taking_the_rest() {
    let s = Scratch::new("read-here");
    koa_out(
        &s,
        r#"read a b <<< 'x y z'; echo "[$a][$b]""#,
        None,
        "[x][y z]\n",
        0,
    );
    same(&s, r#"read a <<< 'x y z'; echo "[$a]""#, None);
    same(&s, r#"read a b c <<< 'x y'; echo "[$a][$b][$c]""#, None);
    same(&s, r#"read a b <<< 'x  y   z'; echo "[$a][$b]""#, None);
    same(&s, r#"read a b <<< 'x y  '; echo "[$a][$b]""#, None);
    same(&s, r#"read x <<< ''; echo "[$x] $?" "#, None);
    koa_out(
        &s,
        r#"read -a arr <<< 'a b  c'; echo "${#arr[@]}:${arr[1]}""#,
        None,
        "3:b\n",
        0,
    );
    same(
        &s,
        r#"IFS=':'; read a b <<< 'a:b:c'; echo "[$a][$b]""#,
        None,
    );
    same(
        &s,
        r#"IFS=':'; read -a arr <<< 'a:b:c'; echo "${#arr[@]}:${arr[2]}""#,
        None,
    );
    same(&s, r#"IFS=; read a b <<< 'x y'; echo "[$a][$b]""#, None);
}

#[test]
fn read_backslash_handling_depends_on_raw() {
    let s = Scratch::new("read-raw");
    same(&s, r#"read -r a b <<< 'x\ y'; echo "[$a][$b]""#, None);
    same(&s, r#"read a b <<< 'x\ y'; echo "[$a][$b]""#, None);
    same(&s, r#"read -r x <<< '\n'; echo "[$x]""#, None);
    s.write("cont", b"ab\\\ncd\n");
    same(
        &s,
        &format!("read x < {}; echo \"[$x] $?\"", s.q("cont")),
        None,
    );
}

#[test]
fn read_limits_the_record_with_n_and_d() {
    let s = Scratch::new("read-n-d");
    same(&s, r#"read -n 2 x <<< 'abcdef'; echo "[$x]""#, None);
    same(&s, r#"read -n 99 x <<< 'ab'; echo "[$x] $?" "#, None);
    same(&s, r#"read -d ':' x <<< 'a:b:c'; echo "[$x]""#, None);
    same(&s, r#"read -d ':' a b <<< 'a:b:c'; echo "[$a][$b]""#, None);
    s.write("three", b"abc\n");
    same(
        &s,
        &format!("read -n 2 x < {}; echo \"[$x] $?\"", s.q("three")),
        None,
    );
    same(&s, r#"read -n 0 x <<< 'ab'; echo "[$x] $?" "#, None);
    same(&s, r#"read -n zz x; echo "$?""#, None);
    same(&s, r#"read -n -1 x; echo "$?""#, None);
}

#[test]
fn read_from_a_file_reopens_per_command_and_reports_eof_status() {
    let s = Scratch::new("read-file");
    s.write("two", b"hello world\nsecond\n");
    s.write("tail", b"l1\nl2");
    koa_out(
        &s,
        &format!("read -r line < {}; echo \"[$line] $?\"", s.q("two")),
        None,
        "[hello world] 0\n",
        0,
    );
    same(
        &s,
        &format!(
            "read -r l1 < {}; read -r l2 < {}; echo \"$l1|$l2\"",
            s.q("two"),
            s.q("two")
        ),
        None,
    );
    same(&s, r#"read x < /dev/null; echo "[$x] $?" "#, None);
}

#[test]
fn read_consumes_only_one_record_from_the_process_stdin() {
    let s = Scratch::new("read-stdin");
    same(&s, r#"read x; echo "[$x] $?" "#, Some(b"abc"));
    same(&s, r#"read a; read b; echo "$a$b""#, Some(b"a\nb\n"));
    same(
        &s,
        r#"read a; read b; read c; echo "$a$b$c""#,
        Some(b"a\nb\nc\n"),
    );
    same(&s, r#"printf 'a\\nb' | read -r x; echo $?"#, None);
    same(&s, r#"printf 'a\nb\n' | read -r x; echo $?"#, None);
}

#[test]
fn read_prompt_and_silent_are_no_ops_off_a_terminal() {
    let s = Scratch::new("read-ps");
    same(&s, r#"read -p 'PR> ' x <<< 'v'; echo "[$x]""#, None);
    same(&s, r#"read -s x <<< 'v'; echo "[$x] $?" "#, None);
}

#[test]
fn read_names_are_validated_and_reply_defaults_to_the_raw_record() {
    let s = Scratch::new("read-names");
    same(&s, r#"read x 9; echo "$?""#, None);
    same(&s, r#"read -a 9; echo "$?""#, None);
    same(&s, r#"read REPLY <<< '  x  '; echo "[$REPLY]""#, None);
    same(&s, r#"read <<< '  x  '; echo "[$REPLY]""#, None);
}

#[test]
fn mapfile_reads_records_from_a_here_string_into_an_array() {
    let s = Scratch::new("mapfile-here");
    koa_out(
        &s,
        r#"mapfile -t arr <<< $'a\nb\nc'; echo "${#arr[@]} ${arr[0]} ${arr[2]}""#,
        None,
        "3 a c\n",
        0,
    );
    same(&s, r#"readarray -t arr <<< 'q'; echo "${arr[0]}""#, None);
    same(
        &s,
        r#"mapfile -t -n 2 arr <<< $'a\nb\nc'; echo "${#arr[@]}""#,
        None,
    );
    same(
        &s,
        r#"mapfile -t -s 1 arr <<< $'a\nb\nc'; echo "${arr[0]}""#,
        None,
    );
    same(
        &s,
        r#"mapfile -t -d ':' arr <<< 'a:b'; echo "${#arr[@]}:${arr[1]}""#,
        None,
    );
    same(&s, r#"mapfile arr <<< 'x'; echo "${MAPFILE[0]}""#, None);
    same(&s, r#"mapfile -t arr <<< ''; echo "${#arr[@]}""#, None);
    same(
        &s,
        r#"mapfile -t -s 5 arr <<< $'a\nb'; echo "${#arr[@]} $?" "#,
        None,
    );
    same(
        &s,
        r#"mapfile -t arr < /dev/null; echo "${#arr[@]} $?" "#,
        None,
    );
}

#[test]
fn mapfile_keeps_the_delimiter_unless_trimmed_and_stops_at_eof() {
    let s = Scratch::new("mapfile-file");
    s.write("no-nl", b"p\nq");
    s.write("keep", b"aXbX");
    same(
        &s,
        &format!(
            "mapfile -t arr < {}; echo \"${{#arr[@]}}:${{arr[1]}}\"",
            s.q("no-nl")
        ),
        None,
    );
    same(
        &s,
        &format!(
            "mapfile -t -d X arr < {}; echo \"${{#arr[@]}}:${{arr[1]}}\"",
            s.q("keep")
        ),
        None,
    );
    same(
        &s,
        &format!("mapfile arr < {}; echo \"[${{arr[0]}}]\"", s.q("keep")),
        None,
    );
    same(&s, r#"mapfile 9; echo "$?""#, None);
}

#[test]
fn shift_moves_the_positional_parameters() {
    let s = Scratch::new("shift");
    koa_out(
        &s,
        r#"set -- a b c; shift 2; echo "$# $1""#,
        None,
        "1 c\n",
        0,
    );
    same(&s, r#"set -- a b c; shift; echo "$# $1""#, None);
    same(&s, r#"set -- a b c; shift; shift; echo "$# $1""#, None);
    same(&s, r#"set -- a; shift; echo "$#""#, None);
    same(&s, r#"shift; echo "$?""#, None);
    same(&s, r#"set -- a b; shift 0; echo "$# $?" "#, None);
    same(&s, r#"set -- a b; shift 5; echo "$?""#, None);
    same(&s, r#"set -- a b c; shift -- 1; echo "$1 $?" "#, None);
    same(&s, r#"set -- a b; shift +1; echo "$# $?" "#, None);
    koa_out(&s, r#"set -- a b; shift 1 2"#, None, "", 2);
    koa_out(&s, r#"set -- a b; shift abc"#, None, "", 2);
    same(&s, r#"set -- a b; shift -1; echo "$?""#, None);
}

#[test]
fn getopts_walks_option_characters_across_words() {
    let s = Scratch::new("getopts");
    koa_out(
        &s,
        r#"set -- -ab -c val; OPTIND=1; getopts 'abc:' o; echo "$o $OPTIND"; getopts 'abc:' o; echo "$o $OPTARG $OPTIND"; getopts 'abc:' o; echo "$o $OPTARG $OPTIND""#,
        None,
        "a 1\nb  2\nc val 4\n",
        0,
    );
    same(
        &s,
        r#"set -- -a -b; OPTIND=1; getopts 'ab' o; echo "$o $OPTIND"; getopts 'ab' o; echo "$o $OPTIND $?" "#,
        None,
    );
    same(
        &s,
        r#"set -- x; OPTIND=1; getopts 'a' o; echo "$o $?" "#,
        None,
    );
    same(&s, r#"getopts 'a' o; echo "$o $OPTIND $?" "#, None);
    same(
        &s,
        r#"set -- -z; OPTIND=1; getopts 'ab' o; echo "$o $?" "#,
        None,
    );
    same(
        &s,
        r#"set -- -z; OPTIND=1; getopts ':ab' o; echo "$o $OPTARG $?" "#,
        None,
    );
    same(
        &s,
        r#"set -- -c; OPTIND=1; getopts 'c:' o; echo "$o $?" "#,
        None,
    );
    same(
        &s,
        r#"set -- -c; OPTIND=1; getopts ':c:' o; echo "$o $OPTARG $?" "#,
        None,
    );
    same(
        &s,
        r#"set -- -cval; OPTIND=1; getopts 'c:' o; echo "$o $OPTARG $OPTIND""#,
        None,
    );
    same(
        &s,
        r#"set -- a; OPTIND=1; getopts 'a' o -- -a; echo "$o $OPTIND $?" "#,
        None,
    );
    same(
        &s,
        r#"set -- - -a; OPTIND=1; getopts 'a' o; echo "$o $OPTIND $?" "#,
        None,
    );
    same(
        &s,
        r#"OPTIND=1; getopts 'abc' o -a; echo "$o $OPTIND""#,
        None,
    );
    same(
        &s,
        r#"unset OPTIND; getopts 'a' o -a; echo "$o $OPTIND""#,
        None,
    );
    same(
        &s,
        r#"OPTIND=0; set -- -a; getopts 'a' o; echo "$o $OPTIND $?" "#,
        None,
    );
    same(
        &s,
        r#"OPTIND=99; getopts 'a' o -a; echo "$o $OPTIND $?" "#,
        None,
    );
    same(&s, r#"getopts 'a' 9; echo "$?""#, None);
    same(&s, r#"getopts; echo "$?""#, None);
}
