#!/usr/bin/env python3
import argparse
import collections
import ctypes
import json
import os
import pathlib
import pty
import queue
import re
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import uuid

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parents[2]
sys.path.insert(0, str(REPO / "scripts"))
sys.path.insert(0, str(HERE))
from harness_proc import hermetic_env, pump, reap, reap_strays, set_winsize, subreaper  # noqa: E402

EVIDENCE = pathlib.Path(os.environ.get("KOA_VERIFY_EVIDENCE", "~/.local/state/koa-verify")).expanduser()
ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")
PROMPT = " koa> "
SYS_LANDLOCK_CREATE_RULESET = 444
LANDLOCK_CREATE_RULESET_VERSION = 1
MARKER = re.compile(r"%([A-Za-z][A-Za-z0-9_]*)%")


def default_koa():
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target"))
    return str((target / "debug" / "koa").resolve())


def base_env(home, extra=()):
    env = hermetic_env(home=str(home))
    for pair in extra:
        key, _, value = pair.partition("=")
        env[key] = value
    return env


def landlock_abi():
    libc = ctypes.CDLL(None, use_errno=True)
    abi = libc.syscall(SYS_LANDLOCK_CREATE_RULESET, None, 0, LANDLOCK_CREATE_RULESET_VERSION)
    return abi if abi > 0 else None


def newest_source():
    newest = 0.0
    for pattern in ("crates/**/*.rs", "crates/**/Cargo.toml", "Cargo.toml", "Cargo.lock"):
        for path in REPO.glob(pattern):
            if "target" not in path.parts:
                newest = max(newest, path.stat().st_mtime)
    return newest


