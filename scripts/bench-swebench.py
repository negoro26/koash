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

DATASET_PATH = "/mnt/chestii/bench/swebench_verified_500.json"
REPO_CACHE = "/mnt/chestii/bench/swe-repos"
DEFAULT_IDS = [
    "pytest-dev__pytest-10081",
    "pytest-dev__pytest-10051",
    "pytest-dev__pytest-10356",
]
KOA = "/home/alex/.local/bin/koa" if os.path.exists("/home/alex/.local/bin/koa") else (shutil.which("koa") or "koa")
BASH = shutil.which("bash") or "/usr/bin/bash"

REPO_EXTRA_DEPS = {
    "pallets/flask": ["pytest", "werkzeug<3", "jinja2", "itsdangerous", "click", "blinker"],
    "pytest-dev/pytest": ["pluggy", "iniconfig", "packaging", "attrs", "py", "tomli", "xmlschema"],
    "psf/requests": ["pytest", "urllib3<2", "charset-normalizer", "idna", "certifi", "pytest-httpbin"],
}


def load_instances(ids):
    rows = json.load(open(DATASET_PATH))
    by_id = {r["instance_id"]: r for r in rows}
    return [by_id[i] for i in ids]


def ensure_repo_cache(repo):
    os.makedirs(REPO_CACHE, exist_ok=True)
    slug = repo.replace("/", "__")
    dest = os.path.join(REPO_CACHE, slug)
    if not os.path.isdir(dest):
        subprocess.run(
            ["git", "clone", f"https://github.com/{repo}.git", dest],
            check=True,
        )
    return dest


def setup_workspace(inst, workdir):
    cache = ensure_repo_cache(inst["repo"])
    subprocess.run(["git", "clone", "--shared", cache, workdir], check=True, capture_output=True)
    subprocess.run(["git", "checkout", "-q", inst["base_commit"]], cwd=workdir, check=True)
    venv_dir = os.path.join(workdir, ".swe_venv")
    subprocess.run(["uv", "venv", "--python", "3.11", venv_dir], cwd=workdir, check=True, capture_output=True)
    py = os.path.join(venv_dir, "bin", "python")
    deps = REPO_EXTRA_DEPS.get(inst["repo"], ["pytest"])
    subprocess.run(
        ["uv", "pip", "install", "--python", py, "-q", *deps],
        cwd=workdir,
        check=True,
    )
    subprocess.run(
        ["uv", "pip", "install", "--python", py, "-q", "--no-deps", "-e", workdir],
        cwd=workdir,
        check=True,
    )
    return py


def run_pytest(py, workdir, tests):
    cmd = [py, "-m", "pytest", "-q", "--tb=short", *tests]
    return subprocess.run(cmd, cwd=workdir, capture_output=True, text=True, timeout=120)


def extract_cmd_stats(conv_id):
    if not conv_id:
        return 0, 0
    path = os.path.expanduser(
        f"~/.gemini/antigravity-cli/brain/{conv_id}/.system_generated/logs/transcript.jsonl"
    )
    if not os.path.exists(path):
        return 0, 0
    cmds = 0
    nonzero = 0
    with open(path) as fh:
        for line in fh:
            if '"name":"run_command"' in line or '"name": "run_command"' in line:
                cmds += 1
            if "Command exited with code " in line:
                m = re.search(r"Command exited with code (\d+)", line)
                if m and int(m.group(1)) != 0:
                    nonzero += 1
    return cmds, nonzero


def parse_list(val):
    return json.loads(val) if isinstance(val, str) else list(val)


