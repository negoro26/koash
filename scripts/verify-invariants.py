#!/usr/bin/env python3
import hashlib
import json
import os
import random
import shutil
import subprocess
import sys
import tempfile
import time

KOA = sys.argv[1] if len(sys.argv) > 1 else shutil.which("koa") or "koa"
BASH = shutil.which("bash") or "/usr/bin/bash"
passed = 0
failed = 0


def check(name, cond, detail=""):
    global passed, failed
    if cond:
        passed += 1
    else:
        failed += 1
        print(f"FAIL [{name}]: {detail}", file=sys.stderr)


def run_koa(cmd, cwd=None, env=None):
    return subprocess.run([KOA, "-c", cmd], cwd=cwd, env=env, capture_output=True, text=True)


def run_bash(cmd, cwd=None, env=None):
    return subprocess.run([BASH, "-c", cmd], cwd=cwd, env=env, capture_output=True, text=True)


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


def test_p2_diff_arith():
    rng = random.Random(20261201)
    ops = ["+", "-", "*", "/", "%", "&", "|", "^", "==", "!=", "<", "<=", ">", ">="]
    cases = [
        "x=-010; echo $((x))",
        "x=+010; echo $((x))",
        "x=010; echo $((x + 2))",
        "echo $((64#@ + 64#_))",
        "echo $((2**3**2))",
        "x=0; echo $((0 && ++x)) $x",
        "x=0; echo $((1 || ++x)) $x",
        "x=5; echo $((x > 3 ? x * 2 : ++x)) $x",
        "a=1; b=2; echo $((a += 3, b *= 4, a + b)) $a $b",
    ]
    for _ in range(50):
        a = rng.randint(-500, 500)
        b = rng.randint(-500, 500)
        c = rng.randint(1, 50)
        op1 = rng.choice(ops)
        op2 = rng.choice(["+", "-", "*", "&", "|", "^"])
        if op1 in ("/", "%") and b == 0:
            b = 7
        cases.append(f"a={a}; b={b}; c={c}; echo $(( (a {op1} b) {op2} c ))")
    for idx, script in enumerate(cases):
        k = run_koa(script)
        b = run_bash(script)
        check(
            f"P2 arith[{idx}]",
            k.returncode == b.returncode and k.stdout == b.stdout,
            f"script={script!r} koa=({k.returncode},{k.stdout!r}) bash=({b.returncode},{b.stdout!r})",
        )


