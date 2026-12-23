import json
import re
import shutil

import koactl

TAG = re.compile(r"[0-9a-hjkmnp-tv-z]{3}")
GHOST = "\x1b[90m"
RED = "\x1b[31m"
GREEN = "\x1b[32m"
RIGHT = "\x1b[C"

FEATURES = {
    "hashline": ["hash-cat", "hash-patch", "hash-case", "hash-stale", "hash-whatif", "hash-delete", "hash-raw", "hash-copy", "hash-number"],
    "undo-redo": ["undo-rm", "undo-redo", "undo-log", "undo-rollback", "undo-rollback-redo", "undo-opaque", "undo-external", "undo-empty", "undo-rpc"],
    "rpc-policy": ["policy-allow", "policy-block", "policy-landlock", "policy-dry-run", "policy-ceiling", "policy-socket", "policy-read-only", "policy-one-exec"],
    "workers": ["worker-tree", "worker-pid", "worker-ids", "worker-isolation", "worker-kill-tree", "worker-lost", "worker-fork", "worker-close", "worker-reap"],
    "tables-fusion": ["table-verbs", "table-text", "table-format", "fusion-window", "fusion-head", "fusion-speed"],
    "prompt": ["prompt-ready", "prompt-suggest", "prompt-no-accept", "prompt-color", "prompt-alias", "prompt-tab", "prompt-continue", "prompt-cancel", "prompt-history"],
    "status-and-pipes": ["pipe-sigpipe", "pipe-write-error", "pipe-nocasematch", "pipe-failed-stage", "pipe-grep-error", "pipe-grep-conflict", "pipe-cat-stream", "pipe-cat-same-file"],
    "redaction": ["redact-clean", "redact-tainted", "redact-lines", "redact-grep-error", "redact-snapshot", "redact-rpc-only"],
}


def text_of(events):
    return "".join(e.get("stdout", "") + e.get("stderr", "") for e in events if e.get("event") == "stream_chunk")


def blob(events):
    return json.dumps(events)


def file_view(c, f, label, name):
    return c.sh(f, label, f"cat {name}").stdout


def bash_and_koa(c, f, label, script):
    shell = c.sh(f, f"{label}-bash", script)
    koa = c.koa_c(f, f"{label}-koa", script)
    return shell, koa


def hashline(c):
    f = "hashline"
    c.sh(f, "seed", "printf 'alpha\\nbeta\\ngamma\\n' > notes.txt")

    def tags(label):
        rows = c.koa_c(f, label, "cat notes.txt | to json").json()
        return {r["line"]: r["hash"] for r in rows}, rows

    first, rows = tags("cat")
    again, _ = tags("cat-again")
    c.check(f, "hash-cat", [r["text"] for r in rows] == ["alpha", "beta", "gamma"] and all(r["file"] == "notes.txt" for r in rows) and all(TAG.fullmatch(t) for t in first.values()) and first == again, f"rows={rows}")

    out = c.koa_c(f, "patch", f"patch notes.txt 2:{first[2]} BETA")
    c.check(f, "hash-patch", out.code == 0 and "patched" in out.stdout and file_view(c, f, "view", "notes.txt") == "alpha\nBETA\ngamma\n", f"exit {out.code} {out.stdout!r} {out.stderr!r}")

    now, _ = tags("cat-after-patch")
    letter = next((n for n, t in now.items() if t.upper() != t), None)
    if letter is None:
        c.check(f, "hash-case", False, "no line of the seed has a letter in its tag; change the seed text")
    else:
        text = {1: "alpha", 2: "BETA", 3: "gamma"}[letter]
        out = c.koa_c(f, "patch-upper", f"patch notes.txt {letter}:{now[letter].upper()} {text}")
        c.check(f, "hash-case", out.code == 0 and "patched" in out.stdout, f"tag {now[letter].upper()}: exit {out.code} {out.stderr!r}")

    before = file_view(c, f, "before-stale", "notes.txt")
    out = c.koa_c(f, "stale", f"patch notes.txt 2:{first[2]} X")
    c.check(f, "hash-stale", out.code == 1 and "E_HASH_MISMATCH" in out.stderr and file_view(c, f, "after-stale", "notes.txt") == before, f"exit {out.code} {out.stderr!r}")

    now, _ = tags("cat-before-whatif")
    out = c.koa_c(f, "what-if", f"patch --what-if notes.txt 3:{now[3]} GAMMA | to json")
    detail = out.json()[0]["detail"] if out.code == 0 else ""
    c.check(f, "hash-whatif", out.code == 0 and "line 3" in detail and file_view(c, f, "after-whatif", "notes.txt") == before, f"exit {out.code} detail {detail!r}")

    out = c.koa_c(f, "delete", f"patch notes.txt 1:{now[1]} --delete")
    c.check(f, "hash-delete", out.code == 0 and "deleted" in out.stdout and file_view(c, f, "after-delete", "notes.txt") == "BETA\ngamma\n", f"exit {out.code} {out.stdout!r} {out.stderr!r}")

    c.sh(f, "seed-raw", "printf 'no newline' > raw.txt")
    out = c.koa_c(f, "raw", "cat -r raw.txt")
    c.check(f, "hash-raw", out.code == 0 and out.stdout == "no newline", f"stdout {out.stdout!r}")

    out = c.koa_c(f, "copy", "cat raw.txt > copy.txt")
    same = c.sh(f, "view-copy", "cmp raw.txt copy.txt")
    c.check(f, "hash-copy", out.code == 0 and same.code == 0, f"exit {out.code} {out.stderr!r}, cmp {same.stdout!r}")

    script = "printf 'a\\nb\\n' > two.txt; cat -n two.txt | tr a-z A-Z"
    shell, koa = bash_and_koa(c, f, "number", script)
    c.check(f, "hash-number", koa.stdout == shell.stdout != "", f"bash {shell.stdout!r} koa {koa.stdout!r}")


