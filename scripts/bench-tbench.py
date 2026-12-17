#!/usr/bin/env python3
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time

DEFAULT_TB2 = "/mnt/chestii/bench/terminal-bench-2"
DEFAULT_TASKS = [
    "log-summary-date-ranges",
    "regex-log",
    "polyglot-c-py",
    "openssl-selfsigned-cert",
    "sqlite-db-truncate",
]
KOA = shutil.which("koa") or "koa"
BASH = shutil.which("bash") or "/usr/bin/bash"


def prepare_workspace(tb2_dir, task, workdir):
    env_dir = os.path.join(tb2_dir, task, "environment")
    for entry in os.listdir(env_dir):
        if entry == "Dockerfile":
            continue
        src = os.path.join(env_dir, entry)
        dst = os.path.join(workdir, entry)
        if os.path.isdir(src):
            shutil.copytree(src, dst)
        else:
            shutil.copy2(src, dst)
    gen = os.path.join(workdir, "log_generator_deterministic.py")
    if os.path.exists(gen):
        code = open(gen).read().replace("/app", workdir)
        open(gen, "w").write(code)
        subprocess.run([sys.executable, gen], cwd=workdir, check=True)
        os.remove(gen)


def grade_task(tb2_dir, task, workdir):
    src_test = os.path.join(tb2_dir, task, "tests", "test_outputs.py")
    test_dir = tempfile.mkdtemp(prefix=f"tb2-grade-{task}-")
    try:
        test_code = open(src_test).read().replace("/app", workdir)
        test_file = os.path.join(test_dir, "test_outputs.py")
        open(test_file, "w").write(test_code)
        res = subprocess.run(
            ["uv", "run", "--with", "pytest", "pytest", "-q", "--tb=short", test_file],
            cwd=workdir,
            capture_output=True,
            text=True,
            timeout=120,
        )
        m_pass = re.search(r"(\d+) passed", res.stdout)
        m_fail = re.search(r"(\d+) failed", res.stdout)
        passed = int(m_pass.group(1)) if m_pass else 0
        failed = int(m_fail.group(1)) if m_fail else (0 if res.returncode == 0 else 1)
        return {
            "ok": res.returncode == 0,
            "passed": passed,
            "failed": failed,
            "output": (res.stdout + "\n" + res.stderr).strip()[-600:],
        }
    finally:
        shutil.rmtree(test_dir, ignore_errors=True)


