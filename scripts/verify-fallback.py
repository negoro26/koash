#!/usr/bin/env python3
import json
import os
import shutil
import subprocess
import sys
import tempfile

koa = os.path.abspath(sys.argv[1])
bash = shutil.which("bash")

AGREE = [
    '[[ -z "" ]] && echo empty',
    '[[ -z "x" ]] || echo nonempty',
    "true && [[ a == a ]] && echo z",
    "false || [[ a == a ]] && echo y",
    "echo go; [[ a == a ]] && echo semi",
    "! false && echo negated",
    "false || ! false && echo negated-or",
    "true && ! true || echo negated-and",
    "((1 + 2 == 3)) && echo arith",
    "true && ((0)) || echo zero",
    "echo a | while read -r l; do echo got $l; done",
    "printf 'a\\nb\\n' | while read -r l; do echo got $l; done",
    "echo a && while false; do :; done; echo end",
    "false || if true; then echo yes; fi",
    "true && for i in 1 2; do echo $i; done",
    "true && until true; do :; done; echo until",
    "true && case b in b) echo matched;; esac",
    "echo b | case b in b) echo piped-case;; esac",
    "true && { echo one; echo two; }",
    "echo x | { read v; echo got $v; }",
    "select x in a b; do echo $x; done",
    "true && select x in a b; do echo $x; break; done",
    "echo a | select x in a b; do echo $x; done",
    "true && function f { echo in-f; }; f",
    "echo a | cat | while read -r l; do echo $l; done",
    "true && eval 'echo ev'",
    "true && source /dev/null; echo sourced",
    "echo a | . /dev/null; echo dotted",
    "echo x >&2",
    "echo x 1>&2",
    "echo x >&2 2>&1",
    "echo x 2>&1 >&2",
    "echo x 1>&2 | cat",
    "echo a >&2 && echo b >&2",
    "echo x 1>f",
    "echo x 1>>f; echo y 1>>f",
    "echo x 3>f",
    "echo x 10>f",
    "cat 0<f2; echo done",
    "cat <&0; echo dup-in",
    "cat 0<&0; echo dup-in-n",
    "echo x &>>f; echo y &>>f",
    "echo x >|f",
    "echo x 2>|f",
    "echo hi |& cat",
    "echo hi 2>&1 | cat",
    "echo hi >f 2>&1",
    "echo a1>f",
    "echo 1 2 3 > f",
    "while read -r l; do echo $l >&2; done < f2",
]

NATIVE_FILES = [("big", 100), ("mid", 10), ("tiny", 1)]
NATIVE = [
    ("ls | where size > 1 | select name | to json", ["big", "f2", "mid"]),
    ("ls | where size >= 10 | select name | to json", ["big", "f2", "mid"]),
    ("ls | where size < 10 | select name | to json", ["tiny"]),
    ("ls | where size > 1 | where size < 100 | select name | to json", ["f2", "mid"]),
    ("ls | select name | to json", ["big", "f2", "mid", "tiny"]),
    ("true && ls | where size > 50 | select name | to json", ["big"]),
    ("ls | where size > 1 | select name | to json 2>&1", ["big", "f2", "mid"]),
]
NATIVE_AGREE = [
    "echo hi 2>&1",
    "/usr/bin/echo hi 2>f",
    "/usr/bin/echo hi &>f",
    "echo hi > f",
    "echo a1 > f",
    "echo 1 > f",
    "echo a | tr a b | tr b c",
    "true && echo native",
    "echo err 2>&1 | cat",
]
bad = []


def scratch():
    root = tempfile.mkdtemp()
    for name, size in NATIVE_FILES:
        with open(os.path.join(root, name), "wb") as fh:
            fh.write(b"x" * size)
    with open(os.path.join(root, "f2"), "w") as fh:
        fh.write("line one\nline two\n")
    return root


def tree(root):
    return sorted(
        (os.path.relpath(os.path.join(d, n), root), open(os.path.join(d, n), "rb").read() if os.path.isfile(os.path.join(d, n)) else None)
        for d, dirs, files in os.walk(root)
        for n in dirs + files
        if not os.path.relpath(d, root).startswith(".koa") and n != ".koa"
    )


def names(root):
    return [entry for entry in tree(root) if entry[0] not in {"big", "f2", "mid", "tiny"}]


def run(argv, cwd):
    out = subprocess.run(argv, cwd=cwd, capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=30)
    return out.returncode, out.stdout, out.stderr


for cmd in AGREE + NATIVE_AGREE:
    a, b = scratch(), scratch()
    want = run([bash, "-c", cmd], a)
    got = run([koa, "-c", cmd], b)
    if want != got or tree(a) != tree(b):
        bad.append(f"{cmd!r}: bash {want} {names(a)}, koa {got} {names(b)}")
    shutil.rmtree(a)
    shutil.rmtree(b, ignore_errors=True)

for cmd, names in NATIVE:
    root = scratch()
    rc, out, err = run([koa, "-c", cmd], root)
    try:
        rows = [row["name"] for row in json.loads(out)]
    except (ValueError, KeyError, TypeError):
        rows = None
    if rc != 0 or sorted(rows or []) != names:
        bad.append(f"{cmd!r}: native table expected {names}, koa rc={rc} out={out!r} err={err!r}")
    shutil.rmtree(root)

for line in bad:
    print("FAIL", line)
print(f"{len(AGREE) + len(NATIVE_AGREE) + len(NATIVE)} fallback checks, {len(bad)} failed")
sys.exit(1 if bad else 0)