def undo_redo(c):
    f = "undo-redo"

    def reseed(label):
        c.sh(f, label, "printf 'one\\n' > keep.txt")

    probe = "[ -e keep.txt ] && echo present || echo gone"
    reseed("seed")
    out = c.koa_c(f, "undo-rm", f"rm keep.txt; {probe}; undo; {probe}")
    states = [line for line in out.stdout.splitlines() if line in ("gone", "present")]
    c.check(f, "undo-rm", states == ["gone", "present"] and file_view(c, f, "view-undo-rm", "keep.txt") == "one\n", f"stdout {out.stdout!r} {out.stderr!r}")

    out = c.koa_c(f, "redo", "rm keep.txt; undo; redo")
    gone = c.sh(f, "view-redo", "test -e keep.txt").code != 0
    c.check(f, "undo-redo", out.code == 0 and gone, f"exit {out.code} {out.stderr!r}, keep.txt gone: {gone}")

    reseed("reseed-log")
    out = c.koa_c(f, "log", "echo two > keep.txt; echo three >> keep.txt; tx-log | to json")
    rows = [r for r in out.json() if "tx_id" in r] if out.code == 0 else []
    c.check(f, "undo-log", [r.get("tx_id") for r in rows] == ["tx_001", "tx_002"] and all(r.get("files") == 1 for r in rows), f"rows {rows}")

    reseed("reseed-rollback")
    out = c.koa_c(f, "rollback", "echo two > keep.txt; echo three >> keep.txt; rollback tx_001")
    c.check(f, "undo-rollback", out.code == 0 and file_view(c, f, "view-rollback", "keep.txt") == "one\n", f"exit {out.code} {out.stderr!r}")

    reseed("reseed-rollback-redo")
    out = c.koa_c(f, "rollback-redo", "echo two > keep.txt; echo three >> keep.txt; rollback tx_001; redo")
    c.check(f, "undo-rollback-redo", out.code == 0 and file_view(c, f, "view-rollback-redo", "keep.txt") == "two\nthree\n", f"exit {out.code} {out.stderr!r}")

    reseed("reseed-external")
    out = c.koa_c(f, "external", "echo two > keep.txt; sed -i s/two/changed/ keep.txt; undo; echo undo=$?; cat keep.txt; undo --force; echo force=$?")
    forced = file_view(c, f, "view-force", "keep.txt")
    reseed("reseed-unrelated")
    other = c.koa_c(f, "unrelated", "echo two > keep.txt; touch other; undo")
    c.check(f, "undo-external", "undo=1\nchanged\n" in out.stdout and "force=0" in out.stdout and "E_TX_OPAQUE" in out.stderr and forced == "one\n" and other.code == 0 and file_view(c, f, "view-unrelated", "keep.txt") == "one\n", f"{out.stdout!r} {out.stderr!r} forced {forced!r}, after an unrelated program: exit {other.code} {other.stderr!r}")

    out = c.koa_c(f, "empty", "undo; echo undo=$?; redo; echo redo=$?")
    c.check(f, "undo-empty", out.stdout == "undo=0\nredo=0\n" and out.stderr == "", f"{out.stdout!r} {out.stderr!r}")

    out = c.koa_c(f, "opaque", "touch x; undo")
    c.check(f, "undo-opaque", out.code == 1 and "E_TX_OPAQUE" in out.stderr, f"exit {out.code} {out.stderr!r}")

    reseed("reseed-rpc")
    rpc = c.rpc(f, "rpc", [
        {"method": "exec", "params": {"session_id": "$SID", "command": "rm keep.txt"}},
        {"method": "exec", "params": {"session_id": "$SID", "command": "undo"}},
    ])
    manifest = rpc.final(1).get("mutated_files_manifest", [])
    restored = [r for e in rpc.find("stream_chunk", 2) for r in e.get("records", [])]
    c.check(f, "undo-rpc", any(p.endswith("/keep.txt") for p in manifest) and restored and restored[0].get("restored_files") == 1 and file_view(c, f, "view-rpc", "keep.txt") == "one\n", f"manifest {manifest} restored {restored}")


