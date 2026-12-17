#!/usr/bin/env python3
import difflib
import glob
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import uuid

CASES_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "posix-cases")
TIMEOUT = 5
ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC"}
if "LLVM_PROFILE_FILE" in os.environ:
    ENV["LLVM_PROFILE_FILE"] = os.environ["LLVM_PROFILE_FILE"]


def parse_cases(path):
    cases = []
    title = None
    divergence = None
    stdin = False
    body = []
    started = False
    for line in open(path, encoding="utf-8"):
        line = line.rstrip("\n")
        if line.startswith("#### "):
            if title is not None:
                cases.append((title, divergence, stdin, "\n".join(body) + "\n"))
            title = line[5:].strip()
            divergence = None
            stdin = False
            body = []
            started = False
        elif title is None:
            continue
        elif not started and not line.strip():
            continue
        elif not started and line.startswith("## "):
            key, _, value = line[3:].partition(":")
            if key.strip() == "koa-divergence":
                divergence = value.strip()
            elif key.strip() == "stdin":
                stdin = True
        else:
            started = True
            body.append(line)
    if title is not None:
        cases.append((title, divergence, stdin, "\n".join(body) + "\n"))
    return cases


def reap_strays(root, case_id):
    prefix = root + os.sep
    marker = f"KOA_CASE_ID={case_id}".encode()
    for name in os.listdir("/proc"):
        if not name.isdigit():
            continue
        pid = int(name)
        try:
            cwd = os.readlink(f"/proc/{pid}/cwd")
        except OSError:
            cwd = None
        if cwd is None or not (cwd == root or cwd.startswith(prefix)):
            try:
                with open(f"/proc/{pid}/environ", "rb") as fh:
                    if marker not in fh.read():
                        continue
            except OSError:
                continue
        try:
            os.kill(pid, signal.SIGKILL)
        except OSError:
            pass


def run_case(argv, body, stdin):
    root = tempfile.mkdtemp(prefix="koa-posix-")
    script = os.path.join(root, "case.sh")
    case_id = uuid.uuid4().hex
    env = dict(ENV, HOME=root, PWD=root, KOA_CASE_ID=case_id)
    try:
        with open(script, "w", encoding="utf-8") as fh:
            fh.write(body)
        if stdin:
            proc = subprocess.run(argv, input=body.encode(), cwd=root, env=env, capture_output=True, timeout=TIMEOUT)
        else:
            proc = subprocess.run(argv + [script], cwd=root, env=env, capture_output=True, timeout=TIMEOUT)
        return {"rc": proc.returncode, "out": proc.stdout, "err": proc.stderr, "timeout": False}
    except subprocess.TimeoutExpired:
        return {"rc": None, "out": b"", "err": b"", "timeout": True}
    finally:
        reap_strays(root, case_id)
        shutil.rmtree(root, ignore_errors=True)


def differences(want, got):
    if want["timeout"] or got["timeout"]:
        return [side for side, run in (("bash timeout", want), ("koa timeout", got)) if run["timeout"]]
    reasons = []
    if want["out"] != got["out"]:
        reasons.append("stdout differs")
    if want["rc"] != got["rc"]:
        reasons.append(f"exit status bash {want['rc']}, koa {got['rc']}")
    if bool(want["err"]) != bool(got["err"]):
        side = "koa" if got["err"] else "bash"
        reasons.append(f"stderr non-empty in {side} only")
    return reasons


def stdout_diff(want, got):
    a = want["out"].decode("utf-8", "replace").splitlines()
    b = got["out"].decode("utf-8", "replace").splitlines()
    return list(difflib.unified_diff(a, b, "bash", "koa", lineterm=""))[:10]


def observe(run):
    return {
        "rc": run["rc"],
        "timeout": run["timeout"],
        "stdout": run["out"].decode("utf-8", "replace")[:4000],
        "stderr_empty": not run["err"],
    }


def main():
    argv = sys.argv[1:]
    as_json = "--json" in argv
    pos = [a for a in argv if not a.startswith("--")]
    if not pos:
        print("usage: verify-posix.py <koa-binary> [filter] [--json]", file=sys.stderr)
        return 2
    koa = os.path.abspath(pos[0])
    if not os.path.exists(koa) and not shutil.which(koa):
        print(f"koa binary not found: {pos[0]}", file=sys.stderr)
        return 2
    pattern = pos[1].lower() if len(pos) > 1 else ""

    results = []
    checked = passed = failed = diverged = 0
    for path in sorted(glob.glob(os.path.join(CASES_DIR, "*.sh"))):
        name = os.path.basename(path)
        for title, divergence, stdin, body in parse_cases(path):
            if pattern and pattern not in name.lower() and pattern not in title.lower():
                continue
            checked += 1
            want = run_case(["bash", "-O", "expand_aliases"], body, stdin)
            got = run_case([koa], body, stdin)
            reasons = differences(want, got)
            if divergence is not None:
                if reasons:
                    diverged += 1
                    status = "divergence"
                else:
                    failed += 1
                    status = "stale-divergence"
                    reasons = ["koa now matches bash; koa-divergence marker is stale"]
            elif reasons:
                failed += 1
                status = "fail"
            else:
                passed += 1
                status = "pass"
            entry = {
                "file": name,
                "title": title,
                "status": status,
                "bash": observe(want),
                "koa": observe(got),
            }
            if divergence is not None:
                entry["divergence"] = divergence
            if status in ("fail", "stale-divergence"):
                entry["reasons"] = reasons
                if want["out"] != got["out"]:
                    entry["diff"] = stdout_diff(want, got)
            results.append(entry)

    if as_json:
        print(json.dumps(results, indent=1))
        return 1 if failed else 0
    for entry in results:
        if entry["status"] in ("fail", "stale-divergence"):
            print(f"FAIL {entry['file']}:{entry['title']}: {'; '.join(entry['reasons'])}")
            for line in entry.get("diff", []):
                print(line)
    print(f"checked {checked} cases: {passed} pass, {failed} fail, {diverged} expected divergences")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
