#!/usr/bin/env python3
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time

koa = os.path.abspath(sys.argv[1])
BASE_ENV = {"PATH": os.environ["PATH"], "LC_ALL": "C.UTF-8", "HOME": "/nonexistent"}

bad = []
checked = 0


def expect(ok, msg):
    global checked
    checked += 1
    if not ok:
        bad.append(msg)


def run_koa(cmd, cwd, extra_env=None):
    env = BASE_ENV.copy()
    if extra_env:
        env.update(extra_env)
    return subprocess.run([koa, "-c", cmd], cwd=cwd, env=env, capture_output=True, text=True, timeout=15)


root = tempfile.mkdtemp(prefix="koa-sock-test-")
sock = os.path.join(root, "koa.sock")
meta_log = os.path.join(root, "meta.jsonl")
os.makedirs(os.path.join(root, "sub"))
with open(os.path.join(root, "a.txt"), "w") as fh:
    fh.write("alpha\nbeta\ngamma\n")
with open(os.path.join(root, "sub", "b.txt"), "w") as fh:
    fh.write("hello world\n")

daemon = subprocess.Popen(
    [koa, "--socket", sock],
    cwd=root,
    env=BASE_ENV,
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    text=True,
)

try:
    for _ in range(50):
        if os.path.exists(sock):
            break
        time.sleep(0.02)
    expect(os.path.exists(sock), "socket file was not created by koa --socket")

    env_sock = {"KOA_SOCK": sock, "KOA_META_LOG": meta_log}

    # 1. Persistent env, alias, function, and cwd across separate `koa -c` calls.
    r = run_koa("export MY_VAR=persist42; alias hi='echo aliased'; greet() { echo \"hello $1\"; }; cd sub", root, env_sock)
    expect(r.returncode == 0, f"setup cmd failed: {r.returncode} {r.stderr!r}")

    r = run_koa("echo $PWD", root, env_sock)
    expect(r.returncode == 0 and r.stdout.strip() == os.path.join(root, "sub"), f"cwd did not persist: {r.stdout!r}")

    r = run_koa("echo $MY_VAR; hi; greet koa", root, env_sock)
    expect(r.returncode == 0 and r.stdout == "persist42\naliased\nhello koa\n", f"state did not persist: {r.stdout!r}")

    # 2. Persistent CoW transactional undo across separate `koa -c` calls!
    r = run_koa("cd .. && rm a.txt", root, env_sock)
    expect(r.returncode == 0 and not os.path.exists(os.path.join(root, "a.txt")), f"rm failed: {r.stderr!r}")

    r = run_koa("undo", root, env_sock)
    expect(r.returncode == 0 and os.path.exists(os.path.join(root, "a.txt")), f"cross-call undo failed: {r.returncode} {r.stdout!r} {r.stderr!r}")
    expect(open(os.path.join(root, "a.txt")).read() == "alpha\nbeta\ngamma\n", "restored file content mismatch")

    # 3. Hashline cat + patch across separate `koa -c` calls.
    r = run_koa("cat a.txt", root, env_sock)
    expect(r.returncode == 0 and "alpha" in r.stdout and "hash" in r.stdout, f"table text format failed: {r.stdout!r}")
    beta_hash = None
    for line in r.stdout.splitlines():
        parts = line.split()
        if len(parts) >= 4 and parts[1] == "2" and parts[3] == "beta":
            beta_hash = parts[2]
    expect(beta_hash is not None, f"could not extract Hashline hash from cat: {r.stdout!r}")
    if beta_hash:
        r = run_koa(f"patch a.txt 2:{beta_hash} BETA_NEW", root, env_sock)
        expect(r.returncode == 0 and "BETA_NEW" in open(os.path.join(root, "a.txt")).read(), f"patch failed: {r.stderr!r}")

    # 4. Output formats: compact and json.
    r = run_koa("ls | where name == a.txt", root, {**env_sock, "KOA_FORMAT": "compact"})
    expect(r.returncode == 0 and r.stdout.startswith("@schema:") and "a.txt" in r.stdout, f"compact format failed: {r.stdout!r}")

    r = run_koa("ls | where name == a.txt", root, {**env_sock, "KOA_FORMAT": "json"})
    recs = [json.loads(l) for l in r.stdout.splitlines() if l.strip()]
    expect(r.returncode == 0 and len(recs) == 1 and recs[0]["name"] == "a.txt", f"json format failed: {r.stdout!r}")

    # 5. Policy + Landlock kernel enforcement over KOA_SOCK.
    escape_file = f"/tmp/koa_sock_escape_{os.getpid()}"
    if os.path.exists(escape_file):
        os.remove(escape_file)
    r = run_koa(
        f"python3 -c \"open('{escape_file}','w').write('x')\"",
        root,
        {**env_sock, "KOA_WRITABLE_PATHS": root, "KOA_ALLOW_NETWORK": "0"},
    )
    expect(r.returncode != 0 and not os.path.exists(escape_file), f"Landlock over KOA_SOCK failed: rc={r.returncode} err={r.stderr!r}")

    # 6. Metadata log captured ShellBench read_files_manifest + landlock_status.
    meta_entries = [json.loads(l) for l in open(meta_log) if l.strip()]
    expect(
        any(any(p.endswith("/a.txt") for p in (m.get("read_files_manifest") or [])) for m in meta_entries),
        f"meta log missing read_files_manifest for a.txt: {meta_entries}",
    )
    expect(
        any(m.get("landlock_status") == "fully_enforced" for m in meta_entries),
        f"meta log missing landlock_status=fully_enforced: {meta_entries}",
    )

    # 7. Non-zero exit codes & syntax errors preserved faithfully.
    r = run_koa("false", root, env_sock)
    expect(r.returncode == 1, f"false should exit 1, got {r.returncode}")

    r = run_koa("echo 'unterminated", root, env_sock)
    expect(r.returncode == 2 and "E_UNCLOSED_SINGLE_QUOTE" in r.stderr, f"syntax error mismatch: rc={r.returncode} err={r.stderr!r}")

    # 8. Named KOA_SESSION isolation on the same daemon.
    r = run_koa("export ISO_VAR=sess_b; cd sub", root, {"KOA_SOCK": sock, "KOA_SESSION": "agent-b"})
    expect(r.returncode == 0, f"named session setup failed: {r.stderr!r}")
    r1 = run_koa("echo ${ISO_VAR:-none}", root, env_sock)
    r2 = run_koa("echo ${ISO_VAR:-none}", root, {"KOA_SOCK": sock, "KOA_SESSION": "agent-b"})
    expect(r1.stdout.strip() == "none" and r2.stdout.strip() == "sess_b", f"session isolation failed: {r1.stdout!r} vs {r2.stdout!r}")

    # 9. Zero self-deadlock when a command inside the daemon runs nested `koa -c`.
    r = run_koa(f"{koa} -c 'echo nested-ok'", root, env_sock)
    expect(r.returncode == 0 and r.stdout.strip() == "nested-ok", f"nested koa -c failed: rc={r.returncode} out={r.stdout!r} err={r.stderr!r}")

    # 10. Clean fallback to standalone `koa -c` when KOA_SOCK is unreachable / dead.
    r = run_koa("echo fallback-ok", root, {"KOA_SOCK": os.path.join(root, "does-not-exist.sock")})
    expect(r.returncode == 0 and r.stdout.strip() == "fallback-ok", f"unreachable socket fallback failed: rc={r.returncode} out={r.stdout!r} err={r.stderr!r}")

finally:
    daemon.terminate()
    try:
        daemon.wait(timeout=5)
    except subprocess.TimeoutExpired:
        daemon.kill()
        daemon.wait()
    shutil.rmtree(root, ignore_errors=True)

print(f"checked {checked} KOA_SOCK persistent daemon auto-attach cases")
for line in bad:
    print("FAIL:", line)
sys.exit(1 if bad else 0)