def policy_requests():
    sid = "$SID"
    return [
        {"method": "session.create", "params": {"policy": {"writable_paths": ["$SCRATCH/out"]}}},
        {"method": "exec", "params": {"session_id": sid, "command": "echo ok > out/a.txt; ls out | select name"}},
        {"method": "exec", "params": {"session_id": sid, "command": "echo no > outside.txt"}},
        {"method": "exec", "params": {"session_id": sid, "command": "python3 -c \"open('py-outside.txt','w').write('x')\""}},
        {"method": "exec", "params": {"session_id": sid, "command": "rm out/a.txt", "policy": {"dry_run": True}}},
        {"method": "exec", "params": {"session_id": sid, "command": "echo wide > outside.txt", "policy": {"writable_paths": ["$SCRATCH"]}}},
    ]


def shape(rpc):
    return [[(e.get("event"), e.get("exit_code"), e.get("reason"), e.get("landlock_status")) for e in events if e.get("event") in ("policy_blocked", "completed")] for _, events in rpc.transcript[1:]]


def rpc_policy(c):
    f = "rpc-policy"
    abi = koactl.landlock_abi()
    if not abi or abi < 3:
        for sub in FEATURES[f]:
            c.check(f, sub, False, f"unmet precondition: Landlock ABI {abi}, a write policy needs 3")
        return
    c.sh(f, "seed", "mkdir out")
    rpc = c.rpc(f, "confined", policy_requests())
    root = str(c.home)
    allow, block, landlock, dry, ceiling = (rpc.final(i) for i in range(1, 6))
    c.check(f, "policy-allow", allow["exit_code"] == 0 and f"{root}/out/a.txt" in allow["mutated_files_manifest"] and allow["landlock_status"] == "fully_enforced" and file_view(c, f, "view-allow", "out/a.txt") == "ok\n", f"{allow}")
    reasons = [e["reason"] for e in rpc.find("policy_blocked")]
    c.check(f, "policy-block", any("outside.txt" in r and "outside writable_paths" in r for r in reasons) and block["exit_code"] == 1 and c.sh(f, "view-block", "test -e outside.txt").code != 0, f"{reasons}")
    stderr = text_of(rpc.events(3))
    c.check(f, "policy-landlock", landlock["exit_code"] != 0 and "PermissionError" in stderr and landlock["landlock_status"] == "fully_enforced" and c.sh(f, "view-landlock", "test -e py-outside.txt").code != 0, f"exit {landlock['exit_code']} {stderr!r}")
    c.check(f, "policy-dry-run", any("dry_run" in r for r in reasons) and dry["exit_code"] == 1 and c.sh(f, "view-dry-run", "test -e out/a.txt").code == 0, f"{reasons}")
    c.check(f, "policy-ceiling", any("outside the session's policy" in r for r in reasons) and ceiling["exit_code"] == 1 and c.sh(f, "view-ceiling", "test -e outside.txt").code != 0, f"{reasons}")
    socket = c.rpc(f, "confined-socket", policy_requests(), transport="socket")
    read_only = c.rpc(f, "read-only", [
        {"method": "session.create", "params": {"policy": {"writable_paths": []}}},
        {"method": "exec", "params": {"session_id": "$SID", "command": "echo no > ro-builtin.txt"}},
        {"method": "exec", "params": {"session_id": "$SID", "command": "python3 -c \"open('ro-program.txt','w')\""}},
        {"method": "exec", "params": {"session_id": "$SID", "command": "cat out/a.txt | cat"}},
    ])
    left = c.sh(f, "view-read-only", "ls ro-builtin.txt ro-program.txt 2>/dev/null").stdout
    c.check(f, "policy-read-only", bool(read_only.find("policy_blocked", 1)) and "PermissionError" in text_of(read_only.events(2)) and read_only.final(3)["exit_code"] == 0 and "ok" in blob(read_only.events(3)) and left == "", f"{shape(read_only)} files {left!r}")

    one = c.rpc(f, "one-exec", [
        {"method": "session.create", "params": {}},
        {"method": "exec", "params": {"session_id": "$SID", "command": "echo no > one-a.txt", "policy": {"writable_paths": ["$SCRATCH/out"]}}},
        {"method": "exec", "params": {"session_id": "$SID", "command": "echo yes > one-b.txt"}},
    ])
    left = c.sh(f, "view-one-exec", "ls one-a.txt one-b.txt 2>/dev/null").stdout
    c.check(f, "policy-one-exec", bool(one.find("policy_blocked", 1)) and one.final(2)["exit_code"] == 0 and left == "one-b.txt\n", f"{shape(one)} files {left!r}")

    c.check(f, "policy-socket", shape(socket) == shape(rpc), f"stdio {shape(rpc)} socket {shape(socket)}")


