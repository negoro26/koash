#!/usr/bin/env python3
"""Fails when a script costs clearly more CPU instructions in NEW than in OLD, counted by callgrind.

usage: scripts/instructions.py OLD NEW
"""
import concurrent.futures
import os
import re
import subprocess
import sys

MOST = 1.02
SCRIPTS = {
    "startup": ":",
    "arithmetic loop": "i=0; while ((i<10000)); do ((i++)); done",
    "array arithmetic": "a=(1 2 3); for ((i=0;i<5000;i++)); do ((a[1]+=a[0]*2+i)); done",
    "for loop": "for ((i=0;i<10000;i++)); do x=$i; done",
    "test loop": "i=0; while [ $i -lt 5000 ]; do i=$((i+1)); done",
    "pattern test": "s=hello.txt; for ((i=0;i<5000;i++)); do [[ $s == *.txt ]]; done",
    "echo": "for ((i=0;i<5000;i++)); do echo $i; done",
    "printf": "for ((i=0;i<5000;i++)); do printf '%s %d\\n' a $i; done",
    "function call": "f() { local a=$1; ((a+1)); }; for ((i=0;i<5000;i++)); do f $i; done",
    "string trimming": "s=/usr/lib/foo.tar.gz; for ((i=0;i<3000;i++)); do a=${s##*/}; b=${a%.gz}; c=${b/foo/bar}; done",
    "array append and sum": 'a=(); for ((i=0;i<5000;i++)); do a+=($i); done; t=0; for x in "${a[@]}"; do ((t+=x)); done',
    "associative array": "declare -A m; for ((i=0;i<3000;i++)); do m[k$i]=$i; done",
    "case": "for ((i=0;i<5000;i++)); do case $((i%3)) in 0) :;; 1) :;; *) :;; esac; done",
    "regex test": "for ((i=0;i<2000;i++)); do [[ abc$i =~ ^abc([0-9]+)$ ]]; done",
    "command substitution": "for ((i=0;i<1000;i++)); do x=$(echo $i); done",
}


def count(job):
    koa, script = job
    done = subprocess.run(
        ["setarch", "-R", "valgrind", "--tool=callgrind", "--callgrind-out-file=/dev/null", koa, "-c", script],
        env={"PATH": os.environ["PATH"], "HOME": "/nonexistent"},
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
        timeout=120,
    )
    found = re.search(r"Collected : (\d+)", done.stderr)
    if done.returncode or not found:
        sys.exit(f"{koa} -c {script!r} exited {done.returncode}\n{done.stderr[-2000:]}")
    return int(found[1])


old, new = sys.argv[1:]
with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
    counts = list(pool.map(count, [(koa, script) for script in SCRIPTS.values() for koa in (old, new)]))
slower = []
print(f"{'':24}{'old':>14}{'new':>14}   new/old")
for name, before, after in zip(SCRIPTS, counts[::2], counts[1::2]):
    ratio = after / before
    print(f"{name:24}{before:14}{after:14}{ratio:10.4f}{'  SLOWER' * (ratio > MOST)}")
    if ratio > MOST:
        slower.append(name)
if slower:
    sys.exit(f"more than {MOST - 1:.0%} more instructions: {', '.join(slower)}")
