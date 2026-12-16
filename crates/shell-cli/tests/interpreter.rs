use std::error::Error;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

type Test = Result<(), Box<dyn Error>>;

const KOA: &str = env!("CARGO_BIN_EXE_koa");

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let dir = std::env::temp_dir().join(format!("koa-interp-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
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

struct Ran {
    status: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run(
    shell: &str,
    dir: &Path,
    args: &[&str],
    stdin: Option<&str>,
    deadline: Duration,
) -> Result<Ran, Box<dyn Error>> {
    let mut child = Command::new(shell)
        .args(args)
        .current_dir(dir)
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("HOME", dir)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(text.as_bytes())?;
    }
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() > deadline {
            child.kill()?;
            child.wait()?;
            return Err(format!("{shell} {args:?} exceeded {deadline:?}").into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = child.wait_with_output()?;
    Ok(Ran {
        status: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

fn script_run(shell: &str, dir: &Path, script: &str) -> Result<Ran, Box<dyn Error>> {
    std::fs::write(dir.join("case.sh"), script)?;
    run(shell, dir, &["case.sh"], None, Duration::from_secs(10))
}

fn matches_bash(group: &str, cases: &[(&str, &str)]) -> Test {
    let mut mismatches = Vec::new();
    for (name, script) in cases {
        let dir = Scratch::new(&format!("{group}-{}", name.replace(' ', "-")))?;
        let want = script_run("bash", dir.path(), script)?;
        let got = script_run(KOA, dir.path(), script)?;
        if want.status != got.status
            || want.stdout != got.stdout
            || want.stderr.is_empty() != got.stderr.is_empty()
        {
            mismatches.push(format!(
                "{name}: bash {:?} {:?} (stderr {}), koa {:?} {:?} (stderr {:?})",
                want.status,
                want.stdout,
                !want.stderr.is_empty(),
                got.status,
                got.stdout,
                got.stderr
            ));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    Ok(())
}

#[test]
fn loops_cases_and_conditions_match_bash() -> Test {
    matches_bash(
        "flow",
        &[
            (
                "break and continue levels",
                "for i in 1 2 3; do for j in a b; do [ $j = b ] && continue 2; echo $i$j; done; done\nwhile true; do while true; do break 2; done; done; echo out",
            ),
            (
                "until and while status",
                "i=0; until [ $i -ge 3 ]; do i=$((i+1)); done; echo $i\nwhile false; do :; done; echo $?\nfor x in; do :; done; echo $?",
            ),
            (
                "case terminators",
                "case a in a) echo A;& b) echo B;;& c) echo C;; *) echo star;; esac\ncase x in a) :;; esac; echo $?",
            ),
            (
                "case pattern quoting",
                "v='x*'; case xyz in $v) echo glob;; esac\ncase xyz in \"$v\") echo lit;; *) echo no;; esac\ncase Q in [[:upper:]]) echo up;; esac",
            ),
            (
                "arithmetic loops",
                "for (( i=0; i<3; i++ )); do echo c$i; done\nfor (( ; ; )); do break; done\n(( 3 > 2 )) && echo big; (( 0 )); echo $?",
            ),
            (
                "double bracket",
                "[[ abc == a* ]] && echo m1\n[[ abc == \"a*\" ]] || echo m2\n[[ abc =~ ^a(.)c$ ]] && echo m3 ${BASH_REMATCH[1]}\n[[ 5 -gt 3 && ( 1 -eq 1 || 2 -eq 3 ) ]] && echo m4\nx=7; [[ x -eq 7 ]] && echo m5\n[[ a < b ]] && echo m6\n[[ -z '' && ! -n '' ]] && echo m7",
            ),
            (
                "for over positional",
                "set -- a 'b c'; for x; do echo \"[$x]\"; done; for x in \"$@\"; do echo \"<$x>\"; done",
            ),
        ],
    )
}

#[test]
fn errexit_exemptions_match_bash() -> Test {
    matches_bash(
        "errexit",
        &[
            (
                "function failure",
                "set -e\nf() { false; echo in-f; }\nf\necho no",
            ),
            (
                "condition and list",
                "set -e\nif false; then :; fi\nfalse && true\n! false\n{ false && true; }\necho kept",
            ),
            (
                "function in or list",
                "set -e\nf() { false; echo in-f; }\nf || echo handled\necho after",
            ),
            (
                "function ending in and list",
                "set -e\ng() { false && true; }\ng\necho no",
            ),
            (
                "subshell in or list",
                "set -e\n(false; echo inner) || echo outer\necho end",
            ),
            ("subshell exit status", "set -e\n(exit 3)\necho no"),
            ("command substitution", "set -e\nx=$(false)\necho no"),
            (
                "double bracket and arithmetic",
                "set -e\n[[ a == a ]]\n(( 1 ))\n[[ a == b ]] || echo alt\n(( 0 ))\necho no",
            ),
            (
                "loops and case",
                "set -e\nwhile false; do :; done\nuntil true; do :; done\ncase x in y) :;; esac\nfor i in 1; do false || true; done\necho ok",
            ),
            (
                "pipeline",
                "set -e\nfalse | cat\necho piped\nfalse | false\necho no",
            ),
            ("pipefail", "set -eo pipefail\nfalse | cat\necho no"),
            ("negated", "set -e\n! true\necho kept\nfalse\necho no"),
        ],
    )
}

#[test]
fn functions_subshells_and_substitutions_match_bash() -> Test {
    matches_bash(
        "functions",
        &[
            (
                "arguments and return",
                "f() { echo \"$1 $#\"; return 3; }\nf a b; echo $?\nf && echo no || echo or\n! f; echo $?",
            ),
            (
                "bare return keeps status",
                "f() { return; }\nfalse; f; echo $?\ng() { true; return; }\nfalse; g; echo $?",
            ),
            (
                "redefinition and nesting",
                "f() { echo one; }\nf() { echo two; }\nf\nh() { k() { echo inner; }; k; }\nh; k",
            ),
            (
                "temporary assignment",
                "a=1\nf() { echo $a; }\na=9 f\necho $a",
            ),
            (
                "subshell isolation",
                "x=1\n( x=2; echo $x )\necho $x\n{ x=3; }\necho $x\n(exit 4); echo $?\n(f() { :; }); type f >/dev/null 2>&1; echo $?",
            ),
            (
                "command substitution nesting",
                "x=$(for i in 1 2 3; do echo $i; done)\necho \"$x\"\ny=$(f() { echo inner; }; f)\necho $y\nz=$( (echo a; echo b) | tr a-z A-Z )\necho $z\necho $(echo a; echo b)",
            ),
            (
                "exit stops at subshell",
                "f() { exit 4; echo no; }\n(f); echo sub=$?\nf\necho no",
            ),
            (
                "command bypasses functions",
                "echo() { builtin_missing; }\ncommand echo plain\nunset -f echo 2>/dev/null",
            ),
            (
                "eval and source",
                "eval 'a=1; b=2'\necho $a $b\neval\necho $?\nf() { eval 'return 5'; echo no; }\nf; echo $?\nprintf 'y=7\\nf() { echo lib $1; }\\n' > lib.sh\n. ./lib.sh\nf z; echo $y\nset -- p q\nsource lib.sh a b\necho $1 $2",
            ),
            (
                "pattern operators",
                "x=abc.tar.gz\necho ${x%.*} ${x%%.*} ${x#*.} ${x##*.} ${x/./-} ${x//./-} ${x/#a/X} ${x/%gz/Z}\ny=aaa; echo ${y//a/bb} ${y/a} ${y//a}\na=(1 2 3); echo ${a[@]/2/X}",
            ),
            (
                "globs",
                "touch a.txt b.txt .hid c.log\necho *.txt\necho [ab].txt\necho *\necho .h*\necho [[:alpha:]].log\necho nomatch*",
            ),
        ],
    )
}

#[test]
fn compound_and_function_pipeline_stages_match_bash() -> Test {
    matches_bash(
        "stages",
        &[
            (
                "compound stages",
                "{ echo a; echo b; } | { tr a-z A-Z; echo tail; }\nfor i in 1 2 3; do echo $i; done | tail -1\nif true; then echo yes; fi | tr a-z A-Z",
            ),
            (
                "function stage",
                "f() { echo f1; echo f2; }\nf | tail -1\ng() { echo \"$@\"; }\ng 'a b' \"c d\" | tr a-z A-Z\nFOO=bar g z | tr a-z A-Z",
            ),
            (
                "stage state is private",
                "a=1\n{ a=2; echo $a; } | tr a-z A-Z\necho $a\nf() { a=3; }\nf | cat\necho $a",
            ),
            (
                "heredoc inside stage",
                "f() { tr a-z A-Z <<EOF\nheredoc $1\nEOF\n}\nf x | tr A-Z a-z\n{ tr a-z A-Z <<EOF\nbrace\nEOF\n} | tr A-Z a-z",
            ),
            (
                "errexit inside stage",
                "set -e\nf() { echo a; false; echo b; }\nf | tr a-z A-Z\necho end",
            ),
            (
                "pipestatus",
                "{ exit 3; } | { exit 4; } | true\necho ${PIPESTATUS[@]}\nf() { return 5; }\nf | true; echo ${PIPESTATUS[0]}",
            ),
            (
                "background jobs",
                "{ sleep 0.1; echo bg-done; } &\nwait\nf() { echo bg-f; }\nf &\nwait $!\necho rc=$?",
            ),
        ],
    )
}

#[test]
fn redirections_traps_and_exec_match_bash() -> Test {
    matches_bash(
        "io",
        &[
            (
                "compound redirections",
                "{ echo out; echo err >&2; } 2>/dev/null\n{ echo a; echo b; } > o.txt; tr a-z A-Z < o.txt\nfor w in x y; do echo $w; done > o3.txt; tr a-z A-Z < o3.txt\nf() { echo in-f; } > o4.txt; f; tr a-z A-Z < o4.txt",
            ),
            (
                "function redirections",
                "f() { echo out; echo err >&2; }\nf 2>/dev/null\nf >/dev/null\nf 2>&1 | tr a-z A-Z",
            ),
            (
                "exec descriptors",
                "exec 3>out.txt\necho hi >&3\nexec 3>&-\ntr a-z A-Z < out.txt\nexec 3< out.txt\ntr a-z A-Z <&3\nexec 3<&-",
            ),
            (
                "exit trap",
                "trap 'echo trapped $?' EXIT\n(trap 'echo inner' EXIT; echo body)\necho main\nexit 3",
            ),
            (
                "exit trap sees failure",
                "trap 'echo cleanup' EXIT\nfalse\necho after",
            ),
            (
                "err trap",
                "trap 'echo ERR $?' ERR\nfalse\necho next\ntrue\nif false; then :; fi\nfalse || true",
            ),
            (
                "exec replaces",
                "( exec echo hi ); echo after\necho $(exec echo x) y\nexec echo replaced\necho never",
            ),
            (
                "unset variable",
                "set -u\necho start\necho ${nope:-d}\necho $nope\necho never",
            ),
        ],
    )
}

#[test]
fn script_file_modes_set_name_and_arguments() -> Test {
    let dir = Scratch::new("modes")?;
    std::fs::write(dir.path().join("show.sh"), "echo \"$0|$1|$2|$#\"\n")?;
    let file = run(
        KOA,
        dir.path(),
        &["show.sh", "a", "b c"],
        None,
        Duration::from_secs(10),
    )?;
    assert_eq!(file.stdout, "show.sh|a|b c|2\n");
    let command = run(
        KOA,
        dir.path(),
        &["-c", "echo \"$0|$1|$2|$#\"", "name", "x", "y z"],
        None,
        Duration::from_secs(10),
    )?;
    assert_eq!(command.stdout, "name|x|y z|2\n");
    let piped = run(
        KOA,
        dir.path(),
        &["-s", "p", "q"],
        Some("echo \"$1$2\"\n"),
        Duration::from_secs(10),
    )?;
    assert_eq!(piped.stdout, "pq\n");
    std::fs::write(
        dir.path().join("shebang.sh"),
        format!("#!{KOA}\necho shebang-$1\n"),
    )?;
    let mut permissions = std::fs::metadata(dir.path().join("shebang.sh"))?.permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    std::fs::set_permissions(dir.path().join("shebang.sh"), permissions)?;
    let executed = run(
        "./shebang.sh",
        dir.path(),
        &["z"],
        None,
        Duration::from_secs(10),
    )?;
    assert_eq!(executed.stdout, "shebang-z\n");
    Ok(())
}

#[test]
fn stdin_script_runs_command_by_command() -> Test {
    let dir = Scratch::new("stdin")?;
    let script = "alias hi='echo ALIASED'\nhi there\nif true; then\n  echo multi\nfi\n";
    let ran = run(KOA, dir.path(), &[], Some(script), Duration::from_secs(10))?;
    assert_eq!(ran.stdout, "ALIASED there\nmulti\n");
    let broken = run(
        KOA,
        dir.path(),
        &[],
        Some("echo before\nif true; then\n  echo x\nfi fi\necho after\n"),
        Duration::from_secs(10),
    )?;
    assert_eq!(broken.stdout, "before\n");
    assert_eq!(broken.status, Some(2));
    assert!(
        broken.stderr.starts_with("stdin:4:4: "),
        "location of the second fi: {}",
        broken.stderr
    );
    Ok(())
}

#[test]
fn syntax_errors_name_file_line_column_and_run_nothing() -> Test {
    let dir = Scratch::new("syntax")?;
    std::fs::write(
        dir.path().join("bad.sh"),
        "echo ran\nif true; then\n  echo x\nfi fi\n",
    )?;
    let ran = run(KOA, dir.path(), &["bad.sh"], None, Duration::from_secs(10))?;
    assert_eq!(ran.status, Some(2));
    assert_eq!(
        ran.stdout, "",
        "the whole file is parsed before anything runs"
    );
    assert!(
        ran.stderr
            .starts_with("bad.sh:4:4: unexpected `fi` (E_UNEXPECTED_TOKEN)"),
        "{}",
        ran.stderr
    );
    Ok(())
}

#[test]
fn streaming_stages_do_not_buffer_unbounded_producers() -> Test {
    let dir = Scratch::new("stream")?;
    let ran = run(
        KOA,
        dir.path(),
        &[
            "-c",
            "yes | head -3 | { tr a-z A-Z; }; yes | { head -2; } | tr a-z A-Z",
        ],
        None,
        Duration::from_secs(20),
    )?;
    assert_eq!(ran.stdout, "Y\nY\nY\nY\nY\n");
    let counted = run(
        KOA,
        dir.path(),
        &["-c", "seq 1 300000 | { wc -l; }"],
        None,
        Duration::from_secs(20),
    )?;
    assert_eq!(counted.stdout.trim(), "300000");
    Ok(())
}

#[test]
fn deep_recursion_stops_with_a_diagnostic_instead_of_crashing() -> Test {
    let dir = Scratch::new("recursion")?;
    let ran = run(
        KOA,
        dir.path(),
        &["-c", "f() { f; }; f; echo never"],
        None,
        Duration::from_secs(20),
    )?;
    assert_eq!(ran.stdout, "");
    assert!(
        ran.stderr.contains("maximum function nesting level"),
        "{}",
        ran.stderr
    );
    assert_eq!(ran.status, Some(1));
    Ok(())
}