def error_code(event):
    error = event.get("error") or {}
    return error.get("code") if isinstance(error, dict) else error


def workers(c):
    f = "workers"
    sid = "$SID"
    created = [
        {"method": "session.create", "params": {}, "as": "a"},
        {"method": "session.create", "params": {}, "as": "b"},
        {"method": "exec", "params": {"session_id": "$a_SID", "command": "export V=a; echo $$"}, "as": "a"},
        {"method": "exec", "params": {"session_id": "$b_SID", "command": "export V=b; echo $$"}, "as": "b"},
        {"action": "tree"},
    ]
    rpc = c.rpc(f, "tree", created)
    tree = rpc.events(4)[0]
    monitor = tree["monitor"]
    procs = tree["processes"]
    supervisors = {p["pid"] for p in procs if p["role"] == "worker"}
    pids = {p["pid"] for p in procs if p["role"] == "body" and p["ppid"] in supervisors}
    a_pid, b_pid = (int(e[0]["pid"]) for e in (rpc.find("process_spawned", 2), rpc.find("process_spawned", 3)))
    echoed = [text_of(rpc.events(i)).strip() for i in (2, 3)]
    c.check(f, "worker-tree", len(pids) == len(supervisors) and all(p["ppid"] == monitor for p in procs if p["role"] == "worker") and {a_pid, b_pid} <= pids and not any(p["role"] == "monitor" for p in procs) and "--rpc" in koactl.proc_table().get(monitor, {"cmd": "--rpc"})["cmd"], f"monitor {monitor} processes {[(p['pid'], p['ppid'], p['role']) for p in procs]}")
    ids = [rpc.reply(i)["result"]["session_id"] for i in (0, 1)]
    c.check(f, "worker-ids", all(re.fullmatch(r"sess-[0-9a-f]{32}", sid) for sid in ids) and ids[0] != ids[1], f"{ids}")
    c.check(f, "worker-pid", len({a_pid, b_pid, monitor}) == 3 and echoed == [str(a_pid), str(b_pid)], f"process_spawned {a_pid},{b_pid}, `echo $$` printed {echoed}, monitor {monitor}")

    lost = c.rpc(f, "kill", [
        {"method": "session.create", "params": {}, "as": "a"},
        {"method": "session.create", "params": {}, "as": "b"},
        {"method": "exec", "params": {"session_id": "$b_SID", "command": "export V=b"}, "as": "b"},
        {"method": "exec", "params": {"session_id": "$a_SID", "command": "sleep 30; echo done"}, "as": "slow", "detach": True},
        {"action": "kill", "pid": "$slow_PID"},
        {"action": "wait", "for": "slow"},
        {"method": "exec", "params": {"session_id": "$a_SID", "command": "echo again"}},
        {"method": "exec", "params": {"session_id": "$b_SID", "command": "echo $V"}},
        {"action": "tree"},
    ])
    killed = lost.events(4)[0]
    slow = lost.events(3)
    after_loss = lost.events(6)
    other = lost.events(7)
    c.check(f, "worker-lost", killed["gone"] and any(error_code(e) == "E_SESSION_LOST" for e in slow) and any(error_code(e) == "E_SESSION_NOT_FOUND" for e in after_loss), f"slow {blob(slow)} after {blob(after_loss)}")
    c.check(f, "worker-kill-tree", bool(killed["children_before"]) and not killed["children_alive_after"], f"{killed}")
    survivors = {p["pid"] for p in lost.events(8)[0]["processes"] if p["role"] == "body"}
    c.check(f, "worker-isolation", text_of(other).strip() == "b" and int(lost.events(4)[0]["pid"]) not in survivors and bool(survivors), f"b printed {text_of(other)!r}, workers left {sorted(survivors)}, killed {killed}")

    fork = c.rpc(f, "fork", [
        {"method": "session.create", "params": {}, "as": "a"},
        {"method": "exec", "params": {"session_id": "$a_SID", "command": "export V=1; f() { echo from-f; }; cd /tmp"}, "as": "a"},
        {"method": "session.fork", "params": {"session_id": "$a_SID"}, "as": "c"},
        {"method": "exec", "params": {"session_id": "$c_SID", "command": "echo $V $PWD; f; V=2; echo $V"}, "as": "c"},
        {"method": "exec", "params": {"session_id": "$a_SID", "command": "echo $V"}},
        {"action": "tree"},
    ])
    in_fork = text_of(fork.events(3))
    in_parent = text_of(fork.events(4)).strip()
    workers_now = {p["pid"] for p in fork.events(5)[0]["processes"] if p["role"] == "body"}
    a_worker = int(fork.find("process_spawned", 1)[0]["pid"])
    c_worker = int(fork.find("process_spawned", 3)[0]["pid"])
    c.check(f, "worker-fork", in_fork == "1 /tmp\nfrom-f\n2\n" and in_parent == "1" and a_worker != c_worker and {a_worker, c_worker} <= workers_now, f"fork printed {in_fork!r}, parent printed {in_parent!r}, workers {a_worker} {c_worker}")

    closed = c.rpc(f, "close", [
        {"method": "session.create", "params": {}, "as": "a"},
        {"method": "exec", "params": {"session_id": "$a_SID", "command": "echo up"}, "as": "a"},
        {"method": "session.close", "params": {"session_id": "$a_SID"}},
        {"method": "exec", "params": {"session_id": "$a_SID", "command": "echo again"}},
        {"action": "tree"},
    ])
    a_sid = closed.reply(0)["result"]["session_id"]
    a_body = int(closed.find("process_spawned", 1)[0]["pid"])
    c.check(f, "worker-close", (closed.reply(2).get("result") or {}).get("closed") == [a_sid] and error_code(closed.reply(3)) == "E_SESSION_NOT_FOUND" and a_body not in {p["pid"] for p in closed.events(4)[0]["processes"]}, f"{blob(closed.events(2))} {blob(closed.events(3))}")

    socket = c.rpc(f, "tree-socket", [{"method": "exec", "params": {"session_id": "$SID", "command": "echo up"}}, {"action": "tree"}], transport="socket")
    socket_workers = [p for p in socket.events(2)[0]["processes"] if p["role"] == "worker"]
    runs = [rpc, lost, fork, closed, socket]
    c.check(f, "worker-reap", bool(socket_workers) and not any(r.leaked for r in runs), f"leaked {[p for r in runs for p in r.leaked]}")