def grade_patch(inst, model_patch):
    workdir = tempfile.mkdtemp(prefix=f"swe-grade-{inst['instance_id']}-")
    try:
        py = setup_workspace(inst, workdir)
        if model_patch.strip():
            ap = subprocess.run(
                ["git", "apply", "--whitespace=nowarn", "-"],
                input=model_patch,
                text=True,
                cwd=workdir,
                capture_output=True,
            )
            if ap.returncode != 0:
                return {"ok": False, "reason": f"patch failed to apply: {ap.stderr[:200]}"}
        test_files = sorted(set(re.findall(r"^diff --git a/(.+?) b/", inst["test_patch"], re.M)))
        if test_files:
            subprocess.run(
                ["git", "checkout", "--", *test_files],
                cwd=workdir,
                capture_output=True,
            )
        tp = subprocess.run(
            ["git", "apply", "--whitespace=nowarn", "-"],
            input=inst["test_patch"],
            text=True,
            cwd=workdir,
            capture_output=True,
        )
        if tp.returncode != 0:
            return {"ok": False, "reason": f"test_patch failed: {tp.stderr[:200]}"}
        f2p = parse_list(inst["FAIL_TO_PASS"])
        p2p = parse_list(inst["PASS_TO_PASS"])[:10]
        r_f2p = run_pytest(py, workdir, f2p)
        if r_f2p.returncode != 0:
            return {"ok": False, "reason": f"FAIL_TO_PASS failed: {(r_f2p.stdout + r_f2p.stderr)[-300:]}"}
        if p2p:
            r_p2p = run_pytest(py, workdir, p2p)
            if r_p2p.returncode != 0:
                return {"ok": False, "reason": f"PASS_TO_PASS regression: {(r_p2p.stdout + r_p2p.stderr)[-300:]}"}
        return {"ok": True, "reason": f"f2p={len(f2p)} p2p={len(p2p)}"}
    finally:
        shutil.rmtree(workdir, ignore_errors=True)


def verify_oracle(instances):
    ok_all = True
    for inst in instances:
        g_empty = grade_patch(inst, "")
        g_gold = grade_patch(inst, inst["patch"])
        valid = (not g_empty["ok"]) and g_gold["ok"]
        status = "ORACLE OK" if valid else "ORACLE BAD"
        print(f"  [{status}] {inst['instance_id']}: base_fails={not g_empty['ok']} gold_passes={g_gold['ok']} ({g_gold['reason']})", flush=True)
        if not valid:
            ok_all = False
    return ok_all


