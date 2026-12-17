#!/usr/bin/env python3
from verify_harness import *

NAMES = [
    "cd", "pwd", "echo", "type", "export", "unset", "alias", "unalias", "history", "jobs", "fg", "bg", "wait",
    "exit", "kill", "pushd", "popd", "dirs",
    "sh", "bash", "sort", "wc", "python3", "sed", "awk", "xargs",
    "nonexistent-command-xyz", "a.b", "", "ll", "gs", "e",
    "./x", "./file", "./a", "./nonexistent", "a/../x", "a/x", "/usr/bin/sh", "/usr/bin",
]
ALIASES = {"ll": "ls -la", "gs": "git status", "e": "echo hi"}
DEFS = "".join(f"alias {name}='{value}'; " for name, value in ALIASES.items())
BASH = ["bash", "-O", "expand_aliases", "-c"]

root = fixture(files=["file"], dirs=["a"])
open(os.path.join(root, "x"), "w").close()
os.chmod(os.path.join(root, "x"), 0o755)
for names in [[n] for n in NAMES] + [["cd", "sh"], ["sh", "nonexistent-command-xyz"], ["nonexistent-command-xyz", "cd"], ["ll", "sh", "cd"]]:
    quoted = " ".join(f"'{n}'" for n in names)
    rows = {row["name"]: row for row in koa_json(f"{DEFS}type {quoted} | to json", root) or []}
    for name in names:
        kind = subprocess.run(BASH + [f"{DEFS}type -t '{name}'"], cwd=root, capture_output=True, text=True).stdout.strip()
        path = sh(f"type -P '{name}'", root).stdout.strip()
        row = rows.get(name)
        ok = {
            "": row is None,
            "file": row is not None and row["kind"] == "external" and row["detail"] == path,
            "alias": row is not None and row["kind"] == "alias" and row["detail"] == ALIASES.get(name),
        }.get(kind, row is not None and row["kind"] == "builtin")
        expect(ok, f"type {name!r}: bash says {kind or 'missing'} {path!r}, koa says {row}")
    want = subprocess.run(BASH + [f"{DEFS}type {quoted} >/dev/null 2>&1"], cwd=root).returncode
    got = run_koa(f"{DEFS}type {quoted} >/dev/null 2>&1", root).returncode
    expect((want == 0) == (got == 0), f"type {quoted} exit code: bash {want}, koa {got}")
dispose(root)
finish("checked {checked} type table rows against bash")
