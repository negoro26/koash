#!/usr/bin/env python3
"""Fails when koa is slower than bash, or when a cost grows faster than its input.

usage: scripts/bench.py KOA [--bash BASH] [FILTER...]
"""
import argparse
import math
import os
import signal
import subprocess
import sys
import tempfile
import threading
import time

LOOP = "for ((i=0;i<N;i++)); do %s; done"
LIST = "a=($(seq N)); "
ARGS = "set -- $(seq N); "

SPEED = {
    "startup": ":",
    "arithmetic loop": "i=0; while ((i<300000)); do ((i++)); done",
    "for loop": "for ((i=0;i<300000;i++)); do x=$i; done",
    "test loop": "i=0; while [ $i -lt 200000 ]; do i=$((i+1)); done",
    "pattern test": "s=hello.txt; for ((i=0;i<200000;i++)); do [[ $s == *.txt ]]; done",
    "echo": "for ((i=0;i<200000;i++)); do echo $i; done",
    "printf": "for ((i=0;i<100000;i++)); do printf '%s %d\\n' a $i; done",
    "function call": "f() { local a=$1; }; for ((i=0;i<200000;i++)); do f $i; done",
    "string trimming": "s=/usr/lib/foo.tar.gz; for ((i=0;i<100000;i++)); do a=${s##*/}; b=${a%.gz}; c=${b/foo/bar}; done",
    "array append and sum": 'a=(); for ((i=0;i<100000;i++)); do a+=($i); done; t=0; for x in "${a[@]}"; do ((t+=x)); done; echo $t',
    "associative array": "declare -A m; for ((i=0;i<50000;i++)); do m[k$i]=$i; done; echo ${#m[@]}",
    "read a file": "while read -r l; do :; done < nums",
    "read a pipe": "cat nums | while read -r l; do :; done",
    "mapfile": "mapfile -t a < nums; echo ${#a[@]}",
    "split words": "set -- $(<nums); echo $#",
    "case": "for ((i=0;i<200000;i++)); do case $((i%3)) in 0) :;; 1) :;; *) :;; esac; done",
    "regex test": "for ((i=0;i<50000;i++)); do [[ abc$i =~ ^abc([0-9]+)$ ]]; done",
    "command substitution": "for ((i=0;i<5000;i++)); do x=$(echo $i); done",
    "subshell": "for ((i=0;i<2000;i++)); do (:); done",
    "external program": "for ((i=0;i<1000;i++)); do /bin/true; done",
    "external pipeline": "for ((i=0;i<500;i++)); do /bin/echo x | /bin/cat; done",
    "glob": "for ((i=0;i<2000;i++)); do set -- s*; done",
    "ls": "for ((i=0;i<500;i++)); do ls; done",
    "cat small files": "for ((i=0;i<1000;i++)); do cat s1; done",
    "cat into wc": "cat big | wc -l",
    "cat into grep into head": "cat big | grep -n fox | head -n 1",
    "cat into grep into wc": "cat big | grep fox | wc -l",
    "grep": "grep fox big",
    "grep -c": "grep -c fox big",
    "grep into /dev/null": "grep fox big > /dev/null",
    "head": "head -n 5 big",
    "tail from stdin": "tail -n 1 < big",
    "sort": "sort -r nums",
}

GROWTH = {
    "a+=(x)": "a=(); " + LOOP % "a+=(x)",
    "a+=(x) in a function": "f() { local a=(); " + LOOP % "a+=(x)" + "; }; f",
    "a+=(x) through a nameref": "declare -n r=a; a=(); " + LOOP % "r+=(x)",
    "${#a[@]}": LIST + LOOP % "x=${#a[@]}",
    "${a[i]}": LIST + LOOP % "x=${a[i]}",
    "${a[@]:i:1}": LIST + LOOP % "x=${a[@]:i:1}",
    "a[i]=": "a=(); " + LOOP % "a[i]=$i",
    "unset a[i]": LIST + LOOP % 'unset "a[i]"',
    "${@:i:1}": ARGS + LOOP % "x=${@:i:1}",
    "shift": ARGS + "while (($#)); do shift; done",
    "s+=x": "s=; " + LOOP % "s+=x",
    "function call with a big array": LIST + "f() { :; }; " + LOOP % "f",
    "subshell with a big array": LIST + LOOP % "(:)",
    "new variables": LOOP % "declare v$i=1",
    "new functions": LOOP % 'eval "f$i() { :; }"',
}
SMALL, LARGE = 2500, 20000
TIMEOUT = 10
MOST_GROWTH = 3 * LARGE / SMALL


def timed(shell, script):
    with open("out", "wb") as out:
        start = time.perf_counter()
        child = subprocess.Popen([shell, "-c", script], stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.DEVNULL)
        late = threading.Timer(TIMEOUT, child.kill)
        late.start()
        killed = child.wait() == -signal.SIGKILL
        spent = (time.perf_counter() - start) * 1000
        late.cancel()
    return math.inf if killed else spent


def best(shell, script, runs):
    fastest = math.inf
    for _ in range(runs):
        spent = timed(shell, script)
        if spent == math.inf:
            break
        fastest = min(fastest, spent)
    return fastest


def fixtures():
    line = b"the quick brown fox jumps over the lazy dog 0123456789\n"
    with open("big", "wb") as big:
        big.write(line * (50_000_000 // len(line)))
    with open("nums", "w") as nums:
        nums.writelines(f"{n}\n" for n in range(1, 100_001))
    for n in range(1, 201):
        with open(f"s{n}", "w") as small:
            small.write(f"{n}\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("koa")
    parser.add_argument("filters", nargs="*")
    parser.add_argument("--bash", default="bash")
    parser.add_argument("--slack", type=float, default=1.15, help="how many times bash's time still counts as equal")
    args = parser.parse_intermixed_args()
    koa = os.path.abspath(args.koa)
    wanted = lambda name: not args.filters or any(f in name for f in args.filters)
    failed = []
    with tempfile.TemporaryDirectory(prefix="koa-bench-") as scratch:
        os.chdir(scratch)
        fixtures()
        print(f"{'':32}{'bash ms':>9}{'koa ms':>9}{'koa/bash':>10}")
        for name, script in SPEED.items():
            if not wanted(name):
                continue
            runs = 30 if name == "startup" else 5
            theirs, ours = best(args.bash, script, runs), best(koa, script, runs)
            slower = ours > theirs * args.slack
            failed += [name] * slower
            print(f"{name:32}{theirs:9.1f}{ours:9.1f}{ours / theirs:10.2f}{'  SLOWER' * slower}", flush=True)
        floor = best(koa, ":", 10)
        print(f"\n{'':32}{f'n={SMALL}':>9}{f'n={LARGE}':>9}{'growth':>10}")
        for name, script in GROWTH.items():
            if not wanted(name):
                continue
            small, large = (max(best(koa, script.replace("N", str(n)), 3) - floor, 0.5) for n in (SMALL, LARGE))
            steep = large > small * MOST_GROWTH and large > 50
            failed += [name] * steep
            print(f"{name:32}{small:9.1f}{large:9.1f}{large / small:10.1f}{'  GROWS TOO FAST' * steep}", flush=True)
        os.chdir("/")
    if failed:
        sys.exit("failed: " + ", ".join(failed))
    print("\nkoa is at least as fast as bash everywhere, and no cost grows faster than its input")


if __name__ == "__main__":
    main()