def run_arm(tb2_dir, task, arm, model, timeout_s):
    workdir = tempfile.mkdtemp(prefix=f"tb2-{task}-{arm}-")
    sock_dir = tempfile.mkdtemp(prefix=f"tb2-sock-{task}-")
    daemon = None
    meta_log = os.path.join(sock_dir, "meta.jsonl")
    try:
        prepare_workspace(tb2_dir, task, workdir)
        raw_inst = open(os.path.join(tb2_dir, task, "instruction.md")).read()
        inst = raw_inst.replace("/app", workdir)

        env = os.environ.copy()
        if arm == "bash":
            env["SHELL"] = BASH
            env.pop("KOA_SOCK", None)
            env.pop("KOA_META_LOG", None)
            preamble = (
                f"Workspace directory: {workdir}\n"
                f"Shell requirement: Execute all shell commands using `{BASH} -c '...'` (standard GNU bash). "
                "Do not invoke `koa`.\n\n"
            )
        else:
            sock_path = os.path.join(sock_dir, "koa.sock")
            daemon_env = env.copy()
            daemon_env.pop("KOA_SOCK", None)
            daemon = subprocess.Popen(
                [KOA, "--socket", sock_path],
                cwd=workdir,
                env=daemon_env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            for _ in range(100):
                if os.path.exists(sock_path):
                    break
                time.sleep(0.01)
            assert os.path.exists(sock_path), f"koa --socket failed to start at {sock_path}"
            env["SHELL"] = KOA
            env["KOA_SOCK"] = sock_path
            env["KOA_META_LOG"] = meta_log
            preamble = (
                f"Workspace directory: {workdir}\n"
                f"Shell environment: Execute shell commands using `{KOA} -c '...'`. "
                f"`KOA_SOCK` is exported and attached to a warm persistent Koa session in `{workdir}` — "
                "`cd`, `export`, aliases, functions, and transactional `undo` history persist across `koa -c` calls.\n"
                "Koa quick tips:\n"
                "- Full Bash syntax works (`|`, `&&`, `if`/`for`/`while`, `[[ ]]`, `$(...)`, `$(( ))`, functions, `source`).\n"
                "- Structured tables: `ls`, `find`, `grep`, `stat` emit tables you can pipe into `where`, `select`, `sort-by`, `group-by`, `first`, `count`, `to json`.\n"
                "- Hashline editing: `cat file` shows `line` and `hash`; `patch file <line>:<hash> <new_line>` edits safely; use `cat -r` for raw text.\n"
                "- Safety: `undo` reverts the last file mutation or loop atomically; `rm --what-if <path>` previews deletions; `tx-log` inspects mutations.\n\n"
            )

        prompt = preamble + inst
        t0 = time.perf_counter()
        proc = subprocess.run(
            [
                "agy",
                "--model",
                model,
                "--output-format",
                "json",
                "--dangerously-skip-permissions",
                "--disable-slash-commands",
                "--print-timeout",
                f"{timeout_s}s",
                "-p",
                prompt,
            ],
            cwd=workdir,
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout_s + 30,
        )
        wall = time.perf_counter() - t0
        meta = {}
        for line in reversed(proc.stdout.splitlines()):
            line = line.strip()
            if line.startswith("{") and line.endswith("}"):
                try:
                    meta = json.loads(line)
                    break
                except json.JSONDecodeError:
                    pass
        grade = grade_task(tb2_dir, task, workdir)
        usage = meta.get("usage", {})

        sock_entries = []
        if os.path.exists(meta_log):
            sock_entries = [json.loads(l) for l in open(meta_log) if l.strip()]
        read_files = sorted({p for e in sock_entries for p in (e.get("read_files_manifest") or [])})
        mutated_files = sorted({p for e in sock_entries for p in (e.get("mutated_files_manifest") or [])})
        avg_exec_ms = (
            round(sum(e.get("duration_ms", 0) for e in sock_entries) / len(sock_entries), 2)
            if sock_entries
            else 0.0
        )

        return {
            "task": task,
            "arm": arm,
            "model": model,
            "agent_status": meta.get("status", f"rc={proc.returncode}"),
            "passed_eval": grade["ok"],
            "tests_passed": grade["passed"],
            "tests_failed": grade["failed"],
            "duration_s": round(meta.get("duration_seconds", wall), 2),
            "turns": meta.get("num_turns", 0),
            "input_tokens": usage.get("input_tokens", 0),
            "output_tokens": usage.get("output_tokens", 0),
            "thinking_tokens": usage.get("thinking_tokens", 0),
            "total_tokens": usage.get("total_tokens", 0),
            "koa_sock_cmds": len(sock_entries),
            "koa_avg_exec_ms": avg_exec_ms,
            "koa_read_files": len(read_files),
            "koa_mutated_files": len(mutated_files),
            "conversation_id": meta.get("conversation_id", ""),
            "grade_tail": "" if grade["ok"] else grade["output"],
        }
    finally:
        if daemon is not None:
            daemon.terminate()
            try:
                daemon.wait(timeout=5)
            except subprocess.TimeoutExpired:
                daemon.kill()
                daemon.wait()
        shutil.rmtree(sock_dir, ignore_errors=True)
        shutil.rmtree(workdir, ignore_errors=True)


def main():
    global KOA
    ap = argparse.ArgumentParser()
    ap.add_argument("--koa", default=KOA, help="koa binary for the koa arm")
    ap.add_argument("--tb2", default=DEFAULT_TB2)
    ap.add_argument("--model", default="gemini-4-hydrogen-medium")
    ap.add_argument("--tasks", nargs="+", default=DEFAULT_TASKS)
    ap.add_argument("--arms", nargs="+", default=["bash", "koa"])
    ap.add_argument("--timeout", type=int, default=180)
    ap.add_argument("--out", default="/mnt/chestii/bench/tb2_koa_sock_results.json")
    args = ap.parse_args()
    KOA = os.path.abspath(args.koa)

    results = []
    for task in args.tasks:
        for arm in args.arms:
            print(f"==> [{task}] arm={arm} model={args.model} ...", flush=True)
            r = run_arm(args.tb2, task, arm, args.model, args.timeout)
            results.append(r)
            verdict = "PASS" if r["passed_eval"] else "FAIL"
            sock_note = (
                f" sock_cmds={r['koa_sock_cmds']} avg_ms={r['koa_avg_exec_ms']} read={r['koa_read_files']}"
                if arm == "koa"
                else ""
            )
            print(
                f"    {verdict} ({r['tests_passed']}/{r['tests_passed']+r['tests_failed']}) "
                f"time={r['duration_s']}s out_tok={r['output_tokens']} total_tok={r['total_tokens']}{sock_note}",
                flush=True,
            )
            if not r["passed_eval"] and r["grade_tail"]:
                print("    grade:", r["grade_tail"].splitlines()[-1], flush=True)

    with open(args.out, "w") as fh:
        json.dump(results, fh, indent=2)

    if "bash" in args.arms and "koa" in args.arms:
        print("\n=== Terminal-Bench 2.0 A/B Summary (KOA_SOCK Persistent vs Bash) ===")
        print("| Task | bash Pass | koa Pass | bash Time | koa Time | bash Tok | koa Tok | sock Cmds |")
        print("|------|-----------|----------|-----------|----------|----------|---------|-----------|")
        by_task = {}
        for r in results:
            by_task.setdefault(r["task"], {})[r["arm"]] = r
        b_pass = k_pass = 0
        b_time = k_time = 0.0
        b_tok = k_tok = 0
        k_cmds = 0
        for task in args.tasks:
            b = by_task[task]["bash"]
            k = by_task[task]["koa"]
            b_pass += int(b["passed_eval"])
            k_pass += int(k["passed_eval"])
            b_time += b["duration_s"]
            k_time += k["duration_s"]
            b_tok += b["total_tokens"]
            k_tok += k["total_tokens"]
            k_cmds += k["koa_sock_cmds"]
            bp = f"{'PASS' if b['passed_eval'] else 'FAIL'} ({b['tests_passed']}/{b['tests_passed']+b['tests_failed']})"
            kp = f"{'PASS' if k['passed_eval'] else 'FAIL'} ({k['tests_passed']}/{k['tests_passed']+k['tests_failed']})"
            print(
                f"| {task} | {bp} | {kp} | {b['duration_s']:.1f}s | {k['duration_s']:.1f}s | "
                f"{b['total_tokens']} | {k['total_tokens']} | {k['koa_sock_cmds']} |"
            )
        print(
            f"| **TOTAL** | **{b_pass}/{len(args.tasks)}** | **{k_pass}/{len(args.tasks)}** | "
            f"**{b_time:.1f}s** | **{k_time:.1f}s** | **{b_tok}** | **{k_tok}** | **{k_cmds}** |"
        )


if __name__ == "__main__":
    main()
