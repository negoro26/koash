#!/usr/bin/env python3
import concurrent.futures
import os
import pathlib
import subprocess
import sys
import time

from harness_proc import scrubbed_environ

koa = sys.argv[1]
here = pathlib.Path(__file__).resolve().parent
named = [here / name for name in sys.argv[2:]]
scripts = named or sorted(here.glob("verify-*.py"))
workers = min(4, max(2, os.cpu_count() or 2))


def run_one(script):
    start = time.monotonic()
    res = subprocess.run(
        [sys.executable, script, koa],
        stdin=subprocess.DEVNULL,
        env=scrubbed_environ(),
        capture_output=True,
        text=True,
    )
    return script.name, res.returncode, res.stdout, res.stderr, time.monotonic() - start


failed = []
with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
    for name, rc, out, err, elapsed in pool.map(run_one, scripts):
        print(f"[{'OK' if rc == 0 else f'FAIL({rc})'} {elapsed:.2f}s] {name}")
        if out.strip():
            print(out.rstrip())
        if err.strip():
            print(err.rstrip(), file=sys.stderr)
        if rc != 0:
            failed.append(name)

if failed:
    print(f"failed checks: {', '.join(failed)}", file=sys.stderr)
    sys.exit(1)
