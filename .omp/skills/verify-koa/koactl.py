#!/usr/bin/env python3
import argparse
import ctypes
import json
import os
import pathlib
import pty
import queue
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import uuid

REPO = pathlib.Path(__file__).resolve().parents[3]
sys.path.insert(0, str(REPO / "scripts"))
from harness_proc import pump, reap, reap_strays, set_winsize, subreaper  # noqa: E402

EVIDENCE = pathlib.Path(os.environ.get("KOA_VERIFY_EVIDENCE", "~/.local/state/koa-verify")).expanduser()
ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")
PROMPT = " koa> "
SYS_LANDLOCK_CREATE_RULESET = 444
LANDLOCK_CREATE_RULESET_VERSION = 1


def default_koa():
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target"))
    return str((target / "debug" / "koa").resolve())


def base_env(scratch, extra=()):
    env = {"PATH": os.environ["PATH"], "HOME": str(scratch), "LC_ALL": "C.UTF-8"}
    for pair in extra:
        key, _, value = pair.partition("=")
        env[key] = value
    return env


def load(run):
    path = EVIDENCE / run / "state.json"
    if not path.exists():
        sys.exit(f"koactl: no run {run!r} under {EVIDENCE}; start one with `koactl.py new`")
    return json.loads(path.read_text())


def record(state, args, kind, **data):
    run_dir = EVIDENCE / state["run"]
    entry = {"t": time.strftime("%Y-%m-%dT%H:%M:%S"), "feature": args.feature, "label": args.label, "kind": kind, **data}
    with open(run_dir / "steps.jsonl", "a") as fh:
        fh.write(json.dumps(entry) + "\n")
    return entry


def artifact(state, args, suffix, content):
    feature = args.feature or "misc"
    directory = EVIDENCE / state["run"] / feature
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / f"{args.label}.{suffix}"
    mode = "wb" if isinstance(content, bytes) else "w"
    with open(path, mode) as fh:
        fh.write(content)
    return str(path)


def check_expect(args, haystack):
    results = [{"text": text, "found": text in haystack} for text in args.expect]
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
    run = time.strftime("%Y%m%d-%H%M%S-") + uuid.uuid4().hex[:6]
    scratch = pathlib.Path(tempfile.mkdtemp(prefix="koa-verify-"))
    (EVIDENCE / run).mkdir(parents=True)
    state = {"run": run, "koa": str(pathlib.Path(args.koa).resolve()), "scratch": str(scratch)}
    (EVIDENCE / run / "state.json").write_text(json.dumps(state, indent=1))
    print(run if args.id else json.dumps({**state, "evidence": str(EVIDENCE / run)}, indent=1))


def newest_source():
    newest = 0.0
    for pattern in ("crates/**/*.rs", "crates/**/Cargo.toml", "Cargo.toml", "Cargo.lock"):
        for path in REPO.glob(pattern):
            if "target" not in path.parts:
                newest = max(newest, path.stat().st_mtime)
    return newest


def landlock_abi():
    libc = ctypes.CDLL(None, use_errno=True)
    abi = libc.syscall(SYS_LANDLOCK_CREATE_RULESET, None, 0, LANDLOCK_CREATE_RULESET_VERSION)
    return abi if abi > 0 else None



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
        abi = landlock_abi()
        print(f"info kernel {os.uname().release}, Landlock ABI {abi} (writable_paths and dry_run need 3, allow_network false needs 4)")

        out = subprocess.run([str(koa), "-c", "echo ready"], cwd=scratch, capture_output=True, text=True, env=base_env(scratch), timeout=15)
        line(out.returncode == 0 and out.stdout == "ready\n", f"koa -c answers (exit {out.returncode})")

        (_, created_events), (_, exec_events) = rpc_session(str(koa), scratch, [{"method": "exec", "params": {"session_id": "$SID", "command": "echo up"}}], "stdio", 15, ())
        created = created_events[-1].get("result", {})
        line("session_id" in created, f"koa --rpc creates a session (landlock_abi {created.get('landlock_abi')})")
        line(any(e.get("event") == "stream_chunk" and "up" in json.dumps(e) for e in exec_events) and exec_events[-1].get("event") == "completed", "koa --rpc exec streams and completes")

        raw = pty_run(str(koa), scratch, [], 100, 1.0)
        line(PROMPT in raw.decode(errors="replace"), f"interactive prompt `{PROMPT.strip()}` appears in a PTY")
    finally:
        reap_strays((str(scratch),))
        shutil.rmtree(scratch, ignore_errors=True)
    sys.exit(1 if problems else 0)


def cmd_sh(args):
    state = load(args.run)
    start = time.monotonic()
    out = subprocess.run(["bash", "-c", args.script], cwd=state["scratch"], capture_output=True, text=True, env=base_env(state["scratch"], args.env), timeout=args.timeout)
    return finish_text(state, args, "sh", args.script, out, time.monotonic() - start)


