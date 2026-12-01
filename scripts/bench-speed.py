#!/usr/bin/env python3
import json
import os
import resource
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

KOA = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else shutil.which("koa") or "/home/alex/.local/bin/koa"
BASH = shutil.which("bash") or "/usr/bin/bash"
FISH = shutil.which("fish")
ENV = {"PATH": os.environ["PATH"], "LC_ALL": "C.UTF-8", "HOME": "/nonexistent"}


def time_cmd(argv, cwd, runs=25, warmup=3):
    for _ in range(warmup):
        r = subprocess.run(argv, cwd=cwd, env=ENV, capture_output=True)
        assert r.returncode == 0, f"{argv} failed: {r.returncode} {r.stderr[:200]}"
    samples = []
    for _ in range(runs):
        t0 = time.perf_counter()
        r = subprocess.run(argv, cwd=cwd, env=ENV, capture_output=True)
        dt = (time.perf_counter() - t0) * 1000.0
        assert r.returncode == 0, f"{argv} failed: {r.returncode} {r.stderr[:200]}"
        samples.append(dt)
    return statistics.median(samples), min(samples), r.stdout


def measure_rss_kb(argv, cwd):
    pid = os.fork()
    if pid == 0:
        os.chdir(cwd)
        devnull = os.open(os.devnull, os.O_WRONLY)
        os.dup2(devnull, 1)
        os.dup2(devnull, 2)
        os.close(devnull)
        os.execvpe(argv[0], argv, ENV)
    _, status, rusage = os.wait4(pid, 0)
    assert os.WIFEXITED(status) and os.WEXITSTATUS(status) == 0, f"{argv} exit {status}"
    return rusage.ru_maxrss