def tables_fusion(c):
    f = "tables-fusion"
    c.sh(f, "seed", "printf 'x\\n' > a10; head -c 300 /dev/zero | tr '\\0' b > b300; head -c 200 /dev/zero | tr '\\0' c > c200")
    out = c.koa_c(f, "verbs", "ls | where size > 100 | sort-by --desc size | select name size | to json")
    c.check(f, "table-verbs", out.code == 0 and out.json() == [{"name": "b300", "size": 300}, {"name": "c200", "size": 200}], f"{out.stdout!r} {out.stderr!r}")

    out = c.koa_c(f, "text", "ls | to json > files.json; cat files.json | count | to json")
    saved = json.loads(c.sh(f, "view-text", "cat files.json").stdout)
    text_form = c.koa_c(f, "text-column", "ls | where name == b300 | select name size > cells.txt; ls | where name == b300 > names.txt")
    cells = c.sh(f, "view-cells", "cat cells.txt").stdout
    names = c.sh(f, "view-names", "cat names.txt").stdout
    c.check(f, "table-text", {r["name"] for r in saved} >= {"a10", "b300", "c200"} and cells == "b300\t300\n" and names == "b300\n", f"files.json {len(saved)} rows, cells {cells!r}, names {names!r}, {text_form.stderr!r}")

    out = c.koa_c(f, "formats", "ls | where name == b300 | select name size | to md; ls | where name == b300 | select name size | to csv; ls | where name == b300 | select name size | to compact")
    c.check(f, "table-format", "| name | size |" in out.stdout and "| b300 | 300 |" in out.stdout and "name,size\nb300,300\n" in out.stdout and "@schema:name|size\nb300¦300\n" in out.stdout, out.stdout)

    c.sh(f, "seed-big", "yes 'some padded line of text for the fusion check' | head -n 1000000 > huge.txt", timeout=60)
    windows = {
        "first": ("cat huge.txt | first 2 | to json", [1, 2]),
        "last": ("cat huge.txt | last 2 | to json", [999999, 1000000]),
        "skip": ("cat huge.txt | skip 999998 | to json", [999999, 1000000]),
    }
    got = {}
    for name, (script, want) in windows.items():
        out = c.koa_c(f, f"fused-{name}", script)
        got[name] = [r["line"] for r in out.json()] if out.code == 0 else out.stderr
    unfused = c.koa_c(f, "control-last", "cat huge.txt | where line > 0 | last 2 | to json")
    c.check(f, "fusion-window", all(got[n] == windows[n][1] for n in windows) and [r["line"] for r in unfused.json()] == [999999, 1000000], f"{got}")

    heads = {}
    for name, stage, want in (("n", "head -n 2", [1, 2]), ("short", "head -2", [1, 2]), ("tail", "tail -n 2", [999999, 1000000])):
        out = c.koa_c(f, f"fused-head-{name}", f"cat huge.txt | {stage} | to json")
        heads[stage] = (out.code == 0 and [r["line"] for r in out.json()] == want, round(out.elapsed * 1000))
    slow = c.koa_c(f, "control-head", "cat huge.txt | where line > 0 | head -n 2 | to json", timeout=120)
    c.check(f, "fusion-head", all(ok and slow.elapsed * 1000 >= 10 * ms for ok, ms in heads.values()), f"{heads}, control {slow.elapsed * 1000:.0f} ms")

    fused = c.koa_c(f, "fused-first-timed", "cat huge.txt | first 2 | to json")
    control = c.koa_c(f, "control-first", "cat huge.txt | where line > 0 | first 2 | to json", timeout=120)
    c.check(f, "fusion-speed", fused.json() == control.json() and control.elapsed >= 10 * fused.elapsed, f"fused {fused.elapsed * 1000:.0f} ms, control {control.elapsed * 1000:.0f} ms")