def cmd_koa(args):
    state = load(args.run)
    scratch = state["scratch"]
    argv = [state["koa"], "-c", args.script]
    start = time.monotonic()
    try:
        out = subprocess.run(argv, cwd=scratch, capture_output=True, text=True, env=base_env(scratch, args.env), timeout=args.timeout)
    finally:
        reap_strays((scratch,))
    return finish_text(state, args, "koa-c", args.script, out, time.monotonic() - start, env=args.env)


def finish_text(state, args, kind, script, out, elapsed, env=()):
    print(f"$ {kind} {script}\nexit {out.returncode} in {elapsed * 1000:.0f} ms")
    if out.stdout:
        print("--- stdout\n" + out.stdout, end="" if out.stdout.endswith("\n") else "\n")
    if out.stderr:
        print("--- stderr\n" + out.stderr, end="" if out.stderr.endswith("\n") else "\n")
    results = check_expect(args, out.stdout + out.stderr)
    record(state, args, kind, command=script, env=list(env), exit=out.returncode, elapsed_ms=round(elapsed * 1000), expect_exit=args.expect_exit, stdout=out.stdout, stderr=out.stderr, expect=results)
    sys.exit(exit_for(out.returncode, results, args.expect_exit))


class Channel:
    def __init__(self, reader, writer, closer):
        self.lines = queue.Queue()
        self.write = writer
        self.close = closer
        threading.Thread(target=self.read, args=(reader,), daemon=True).start()

    def read(self, reader):
        for line in reader:
            self.lines.put(line.rstrip("\n"))


def is_final(event, rid):
    return event.get("id") == rid and (event.get("event") == "completed" or "error" in event or "result" in event)


