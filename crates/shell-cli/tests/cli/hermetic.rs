use std::path::Path;

use crate::common::{RpcClient, Run, Scratch, Test, hermetic, koa, rerun_with_env};

const SPAWN: &str = concat!("Command::", "new(");
const CHILD: &str = "KOA_HERMETIC_TEST_CHILD";
const LEAK: &str = "a_parent_koa_environment_never_reaches_a_spawned_koa";

const POISON: [(&str, &str); 6] = [
    (CHILD, "1"),
    ("KOA_SOCK", "/nonexistent/parent.sock"),
    ("KOA_SESSION", "parent"),
    ("KOA_DRY_RUN", "1"),
    ("KOA_WRITABLE_PATHS", "/nonexistent"),
    ("TZ", "Asia/Tokyo"),
];

fn assert_clean_children(dir: &Path) -> Test {
    let env = hermetic("/usr/bin/env", dir).output()?;
    let seen = String::from_utf8_lossy(&env.stdout);
    let mut names: Vec<&str> = seen
        .lines()
        .filter_map(|l| l.split_once('=').map(|(name, _)| name))
        .filter(|name| *name != "LLVM_PROFILE_FILE")
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["HOME", "KOA", "LC_ALL", "PATH", "PWD", "TZ"],
        "{seen}"
    );
    assert!(seen.contains("TZ=UTC\n"), "{seen}");

    let probe = "echo \"${KOA_SOCK-unset} ${KOA_SESSION-unset} ${KOA_DRY_RUN-unset} ${KOA_WRITABLE_PATHS-unset} ${KOA_HERMETIC_TEST_CHILD-unset}\"";
    let run = koa(dir, probe)?;
    assert_eq!(
        run.stdout, "unset unset unset unset unset\n",
        "{}",
        run.stderr
    );

    let (mut rpc, sid) = RpcClient::session(dir)?;
    let events = rpc.exec(&sid, probe, None)?;
    let out = crate::common::stream(&events, "stdout");
    assert_eq!(out, "unset unset unset unset unset\n", "{events:?}");
    Ok(())
}

#[test]
fn a_parent_koa_environment_never_reaches_a_spawned_koa() -> Test {
    if std::env::var_os(CHILD).is_some() {
        let dir = Scratch::new("hermetic-child")?;
        return assert_clean_children(&dir);
    }
    let run: Run = rerun_with_env(&format!("hermetic::{LEAK}"), &POISON)?;
    assert!(
        run.code == 0 && run.stdout.contains("1 passed"),
        "{}\n{}",
        run.stdout,
        run.stderr
    );
    Ok(())
}

#[test]
fn spawned_processes_read_no_stdin_unless_the_test_feeds_it() -> Test {
    let dir = Scratch::new("hermetic-stdin")?;
    let out = hermetic("/bin/sh", &dir)
        .args(["-c", "readlink /proc/self/fd/0"])
        .output()?;
    assert_eq!(String::from_utf8_lossy(&out.stdout), "/dev/null\n");
    Ok(())
}

#[test]
fn only_the_harness_builds_commands() -> Test {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cli");
    let mut offenders = Vec::new();
    for entry in std::fs::read_dir(tests)? {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "rs") || path.ends_with("common.rs") {
            continue;
        }
        for (n, line) in std::fs::read_to_string(&path)?.lines().enumerate() {
            if line.contains(SPAWN) {
                offenders.push(format!("{}:{}", path.display(), n + 1));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "spawn through common::hermetic: {offenders:?}"
    );
    Ok(())
}
