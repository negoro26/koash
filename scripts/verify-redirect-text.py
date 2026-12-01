#!/usr/bin/env python3
import json
import os
import shutil
import subprocess
import sys
import tempfile

koa = os.path.abspath(sys.argv[1])
ENV = {"PATH": os.environ["PATH"], "LC_ALL": "C.UTF-8", "HOME": "/nonexistent"}

bad = []
checked = 0


def expect(ok, msg):
    global checked
    checked += 1
    if not ok:
        bad.append(msg)


def run_koa(cmd, cwd):
    return subprocess.run([koa, "-c", cmd], cwd=cwd, env=ENV, capture_output=True, text=True, timeout=15)


root = tempfile.mkdtemp(prefix="koa-redir-text-")
try:
    with open(os.path.join(root, "a.txt"), "w") as fh:
        fh.write("-----BEGIN KEY-----\nkeydata\n-----END KEY-----\n")
    with open(os.path.join(root, "b.txt"), "w") as fh:
        fh.write("-----BEGIN CERT-----\ncertdata\n-----END CERT-----\n")
    with open(os.path.join(root, "log.txt"), "w") as fh:
        fh.write("INFO ok\nERROR boom\nWARN meh\nERROR second\n")

    # 1. `cat a b > c` writes plain concatenated POSIX text (never NDJSON Hashline rows).
    r = run_koa("cat a.txt b.txt > combined.pem", root)
    got = open(os.path.join(root, "combined.pem")).read() if os.path.exists(os.path.join(root, "combined.pem")) else ""
    want = open(os.path.join(root, "a.txt")).read() + open(os.path.join(root, "b.txt")).read()
    expect(r.returncode == 0 and got == want, f"cat a b > c mismatch: rc={r.returncode} got={got!r}")

    # 2. `cat a >> c` appends plain POSIX text.
    r = run_koa("cat a.txt > app.txt && cat b.txt >> app.txt", root)
    got_app = open(os.path.join(root, "app.txt")).read() if os.path.exists(os.path.join(root, "app.txt")) else ""
    expect(r.returncode == 0 and got_app == want, f"cat >> mismatch: rc={r.returncode} got={got_app!r}")

    # 3. `ls > out` writes plain filenames (the #[text] column), never NDJSON.
    r = run_koa("ls > ls_out.txt", root)
    ls_lines = [l for l in open(os.path.join(root, "ls_out.txt")).read().splitlines() if l]
    expect(
        r.returncode == 0
        and "a.txt" in ls_lines
        and "b.txt" in ls_lines
        and not any(l.startswith("{") for l in ls_lines),
        f"ls > out mismatch: rc={r.returncode} lines={ls_lines!r}",
    )

    # 4. `grep ... > out` writes plain matched lines (the #[text] column), never NDJSON.
    r = run_koa("grep ERROR log.txt > grep_out.txt", root)
    grep_got = open(os.path.join(root, "grep_out.txt")).read() if os.path.exists(os.path.join(root, "grep_out.txt")) else ""
    expect(
        r.returncode == 0 and grep_got == "ERROR boom\nERROR second\n",
        f"grep > out mismatch: rc={r.returncode} got={grep_got!r}",
    )

    # 5. Explicit `to json > out.json` still writes JSON bytes untouched.
    r = run_koa("ls | where name == a.txt | select name | to json > out.json", root)
    parsed = json.loads(open(os.path.join(root, "out.json")).read()) if r.returncode == 0 else None
    expect(r.returncode == 0 and parsed == [{"name": "a.txt"}], f"to json > out.json mismatch: {parsed!r}")

    # 6. Structured tables are still preserved for builtin-to-builtin pipes, TTY/table output, and --rpc.
    r = run_koa("cat a.txt", root)
    expect(r.returncode == 0 and "hash" in r.stdout and "line" in r.stdout and "keydata" in r.stdout, f"cat table output broken: {r.stdout!r}")

    r = run_koa("ls | where name == a.txt | count", root)
    expect(r.returncode == 0 and "1" in r.stdout, f"builtin-to-builtin table pipe broken: {r.stdout!r}")

    proc = subprocess.Popen(
        [koa, "--rpc"],
        cwd=root,
        env=ENV,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        bufsize=1,
    )
    proc.stdin.write(json.dumps({"id": 1, "method": "session.create", "params": {}}) + "\n")
    proc.stdin.flush()
    sid = json.loads(proc.stdout.readline())["result"]["session_id"]
    proc.stdin.write(json.dumps({"id": 2, "method": "exec", "params": {"session_id": sid, "command": "cat a.txt"}}) + "\n")
    proc.stdin.flush()
    rpc_events = []
    while True:
        ev = json.loads(proc.stdout.readline())
        rpc_events.append(ev)
        if ev.get("event") == "completed":
            break
    proc.stdin.close()
    proc.wait(timeout=5)
    has_records = any(isinstance(e.get("records"), list) and len(e["records"]) == 3 and "hash" in e["records"][0] for e in rpc_events)
    expect(has_records, f"--rpc structured records broken: {rpc_events}")

finally:
    shutil.rmtree(root, ignore_errors=True)

print(f"checked {checked} file-redirect plain-text sink cases")
for line in bad:
    print("FAIL:", line)
sys.exit(1 if bad else 0)