def substitute(value, subs):
    if isinstance(value, str):
        for key, replacement in subs.items():
            value = value.replace(key, replacement)
        return value
    if isinstance(value, list):
        return [substitute(v, subs) for v in value]
    if isinstance(value, dict):
        return {k: substitute(v, subs) for k, v in value.items()}
    return value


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
                proc.kill()
                proc.wait()

        return Channel(proc.stdout, write, close)
    path = os.path.join(scratch, "koa.sock")
    proc = subprocess.Popen([koa, "--socket", path], cwd=scratch, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(100):
        if os.path.exists(path):
            break
        time.sleep(0.05)
    sock = socket.socket(socket.AF_UNIX)
    sock.connect(path)
    reader = sock.makefile("r")

    def write(line):
        sock.sendall((line + "\n").encode())

    def close():
        sock.close()
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()

    return Channel(reader, write, close)


def rpc_session(koa, scratch, requests, transport, timeout, extra_env):
    scratch = str(scratch)
    env = base_env(scratch, extra_env)
    channel = open_channel(koa, scratch, transport, env)
    subs = {"$SCRATCH": scratch}
    transcript = []
    try:
        batch = [{"method": "session.create", "params": {}}] if not any(r["method"] == "session.create" for r in requests) else []
        for rid, request in enumerate(batch + requests, 1):
            sent = {"id": rid, **substitute(request, subs)}
            channel.write(json.dumps(sent))
            events = []
            end = time.time() + timeout
            while time.time() < end:
                try:
                    line = channel.lines.get(timeout=max(0.01, end - time.time()))
                except queue.Empty:
                    break
                event = json.loads(line)
                events.append(event)
                if is_final(event, rid):
                    break
            transcript.append((sent, events))
            sid = events[-1].get("result", {}).get("session_id") if events else None
            if sid:
                subs["$SID"] = sid
        return transcript
    finally:
        channel.close()
        reap_strays((scratch,))


def cmd_rpc(args):
    state = load(args.run)
    text = pathlib.Path(args.requests[1:]).read_text() if args.requests.startswith("@") else args.requests
    requests = json.loads(text)
    transcript = rpc_session(state["koa"], state["scratch"], requests, args.transport, args.timeout, args.env)
    lines = []
    for sent, events in transcript:
        lines.append(json.dumps({"request": sent}))
        lines.extend(json.dumps(event) for event in events)
    print("\n".join(lines))
    flat = lines
    results = check_expect(args, "\n".join(lines))
    path = artifact(state, args, "rpc.jsonl", "\n".join(lines) + "\n")
    record(state, args, "rpc", transport=args.transport, requests=requests, events=len(lines), transcript=path, expect=results)
    sys.exit(exit_for(0, results))


def pty_run(koa, scratch, steps, cols, settle, extra_env=()):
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
    return out


def cmd_pty(args):
    state = load(args.run)
    steps = [(text, float(wait)) for text, wait in json.loads(args.steps)]
    raw = pty_run(state["koa"], state["scratch"], steps, args.cols, args.settle, args.env)
    decoded = raw.decode(errors="replace")
    clean = ANSI.sub("", decoded.replace("\r\n", "\n"))
    print(clean)
    results = check_expect(args, decoded)
    raw_path = artifact(state, args, "pty.raw", raw)
    clean_path = artifact(state, args, "pty.txt", clean)
    record(state, args, "pty", steps=steps, cols=args.cols, raw=raw_path, text=clean_path, expect=results)
    sys.exit(exit_for(0, results))


def cmd_report(args):
    state = load(args.run)
    path = EVIDENCE / state["run"] / "steps.jsonl"
    print(f"evidence {EVIDENCE / state['run']}")
    for line in path.read_text().splitlines() if path.exists() else []:
        step = json.loads(line)
        missing = [r["text"] for r in step.get("expect", []) if not r["found"]]
        status = "MISSING " + repr(missing) if missing else f"exit {step['exit']}" if "exit" in step else "ok"
        what = step.get("command") or json.dumps(step.get("requests") or step.get("steps"))
        print(f"{step['feature']}/{step['label']}\t{step['kind']}\t{status}\t{what[:100]}")


def cmd_cleanup(args):
    state = load(args.run)
    scratch = pathlib.Path(state["scratch"])
    for proc in pathlib.Path("/proc").iterdir():
        if not proc.name.isdigit():
            continue
        try:
            cwd = os.readlink(proc / "cwd")
        except OSError:
            continue
        if cwd == str(scratch) or cwd.startswith(str(scratch) + os.sep):
            try:
                os.kill(int(proc.name), signal.SIGKILL)
                print(f"killed {proc.name} (cwd {cwd})")
            except ProcessLookupError:
                pass
    shutil.rmtree(scratch, ignore_errors=True)
    print(f"removed scratch {scratch}")
    print(f"evidence kept at {EVIDENCE / state['run']}")
    for path in sorted((EVIDENCE / state["run"]).rglob("*")):
        if path.is_file():
            print(f"  {path.relative_to(EVIDENCE / state['run'])}")


def common(sub, with_run=True):
    if with_run:
        sub.add_argument("run")
    sub.add_argument("--feature", default="misc", help="feature ID from features/, names the evidence subdirectory")
    sub.add_argument("--label", default=None, help="step name, names the artifact file")
    sub.add_argument("--expect", action="append", default=[], help="text that must appear in the output (repeatable)")
    sub.add_argument("--expect-exit", type=int, default=None, help="exit code the command must have; any other code fails")
    sub.add_argument("--env", action="append", default=[], metavar="K=V", help="extra environment for koa (repeatable)")
    sub.add_argument("--timeout", type=float, default=30)


def main():
    parser = argparse.ArgumentParser(description="Drive koa for verification: run state, isolated drives, evidence")
    subs = parser.add_subparsers(dest="cmd", required=True)

    sub = subs.add_parser("doctor", help="read-only check that the koa binary is worth driving")
    sub.add_argument("--koa", default=default_koa())
    sub.set_defaults(fn=cmd_doctor)

    sub = subs.add_parser("new", help="create a run: scratch directory plus evidence directory")
    sub.add_argument("--koa", default=default_koa())
    sub.add_argument("--id", action="store_true", help="print only the run id")
    sub.set_defaults(fn=cmd_new)

    sub = subs.add_parser("sh", help="run bash in the scratch directory: seed files, take a second view")
    common(sub)
    sub.add_argument("script")
    sub.set_defaults(fn=cmd_sh)

    sub = subs.add_parser("koa", help="run `koa -c SCRIPT` in the scratch directory with a scrubbed environment")
    common(sub)
    sub.add_argument("script")
    sub.set_defaults(fn=cmd_koa)

    sub = subs.add_parser("rpc", help="send JSON-RPC requests to a fresh koa --rpc (or --socket) server")
    common(sub)
    sub.add_argument("requests", help='JSON array of {"method","params"}, or @FILE; $SID and $SCRATCH are substituted')
    sub.add_argument("--transport", choices=["stdio", "socket"], default="stdio")
    sub.set_defaults(fn=cmd_rpc)

    sub = subs.add_parser("pty", help="drive the interactive prompt in a PTY")
    common(sub)
    sub.add_argument("--steps", required=True, help='JSON array of [text, wait_seconds], e.g. [["echo hi\\r", 0.5]]')
    sub.add_argument("--cols", type=int, default=100)
    sub.add_argument("--settle", type=float, default=1.0)
    sub.set_defaults(fn=cmd_pty)

    sub = subs.add_parser("report", help="list the recorded steps of a run")
    sub.add_argument("run")
    sub.set_defaults(fn=cmd_report)

    sub = subs.add_parser("cleanup", help="kill processes left in the scratch directory and remove it, keeping evidence")
    sub.add_argument("run")
    sub.set_defaults(fn=cmd_cleanup)

    args = parser.parse_args()
    if hasattr(args, "label") and args.label is None:
        args.label = f"step-{int(time.time() * 1000)}"
    args.fn(args)


if __name__ == "__main__":
    main()
