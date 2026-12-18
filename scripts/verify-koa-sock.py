#!/usr/bin/env python3
import hashlib
import stat

from verify_harness import *

BASE_ENV = hermetic_env()


def run_koa(cmd, cwd, extra_env=None):
    env = BASE_ENV.copy()
    if extra_env:
        env.update(extra_env)
    return subprocess.run([koa, "-c", cmd], cwd=cwd, env=env, capture_output=True, text=True, timeout=15)


def dir_fingerprint(root):
    items = []
    for base, dirs, files in os.walk(root):
        dirs[:] = sorted(d for d in dirs if d != ".koa")
        files.sort()
        rel_base = os.path.relpath(base, root)
        for d in dirs:
            items.append(("D", os.path.join(rel_base, d), ""))
        for f in files:
            p = os.path.join(base, f)
            h = hashlib.sha256(open(p, "rb").read()).hexdigest()
            items.append(("F", os.path.join(rel_base, f), h))
    return items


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

    r = run_koa("export MY_VAR=persist42; alias hi='echo aliased'; greet() { echo \"hello $1\"; }; cd sub", root, env_sock)
    expect(r.returncode == 0, f"setup cmd failed: {r.returncode} {r.stderr!r}")

    r = run_koa("echo $PWD", root, env_sock)
    expect(r.returncode == 0 and r.stdout.strip() == os.path.join(root, "sub"), f"cwd did not persist: {r.stdout!r}")

    r = run_koa("echo $MY_VAR; hi; greet koa", root, env_sock)
    expect(r.returncode == 0 and r.stdout == "persist42\naliased\nhello koa\n", f"state did not persist: {r.stdout!r}")

    r = run_koa("cd .. && rm a.txt", root, env_sock)
    expect(r.returncode == 0 and not os.path.exists(os.path.join(root, "a.txt")), f"rm failed: {r.stderr!r}")

    r = run_koa("undo", root, env_sock)
    expect(r.returncode == 0 and os.path.exists(os.path.join(root, "a.txt")), f"cross-call undo failed: {r.returncode} {r.stdout!r} {r.stderr!r}")
    expect(open(os.path.join(root, "a.txt")).read() == "alpha\nbeta\ngamma\n", "restored file content mismatch")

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

    r = run_koa("ls | where name == a.txt", root, {**env_sock, "KOA_FORMAT": "compact"})
    expect(r.returncode == 0 and r.stdout.startswith("@schema:") and "a.txt" in r.stdout, f"compact format failed: {r.stdout!r}")

    r = run_koa("ls | where name == a.txt", root, {**env_sock, "KOA_FORMAT": "json"})
    recs = [json.loads(l) for l in r.stdout.splitlines() if l.strip()]
    expect(r.returncode == 0 and len(recs) == 1 and recs[0]["name"] == "a.txt", f"json format failed: {r.stdout!r}")

    escape_file = f"/tmp/koa_sock_escape_{os.getpid()}"
    if os.path.exists(escape_file):
        os.remove(escape_file)
    r = run_koa(
        f"python3 -c \"open('{escape_file}','w').write('x')\"",
        root,
        {**env_sock, "KOA_WRITABLE_PATHS": root, "KOA_ALLOW_NETWORK": "0"},
    )
    expect(r.returncode != 0 and not os.path.exists(escape_file), f"Landlock over KOA_SOCK failed: rc={r.returncode} err={r.stderr!r}")

    meta_entries = [json.loads(l) for l in open(meta_log) if l.strip()]
    expect(
        any(any(p.endswith("/a.txt") for p in (m.get("read_files_manifest") or [])) for m in meta_entries),
        f"meta log missing read_files_manifest for a.txt: {meta_entries}",
    )
    expect(
        any(m.get("landlock_status") == "fully_enforced" for m in meta_entries),
        f"meta log missing landlock_status=fully_enforced: {meta_entries}",
    )

    r = run_koa("false", root, env_sock)
    expect(r.returncode == 1, f"false should exit 1, got {r.returncode}")

    r = run_koa("echo 'unterminated", root, env_sock)
    expect(r.returncode == 2 and "E_UNCLOSED_SINGLE_QUOTE" in r.stderr, f"syntax error mismatch: rc={r.returncode} err={r.stderr!r}")

    r = run_koa("export ISO_VAR=sess_b; cd sub", root, {"KOA_SOCK": sock, "KOA_SESSION": "agent-b"})
    expect(r.returncode == 0, f"named session setup failed: {r.stderr!r}")
    r1 = run_koa("echo ${ISO_VAR:-none}", root, env_sock)
    r2 = run_koa("echo ${ISO_VAR:-none}", root, {"KOA_SOCK": sock, "KOA_SESSION": "agent-b"})
    expect(r1.stdout.strip() == "none" and r2.stdout.strip() == "sess_b", f"session isolation failed: {r1.stdout!r} vs {r2.stdout!r}")

    r = run_koa(f"{koa} -c 'echo nested-ok'", root, env_sock)
    expect(r.returncode == 0 and r.stdout.strip() == "nested-ok", f"nested koa -c failed: rc={r.returncode} out={r.stdout!r} err={r.stderr!r}")

    r = run_koa("echo fallback-ok", root, {"KOA_SOCK": os.path.join(root, "does-not-exist.sock")})
    expect(r.returncode == 0 and r.stdout.strip() == "fallback-ok", f"unreachable socket fallback failed: rc={r.returncode} out={r.stdout!r} err={r.stderr!r}")

    marker = os.path.join(root, "unconfined-marker")
    dead = {"KOA_SOCK": os.path.join(root, "does-not-exist.sock")}
    for var, value in [("KOA_DRY_RUN", "1"), ("KOA_WRITABLE_PATHS", root), ("KOA_ALLOW_NETWORK", "0")]:
        r = run_koa(f"echo x > {marker}", root, {**dead, var: value})
        expect(r.returncode == 2 and not os.path.exists(marker), f"{var} fell back to an unconfined local run: rc={r.returncode} err={r.stderr!r}")
    for var, value in [("KOA_DRY_RUN", "y"), ("KOA_TIMEOUT_MS", "30s")]:
        r = run_koa(f"echo x > {marker}", root, {**env_sock, var: value})
        expect(r.returncode == 2 and not os.path.exists(marker), f"{var}={value} was not rejected: rc={r.returncode} err={r.stderr!r}")

    second = subprocess.run([koa, "--socket", sock], cwd=root, env=BASE_ENV, capture_output=True, text=True, timeout=10)
    expect(second.returncode != 0, f"a second server took over a live socket: rc={second.returncode}")
    r = run_koa("echo still-up", root, env_sock)
    expect(r.returncode == 0 and r.stdout.strip() == "still-up", f"first server stopped serving: rc={r.returncode} err={r.stderr!r}")

    cow = os.path.join(root, "cow")
    os.makedirs(cow)
    with open(os.path.join(cow, "a.txt"), "w") as fh:
        fh.write("alpha\nbeta\ngamma\n")
    cow_sock = os.path.join(root, "cow.sock")
    cow_daemon = subprocess.Popen(
        [koa, "--socket", cow_sock],
        cwd=cow,
        env=BASE_ENV,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        for _ in range(50):
            if os.path.exists(cow_sock):
                break
            time.sleep(0.02)
        cow_env = {"KOA_SOCK": cow_sock}
        s0 = dir_fingerprint(cow)
        for op in ("cp a.txt b.txt", "mv b.txt c.txt", "rm c.txt", "for i in 1 2 3; do cp a.txt f_$i.txt; done"):
            before = dir_fingerprint(cow)
            r = run_koa(op, cow, cow_env)
            expect(r.returncode == 0, f"cow exec {op!r} failed: {r.stderr!r}")
            after = dir_fingerprint(cow)
            ru = run_koa("undo", cow, cow_env)
            expect(ru.returncode == 0 and dir_fingerprint(cow) == before, f"cow undo after {op!r} failed: {ru.stderr!r}")
            rr = run_koa("redo", cow, cow_env)
            expect(rr.returncode == 0 and dir_fingerprint(cow) == after, f"cow redo after {op!r} failed: {rr.stderr!r}")
        for _ in range(4):
            run_koa("undo", cow, cow_env)
        expect(dir_fingerprint(cow) == s0, f"cow did not unwind to its start: {dir_fingerprint(cow)}")
        run_koa("cp a.txt before_ext.txt", cow, cow_env)
        run_koa("/usr/bin/env true", cow, cow_env)
        rclean = run_koa("undo", cow, cow_env)
        expect(rclean.returncode == 0 and not os.path.exists(os.path.join(cow, "before_ext.txt")), f"undo after a read-only external failed: {rclean.stderr!r}")
        run_koa("cp a.txt ext_mut.txt", cow, cow_env)
        run_koa("/bin/sh -c 'echo external >> ext_mut.txt'", cow, cow_env)
        ropq = run_koa("undo", cow, cow_env)
        expect(ropq.returncode != 0 and "E_TX_OPAQUE" in ropq.stderr, f"the opaque guard did not block undo after an external mutation: {ropq.stderr!r}")
        rforce = run_koa("undo --force", cow, cow_env)
        expect(rforce.returncode == 0 and not os.path.exists(os.path.join(cow, "ext_mut.txt")), f"undo --force did not rewind: {rforce.stderr!r}")
    finally:
        cow_daemon.terminate()
        try:
            cow_daemon.wait(timeout=5)
        except subprocess.TimeoutExpired:
            cow_daemon.kill()
            cow_daemon.wait()

    r = run_koa("ls | to json > list.json", root)
    parsed = json.loads(open(os.path.join(root, "list.json")).read())
    expect(r.returncode == 0 and isinstance(parsed, list) and len(parsed) >= 3, f"to json through a redirect stopped being JSON: {r.returncode} {parsed!r}")

    r = run_koa("cat -r --lines 2..3 a.txt", cow)
    expect(r.returncode == 0 and r.stdout == "beta\ngamma\n", f"cat -r --lines 2..3 raw bytes: {r.stdout!r}")

    rows = json.loads(run_koa("cat -L 1:3 a.txt | to json", cow).stdout)
    r = run_koa(f"printf 'x\\n' | patch a.txt 1:{rows[0]['hash']}..3:zzz --stdin", cow)
    expect(r.returncode != 0 and "E_HASH_MISMATCH" in r.stderr, f"range patch accepted a stale end hash: {r.stderr!r}")
    expect(open(os.path.join(cow, "a.txt")).read() == "alpha\nbeta\ngamma\n", "a rejected range patch still mutated the file")

    expect(stat.S_IMODE(os.stat(sock).st_mode) == 0o600, f"socket mode is {oct(os.stat(sock).st_mode)}")

finally:
    daemon.terminate()
    try:
        daemon.wait(timeout=5)
    except subprocess.TimeoutExpired:
        daemon.kill()
        daemon.wait()
    shutil.rmtree(root, ignore_errors=True)

finish("checked {checked} KOA_SOCK persistent daemon auto-attach cases")
