#!/usr/bin/env python3
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

from harness_proc import scrubbed_environ

SEED = 1
COUNT = 2000
HERE = pathlib.Path(__file__).resolve().parent
KNOWN = HERE / "fuzz-known.json"


def bash_series():
    bash = shutil.which("bash", path="/usr/bin:/bin")
    res = subprocess.run(
        [bash, "-c", 'echo "${BASH_VERSINFO[0]}.${BASH_VERSINFO[1]}"'],
        stdin=subprocess.DEVNULL,
        env={"PATH": "/usr/bin:/bin"},
        capture_output=True,
        text=True,
        check=True,
    )
    return res.stdout.strip()


def run_fuzzer(koa, report):
    jobs = len(os.sched_getaffinity(0))
    argv = [
        sys.executable, HERE / "fuzz-posix.py", koa,
        "--seed", str(SEED), "--count", str(COUNT), "--jobs", str(jobs), "--json", report, "--settled", KNOWN,
    ]
    res = subprocess.run(
        argv,
        stdin=subprocess.DEVNULL,
        env=scrubbed_environ(),
        capture_output=True,
        text=True,
    )
    if res.returncode not in (0, 1):
        print(res.stdout, end="")
        print(res.stderr, end="", file=sys.stderr)
        sys.exit(f"fuzz-posix.py exited {res.returncode}")
    summary = res.stdout.split("\n", 1)[0]
    print(summary)


def main():
    koa = sys.argv[1]
    series = bash_series()
    entries = json.loads(KNOWN.read_text(encoding="utf-8"))
    known = {sig: e["reason"] for sig, e in entries.items() if series in e.get("bash", [series])}
    with tempfile.TemporaryDirectory(prefix="koa-fuzz-gate-") as tmp:
        report = os.path.join(tmp, "classes.json")
        run_fuzzer(koa, report)
        found = json.loads(pathlib.Path(report).read_text(encoding="utf-8"))

    new = sorted(set(found) - set(known))
    stale = sorted(set(known) - set(found))
    for sig in new:
        entry = found[sig]
        print(f"\nNEW divergence {sig} (snippet {entry['index']}): {', '.join(entry['reasons'])}", file=sys.stderr)
        print(entry["snippet"], end="", file=sys.stderr)
        print(f"--- bash rc={entry['bash']['rc']}\n{entry['bash']['stdout']}", file=sys.stderr)
        print(f"--- koa rc={entry['koa']['rc']}\n{entry['koa']['stdout']}{entry['koa']['stderr']}", file=sys.stderr)
    for sig in stale:
        print(f"STALE allowlist entry {sig} no longer reproduces ({known[sig]}); delete it from {KNOWN.name}", file=sys.stderr)
    print(f"bash {series}: {len(found)} divergence classes, {len(known)} allowlisted, {len(new)} new, {len(stale)} stale")
    if new or stale:
        sys.exit(1)


if __name__ == "__main__":
    main()