def test_p5_cow_undo_redo():
    tmp = tempfile.mkdtemp(prefix="koa-inv-cow-")
    sock = os.path.join(tmp, "koa.sock")
    work = os.path.join(tmp, "work")
    os.makedirs(work)
    daemon = None
    try:
        env = os.environ.copy()
        env.pop("KOA_SOCK", None)
        daemon = subprocess.Popen(
            [KOA, "--socket", sock],
            cwd=work,
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        for _ in range(100):
            if os.path.exists(sock):
                break
            time.sleep(0.01)
        senv = env.copy()
        senv["KOA_SOCK"] = sock

        with open(os.path.join(work, "a.txt"), "w") as fh:
            fh.write("alpha\nbeta\ngamma\n")
        s0 = dir_fingerprint(work)

        ops = [
            "cp a.txt b.txt",
            "mv b.txt c.txt",
            "rm c.txt",
            "for i in 1 2 3; do cp a.txt f_$i.txt; done",
        ]
        for op in ops:
            before = dir_fingerprint(work)
            r = run_koa(op, cwd=work, env=senv)
            check(f"P5 exec {op}", r.returncode == 0, r.stderr)
            after = dir_fingerprint(work)
            ru = run_koa("undo", cwd=work, env=senv)
            check(f"P5 undo {op}", ru.returncode == 0 and dir_fingerprint(work) == before, ru.stderr)
            rr = run_koa("redo", cwd=work, env=senv)
            check(f"P5 redo {op}", rr.returncode == 0 and dir_fingerprint(work) == after, rr.stderr)

        for _ in ops:
            run_koa("undo", cwd=work, env=senv)
        check("P5 full unwind to S0", dir_fingerprint(work) == s0, f"{dir_fingerprint(work)} != {s0}")

        run_koa("cp a.txt before_ext.txt", cwd=work, env=senv)
        run_koa("/usr/bin/env true", cwd=work, env=senv)
        rclean = run_koa("undo", cwd=work, env=senv)
        check(
            "P5 verified undo succeeds after read-only external",
            rclean.returncode == 0 and not os.path.exists(os.path.join(work, "before_ext.txt")),
            rclean.stderr,
        )

        run_koa("cp a.txt ext_mut.txt", cwd=work, env=senv)
        run_koa("/bin/sh -c 'echo external >> ext_mut.txt'", cwd=work, env=senv)
        ropq = run_koa("undo", cwd=work, env=senv)
        check("P5 opaque guard blocks undo after external file mutation", ropq.returncode != 0 and "E_TX_OPAQUE" in ropq.stderr, ropq.stderr)
        rforce = run_koa("undo --force", cwd=work, env=senv)
        check(
            "P5 undo --force rewinds externally mutated tx",
            rforce.returncode == 0 and not os.path.exists(os.path.join(work, "ext_mut.txt")),
            rforce.stderr,
        )
    finally:
        if daemon is not None:
            daemon.terminate()
            daemon.wait(timeout=5)
        shutil.rmtree(tmp, ignore_errors=True)


def test_p6_redirect_plain_text():
    tmp = tempfile.mkdtemp(prefix="koa-inv-redir-")
    try:
        with open(os.path.join(tmp, "k.txt"), "w") as fh:
            fh.write("line1\nline2\n")
        with open(os.path.join(tmp, "c.txt"), "w") as fh:
            fh.write("line3\n")
        r = run_koa("cat k.txt c.txt > combined.txt", cwd=tmp)
        check("P6 cat >", r.returncode == 0 and open(os.path.join(tmp, "combined.txt")).read() == "line1\nline2\nline3\n")
        r = run_koa("cat c.txt >> combined.txt", cwd=tmp)
        check("P6 cat >>", r.returncode == 0 and open(os.path.join(tmp, "combined.txt")).read() == "line1\nline2\nline3\nline3\n")
        r = run_koa("ls > list.txt", cwd=tmp)
        ls_txt = open(os.path.join(tmp, "list.txt")).read()
        check("P6 ls > plain text", r.returncode == 0 and not ls_txt.lstrip().startswith("{") and "k.txt" in ls_txt, ls_txt)
        r = run_koa("grep line k.txt > g.txt", cwd=tmp)
        g_txt = open(os.path.join(tmp, "g.txt")).read()
        check("P6 grep > plain text", r.returncode == 0 and g_txt == "line1\nline2\n", repr(g_txt))
        r = run_koa("ls | to json > list.json", cwd=tmp)
        parsed = json.loads(open(os.path.join(tmp, "list.json")).read())
        check("P6 to json > stays JSON", r.returncode == 0 and isinstance(parsed, list) and len(parsed) >= 3)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def test_p7_cat_fusion_and_pipestatus():
    tmp = tempfile.mkdtemp(prefix="koa-inv-cat-")
    try:
        rng = random.Random(77)
        for nlines in (0, 1, 5, 50, 180):
            p = os.path.join(tmp, f"f_{nlines}.txt")
            with open(p, "w") as fh:
                for i in range(nlines):
                    fh.write(f"row_{i}_{rng.randint(0, 999)}\n")
            for k in (1, 3, 10):
                r_fused = run_koa(f"cat {p} | first {k} > o1 && cat -r o1", cwd=tmp)
                r_unfused = run_koa(f"cat {p} | skip 0 | first {k} > o2 && cat -r o2", cwd=tmp)
                check(
                    f"P7 cat|first({nlines},{k})",
                    r_fused.returncode == 0 and r_fused.stdout == r_unfused.stdout,
                    f"fused={r_fused.stdout!r} unfused={r_unfused.stdout!r}",
                )
        rps = run_koa("false | true | false; echo ${PIPESTATUS[@]}")
        check("P7 PIPESTATUS arity", rps.stdout.strip() == "1 0 1", repr(rps.stdout))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def test_p8_koa_sock_fallback():
    env = os.environ.copy()
    env["KOA_SOCK"] = "/tmp/koa-nonexistent-dead-socket-99999.sock"
    r = run_koa("echo alive", env=env)
    check("P8 dead KOA_SOCK fallback", r.returncode == 0 and r.stdout.strip() == "alive", r.stderr)


def test_p9_set_contracts():
    tmp = tempfile.mkdtemp(prefix="koa-inv-set-")
    try:
        r = run_koa("set -e; y=$(false; echo survived); echo $y")
        b = run_bash("set -e; y=$(false; echo survived); echo $y")
        check("P9 set -e in $()", r.returncode == b.returncode == 0 and r.stdout == b.stdout == "survived\n", f"rc={r.returncode} out={r.stdout!r}")
        r = run_koa("set -e; if false; then echo bad; fi; echo ok")
        check("P9 set -e in if", r.returncode == 0 and r.stdout.strip() == "ok", f"rc={r.returncode} out={r.stdout!r}")
        r = run_koa("set -e; ! false; echo ok")
        check("P9 set -e with !", r.returncode == 0 and r.stdout.strip() == "ok", f"rc={r.returncode} out={r.stdout!r}")
        r = run_koa("set -o pipefail; false | true")
        check("P9 pipefail", r.returncode != 0, f"rc={r.returncode}")

        target = os.path.join(tmp, "keep.txt")
        with open(target, "w") as fh:
            fh.write("original\n")
        r = run_koa(f"set -C; echo clobber > {target}", cwd=tmp)
        check(
            "P9 set -C never clobbers",
            r.returncode != 0 and open(target).read() == "original\n",
            f"rc={r.returncode} content={open(target).read()!r}",
        )
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def test_p10_table_algebra():
    tmp = tempfile.mkdtemp(prefix="koa-inv-tbl-")
    try:
        for i in range(12):
            open(os.path.join(tmp, f"item_{i:02d}.txt"), "w").close()
        r_base = run_koa("ls | sort-by name | to json", cwd=tmp)
        r_rev2 = run_koa("ls | sort-by name | reverse | reverse | to json", cwd=tmp)
        check("P10 reverse(reverse(B)) == B", r_base.returncode == 0 and r_base.stdout == r_rev2.stdout)

        rows = json.loads(r_base.stdout)
        total = len(rows)
        for n in (0, 1, 5, 20):
            rf = run_koa(f"ls | first {n} | to json", cwd=tmp)
            check(f"P10 count(first {n})", len(json.loads(rf.stdout)) == min(n, total))
            rs = run_koa(f"ls | skip {n} | to json", cwd=tmp)
            check(f"P10 count(skip {n})", len(json.loads(rs.stdout)) == max(0, total - n))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def test_p11_rpc_symlink_escape_blocked():
    tmp = tempfile.mkdtemp(prefix="koa-inv-rpc-")
    try:
        box = os.path.join(tmp, "box")
        outside = os.path.join(tmp, "outside")
        os.makedirs(box)
        os.makedirs(outside)
        os.symlink(outside, os.path.join(box, "link_out"))
        os.symlink(os.path.join(outside, "dangling_pwned"), os.path.join(box, "dangling"))

        proc = subprocess.Popen(
            [KOA, "--rpc"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        assert proc.stdin and proc.stdout

        def rpc_call(rid, method, params):
            proc.stdin.write(json.dumps({"id": rid, "method": method, "params": params}) + "\n")
            proc.stdin.flush()
            events = []
            while True:
                msg = json.loads(proc.stdout.readline())
                if "result" in msg or "error" in msg:
                    return msg
                events.append(msg)
                if msg.get("event") == "completed":
                    return events

        resp0 = rpc_call(1, "session.create", {"cwd": box})
        sid = resp0["result"]["session_id"]
        policy = {"writable_paths": [box], "allow_network": False}
        for rid, cmd, label in (
            (2, f"echo pwned > {box}/link_out/ghost/../pwned", "ghost_dotdot"),
            (3, f"echo pwned > {box}/dangling", "dangling_symlink"),
        ):
            ev = rpc_call(rid, "exec", {"session_id": sid, "command": cmd, "policy": policy})
            rc = ev[-1]["exit_code"] if isinstance(ev, list) else -1
            check(f"P11 RPC blocks {label}", rc != 0, json.dumps(ev))
        proc.stdin.close()
        proc.wait(timeout=5)
        check("P11 outside/pwned not created", not os.path.exists(os.path.join(outside, "pwned")))
        check("P11 outside/dangling_pwned not created", not os.path.exists(os.path.join(outside, "dangling_pwned")))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def test_p12_agent_ergonomics():
    tmp = tempfile.mkdtemp(prefix="koa-inv-ergo-")
    try:
        src = os.path.join(tmp, "sample.py")
        with open(src, "w") as fh:
            fh.write("line1 alpha\nline2 beta\nline3 gamma(\nline4 delta\nline5 epsilon\n")

        r = run_koa(f"cat -L 2:4 {src} | to json", cwd=tmp)
        rows = json.loads(r.stdout) if r.returncode == 0 else []
        check(
            "P12 cat -L 2:4 preserves 1-based lines and hashes",
            r.returncode == 0 and [row["line"] for row in rows] == [2, 3, 4] and all(len(row["hash"]) == 3 for row in rows),
            f"rc={r.returncode} rows={rows}",
        )

        r_raw = run_koa(f"cat -r --lines 2..3 {src}", cwd=tmp)
        check("P12 cat -r --lines 2..3 raw bytes", r_raw.returncode == 0 and r_raw.stdout == "line2 beta\nline3 gamma(\n", repr(r_raw.stdout))

        r_w = run_koa(f"cat {src} | where line >= 2 and line <= 4 | to json", cwd=tmp)
        w_rows = json.loads(r_w.stdout) if r_w.returncode == 0 else []
        check(
            "P12 where unquoted >= and <= compound",
            r_w.returncode == 0 and [row["line"] for row in w_rows] == [2, 3, 4],
            f"rc={r_w.returncode} err={r_w.stderr!r}",
        )

        r_or = run_koa(f"cat {src} | where line == 1 or line >= 5 | to json", cwd=tmp)
        or_rows = json.loads(r_or.stdout) if r_or.returncode == 0 else []
        check(
            "P12 where compound or with >=",
            r_or.returncode == 0 and [row["line"] for row in or_rows] == [1, 5],
            f"rc={r_or.returncode} err={r_or.stderr!r}",
        )

        r_redir = run_koa(f"cat {src} | where line >= 4 > out.txt", cwd=tmp)
        check(
            "P12 where >= still allows trailing > redirect",
            r_redir.returncode == 0 and open(os.path.join(tmp, "out.txt")).read() == "line4 delta\nline5 epsilon\n",
            r_redir.stderr,
        )

        r_basic = run_koa(f"grep 'alpha\\|gamma(' {src} | to json", cwd=tmp)
        basic_rows = json.loads(r_basic.stdout) if r_basic.returncode == 0 else []
        check(
            "P12 grep GNU basic-regexp default handles \\| and literal (",
            r_basic.returncode == 0 and [row["line"] for row in basic_rows] == [1, 3],
            f"rc={r_basic.returncode} rows={basic_rows} err={r_basic.stderr!r}",
        )

        r_ext = run_koa(f"grep -E 'alpha|delta' {src} | to json", cwd=tmp)
        ext_rows = json.loads(r_ext.stdout) if r_ext.returncode == 0 else []
        check(
            "P12 grep -E uses extended-regexp alternation",
            r_ext.returncode == 0 and [row["line"] for row in ext_rows] == [1, 4],
            f"rc={r_ext.returncode} err={r_ext.stderr!r}",
        )

        a2 = f"2:{rows[0]['hash']}"
        a4 = f"4:{rows[2]['hash']}"
        r_bad = run_koa(f"printf 'x\\n' | patch {src} {a2}..4:zzz --stdin", cwd=tmp)
        check("P12 range patch rejects stale end hash", r_bad.returncode != 0 and "E_HASH_MISMATCH" in r_bad.stderr, r_bad.stderr)

        r_wi = run_koa(f"printf 'newA\\nnewB\\n' | patch --what-if {src} {a2}..{a4} --stdin | to json", cwd=tmp)
        check("P12 range patch --what-if succeeds without mutating", r_wi.returncode == 0 and "line3 gamma(" in open(src).read(), r_wi.stderr)

        r_patch = run_koa(f"printf 'newA\\nnewB\\n' | patch {src} {a2}..{a4} --stdin", cwd=tmp)
        check(
            "P12 range patch --stdin replaces lines 2..4",
            r_patch.returncode == 0 and open(src).read() == "line1 alpha\nnewA\nnewB\nline5 epsilon\n",
            f"rc={r_patch.returncode} content={open(src).read()!r} err={r_patch.stderr!r}",
        )
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    test_p2_diff_arith()
    test_p5_cow_undo_redo()
    test_p6_redirect_plain_text()
    test_p7_cat_fusion_and_pipestatus()
    test_p8_koa_sock_fallback()
    test_p9_set_contracts()
    test_p10_table_algebra()
    test_p11_rpc_symlink_escape_blocked()
    test_p12_agent_ergonomics()
    print(f"invariants: {passed} passed, {failed} failed")
    sys.exit(0 if failed == 0 else 1)
