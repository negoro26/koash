use std::error::Error;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::common::{Scratch, Test, hermetic, koa};

const SKIP: i32 = 77;

#[derive(Default)]
struct Case {
    title: String,
    setup: Vec<String>,
    stderr: Vec<String>,
    script: Vec<String>,
    expected: Option<Vec<String>>,
}

fn parse(text: &str) -> Vec<Case> {
    let mut cases: Vec<Case> = Vec::new();
    for line in text.lines() {
        if let Some(title) = line.strip_prefix("#### ") {
            cases.push(Case {
                title: title.to_string(),
                ..Case::default()
            });
            continue;
        }
        let Some(case) = cases.last_mut() else {
            continue;
        };
        if let Some(expected) = &mut case.expected {
            expected.push(line.to_string());
        } else if line == "---" {
            case.expected = Some(Vec::new());
        } else if let Some(command) = line.strip_prefix("## setup: ") {
            case.setup.push(command.to_string());
        } else if let Some(needle) = line.strip_prefix("## stderr: ") {
            case.stderr.push(needle.to_string());
        } else {
            case.script.push(line.to_string());
        }
    }
    cases
}

fn run_case(index: usize, case: &Case) -> Result<Option<String>, Box<dyn Error>> {
    let dir = Scratch::new(&format!("case-{index}"))?;
    let here = dir.to_string_lossy().into_owned();
    if !case.setup.is_empty() {
        let setup = hermetic("sh", &dir)
            .args(["-c", &case.setup.join("\n")])
            .output()?;
        match setup.status.code() {
            Some(0) => {}
            Some(SKIP) => return Ok(None),
            _ => {
                let why = String::from_utf8_lossy(&setup.stderr);
                return Ok(Some(format!("setup failed: {why}")));
            }
        }
    }
    let run = koa(&dir, &case.script.join("\n"))?;
    let mut problems = Vec::new();
    if let Some(expected) = &case.expected {
        let mut want = expected.join("\n").trim_end().replace("$PWD", &here);
        if !want.is_empty() {
            want.push('\n');
        }
        if run.stdout != want {
            problems.push(format!("stdout {:?}, wanted {want:?}", run.stdout));
        }
    }
    for needle in &case.stderr {
        let (negated, needle) = needle
            .strip_prefix('!')
            .map_or((false, needle.as_str()), |n| (true, n));
        if run.stderr.contains(&needle.replace("$PWD", &here)) == negated {
            let verb = if negated { "has" } else { "lacks" };
            problems.push(format!("stderr {verb} {needle:?}: {:?}", run.stderr));
        }
    }
    Ok((!problems.is_empty()).then(|| problems.join("; ")))
}

#[test]
fn koa_cases() -> Test {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/cases");
    let mut cases = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let file = path
            .file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        for mut case in parse(&std::fs::read_to_string(&path)?) {
            case.title = format!("{file}: {}", case.title);
            cases.push(case);
        }
    }
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(case) = cases.get(i) else { break };
                    let outcome = run_case(i, case).unwrap_or_else(|e| Some(e.to_string()));
                    if let (Some(why), Ok(mut all)) = (outcome, failures.lock()) {
                        all.push(format!("{}: {why}", case.title));
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().map_err(|e| e.to_string())?;
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    Ok(())
}

#[test]
fn ulimit_u_stops_the_processes_koa_starts_itself_until_the_subshell_ends() -> Test {
    if nix::unistd::geteuid().is_root() {
        return Ok(());
    }
    let dir = Scratch::new("ulimit-u")?;
    let run = koa(
        &dir,
        "(ulimit -u 1; /bin/true; echo \"inside $?\"); /bin/true; echo \"after $?\"",
    )?;
    assert_eq!(run.stdout, "inside 127\nafter 0\n", "{}", run.stderr);
    Ok(())
}
