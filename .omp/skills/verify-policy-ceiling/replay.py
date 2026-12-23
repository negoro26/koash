#!/usr/bin/env python3
"""Replay the model's claims against a real `koa` binary.

    python3 replay.py PATH_TO_KOA

Each scenario is one sequence of requests from the model, sent to `koa --rpc` (or
`koa --socket` for the socket reach). run.py calls `run(koa)`; the result is a list of
(scenario, ok, what happened).
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "scripts"))
from harness_proc import RpcClient  # noqa: E402


class Rpc(RpcClient):
    def exec(self, sid, command, policy=None, **extra):
        params = {"session_id": sid, "command": command, **extra}
        if policy is not None:
            params["policy"] = policy
        out = self.call("exec", params)
        blocked = [o for o in out if o.get("event") == "policy_blocked"]
        errors = [o["error"]["message"] for o in out if "error" in o]
        done = [o for o in out if o.get("event") == "completed"]
        if blocked:
            return "BLOCKED: " + blocked[0]["reason"]
        if errors:
            return "ERROR: " + errors[0]
        return f"ran exit={done[0]['exit_code']}"

    def create(self, **params):
        last = self.call("session.create", params)[-1]
        return last["result"]["session_id"] if "result" in last else "ERROR: " + last["error"]["message"]

    def close_session(self, sid):
        return self.call("session.close", {"session_id": sid})[-1]


def run(koa):
    base = Path(tempfile.mkdtemp(prefix="ceiling-replay-")).resolve()
    a, b = base / "a", base / "b"
    a.mkdir()
    b.mkdir()
    results = []

    def check(name, got, want):
        results.append((name, got.startswith(want) or want in got, got))

    rpc = Rpc(koa, base)
    try:
        abi = rpc.call("session.create", {})[-1]["result"]["landlock_abi"] or 0
        s = rpc.create(policy={"allow_network": False})
        check("R1 a request for network under a no-network ceiling is blocked", rpc.exec(s, "curl http://127.0.0.1:1/", {"allow_network": True}), "BLOCKED")
        s = rpc.create(policy={"writable_paths": [str(a)]})
        check("R2a a write outside the ceiling's path is blocked", rpc.exec(s, f"touch {b}/f"), "BLOCKED")
        check("R2b a request for a path outside the ceiling is refused", rpc.exec(s, "true", {"writable_paths": [str(b)]}), "outside the session's policy")
        check("R2c a request inside the ceiling runs", rpc.exec(s, f"touch {a}/f", {"writable_paths": [str(a)]}), "ran exit=0")
        check("R2e an exec with an empty list is read-only inside the ceiling's path", rpc.exec(s, f"/usr/bin/touch {a}/ro", {"writable_paths": []}) + (" and wrote" if (a / "ro").exists() else ""), "ran exit=1")
        sealed = rpc.create(policy={"writable_paths": []})
        check("R2f a read-only session cannot write, even through an external program", rpc.exec(sealed, f"/usr/bin/touch {a}/sealed") + (" and wrote" if (a / "sealed").exists() else ""), "ran exit=1")
        check("R2g a read-only session refuses a request for a path", rpc.exec(sealed, "true", {"writable_paths": [str(a)]}), "outside the session's policy")
        fork = rpc.call("session.fork", {"session_id": s})[-1]["result"]["session_id"]
        check("R3 a fork keeps the ceiling", rpc.exec(fork, f"touch {b}/f"), "BLOCKED")
        snapshot = rpc.call("session.snapshot", {"session_id": s})[-1]["result"]["snapshot"]
        restored = rpc.call("session.restore", {"snapshot": snapshot})[-1]["result"]["session_id"]
        check("R4a a restore with no policy has no ceiling (by design: the ceiling binds execs, not clients)", rpc.exec(restored, f"touch {b}/f"), "ran exit=0")
        restored = rpc.call("session.restore", {"snapshot": snapshot, "policy": {"writable_paths": [str(a)]}})[-1]["result"]["session_id"]
        check("R4b a restore with a policy takes it as its ceiling", rpc.exec(restored, f"touch {b}/g"), "BLOCKED")
        check("R5 create with a policy that cannot be resolved makes no session", rpc.create(policy={"writable_paths": [str(base / "gone")]}), "ERROR: writable path")
        auto = rpc.exec("auto-bad", "true", {"writable_paths": [str(base / "gone")]}, auto_create=True)
        check("R6a auto_create with a policy that cannot be resolved is refused", auto, "ERROR: writable path")
        check("R6b and leaves no session behind", rpc.exec("auto-bad", "true"), "ERROR")
        check("R2d a request that names no path keeps the ceiling's path", rpc.exec(s, f"touch {b}/h", {"allow_network": False}), "BLOCKED")
        dry = rpc.create(policy={"dry_run": True})
        check("R7 a request for dry_run false under a dry_run ceiling is still dry", rpc.exec(dry, f"touch {a}/g", {"dry_run": False}), "BLOCKED")
        free = rpc.create()
        check("R12a a narrowed exec is blocked", rpc.exec(free, f"touch {a}/k", {"dry_run": True}), "BLOCKED")
        check("R12b and the next exec has the ceiling back, not the narrowing", rpc.exec(free, f"touch {a}/k"), "ran exit=0")
        check("R9 a no-network request on a session with no ceiling is checked against the request", rpc.exec(free, "curl http://127.0.0.1:1/", {"allow_network": False}), "BLOCKED")
        check("R8a an external program under dry_run is refused", rpc.exec(dry, f"sh -c 'echo x > {a}/h'"), "BLOCKED")
        if abi >= 3:
            confined = rpc.create(policy={"writable_paths": [str(a)]})
            wrote = rpc.exec(confined, f"sh -c 'echo x > {b}/h'")
            check("R8b an external program cannot write outside writable_paths (the kernel confines it)", ("wrote: " if (b / "h").exists() else "kept out: ") + wrote, "kept out: ran exit=")
        sealed = rpc.create(policy={"writable_paths": []})
        check("R8c a read-only session may discard output to /dev/null", rpc.exec(sealed, "echo x > /dev/null"), "ran exit=0")
        check("R8d and still cannot remove the device", rpc.exec(sealed, "rm /dev/null"), "BLOCKED")
        kept = rpc.create()
        rpc.exec(kept, f"exec 3>{a}/fd", {"writable_paths": [str(a)]})
        rpc.exec(kept, "echo leaked >&3", {"writable_paths": [str(b)]})
        check("R13 a descriptor an exec left open does not carry a write into an exec with another write scope", (a / "fd").read_text() or "empty", "empty")
        isolated = rpc.call("session.fork", {"session_id": s, "isolated": True})[-1]["result"]["session_id"]
        check("R3b an isolated fork keeps the ceiling", rpc.exec(isolated, f"touch {b}/i"), "BLOCKED")
        rpc.exec("worker-dies", "true", {"writable_paths": [str(a)]}, auto_create=True)
        check("R14a before its worker ends, the id has the ceiling", rpc.exec("worker-dies", f"touch {b}/w"), "BLOCKED")
        rpc.exec("worker-dies", "kill -9 $$")
        check("R14b after its worker ended, auto_create keeps the ceiling the id died with", rpc.exec("worker-dies", f"touch {b}/w", auto_create=True), "BLOCKED")
        gap = rpc.create(policy={"writable_paths": [str(a)]})
        closed = (rpc.close_session(gap).get("result") or {}).get("closed")
        check("R15a session.close releases the session and names it closed", f"closed={closed}", f"closed=['{gap}']")
        check("R15b after a close, auto_create keeps the closed session's ceiling", rpc.exec(gap, f"touch {b}/r15", auto_create=True), "BLOCKED")
        parent = rpc.create(policy={"writable_paths": [str(a)]})
        iso = rpc.call("session.fork", {"session_id": parent, "isolated": True})[-1]["result"]["session_id"]
        plain = rpc.call("session.fork", {"session_id": parent})[-1]["result"]["session_id"]
        reply = rpc.close_session(parent)
        check("R16a closing a parent releases its isolated fork and spares a plain fork",
              f"closed={sorted((reply.get('result') or {}).get('closed', []))}", f"closed={sorted([parent, iso])}")
        check("R16b the isolated fork is gone: no request reaches it", rpc.exec(iso, f"touch {b}/r16"), "ERROR")
        check("R16c and after a parent close, auto_create on the isolated fork keeps its ceiling", rpc.exec(iso, f"touch {b}/r16c", auto_create=True), "BLOCKED")
        check("R16d a plain fork of a closed parent keeps running", rpc.exec(plain, f"touch {a}/r16d"), "ran exit=0")
    finally:
        rpc.close()

    env = {k: v for k, v in os.environ.items() if not k.startswith("KOA_")}
    env.update(KOA_ALLOW_NETWORK="0", KOA_SOCK=str(base / "no-such-socket"))
    attach = subprocess.run([koa, "-c", "echo ran"], env=env, capture_output=True, text=True, cwd=base)
    check("R10 koa attach with a policy variable set and no server refuses to run", f"exit={attach.returncode} out={attach.stdout.strip()!r}", "exit=2 out=''")

    results.append(socket_reach(koa, base, abi))
    shutil.rmtree(base, ignore_errors=True)
    return results


def socket_reach(koa, base, abi):
    """I1 live: is a command under a restricted exec served by the server's own socket, with the kernel's socket scope off?"""
    name = "R11 a restricted exec is not served by the server socket (I1)"
    if shutil.which("python3") is None:
        return (name, True, "skipped: no python3")
    if abi < 3:
        return (name, True, f"ABI {abi} < 3: no restricted exec runs, so none can connect")
    sockdir = base / "sock"
    sockdir.mkdir(mode=0o700)
    sock = sockdir / "koa.sock"
    script = base / "reach.py"
    script.write_text(
        "import socket, sys\n"
        "s = socket.socket(socket.AF_UNIX)\n"
        "s.settimeout(10)\n"
        f"s.connect({str(sock)!r})\n"
        "s.sendall(b'{\"id\": 1, \"method\": \"session.create\"}\\n')\n"
        "sys.exit(0 if b'session_id' in s.recv(65536) else 3)\n"
    )
    server = subprocess.Popen([koa, "--socket", str(sock)], stderr=subprocess.DEVNULL, cwd=base,
                              env={**os.environ, "KOA_LANDLOCK_ABI_MAX": "8"})
    try:
        for _ in range(100):
            if sock.exists():
                break
            time.sleep(0.05)
        import socket

        client = socket.socket(socket.AF_UNIX)
        client.connect(str(sock))
        reader = client.makefile("rw")
        reader.write(json.dumps({"id": 1, "method": "session.create", "params": {"policy": {"writable_paths": [str(base / "a")]}}}) + "\n")
        reader.flush()
        sid = json.loads(reader.readline())["result"]["session_id"]
        reader.write(json.dumps({"id": 2, "method": "exec", "params": {"session_id": sid, "command": f"python3 {script}"}}) + "\n")
        reader.flush()
        code = None
        while code is None:
            line = json.loads(reader.readline())
            if line.get("event") == "completed":
                code = line["exit_code"]
        served = code == 0
        return (name, not served, f"ABI {min(abi, 8)}: the connection {'was served' if served else 'was refused'}")
    finally:
        server.kill()
        server.wait()


if __name__ == "__main__":
    failed = False
    for scenario, ok, got in run(sys.argv[1]):
        print(("ok   " if ok else "FAIL ") + scenario + "\n       " + got)
        failed |= not ok
    sys.exit(1 if failed else 0)