def prompt(c):
    f = "prompt"
    hist = [["echo hello_fish > m1\r", 0.5], ["rm m1\r", 0.4], ["echo hello_", 0.3]]
    ready = c.pty(f, "ready", [])
    c.check(f, "prompt-ready", koactl.PROMPT in ready.decoded, ready.text[-200:])

    run = c.pty(f, "suggest", hist + [[RIGHT, 0.3], ["\r", 0.5]])
    m1 = c.sh(f, "view-suggest", "cat m1").stdout
    c.check(f, "prompt-suggest", f"{GHOST}fish > m1" in run.decoded and m1 == "hello_fish\n", f"ghost drawn: {GHOST + 'fish > m1' in run.decoded}, m1 {m1!r}")

    c.pty(f, "no-accept", [["echo hello_fish > m2\r", 0.5], ["rm m2\r", 0.4], ["echo hello_", 0.3], ["\r", 0.5]])
    c.check(f, "prompt-no-accept", c.sh(f, "view-no-accept", "test -e m2").code != 0, "m2 exists: Enter ran ghost text")

    run = c.pty(f, "color", [["kzqalias", 0.3]])
    c.check(f, "prompt-color", f"{RED}kzqalias" in run.decoded and f"{GREEN}kzqalias" not in run.decoded, run.decoded[-200:])

    run = c.pty(f, "alias", [["alias kzqalias='echo ran > m3'\r", 0.5], ["kzqalias\r", 0.5]])
    c.check(f, "prompt-alias", f"{GREEN}kzqalias" in run.decoded and c.sh(f, "view-alias", "cat m3").stdout == "ran\n", run.decoded[-200:])

    c.pty(f, "tab", [["echo x > seed_col\r", 0.5], ["ls | select na\t", 0.4], [" > m4\r", 0.6]])
    c.check(f, "prompt-tab", "seed_col" in c.sh(f, "view-tab", "cat m4").stdout, "m4 lacks seed_col: Tab did not complete `na` to `name`")

    run = c.pty(f, "continue", [["echo joined |\r", 0.5], ["cat > m5\r", 0.6]])
    c.check(f, "prompt-continue", c.sh(f, "view-continue", "cat m5").stdout == "joined\n" and "\x1b[K> " in run.decoded, run.decoded[-300:])

    c.pty(f, "cancel", [["echo dropped > m6 |\r", 0.5], ["\x03", 0.4], ["echo after > m7\r", 0.5]])
    c.check(f, "prompt-cancel", c.sh(f, "view-cancel", "test ! -e m6 && cat m7").stdout == "after\n", "Ctrl-C did not drop the unfinished command")

    lines = [json.loads(line) for line in c.sh(f, "history", "cat .koa_history").stdout.splitlines()]
    commands = [entry["command"] for entry in lines]
    c.check(f, "prompt-history", "echo hello_fish > m1" in commands and "rm m1" in commands and "echo joined |\ncat > m5" in commands and not any("dropped" in cmd for cmd in commands) and all("exit_code" in e and "cwd" in e for e in lines), f"{commands}")