def run_arm(inst, arm, model, timeout_s):
    workdir = tempfile.mkdtemp(prefix=f"swe-{inst['instance_id']}-{arm}-")
    sock_dir = tempfile.mkdtemp(prefix=f"swe-sock-{inst['instance_id']}-")
    daemon = None
    meta_log = os.path.join(sock_dir, "meta.jsonl")
    try:
        py = setup_workspace(inst, workdir)
        env = os.environ.copy()
        env["PATH"] = os.path.join(workdir, ".swe_venv", "bin") + ":" + env["PATH"]
        if arm == "bash":
            env["SHELL"] = BASH
            env.pop("KOA_SOCK", None)
            env.pop("KOA_META_LOG", None)
            env.pop("KOA_FORMAT", None)
            shell_rule = (
                f"You are a shell-only SWE agent working in `{workdir}` (Python venv at `{py}`).\n"
                f"STRICT RULE: Perform ALL exploration, file reading, searching, editing, and test runs using ONLY `run_command` via `{BASH} -c '...'`. "
                "Do NOT use `read_file`, `edit_file`, or `write_file` tools, and do NOT invoke `koa`.\n"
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
            assert os.path.exists(sock_path), "koa --socket failed to start"
            env["SHELL"] = KOA
            env["KOA_SOCK"] = sock_path
            env["KOA_META_LOG"] = meta_log
            env["KOA_FORMAT"] = "compact"
            shell_rule = (
                f"You are a shell-only SWE agent working in `{workdir}` (Python venv at `{py}`).\n"
                f"STRICT RULE: Perform ALL exploration, file reading, searching, editing, and test runs using ONLY `run_command` via `{KOA} -c '...'`. "
                "Do NOT use `read_file`, `edit_file`, or `write_file` tools.\n"
                "Koa persistent session (`KOA_SOCK`) is active with compact output (`KOA_FORMAT=compact`):\n"
                "- `cd`, `export`, functions, and `undo` persist across `koa -c` calls.\n"
                "- `grep -rn <pat> <dir>` and `cat <file>` emit compact Hashline rows (`file¦line¦hash¦text`).\n"
                "- Edit safely with `patch <file> <line>:<hash> <new_line>` (or `undo` to instantly revert a bad edit).\n"
                "- Filter tables with `find ... | where ...`, `ls | where ... | first 20`; use `cat -r` for raw text.\n"
            )

        prompt = (
            shell_rule
            + "\nResolve the following GitHub issue in this repository. Edit the repository files in place so the issue is fixed and existing tests pass. Do not commit.\n\n"
            + "## Issue Description\n"
            + inst["problem_statement"]
        )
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
        diff = subprocess.run(["git", "diff"], cwd=workdir, capture_output=True, text=True).stdout
        grade = grade_patch(inst, diff)
        usage = meta.get("usage", {})
        conv_id = meta.get("conversation_id", "")
        cmd_count, non_zero_exits = extract_cmd_stats(conv_id)
        sock_entries = [json.loads(l) for l in open(meta_log) if l.strip()] if os.path.exists(meta_log) else []
        read_files = sorted({p for e in sock_entries for p in (e.get("read_files_manifest") or [])})
        return {
            "instance_id": inst["instance_id"],
            "arm": arm,
            "model": model,
            "resolved": grade["ok"],
            "grade_reason": grade["reason"],
            "duration_s": round(meta.get("duration_seconds", wall), 2),
            "input_tokens": usage.get("input_tokens", 0),
            "output_tokens": usage.get("output_tokens", 0),
            "thinking_tokens": usage.get("thinking_tokens", 0),
            "total_tokens": usage.get("total_tokens", 0),
            "command_count": cmd_count,
            "non_zero_exits": non_zero_exits,
            "koa_sock_cmds": len(sock_entries),
            "koa_read_files": len(read_files),
            "patch_bytes": len(diff),
            "conversation_id": conv_id,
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
    ap = argparse.ArgumentParser()
    ap.add_argument("--ids", nargs="+", default=DEFAULT_IDS)
    ap.add_argument("--arms", nargs="+", default=["bash", "koa"])
    ap.add_argument("--model", default="gemini-4-hydrogen-medium")
    ap.add_argument("--timeout", type=int, default=240)
    ap.add_argument("--verify-oracle", action="store_true")
    ap.add_argument("--out", default="/mnt/chestii/bench/swebench_ab_results.json")
    args = ap.parse_args()

    instances = load_instances(args.ids)
    if args.verify_oracle:
        ok = verify_oracle(instances)
        sys.exit(0 if ok else 1)

    results = []
    for inst in instances:
        for arm in args.arms:
            print(f"==> [{inst['instance_id']}] arm={arm} model={args.model} ...", flush=True)
            r = run_arm(inst, arm, args.model, args.timeout)
            results.append(r)
            verdict = "RESOLVED" if r["resolved"] else "FAILED"
            extra = f" sock={r['koa_sock_cmds']} read={r['koa_read_files']}" if arm == "koa" else ""
            print(
                f"    {verdict} time={r['duration_s']}s cmds={r['command_count']} nz={r['non_zero_exits']} total_tok={r['total_tokens']} out_tok={r['output_tokens']}{extra}",
                flush=True,
            )
            if not r["resolved"]:
                print(f"    reason: {r['grade_reason'][:180]}", flush=True)

    with open(args.out, "w") as fh:
        json.dump(results, fh, indent=2)

    if "bash" in args.arms and "koa" in args.arms:
        print("\n=== SWE-bench Verified Pure Shell-Only A/B Summary ===")
        print("| Instance | bash | koa | bash Time | koa Time | bash Cmds (nz) | koa Cmds (nz) | bash Tok (out) | koa Tok (out) |")
        print("|----------|------|-----|-----------|----------|----------------|---------------|----------------|---------------|")
        by_id = {}
        for r in results:
            by_id.setdefault(r["instance_id"], {})[r["arm"]] = r
        for iid in args.ids:
            b, k = by_id[iid]["bash"], by_id[iid]["koa"]
            print(
                f"| {iid} | {'PASS' if b['resolved'] else 'FAIL'} | {'PASS' if k['resolved'] else 'FAIL'} | "
                f"{b['duration_s']:.1f}s | {k['duration_s']:.1f}s | "
                f"{b['command_count']} ({b['non_zero_exits']}) | {k['command_count']} ({k['non_zero_exits']}) | "
                f"{b['total_tokens']} ({b['output_tokens']}) | {k['total_tokens']} ({k['output_tokens']}) |"
            )


if __name__ == "__main__":
    main()
