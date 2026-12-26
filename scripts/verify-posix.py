#!/usr/bin/env python3
import difflib
import glob
import json
import os
import shutil
import subprocess
import sys

from harness_proc import case_dir, parallel

CASES_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "posix-cases")
TIMEOUT = 5
BASH = os.environ.get("REFERENCE_BASH", "bash")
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
            value = value.removeprefix(" ")
            if key.strip() == "koa-divergence":
                divergence = {"reason": value.strip(), "stdout": "", "status": None}
            elif key.strip() == "koa-stdout":
                divergence["stdout"] += value + "\n"
            elif key.strip() == "koa-status":
                divergence["status"] = int(value)
            elif key.strip() == "stdin":
                stdin = True
        else:
            started = True
            body.append(line)
    if title is not None:
        cases.append((title, divergence, stdin, "\n".join(body) + "\n"))
    for title, divergence, _, _ in cases:
        if divergence is not None and divergence["status"] is None:
            raise ValueError(f"{path}: {title}: koa-divergence needs koa-status")
    return cases


def run_case(argv, body, stdin):
    with case_dir("koa-posix-") as case:
        script = case.write(body)
        env = case.env(ENV, HOME=case.root, PWD=case.root)
        try:
            if stdin:
                proc = subprocess.run(argv, input=body.encode(), cwd=case.root, env=env, capture_output=True, timeout=TIMEOUT)
            else:
                proc = subprocess.run(argv + [script], stdin=subprocess.DEVNULL, cwd=case.root, env=env, capture_output=True, timeout=TIMEOUT)
            return {"rc": proc.returncode, "out": proc.stdout, "err": proc.stderr, "timeout": False}
        except subprocess.TimeoutExpired:
            return {"rc": None, "out": b"", "err": b"", "timeout": True}


def run_both(job):
    koa, _, _, _, stdin, body = job
    return run_case([BASH, "-O", "expand_aliases"], body, stdin), run_case([koa], body, stdin)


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


def unstated(divergence, got):
    if got["timeout"]:
        return ["koa timeout"]
    reasons = []
    if got["out"] != divergence["stdout"].encode():
        reasons.append("koa stdout differs from koa-stdout")
    if got["rc"] != divergence["status"]:
        reasons.append(f"koa exit status {got['rc']}, koa-status {divergence['status']}")
    return reasons


def stdout_diff(label, want, got):
    a = want.decode("utf-8", "replace").splitlines()
    b = got.decode("utf-8", "replace").splitlines()
    return list(difflib.unified_diff(a, b, label, "koa", lineterm=""))[:10]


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
    jobs = [
        (koa, os.path.basename(path), *case)
        for path in sorted(glob.glob(os.path.join(CASES_DIR, "*.sh")))
        for case in parse_cases(path)
        if not pattern or pattern in os.path.basename(path).lower() or pattern in case[0].lower()
    ]
    for (_, name, title, divergence, _, _), (want, got) in zip(jobs, parallel(run_both, jobs)):
        checked += 1
        reasons = differences(want, got)
        expected, label = want["out"], "bash"
        if divergence is not None:
            broken = unstated(divergence, got)
            if broken or want["timeout"]:
                failed += 1
                status = "fail"
                reasons = broken or reasons
                expected, label = divergence["stdout"].encode(), "koa-stdout"
            elif reasons:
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
            entry["divergence"] = divergence["reason"]
        if status in ("fail", "stale-divergence"):
            entry["reasons"] = reasons
            if expected != got["out"]:
                entry["diff"] = stdout_diff(label, expected, got["out"])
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