def status_and_pipes(c):
    f = "status-and-pipes"
    for sub, label, script in (
        ("pipe-sigpipe", "sigpipe", "while true; do echo x; done | head -1; echo ${PIPESTATUS[@]}"),
        ("pipe-nocasematch", "nocasematch", "shopt -s nocasematch; [[ ABC == abc ]] && echo match; case HELLO in hello) echo case;; esac; [[ A == [[:lower:]] ]] || echo class; shopt -u nocasematch; [[ ABC == abc ]] || echo off"),
        ("pipe-failed-stage", "failed-stage", "echo $((1/0)) 2>/dev/null | cat; echo ${PIPESTATUS[@]}; { echo $((1/0)) | cat; } 2>&1 | wc -l"),
    ):
        shell, koa = bash_and_koa(c, f, label, script)
        c.check(f, sub, koa.stdout == shell.stdout and koa.stdout != "", f"bash {shell.stdout!r} koa {koa.stdout!r}")

    shell, koa = bash_and_koa(c, f, "write-error", "echo hi > /dev/full; echo status=$?")
    c.check(f, "pipe-write-error", koa.stdout == shell.stdout == "status=1\n" and "write error" in koa.stderr, f"bash {shell.stdout!r} koa {koa.stdout!r} {koa.stderr!r}")

    c.sh(f, "seed", "printf 'a\\nb\\n' > f.txt")
    out = c.koa_c(f, "grep-error", "grep 'a\\(' f.txt")
    c.check(f, "pipe-grep-error", out.code == 2 and "`a\\(`" in out.stderr and "E_GREP" in out.stderr, f"exit {out.code} {out.stderr!r}")

    out = c.koa_c(f, "grep-conflict", "grep -E -F a f.txt")
    c.check(f, "pipe-grep-conflict", out.code == 2 and out.stdout == "" and "conflicting matchers" in out.stderr, f"exit {out.code} {out.stdout!r} {out.stderr!r}")

    c.sh(f, "seed-big", "yes 'some padded line of text' | head -c 100000000 > big.txt")
    peak = "while read -r k v _; do [ $k = VmHWM: ] && echo $v; done < /proc/$$/status"
    out_big = c.koa_c(f, "cat-memory", f"cat big.txt | wc -c; {peak}")
    endless = c.koa_c(f, "cat-endless", "yes | cat | head -n 2; echo ${PIPESTATUS[@]}", timeout=15)
    size, _, kilobytes = out_big.stdout.strip().partition("\n")
    c.check(f, "pipe-cat-stream", size == "100000000" and int(kilobytes or 10**9) < 50000 and endless.stdout == "y\ny\n141 0 0\n", f"{out_big.stdout!r} KB peak, endless {endless.stdout!r}")

    c.koa_c(f, "cat-same-file", "cat big.txt | head -n 3 > big.txt")
    c.check(f, "pipe-cat-same-file", c.sh(f, "view-same-file", "wc -l < big.txt").stdout.strip() == "3", "cat lost the file a later stage overwrites")


