#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::process::{Command, Stdio};

const KOA: &str = env!("CARGO_BIN_EXE_koa");
const BASH: &str = "/bin/bash";

struct Run {
    status: i32,
    stdout: String,
    stderr: String,
}

fn shell(bin: &str, args: &[&str]) -> Run {
    let output = Command::new(bin)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/tmp")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn");
    Run {
        status: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn koa(script: &str) -> Run {
    shell(KOA, &["-c", script])
}

fn bash(script: &str) -> Run {
    shell(BASH, &["--norc", "--noprofile", "-c", script])
}

fn same_as_bash(script: &str) {
    let k = koa(script);
    let b = bash(script);
    assert_eq!(
        k.status, b.status,
        "status for `{script}`\nkoa: {}\nbash: {}",
        k.stdout, b.stdout
    );
    assert_eq!(
        k.stdout, b.stdout,
        "stdout for `{script}`\nkoa: {:?}\nbash: {:?}",
        k.stdout, b.stdout
    );
}

#[test]
fn declare_scalar_and_attributes_round_trip() {
    same_as_bash("declare X=1; declare -p X");
    same_as_bash("declare -x X=1; declare -p X");
    same_as_bash("declare -r R=1; declare -p R");
    same_as_bash("declare -i I=1+1; declare -p I");
    same_as_bash("declare -i I=5; I=I+1; declare -p I");
    same_as_bash("declare X=\"a b\"; declare -p X");
    same_as_bash("declare -i X=0x10; declare -p X");
    same_as_bash("typeset X=1; declare -p X");
    same_as_bash("declare X; declare -p X");
    same_as_bash("declare -i NEW; declare -p NEW");
}

#[test]
fn declare_indexed_arrays_match_bash() {
    same_as_bash("declare -a arr=(a b); declare -p arr");
    same_as_bash("declare arr=(a b); declare -p arr");
    same_as_bash("typeset -a arr=(a b); declare -p arr");
    same_as_bash("declare -a arr=(a b); declare -a arr=([0]=\"a\" [1]=\"b\"); declare -p arr");
    same_as_bash("declare -a arr=(a b); declare -a arr+=([2]=c); declare -p arr");
    same_as_bash("X=s; declare -a X; declare -p X");
    same_as_bash("declare -a arr; arr[1]=x; declare -p arr");
}

#[test]
fn declare_associative_arrays_match_bash() {
    same_as_bash("declare -A m=([k]=v); declare -p m");
    same_as_bash("declare -A m=([k]=v); unset 'm[k]'; declare -p m");
}

#[test]
fn declare_p_listing_and_errors_match_bash() {
    same_as_bash("declare -p NOPE 2>/dev/null; echo st=$?");
    same_as_bash("declare -f; echo st=$?");
    same_as_bash("declare -F; echo st=$?");
    same_as_bash("declare -f nosuch 2>/dev/null; echo st=$?");
}

#[test]
fn unset_variables_and_elements_match_bash() {
    same_as_bash("declare -a arr=(a b c); unset 'arr[1]'; declare -p arr");
    same_as_bash("declare -a arr=(a b c); unset 'arr[-1]'; declare -p arr");
    same_as_bash("declare -a arr=(a b); unset 'arr[0]' 'arr[1]'; declare -p arr");
    same_as_bash("declare X=1; unset X; declare -p X 2>/dev/null; echo st=$?");
    same_as_bash("unset NOPE; echo st=$?");
    same_as_bash("declare -r R=1; unset R; echo st=$?");
}

#[test]
fn readonly_matches_bash() {
    same_as_bash("readonly R=1; readonly R=2; echo st=$?");
    same_as_bash("readonly R=1\nR=2\necho st=$?");
    same_as_bash("readonly -a arr=(a b); declare -p arr");
    same_as_bash("readonly RX=1; readonly -p RX; echo st=$?");
}

#[test]
fn export_matches_bash() {
    same_as_bash("export X=1; export -n X; declare -p X");
    same_as_bash("X=1; export X; /bin/sh -c 'echo x=$X'");
    same_as_bash("export Y=2; /bin/sh -c 'echo y=$Y'");
    same_as_bash("export -p X; echo st=$?");
    same_as_bash("export arr=(1 2); declare -p arr");
    same_as_bash("export NOT_SET_KOA; echo st=$?");
}

#[test]
fn local_outside_a_function_fails_like_bash() {
    same_as_bash("local X=1; echo \"st=$?\"");
    same_as_bash("local -a arr=(a b); echo \"st=$?\"");
    let k = koa("local X=1");
    assert!(
        k.stderr.contains("local: can only be used in a function"),
        "koa stderr: {}",
        k.stderr
    );
    assert_eq!(k.status, 1);
}

#[test]
fn export_rejects_invalid_identifiers() {
    let k = koa("export 1bad=x");
    assert_eq!(k.status, 1);
    assert!(k.stderr.contains("1bad"), "koa stderr: {}", k.stderr);
}

#[test]
fn declare_p_output_re_reads() {
    let k = koa("declare -A m=([k]=v [j]=w); declare -A r=([j]=\"w\" [k]=\"v\" ); declare -p r");
    assert_eq!(k.stdout, "declare -A r=([j]=\"w\" [k]=\"v\" )\n");
    let k =
        koa("declare -a arr=(a b c); declare -a r=([0]=\"a\" [1]=\"b\" [2]=\"c\"); declare -p r");
    assert_eq!(k.stdout, "declare -a r=([0]=\"a\" [1]=\"b\" [2]=\"c\")\n");
    let k = koa("declare -x -r -i X=1+1; declare -p X");
    assert_eq!(k.stdout, "declare -irx X=\"2\"\n");
}

#[test]
fn function_scope_cases_need_compound_commands() {
    // `f() { local X=1; }`, `declare -g` inside a function, and function
    // listing through `declare -f NAME` need Command::Function execution,
    // which is still E_UNSUPPORTED. These cases belong here once it lands.
}