def proc_table():
    table = {}
    for entry in pathlib.Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            stat = (entry / "stat").read_text()
            cmd = (entry / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace").strip()
        except OSError:
            continue
        rest = stat.rsplit(")", 1)[1].split()
        table[int(entry.name)] = {"pid": int(entry.name), "state": rest[0], "ppid": int(rest[1]), "cmd": cmd}
    return table


def descendants(root):
    table = proc_table()
    found, frontier = [], [root]
    while frontier:
        parent = frontier.pop()
        for info in table.values():
            if info["ppid"] == parent and info["state"] != "Z":
                found.append(info)
                frontier.append(info["pid"])
    return found


def role(info, root):
    if info["pid"] == root:
        return "monitor"
    words = info["cmd"].split()
    return "worker" if "--worker" in words else "body" if "--worker-body" in words else "child"


def alive(pid):
    try:
        os.waitpid(pid, os.WNOHANG)
    except ChildProcessError:
        pass
    info = proc_table().get(pid)
    return info is not None and info["state"] != "Z"


class Out:
    def __init__(self, code, stdout, stderr, elapsed):
        self.code, self.stdout, self.stderr, self.elapsed = code, stdout, stderr, elapsed

    @property
    def text(self):
        return self.stdout + self.stderr

    def json(self):
        return json.loads(self.stdout)


class Pty:
    def __init__(self, raw):
        self.raw = raw
        self.decoded = raw.decode(errors="replace")
        self.text = ANSI.sub("", self.decoded.replace("\r\n", "\n"))


class Channel:
    def __init__(self, reader, writer, closer, pid):
        self.lines = queue.Queue()
        self.write, self.close, self.pid = writer, closer, pid
        threading.Thread(target=self.read, args=(reader,), daemon=True).start()

    def read(self, reader):
        for line in reader:
            self.lines.put(line.rstrip("\n"))


def stop(proc):
    proc.terminate()
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()


def open_channel(koa, scratch, transport, env):
    if transport == "stdio":
        proc = subprocess.Popen([koa, "--rpc"], cwd=scratch, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)

        def write(line):
            proc.stdin.write(line + "\n")
            proc.stdin.flush()

        def close():
            proc.stdin.close()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                stop(proc)

        return Channel(proc.stdout, write, close, proc.pid)
    path = os.path.join(scratch, "koa.sock")
    proc = subprocess.Popen([koa, "--socket", path], cwd=scratch, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(100):
        if os.path.exists(path):
            break
        time.sleep(0.05)
    sock = socket.socket(socket.AF_UNIX)
    sock.connect(path)

    def write(line):
        sock.sendall((line + "\n").encode())

    def close():
        sock.close()
        stop(proc)

    return Channel(sock.makefile("r"), write, close, proc.pid)


def is_final(event, rid):
    return event.get("id") == rid and (event.get("event") == "completed" or "error" in event or "result" in event)


def substitute(value, subs):
    if isinstance(value, str):
        for key in sorted(subs, key=len, reverse=True):
            value = value.replace(key, subs[key])
        return value
    if isinstance(value, list):
        return [substitute(v, subs) for v in value]
    if isinstance(value, dict):
        return {k: substitute(v, subs) for k, v in value.items()}
    return value


class Rpc:
    def __init__(self, transcript, leaked):
        self.transcript, self.leaked = transcript, leaked

    def events(self, index):
        return self.transcript[index][1]

    def lines(self):
        out = []
        for sent, events in self.transcript:
            out.append(json.dumps({"request": sent} if "method" in sent else sent))
            out.extend(json.dumps(event) for event in events)
        return out

    def find(self, name, index=None):
        scope = [self.transcript[index][1]] if index is not None else [e for _, e in self.transcript]
        return [event for events in scope for event in events if event.get("event") == name]

    def reply(self, index):
        for event in self.transcript[index][1]:
            if "result" in event or "error" in event:
                return event
        return None

    def final(self, index):
        for event in reversed(self.transcript[index][1]):
            if event.get("event") == "completed" or "error" in event or "result" in event:
                return event
        return None


def run_rpc(koa, scratch, requests, transport="stdio", timeout=15, extra_env=()):
    subreaper()
    scratch = str(scratch)
    channel = open_channel(koa, scratch, transport, base_env(scratch, extra_env))
    by_id = collections.defaultdict(list)
    subs = {"$SCRATCH": scratch}
    names = {}
    outstanding = {}
    rows = []
    remaining = []
    survivors = []

    def pull(deadline):
        try:
            line = channel.lines.get(timeout=max(0.01, deadline - time.time()))
        except queue.Empty:
            return None
        event = json.loads(line)
        by_id[event.get("id")].append(event)
        return event

    def settled(rid, until_spawn):
        return any(is_final(e, rid) or (until_spawn and e.get("event") == "process_spawned") for e in by_id[rid])

    def wait(rid, until_spawn=False):
        end = time.time() + timeout
        while not settled(rid, until_spawn) and time.time() < end:
            pull(end)

    def learn(rid, name):
        for event in by_id[rid]:
            sid = event.get("result", {}).get("session_id") if isinstance(event.get("result"), dict) else None
            if sid:
                subs["$SID"] = sid
                if name:
                    subs[f"${name}_SID"] = sid
            if event.get("event") == "process_spawned":
                subs["$WORKER"] = str(event["pid"])
                if name:
                    subs[f"${name}_PID"] = str(event["pid"])

    def snapshot():
        return [{**info, "role": role(info, channel.pid)} for info in descendants(channel.pid)]

    try:
        first = [{"method": "session.create", "params": {}}] if not any(r.get("method") == "session.create" for r in requests) else []
        rid = 0
        for item in first + requests:
            if "action" in item:
                act = substitute(item, subs)
                helper = []
                if act["action"] == "tree":
                    tree = snapshot()
                    helper.append({"event": "helper_tree", "monitor": channel.pid, "processes": tree})
                elif act["action"] == "kill":
                    pid = int(act["pid"])
                    kids = [info["pid"] for info in descendants(pid)]
                    os.kill(pid, signal.SIGKILL)
                    end = time.time() + 5
                    while alive(pid) and time.time() < end:
                        time.sleep(0.02)
                    time.sleep(0.3)
                    helper.append({"event": "helper_kill", "pid": pid, "signal": 9, "gone": not alive(pid), "children_before": kids, "children_alive_after": [k for k in kids if alive(k)]})
                elif act["action"] == "wait":
                    wait(outstanding[act["for"]])
                    helper.append({"event": "helper_wait", "for": act["for"]})
                rows.append((act, helper))
                continue
            rid += 1
            name = item.get("as")
            sent = {"id": rid, **substitute({k: v for k, v in item.items() if k not in ("as", "detach")}, subs)}
            channel.write(json.dumps(sent))
            if item.get("detach"):
                outstanding[name or str(rid)] = rid
                wait(rid, until_spawn=True)
            else:
                wait(rid)
            learn(rid, name)
            rows.append((sent, by_id[rid]))
        end = time.time() + 3
        for pending in outstanding.values():
            while not settled(pending, False) and time.time() < end:
                pull(end)
        remaining = snapshot()
    finally:
        channel.close()
        deadline = time.time() + 3
        survivors = list(remaining)
        while survivors and time.time() < deadline:
            survivors = [info for info in survivors if alive(info["pid"])]
            time.sleep(0.05)
        for info in survivors:
            try:
                os.kill(info["pid"], signal.SIGKILL)
                os.waitpid(info["pid"], 0)
            except (ProcessLookupError, ChildProcessError):
                pass
        reap_strays((scratch,))
    return Rpc(rows, survivors)


def run_pty(koa, scratch, steps, cols=100, settle=1.0, extra_env=()):
    subreaper()
    scratch = str(scratch)
    pid, fd = pty.fork()
    if pid == 0:
        set_winsize(0, cols)
        os.chdir(scratch)
        env = base_env(scratch, extra_env)
        env["TERM"] = "xterm-256color"
        os.execve(koa, [koa, "--norc"], env)
    try:
        out = pump(fd, quiet=settle, limit=settle)
        for text, wait in steps:
            os.write(fd, text.encode())
            out = pump(fd, out, quiet=wait, limit=wait)
        os.write(fd, b"exit\r")
        out = pump(fd, out, quiet=0.3, limit=1.0)
    finally:
        reap(pid)
        os.close(fd)
        reap_strays((scratch,))
    return Pty(out)


class Run:
    def __init__(self, state, home=None):
        self.state = state
        self.id = state["run"]
        self.koa = state["koa"]
        self.home = pathlib.Path(home or state["scratch"])
        self.dir = EVIDENCE / self.id
        self.vars = state.setdefault("vars", {})

    @classmethod
    def load(cls, run):
        path = EVIDENCE / run / "state.json"
        if not path.exists():
            sys.exit(f"koactl: no run {run!r} under {EVIDENCE}; start one with `koactl.py new`")
        return cls(json.loads(path.read_text()))

    @classmethod
    def create(cls, koa):
        run = time.strftime("%Y%m%d-%H%M%S-") + uuid.uuid4().hex[:6]
        scratch = pathlib.Path(tempfile.mkdtemp(prefix="koa-verify-"))
        (EVIDENCE / run).mkdir(parents=True)
        state = {"run": run, "koa": str(pathlib.Path(koa).resolve()), "scratch": str(scratch), "vars": {}}
        (EVIDENCE / run / "state.json").write_text(json.dumps(state, indent=1))
        return cls(state)

    def within(self, name):
        home = self.home / name
        home.mkdir(mode=0o700, exist_ok=True)
        return Run(self.state, home)

    def save(self):
        (self.dir / "state.json").write_text(json.dumps(self.state, indent=1))

    def sub(self, value):
        return substitute(value, {f"%{k}%": v for k, v in self.vars.items()})

    def grab(self, out, spec):
        for item in spec:
            name, _, pattern = item.partition("=")
            found = re.search(pattern, out.stdout)
            if not found:
                raise SystemExit(f"koactl: --grab {name}: {pattern!r} not found in stdout {out.stdout!r}")
            self.vars[name] = found.group(1) if found.groups() else found.group(0)
        if spec:
            self.save()

    def record(self, feature, label, kind, **data):
        entry = {"t": time.strftime("%Y-%m-%dT%H:%M:%S"), "feature": feature, "label": label, "kind": kind, **data}
        with open(self.dir / "steps.jsonl", "a") as fh:
            fh.write(json.dumps(entry) + "\n")

    def artifact(self, feature, label, suffix, content):
        directory = self.dir / feature
        directory.mkdir(parents=True, exist_ok=True)
        path = directory / f"{label}.{suffix}"
        with open(path, "wb" if isinstance(content, bytes) else "w") as fh:
            fh.write(content)
        return str(path)

    def sh(self, feature, label, script, env=(), timeout=30, expect=()):
        script = self.sub(script)
        start = time.monotonic()
        try:
            proc = subprocess.run(["bash", "-c", script], cwd=self.home, capture_output=True, text=True, env=base_env(self.home, env), timeout=timeout)
            out = Out(proc.returncode, proc.stdout, proc.stderr, time.monotonic() - start)
        except subprocess.TimeoutExpired:
            out = Out(124, "", f"timed out after {timeout}s", time.monotonic() - start)
        self.record(feature, label, "sh", command=script, exit=out.code, elapsed_ms=round(out.elapsed * 1000), stdout=out.stdout, stderr=out.stderr)
        return out

    def koa_c(self, feature, label, script, env=(), timeout=30):
        script = self.sub(script)
        start = time.monotonic()
        try:
            proc = subprocess.run([self.koa, "-c", script], cwd=self.home, capture_output=True, text=True, env=base_env(self.home, env), timeout=timeout)
            out = Out(proc.returncode, proc.stdout, proc.stderr, time.monotonic() - start)
        except subprocess.TimeoutExpired:
            out = Out(124, "", f"timed out after {timeout}s", time.monotonic() - start)
        finally:
            reap_strays((str(self.home),))
        self.record(feature, label, "koa-c", command=script, env=list(env), exit=out.code, elapsed_ms=round(out.elapsed * 1000), stdout=out.stdout, stderr=out.stderr)
        return out

    def rpc(self, feature, label, requests, transport="stdio", timeout=15, env=()):
        requests = self.sub(requests)
        result = run_rpc(self.koa, self.home, requests, transport, timeout, env)
        path = self.artifact(feature, label, "rpc.jsonl", "\n".join(result.lines()) + "\n")
        self.record(feature, label, "rpc", transport=transport, requests=requests, events=len(result.lines()), transcript=path, leaked=result.leaked)
        return result

    def pty(self, feature, label, steps, cols=100, settle=1.0, env=()):
        steps = self.sub(steps)
        result = run_pty(self.koa, self.home, [(t, float(w)) for t, w in steps], cols, settle, env)
        raw = self.artifact(feature, label, "pty.raw", result.raw)
        text = self.artifact(feature, label, "pty.txt", result.text)
        self.record(feature, label, "pty", steps=steps, cols=cols, raw=raw, text=text)
        return result

    def check(self, feature, sub, ok, detail=""):
        self.record(feature, sub, "check", sub=sub, ok=bool(ok), detail=detail)
        return bool(ok)


def check_expect(expect, haystack):
    results = [{"text": text, "found": text in haystack} for text in expect]
    for result in results:
        print(f"expect {result['text']!r}: {'found' if result['found'] else 'MISSING'}")
    return results


def exit_for(code, results, want=None):
    if any(not r["found"] for r in results):
        return 1
    if want is not None:
        return 0 if code == want else code or 1
    return code


def cmd_new(args):
    run = Run.create(args.koa)
    print(run.id if args.id else json.dumps({**run.state, "evidence": str(run.dir)}, indent=1))


def cmd_doctor(args):
    koa = pathlib.Path(args.koa)
    problems = []

    def line(ok, text):
        print(f"{'ok  ' if ok else 'FAIL'} {text}")
        if not ok:
            problems.append(text)

    line(koa.is_file() and os.access(koa, os.X_OK), f"binary {koa}")
    if problems:
        print("build it: `cargo build --locked --bin koa` in the repo root")
        sys.exit(1)

    scratch = pathlib.Path(tempfile.mkdtemp(prefix="koa-doctor-"))
    try:
        version = subprocess.run([str(koa), "-V"], capture_output=True, text=True, env=base_env(scratch), timeout=10)
        line(version.returncode == 0 and version.stdout.startswith("koa "), f"version {version.stdout.strip()!r}")
        head = subprocess.run(["git", "-C", str(REPO), "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout.strip()
        dirty = bool(subprocess.run(["git", "-C", str(REPO), "status", "--porcelain", "--", "crates", "Cargo.toml", "Cargo.lock"], capture_output=True, text=True).stdout.strip())
        print(f"info repo HEAD {head}{' (uncommitted source changes)' if dirty else ''}")
        stale = koa.stat().st_mtime < newest_source()
        line(not stale, "binary is newer than every source file" if not stale else "binary is OLDER than the source: rebuild with `cargo build --locked --bin koa`")

        leaked = sorted(k for k in os.environ if k.startswith("KOA_"))
        print(f"info KOA_* in your environment: {leaked or 'none'}" + (" (koactl scrubs them; by hand use `env -u KOA_SOCK`)" if leaked else ""))
        print(f"info kernel {os.uname().release}, Landlock ABI {landlock_abi()} (writable_paths and dry_run need 3, allow_network false needs 4)")

        proc = subprocess.run([str(koa), "-c", "echo ready"], cwd=scratch, capture_output=True, text=True, env=base_env(scratch), timeout=15)
        line(proc.returncode == 0 and proc.stdout == "ready\n", f"koa -c answers (exit {proc.returncode})")

        for transport in ("stdio", "socket"):
            rpc = run_rpc(str(koa), scratch, [{"method": "exec", "params": {"session_id": "$SID", "command": "echo up"}}, {"action": "tree"}], transport)
            created = rpc.reply(0)["result"]
            line("session_id" in created, f"koa --{'rpc' if transport == 'stdio' else 'socket'} creates a session (landlock_abi {created.get('landlock_abi')})")
            exec_events = rpc.events(1)
            line(any("up" in json.dumps(e) for e in exec_events if e.get("event") == "stream_chunk") and exec_events[-1].get("event") == "completed", f"{transport} exec streams and completes")
            procs = rpc.events(2)[0]["processes"]
            workers = {p["pid"] for p in procs if p["role"] == "worker" and p["ppid"] == rpc.events(2)[0]["monitor"]}
            bodies = {p["pid"] for p in procs if p["role"] == "body" and p["ppid"] in workers}
            spawned = rpc.find("process_spawned", 1)
            line(bool(spawned) and spawned[0]["pid"] in bodies, f"{transport}: exec ran in the `koa --worker-body` of a `koa --worker` child of the monitor (pid {spawned[0]['pid'] if spawned else None})")
            line(not rpc.leaked, f"{transport}: no worker or child outlives the monitor" + (f" (leaked {[p['pid'] for p in rpc.leaked]}, killed)" if rpc.leaked else ""))

        raw = run_pty(str(koa), scratch, [], 100, 1.0)
        line(PROMPT in raw.decoded, f"interactive prompt `{PROMPT.strip()}` appears in a PTY")
    finally:
        reap_strays((str(scratch),))
        shutil.rmtree(scratch, ignore_errors=True)
    sys.exit(1 if problems else 0)


def finish_text(run, args, kind, out, script):
    print(f"$ {kind} {script}\nexit {out.code} in {out.elapsed * 1000:.0f} ms")
    if out.stdout:
        print("--- stdout\n" + out.stdout, end="" if out.stdout.endswith("\n") else "\n")
    if out.stderr:
        print("--- stderr\n" + out.stderr, end="" if out.stderr.endswith("\n") else "\n")
    results = check_expect(args.expect, out.text)
    run.record(args.feature, args.label, "expect", expect=results, expect_exit=args.expect_exit, exit=out.code)
    run.grab(out, args.grab)
    sys.exit(exit_for(out.code, results, args.expect_exit))


def cmd_sh(args):
    run = Run.load(args.run)
    finish_text(run, args, "sh", run.sh(args.feature, args.label, args.script, args.env, args.timeout), args.script)


def cmd_koa(args):
    run = Run.load(args.run)
    finish_text(run, args, "koa-c", run.koa_c(args.feature, args.label, args.script, args.env, args.timeout), args.script)


def cmd_rpc(args):
    run = Run.load(args.run)
    text = pathlib.Path(args.requests[1:]).read_text() if args.requests.startswith("@") else args.requests
    result = run.rpc(args.feature, args.label, json.loads(text), args.transport, args.timeout, args.env)
    lines = result.lines()
    print("\n".join(lines))
    for info in result.leaked:
        print(f"LEAKED {info['role']} {info['pid']}: {info['cmd']} (killed)")
    results = check_expect(args.expect, "\n".join(lines))
    run.record(args.feature, args.label, "expect", expect=results)
    sys.exit(1 if result.leaked and any(p["role"] in ("worker", "body") for p in result.leaked) else exit_for(0, results))


def cmd_pty(args):
    run = Run.load(args.run)
    result = run.pty(args.feature, args.label, json.loads(args.steps), args.cols, args.settle, args.env)
    print(result.text)
    results = check_expect(args.expect, result.decoded)
    run.record(args.feature, args.label, "expect", expect=results)
    sys.exit(exit_for(0, results))


def cmd_report(args):
    run = Run.load(args.run)
    path = run.dir / "steps.jsonl"
    print(f"evidence {run.dir}")
    for line in path.read_text().splitlines() if path.exists() else []:
        step = json.loads(line)
        if step["kind"] == "check":
            print(f"{step['feature']}/{step['sub']}\tcheck\t{'PASS' if step['ok'] else 'FAIL'}\t{step['detail'][:100]}")
            continue
        if step["kind"] == "expect":
            missing = [r["text"] for r in step["expect"] if not r["found"]]
            print(f"{step['feature']}/{step['label']}\texpect\t{'MISSING ' + repr(missing) if missing else 'ok'}")
            continue
        what = step.get("command") or json.dumps(step.get("requests") or step.get("steps"))
        print(f"{step['feature']}/{step['label']}\t{step['kind']}\t{'exit ' + str(step['exit']) if 'exit' in step else 'ok'}\t{what[:100]}")


def sweep(scratch):
    for info in proc_table().values():
        try:
            cwd = os.readlink(f"/proc/{info['pid']}/cwd")
        except OSError:
            continue
        if cwd == str(scratch) or cwd.startswith(str(scratch) + os.sep):
            try:
                os.kill(info["pid"], signal.SIGKILL)
                print(f"killed {info['pid']} (cwd {cwd}): {info['cmd'][:80]}")
            except ProcessLookupError:
                pass
    shutil.rmtree(scratch, ignore_errors=True)


def cmd_cleanup(args):
    run = Run.load(args.run)
    scratch = pathlib.Path(run.state["scratch"])
    sweep(scratch)
    print(f"removed scratch {scratch}")
    print(f"evidence kept at {run.dir}")
    for path in sorted(run.dir.rglob("*")):
        if path.is_file():
            print(f"  {path.relative_to(run.dir)}")


def cmd_verify(args):
    import journeys

    problems = lint_problems()
    if problems:
        print("\n".join(f"LINT {p}" for p in problems))
        sys.exit(1)
    names = args.features or list(journeys.FEATURES)
    unknown = [n for n in names if n not in journeys.FEATURES]
    if unknown:
        sys.exit(f"koactl: unknown feature {unknown}; known: {list(journeys.FEATURES)}")
    run = Run.create(args.koa)
    failed = []
    try:
        for name in names:
            seen = {}
            ctx = run.within(name)
            original = ctx.check

            def tracked(feature, sub, ok, detail="", _o=original, _s=seen):
                _s[sub] = _o(feature, sub, ok, detail)
                print(f"{'PASS' if ok else 'FAIL'} {feature}/{sub}" + (f": {detail}" if detail and not ok else ""))
                return ok

            ctx.check = tracked
            try:
                journeys.FEATURE_FUNCS[name](ctx)
            except Exception as err:
                tracked(name, "journey-error", False, f"{type(err).__name__}: {err}")
            for sub in journeys.FEATURES[name]:
                if sub not in seen:
                    tracked(name, sub, False, "no check ran for this sub-feature")
            failed += [f"{name}/{s}" for s, ok in seen.items() if not ok]
    finally:
        sweep(pathlib.Path(run.state["scratch"]))
    print(f"evidence kept at {run.dir}")
    print(f"{'FAILED ' + ', '.join(failed) if failed else 'all checks passed'}")
    sys.exit(1 if failed else 0)


def md_sections(path):
    text = path.read_text()
    return re.findall(r"^## (.+)$", text, re.M), text


def lint_problems():
    import journeys

    problems = []
    features = HERE / "features"
    readme = (features / "README.md").read_text()
    listed = set(re.findall(r"\]\(\./([a-z0-9-]+)\.md\)", readme))
    files = {p.stem for p in features.glob("*.md") if p.stem != "README"}
    problems += [f"features/README.md lists {n}.md, which does not exist" for n in sorted(listed - files)]
    problems += [f"features/{n}.md is not listed in features/README.md" for n in sorted(files - listed)]
    problems += [f"features/{n}.md has no journey in journeys.py" for n in sorted(files - set(journeys.FEATURES))]
    problems += [f"journeys.py has {n} but features/{n}.md does not exist" for n in sorted(set(journeys.FEATURES) - files)]
    for name in sorted(files & set(journeys.FEATURES)):
        h2, text = md_sections(features / f"{name}.md")
        want = ["Sub-features", "How to get to it (user POV)", "Driving it with koactl", "Gotchas"]
        if h2 != want:
            problems.append(f"features/{name}.md H2 sections are {h2}, want {want}")
            continue
        section = text.split("## Sub-features", 1)[1].split("\n## ", 1)[0]
        ids = re.findall(r"^- `([a-z0-9-]+)`", section, re.M)
        if ids != journeys.FEATURES[name]:
            problems.append(f"features/{name}.md sub-features {ids} differ from journeys.FEATURES[{name!r}] {journeys.FEATURES[name]}")
    parser = build_parser()
    docs = [HERE / "SKILL.md", *sorted(features.glob("*.md"))]
    for doc in docs:
        for snippet in re.findall(r"\$KC ([^\n`]+)", doc.read_text()):
            if snippet.count(")") > snippet.count("("):
                snippet = snippet.rsplit(")", 1)[0]
            try:
                words = shlex.split(snippet.replace("$R", "RUN"))
            except ValueError:
                continue
            if not words or words[0] not in parser_choices(parser):
                problems.append(f"{doc.name}: `$KC {snippet.strip()[:60]}` is not a koactl.py subcommand")
                continue
            sub = parser_choices(parser)[words[0]]
            known = {opt for action in sub._actions for opt in action.option_strings}
            for word in words[1:]:
                if word.startswith("--") and word.split("=")[0] not in known:
                    problems.append(f"{doc.name}: `$KC {words[0]}` has no option {word}")
    return problems


def parser_choices(parser):
    for action in parser._actions:
        if isinstance(action, argparse._SubParsersAction):
            return action.choices
    return {}


def cmd_lint(args):
    problems = lint_problems()
    print("\n".join(problems) if problems else "map and docs agree with journeys.py and koactl.py")
    sys.exit(1 if problems else 0)


def common(sub):
    sub.add_argument("run")
    sub.add_argument("--feature", default="misc", help="evidence subdirectory, a feature ID from features/")
    sub.add_argument("--label", default=None, help="step name, names the artifact file")
    sub.add_argument("--expect", action="append", default=[], help="text that must appear in the output (repeatable)")
    sub.add_argument("--expect-exit", type=int, default=None, help="exit code the command must have; any other code fails")
    sub.add_argument("--env", action="append", default=[], metavar="K=V", help="extra environment for koa (repeatable)")
    sub.add_argument("--timeout", type=float, default=30)


def build_parser():
    parser = argparse.ArgumentParser(description="Drive koa for verification: run state, isolated drives, journeys, evidence")
    subs = parser.add_subparsers(dest="cmd", required=True)

    sub = subs.add_parser("doctor", help="read-only check that the koa binary is worth driving")
    sub.add_argument("--koa", default=default_koa())
    sub.set_defaults(fn=cmd_doctor)

    sub = subs.add_parser("new", help="create a run: scratch directory plus evidence directory")
    sub.add_argument("--koa", default=default_koa())
    sub.add_argument("--id", action="store_true", help="print only the run id")
    sub.set_defaults(fn=cmd_new)

    sub = subs.add_parser("verify", help="run the journeys of FEATURE... (default all) in a fresh run and assert every sub-feature")
    sub.add_argument("features", nargs="*")
    sub.add_argument("--koa", default=default_koa())
    sub.set_defaults(fn=cmd_verify)

    sub = subs.add_parser("lint", help="check features/ and the docs against journeys.py and the subcommands, no binary needed")
    sub.set_defaults(fn=cmd_lint)

    for name, fn, text in (("sh", cmd_sh, "run bash in the scratch directory: seed files, take a second view"), ("koa", cmd_koa, "run `koa -c SCRIPT` in the scratch directory with a scrubbed environment")):
        sub = subs.add_parser(name, help=text)
        common(sub)
        sub.add_argument("script")
        sub.add_argument("--grab", action="append", default=[], metavar="NAME=REGEX", help="save group 1 of REGEX from stdout as %%NAME%% for later steps (repeatable)")
        sub.set_defaults(fn=fn)

    sub = subs.add_parser("rpc", help="send requests to a fresh koa --rpc (or --socket) server")
    common(sub)
    sub.add_argument("requests", help='JSON array of {"method","params"[,"as","detach"]} or {"action":"tree"|"kill"|"wait"}, or @FILE')
    sub.add_argument("--transport", choices=["stdio", "socket"], default="stdio")
    sub.set_defaults(fn=cmd_rpc)

    sub = subs.add_parser("pty", help="drive the interactive prompt in a PTY")
    common(sub)
    sub.add_argument("--steps", required=True, help='JSON array of [text, wait_seconds], e.g. [["echo hi\\r", 0.5]]')
    sub.add_argument("--cols", type=int, default=100)
    sub.add_argument("--settle", type=float, default=1.0)
    sub.set_defaults(fn=cmd_pty)

    sub = subs.add_parser("report", help="list the recorded steps and checks of a run")
    sub.add_argument("run")
    sub.set_defaults(fn=cmd_report)

    sub = subs.add_parser("cleanup", help="kill processes left in the scratch directory and remove it, keeping evidence")
    sub.add_argument("run")
    sub.set_defaults(fn=cmd_cleanup)
    return parser


def main():
    args = build_parser().parse_args()
    if hasattr(args, "label") and args.label is None:
        args.label = f"step-{int(time.time() * 1000)}"
    args.fn(args)


if __name__ == "__main__":
    main()