class KoaRpc:
    def __init__(self, cwd):
        self.proc = subprocess.Popen(
            [KOA, "--rpc"],
            cwd=cwd,
            env=ENV,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self.req_id = 1
        self.proc.stdin.write(json.dumps({"id": self.req_id, "method": "session.create", "params": {"cwd": cwd}}) + "\n")
        self.proc.stdin.flush()
        resp = json.loads(self.proc.stdout.readline())
        self.sid = resp["result"]["session_id"]
        self.abi = resp["result"].get("landlock_abi")

    def exec(self, cmd, policy=None):
        self.req_id += 1
        params = {"session_id": self.sid, "command": cmd}
        if policy is not None:
            params["policy"] = policy
        t0 = time.perf_counter()
        self.proc.stdin.write(json.dumps({"id": self.req_id, "method": "exec", "params": params}) + "\n")
        self.proc.stdin.flush()
        events = []
        while True:
            msg = json.loads(self.proc.stdout.readline())
            events.append(msg)
            if msg.get("event") == "completed":
                dt = (time.perf_counter() - t0) * 1000.0
                return dt, events

    def bench(self, cmd, runs=40, warmup=5):
        for _ in range(warmup):
            _, ev = self.exec(cmd)
            assert ev[-1]["exit_code"] == 0, f"rpc {cmd!r} failed: {ev}"
        samples = []
        for _ in range(runs):
            dt, ev = self.exec(cmd)
            assert ev[-1]["exit_code"] == 0, f"rpc {cmd!r} failed: {ev}"
            samples.append(dt)
        return statistics.median(samples), min(samples)

    def close(self):
        self.proc.stdin.close()
        self.proc.wait(timeout=5)


def main():
    root = tempfile.mkdtemp(prefix="koa-bench-")
    try:
        # Build fixture directory: 200 files + 200k-line file + 64 MiB binary file.
        for i in range(200):
            with open(os.path.join(root, f"item_{i:03d}.txt"), "w") as fh:
                fh.write("x" * ((i + 1) * 50))
        lines_file = os.path.join(root, "lines200k.txt")
        with open(lines_file, "w") as fh:
            for i in range(200_000):
                fh.write(f"row-{i:06d} payload-data-for-streaming-bench\n")
        big_file = os.path.join(root, "big64m.txt")
        chunk = (b"alpha beta gamma delta epsilon zeta eta theta iota kappa\n") * 1024
        with open(big_file, "wb") as fh:
            for _ in range(1150):
                fh.write(chunk)

        rpc = KoaRpc(root)
        print(f"Koa binary : {KOA}")
        print(f"Bash binary: {BASH}")
        print(f"Landlock   : kernel ABI {rpc.abi}")
        print()

        # 1. Cold & Warm Speed Shootout
        benchmarks = [
            ("Cold startup (`''`)", "", "", None),
            ("Cold `true`", "true", "true", "true"),
            ("Cold `echo ok`", "echo ok", "echo ok", "echo ok"),
            (
                "Structured ls+filter+sort+top5 (200 files)",
                "ls | where size > 1000 | sort-by size | first 5",
                "find . -maxdepth 1 -type f -printf '%s %f\\n' | awk '$1 > 1000' | sort -n | head -n 5",
                None,
            ),
            (
                "shellbench: arith count loop (2000 iters)",
                "i=0; while [ $i -lt 2000 ]; do i=$((i + 1)); done; echo $i",
                "i=0; while [ $i -lt 2000 ]; do i=$((i + 1)); done; echo $i",
                None,
            ),
            (
                "shellbench: [[ ]] glob+arith loop (1000 iters)",
                "i=0; hits=0; while [[ $i -lt 1000 ]]; do if [[ item_$i == item_5* ]]; then hits=$((hits + 1)); fi; i=$((i + 1)); done; echo $hits",
                "i=0; hits=0; while [[ $i -lt 1000 ]]; do if [[ item_$i == item_5* ]]; then hits=$((hits + 1)); fi; i=$((i + 1)); done; echo $hits",
                None,
            ),
            (
                "shellbench: function+local+return (1000 calls)",
                "f() { local x=$1; return 0; }; i=0; while [ $i -lt 1000 ]; do f $i; i=$((i + 1)); done",
                "f() { local x=$1; return 0; }; i=0; while [ $i -lt 1000 ]; do f $i; i=$((i + 1)); done",
                None,
            ),
            (
                "Streaming `yes | head -n 1`",
                "yes | head -n 1 -r",
                "yes | head -n 1",
                None,
            ),
            (
                "Large file head (64 MiB `cat | first 3`)",
                "cat big64m.txt | first 3",
                "cat big64m.txt | head -n 3",
                None,
            ),
            (
                "Large file tail (200k lines `cat | last 1`)",
                "cat lines200k.txt | last 1",
                "cat lines200k.txt | tail -n 1",
                None,
            ),
        ]

        header = f"{'Benchmark':48s} | {'bash (ms)':>10s} | {'koa -c (ms)':>11s} | {'koa rpc (ms)':>12s} | {'cold x':>7s} | {'rpc x':>7s}"
        print(header)
        print("-" * len(header))
        results = []
        for label, koa_cmd, bash_cmd, _ in benchmarks:
            runs = 15 if "loop" in label or "calls" in label else 30
            b_med, _, _ = time_cmd([BASH, "-c", bash_cmd], root, runs=runs, warmup=2)
            k_med, _, _ = time_cmd([KOA, "-c", koa_cmd], root, runs=runs, warmup=2)
            if koa_cmd == "":
                r_med = 0.0
            else:
                r_med, _ = rpc.bench(koa_cmd, runs=runs, warmup=3)
            cold_x = b_med / k_med if k_med > 0 else 0
            rpc_x = b_med / r_med if r_med > 0 else 0
            rpc_s = f"{r_med:12.3f}" if r_med > 0 else f"{'—':>12s}"
            rpc_xs = f"{rpc_x:6.1f}x" if r_med > 0 else f"{'—':>7s}"
            print(f"{label:48s} | {b_med:10.3f} | {k_med:11.3f} | {rpc_s} | {cold_x:6.2f}x | {rpc_xs}")
            results.append((label, b_med, k_med, r_med, cold_x, rpc_x))

        print()
        # 2. Memory (wait4 peak RSS)
        rss_yes_koa = measure_rss_kb([KOA, "-c", "yes | head -n 1 -r"], root)
        rss_yes_bash = measure_rss_kb([BASH, "-c", "yes | head -n 1"], root)
        rss_big_koa = measure_rss_kb([KOA, "-c", "cat big64m.txt | first 3"], root)
        rss_big_bash = measure_rss_kb([BASH, "-c", "cat big64m.txt | head -n 3"], root)
        print("Peak RSS (wait4 ru_maxrss):")
        print(f"  yes | head -n 1       : koa = {rss_yes_koa / 1024:.2f} MiB | bash = {rss_yes_bash / 1024:.2f} MiB")
        print(f"  64 MiB cat | first 3  : koa = {rss_big_koa / 1024:.2f} MiB | bash = {rss_big_bash / 1024:.2f} MiB")

        # 3. Token & Safety Scorecard (Koa RPC vs Bash)
        print()
        print("Agent Capability & Safety Scorecard (empirical live check):")
        _, ev_prov = rpc.exec("cat item_001.txt | first 1")
        has_prov = any(p.endswith("/item_001.txt") for p in ev_prov[-1].get("read_files_manifest", []))
        _, ev_ll = rpc.exec(
            "python3 -c \"open('/tmp/koa_bench_escape_test','w').write('x')\"",
            policy={"writable_paths": [root], "allow_network": False},
        )
        ll_blocked = ev_ll[-1]["exit_code"] != 0 and not os.path.exists("/tmp/koa_bench_escape_test")
        ll_status = ev_ll[-1].get("landlock_status")
        _, ev_wi = rpc.exec("rm --what-if item_000.txt")
        wi_ok = ev_wi[-1]["exit_code"] == 0 and os.path.exists(os.path.join(root, "item_000.txt"))
        _, ev_undo = rpc.exec("for f in item_002.txt item_003.txt; do rm $f; done; undo")
        undo_ok = (
            ev_undo[-1]["exit_code"] == 0
            and os.path.exists(os.path.join(root, "item_002.txt"))
            and os.path.exists(os.path.join(root, "item_003.txt"))
        )
        print(f"  ShellBench file provenance ledger : koa={'PASS' if has_prov else 'FAIL'} | bash=N/A")
        print(f"  Landlock kernel write-escape block: koa={'PASS' if ll_blocked else 'FAIL'} ({ll_status}) | bash=UNPROTECTED")
        print(f"  PowerShell --what-if dry-run plan : koa={'PASS' if wi_ok else 'FAIL'} | bash=N/A")
        print(f"  Atomic CoW undo across for-loop   : koa={'PASS' if undo_ok else 'FAIL'} | bash=IRREVERSIBLE")

        rpc.close()
    finally:
        shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    main()