def redaction(c):
    f = "redaction"
    secret_a, secret_b = "first-line-secret-1", "second-line-secret-2"
    if not shutil.which("curl"):
        for sub in FEATURES[f]:
            c.check(f, sub, False, "unmet precondition: `curl` is not on PATH, and running it by name is what taints a session")
        return
    setup = f"export DEMO_API_TOKEN=$'{secret_a}\\n{secret_b}'; printf '%s\\n' \"$DEMO_API_TOKEN\" > sec.txt; echo clean:$DEMO_API_TOKEN"
    tainted = "curl --version >/dev/null 2>&1; echo \"$DEMO_API_TOKEN\"; cat sec.txt; cat sec.txt | to compact; echo \"$DEMO_API_TOKEN\" | grep 'first-line-secret-1\\('"
    rpc = c.rpc(f, "session", [
        {"method": "exec", "params": {"session_id": "$SID", "command": setup}},
        {"method": "exec", "params": {"session_id": "$SID", "command": tainted}},
        {"method": "session.snapshot", "params": {"session_id": "$SID"}},
    ])
    before, after = rpc.events(1), rpc.events(2)
    c.check(f, "redact-clean", secret_a in text_of(before), f"untainted output {text_of(before)!r}")
    output = [e for e in after if e.get("event") in ("stream_chunk", "completed")]
    leaked = [s for s in (secret_a, secret_b) if s in blob(output)]
    c.check(f, "redact-tainted", not leaked and "[REDACTED]" in blob(output), f"leaked {leaked}")
    records = [r for e in rpc.find("stream_chunk", 2) for r in e.get("records", [])]
    c.check(f, "redact-lines", len(records) == 2 and all(r["text"] == "[REDACTED]" for r in records), f"records {records}")
    errors = [e.get("stderr", "") for e in after if e.get("event") == "stream_chunk" and e.get("stderr")]
    c.check(f, "redact-grep-error", any("invalid regular expression" in text and "[REDACTED]" in text for text in errors) and not any("first-line-secret" in text for text in errors), f"stderr {errors}")
    snapshot = blob(rpc.events(3))
    c.check(f, "redact-snapshot", "DEMO_API_TOKEN" in snapshot and "[REDACTED]" in snapshot and secret_a not in snapshot and secret_b not in snapshot, "the snapshot holds the secret, or not the variable")
    out = c.koa_c(f, "one-shot", f"export DEMO_API_TOKEN={secret_a}; curl --version >/dev/null 2>&1; echo $DEMO_API_TOKEN")
    c.check(f, "redact-rpc-only", out.stdout == f"{secret_a}\n", f"stdout {out.stdout!r}")


FEATURE_FUNCS = {
    "hashline": hashline,
    "undo-redo": undo_redo,
    "rpc-policy": rpc_policy,
    "workers": workers,
    "tables-fusion": tables_fusion,
    "prompt": prompt,
    "status-and-pipes": status_and_pipes,
    "redaction": redaction,
}
