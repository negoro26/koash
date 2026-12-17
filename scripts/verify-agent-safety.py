#!/usr/bin/env python3
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading

koa = os.path.abspath(sys.argv[1])
ENV = {"PATH": os.environ["PATH"], "LC_ALL": "C.UTF-8", "HOME": "/nonexistent"}

bad = []
checked = 0


def expect(ok, msg):
    global checked
    checked += 1
    if not ok:
        bad.append(msg)


def tree_snapshot(root):
    snap = []
    for d, dirs, files in os.walk(root):
        dirs.sort()
        files.sort()
        rel_d = os.path.relpath(d, root)
        if rel_d.startswith(".koa"):
            continue
        for f in files:
            p = os.path.join(d, f)
            snap.append((os.path.relpath(p, root), open(p, "rb").read()))
        for sub in dirs:
            if sub != ".koa":
                snap.append((os.path.relpath(os.path.join(d, sub), root) + "/", None))
    return sorted(snap)


def run_cli(script, cwd):
    return subprocess.run([koa, "-c", script], cwd=cwd, env=ENV, capture_output=True, text=True, timeout=15)


class RpcClient:
    def __init__(self, cwd):
        self.proc = subprocess.Popen(
            [koa, "--rpc"],
            cwd=cwd,
            env=ENV,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self.req_id = 0

    def call(self, method, params):
        self.req_id += 1
        rid = self.req_id
        self.proc.stdin.write(json.dumps({"id": rid, "method": method, "params": params}) + "\n")
        self.proc.stdin.flush()
        events = []
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise RuntimeError(f"RPC EOF: {self.proc.stderr.read()}")
            msg = json.loads(line)
            if "result" in msg or "error" in msg:
                return msg
            events.append(msg)
            if msg.get("event") == "completed":
                return events

    def close(self):
        self.proc.stdin.close()
        self.proc.wait(timeout=5)


root = tempfile.mkdtemp()
allowed = os.path.join(root, "allowed")
blocked_dir = os.path.join(root, "blocked")
os.makedirs(allowed)
os.makedirs(blocked_dir)

with open(os.path.join(allowed, "a.txt"), "w") as fh:
    fh.write("alpha\nbeta\ngamma\n")
with open(os.path.join(allowed, "b.txt"), "w") as fh:
    fh.write("needle here\n")
with open(os.path.join(allowed, "c.txt"), "w") as fh:
    fh.write("line1\nline2\n")

before = tree_snapshot(root)
cat_rows = json.loads(run_cli("cat a.txt | to json", allowed).stdout)
anchor = f"1:{cat_rows[0]['hash']}"

for label, cmd, want_action in [
    ("rm --what-if", "rm --what-if a.txt b.txt | to json", "remove"),
    ("mv --what-if", "mv --what-if a.txt moved.txt | to json", "move"),
    ("cp --what-if", "cp --what-if a.txt copied.txt | to json", "copy"),
    ("mkdir --what-if", "mkdir --what-if -p sub/deep | to json", "mkdir"),
    ("patch --what-if", f"patch --what-if a.txt {anchor} 'ALPHA' | to json", "patch"),
]:
    res = run_cli(cmd, allowed)
    rows = json.loads(res.stdout) if res.returncode == 0 and res.stdout.strip() else []
    expect(
        res.returncode == 0 and len(rows) >= 1 and all(r.get("action") == want_action for r in rows),
        f"{label}: rc={res.returncode} out={res.stdout!r} err={res.stderr!r}",
    )

after = tree_snapshot(root)
expect(before == after, f"--what-if mutated filesystem! before={before} after={after}")

rpc = RpcClient(allowed)
created = rpc.call("session.create", {})["result"]
sid = created["session_id"]
abi = created.get("landlock_abi")
expect(isinstance(sid, str) and sid.startswith("sess-"), f"bad session_id: {created}")

for label, cmd, expected_suffix in [
    ("cat read provenance", "cat a.txt", "/a.txt"),
    ("head read provenance", "head -n 1 c.txt", "/c.txt"),
    ("grep read provenance", "grep needle b.txt", "/b.txt"),
    ("stat read provenance", "stat a.txt", "/a.txt"),
    ("stdin redir read provenance", "head -n 1 < b.txt", "/b.txt"),
]:
    events = rpc.call("exec", {"session_id": sid, "command": cmd})
    comp = events[-1]
    reads = comp.get("read_files_manifest", [])
    expect(
        comp["exit_code"] == 0 and any(p.endswith(expected_suffix) for p in reads),
        f"{label}: rc={comp['exit_code']} reads={reads}",
    )

events = rpc.call("exec", {"session_id": sid, "command": "echo hi"})
expect(events[-1].get("read_files_manifest", []) == [], f"read_files_manifest leaked across execs: {events[-1]}")

escape_path = os.path.join(blocked_dir, "traversal.txt")
events = rpc.call(
    "exec",
    {
        "session_id": sid,
        "command": f"echo pwn > {allowed}/../blocked/traversal.txt",
        "policy": {"writable_paths": [allowed], "allow_network": True},
    },
)
expect(
    any(e.get("event") == "policy_blocked" for e in events) and not os.path.exists(escape_path),
    f"traversal redirect not blocked: {events}",
)

if abi is not None and abi >= 1:
    touch_bin = shutil.which("touch") or "/usr/bin/touch"
    blocked_file = os.path.join(blocked_dir, "escaped_touch.txt")
    events = rpc.call(
        "exec",
        {
            "session_id": sid,
            "command": f"{touch_bin} {blocked_file}",
            "policy": {"writable_paths": [allowed], "allow_network": True},
        },
    )
    comp = events[-1]
    expect(
        comp["exit_code"] != 0
        and not os.path.exists(blocked_file)
        and comp.get("landlock_status") == "fully_enforced",
        f"Landlock failed to block {touch_bin} outside writable_paths: {events}",
    )

    py_blocked = os.path.join(blocked_dir, "escaped_py.txt")
    events = rpc.call(
        "exec",
        {
            "session_id": sid,
            "command": f"python3 -c \"open('{py_blocked}', 'w').write('pwn')\"",
            "policy": {"writable_paths": [allowed], "allow_network": True},
        },
    )
    comp = events[-1]
    expect(
        comp["exit_code"] != 0 and not os.path.exists(py_blocked),
        f"Landlock failed to block python3 file write outside writable_paths: {events}",
    )

    ok_file = os.path.join(allowed, "inside_ok.txt")
    events = rpc.call(
        "exec",
        {
            "session_id": sid,
            "command": f"{touch_bin} {ok_file}",
            "policy": {"writable_paths": [allowed], "allow_network": True},
        },
    )
    comp = events[-1]
    expect(
        comp["exit_code"] == 0 and os.path.exists(ok_file) and comp.get("landlock_status") == "fully_enforced",
        f"Landlock blocked legitimate write inside writable_paths: {events}",
    )

    dry_file = os.path.join(allowed, "dry_nope.txt")
    events = rpc.call(
        "exec",
        {
            "session_id": sid,
            "command": f"{touch_bin} {dry_file}",
            "policy": {"dry_run": True, "allow_network": True},
        },
    )
    comp = events[-1]
    expect(
        comp["exit_code"] != 0 and not os.path.exists(dry_file),
        f"Landlock dry_run failed to block external touch: {events}",
    )

    if abi >= 4:
        srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        srv.bind(("127.0.0.1", 0))
        port = srv.getsockname()[1]
        srv.listen(1)
        srv.settimeout(2)
        t = threading.Thread(target=lambda: (srv.accept()[0].close() if True else None), daemon=True)
        t.start()
        events = rpc.call(
            "exec",
            {
                "session_id": sid,
                "command": f"python3 -c \"import socket; socket.create_connection(('127.0.0.1', {port}), timeout=1)\"",
                "policy": {"allow_network": False},
            },
        )
        srv.close()
        comp = events[-1]
        expect(
            comp["exit_code"] != 0 and comp.get("landlock_status") == "fully_enforced",
            f"Landlock ABI {abi} failed to block python3 TCP connect: {events}",
        )

policy = {"writable_paths": [allowed], "allow_network": True}
victim = os.path.join(blocked_dir, "victim.txt")
with open(victim, "w") as fh:
    fh.write("precious\n")
os.makedirs(os.path.join(allowed, "src"))
os.makedirs(os.path.join(allowed, "dst", "src"))
with open(os.path.join(allowed, "src", "x"), "w") as fh:
    fh.write("attacker\n")
os.symlink(victim, os.path.join(allowed, "dst", "src", "x"))
rpc.call("exec", {"session_id": sid, "command": "cp -r src dst", "policy": policy})
rpc.call("exec", {"session_id": sid, "command": "cp -rp src dst", "policy": policy})
expect(open(victim).read() == "precious\n", "cp -r wrote through a symlink child out of the writable root")
os.symlink(blocked_dir, os.path.join(allowed, "abs_out"))
os.symlink("../blocked", os.path.join(allowed, "rel_out"))
for target in ("abs_out", "rel_out", "../blocked"):
    rpc.call("exec", {"session_id": sid, "command": f"echo pwn > {target}/leak.txt; mkdir -p {target}/dir; mv src {target}/moved", "policy": policy})
expect(
    sorted(os.listdir(blocked_dir)) == ["victim.txt"] and os.path.isdir(os.path.join(allowed, "src")),
    f"a write left the writable root through a link or dotdot: {os.listdir(blocked_dir)}",
)

mode_file = os.path.join(allowed, "mode.txt")
with open(mode_file, "w") as fh:
    fh.write("m\n")
os.chmod(mode_file, 0o600)
chmod_bin = shutil.which("chmod") or "/usr/bin/chmod"
events = rpc.call("exec", {"session_id": sid, "command": f"{chmod_bin} 777 {mode_file}", "policy": {"dry_run": True}})
expect(
    any(e.get("event") == "policy_blocked" for e in events) and os.stat(mode_file).st_mode & 0o777 == 0o600,
    f"dry_run let an external change a mode: {events}",
)

mutate = os.path.join(allowed, "mutate")
with open(mutate, "w") as fh:
    fh.write(f"#!/bin/sh\n{chmod_bin} 777 \"$1\"\n")
os.chmod(mutate, 0o755)
chmod_cmd = f"{chmod_bin} 777 {mode_file}"
for label, cmd in [
    ("function defined after the call", f"mutate {mode_file}; mutate() {{ :; }}"),
    ("command skips the function", f"mutate() {{ :; }}; command mutate {mode_file}"),
    ("ERR trap", f"trap '{chmod_cmd}' ERR; false"),
    ("EXIT trap", f"trap '{chmod_cmd}' EXIT"),
    ("arithmetic command substitution", f"x='$({chmod_cmd})'; echo $((x))"),
]:
    other = rpc.call("session.create", {})["result"]["session_id"]
    rpc.call("exec", {"session_id": other, "command": f"export PATH={allowed}:$PATH"})
    for policy in ({"dry_run": True}, {"dry_run": True, "writable_paths": [allowed]}):
        events = rpc.call("exec", {"session_id": other, "command": cmd, "policy": policy})
        expect(
            os.stat(mode_file).st_mode & 0o777 == 0o600,
            f"dry_run ({label}, {sorted(policy)}) let an external change a mode: {events}",
        )

rpc.call("exec", {"session_id": sid, "command": f"mkdir -p {allowed} {allowed}/x/../y", "policy": {"writable_paths": [allowed]}})
expect(os.path.isdir(os.path.join(allowed, "y")), "mkdir -p of the writable root or through dotdot failed")

if abi is not None and abi >= 9:
    sock_path = os.path.join(root, "outside.sock")
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind(sock_path)
    srv.listen(4)
    connect = f"python3 -c \"import socket; s=socket.socket(socket.AF_UNIX); s.connect('{sock_path}')\""
    events = rpc.call("exec", {"session_id": sid, "command": connect, "policy": {"allow_network": True, "writable_paths": [allowed]}})
    expect(events[-1]["exit_code"] != 0, f"a confined child reached a pathname unix socket: {events}")
    events = rpc.call("exec", {"session_id": sid, "command": connect})
    expect(events[-1]["exit_code"] == 0, f"an unconfined child could not reach the socket: {events}")
    srv.close()

rpc.close()
shutil.rmtree(root)
print(f"checked {checked} agent safety, provenance, what-if, and Landlock (ABI {abi}) cases")
for line in bad:
    print("FAIL:", line)
sys.exit(1 if bad else 0)
