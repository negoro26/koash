#!/usr/bin/env python3
import json
import os
import shutil
import subprocess
import sys
import tempfile

koa = os.path.abspath(sys.argv[1])
bash = shutil.which("bash")
ENV = {"PATH": os.environ["PATH"], "LC_ALL": "C.UTF-8", "HOME": "/nonexistent"}

bad = []
checked = 0


def run(argv, cwd, stdin_text=None):
    return subprocess.run(
        argv,
        cwd=cwd,
        env=ENV,
        input=stdin_text,
        capture_output=True,
        text=True,
        timeout=15,
    )


def agree(script, cwd, stdin_text=None):
    global checked
    checked += 1
    b = run([bash, "-c", script], cwd, stdin_text)
    k = run([koa, "-c", script], cwd, stdin_text)
    if k.returncode != b.returncode or k.stdout != b.stdout:
        bad.append(
            f"{script!r}: koa=(rc={k.returncode}, out={k.stdout!r}, err={k.stderr[:120]!r}) "
            f"!= bash=(rc={b.returncode}, out={b.stdout!r}, err={b.stderr[:120]!r})"
        )


def expect(ok, msg):
    global checked
    checked += 1
    if not ok:
        bad.append(msg)


root = tempfile.mkdtemp()
os.makedirs(os.path.join(root, "sub"))
with open(os.path.join(root, "a.txt"), "w") as fh:
    fh.write("alpha\nbeta\ngamma\n")
with open(os.path.join(root, "b.txt"), "w") as fh:
    fh.write("one two three\nfour five\n")
with open(os.path.join(root, "empty.txt"), "w") as fh:
    pass
os.symlink("a.txt", os.path.join(root, "link.txt"))
with open(os.path.join(root, "lib.sh"), "w") as fh:
    fh.write(
        """LIB_VAR=loaded
greet() {
  local who=$1
  echo "hi $who from $LIB_VAR"
}
if [ "$1" = "early" ]; then
  return 7
fi
"""
    )

# 1. Differential bash verification for native if/elif/else, for, while, until, {, [[ ]], test/[, functions, local, return, shift, read, source.
CASES = [
    "if true; then echo yes; fi",
    "if false; then echo yes; fi",
    "if false; then echo a; elif true; then echo b; else echo c; fi",
    "if false; then echo a; elif false; then echo b; else echo c; fi",
    "if true; then if false; then echo inner1; else echo inner2; fi; fi",
    "set -e; if false; then echo no; else echo ok; fi; echo after",
    "for x in a b c; do echo $x; done",
    "for x in; do echo $x; done",
    "list='one two three'; for x in $list; do echo \"[$x]\"; done",
    "for x in 'a b' c; do echo \"[$x]\"; done",
    "for x in 1 2 3 4 5; do if [ $x -eq 2 ]; then continue; fi; if [ $x -eq 4 ]; then break; fi; echo $x; done",
    "for i in 1 2; do for j in a b c; do if [ $j = b ]; then break 2; fi; echo $i$j; done; done",
    "for i in 1 2; do for j in a b; do if [ $j = a ]; then continue 2; fi; echo $i$j; done; echo after-$i; done",
    "i=0; while [ $i -lt 5 ]; do echo $i; i=$((i + 1)); done",
    "i=0; until [ $i -ge 3 ]; do echo $i; i=$((i + 1)); done",
    "while false; do echo never; done",
    "until true; do echo never; done",
    "{ echo one; echo two; }",
    "{ echo a; echo b; echo c; } | head -n 2",
    "for x in a b c; do echo $x; done | awk '/b/'",
    "printf 'x\\ny\\nz\\n' | while read line; do echo \"got:$line\"; done",
    "while read -r a b; do echo \"[$a][$b]\"; done < b.txt",
    "printf 'a\\nb\\nc\\n' | { read first; echo \"1:$first\"; cat; }",
    "printf 'no_nl' | { read x; echo \"rc=$? x=$x\"; }",
    "test -f a.txt && echo file",
    "test -d sub && echo dir",
    "test -L link.txt && echo link",
    "test -s a.txt && ! test -s empty.txt && echo size",
    "test -z '' && test -n hi && echo str",
    "[ 5 -eq 5 ] && [ 3 -lt 5 ] && [ 5 -ge 5 ] && [ 4 -ne 5 ] && echo int",
    "[ a = a -a b != c ] && echo compound",
    "[ ! -e nonexistent ] && echo neg",
    "[[ -f a.txt && -d sub ]] && echo db1",
    "[[ foo == f* && foo != 'f*' ]] && echo glob",
    "[[ 'a/b/c' == a*c ]] && echo globslash",
    "[[ abc < def && xyz > abc ]] && echo lex",
    "[[ hello123 =~ ^[a-z]+[0-9]+$ ]] && echo regex",
    "x=5; [[ x -eq 5 && x -lt 10 ]] && echo arithcmp",
    "y=1; [[ -v y && ! -v nope ]] && echo varset",
    "[[ false_branch == nope || true_branch == true* ]] && echo orok",
    "f() { echo \"n=$# 1=$1 2=$2\"; }; f alpha beta",
    "function g { echo \"all=$*\"; }; g one two three",
    "h() { for a in \"$@\"; do echo \"[$a]\"; done; }; h 'a b' c ''",
    "h() { for a; do echo \"[$a]\"; done; }; h 'x y' z",
    "x=outer; f() { local x=inner; echo $x; }; f; echo $x",
    "f() { local tmp=42; echo $tmp; }; f; echo \"after:${tmp:-unset}\"",
    "f() { if [ $1 -gt 0 ]; then return 42; fi; echo fell; }; f 1; echo rc=$?",
    "f() { echo $1; shift; echo $1 $#; shift 2; echo $#; }; f a b c d",
    "f() { echo \"hi $1\"; }; type -t f",
    "f() { echo hi; }; unset -f f; type -t f",
    "fact() { if [ $1 -le 1 ]; then echo 1; return 0; fi; local prev=$(fact $(($1 - 1))); echo $(($1 * prev)); }; fact 6",
    "source ./lib.sh; greet world",
    ". ./lib.sh early; echo rc=$?",
    "source ./lib.sh && echo $LIB_VAR",
    "i=0; s=0; while [[ $i -lt 50 ]]; do i=$((i + 1)); s=$((s + i)); done; echo $s",
]

for script in CASES:
    agree(script, root)

# 2. Compound redirections agree with bash.
for script, fname in [
    ("for x in 1 2 3; do echo $x; done > out1.txt", "out1.txt"),
    ("if true; then echo hello; fi > out2.txt; echo world >> out2.txt", "out2.txt"),
    ("{ echo a; echo b; } > out3.txt", "out3.txt"),
]:
    b_dir = tempfile.mkdtemp()
    k_dir = tempfile.mkdtemp()
    rb = run([bash, "-c", script], b_dir)
    rk = run([koa, "-c", script], k_dir)
    bf = open(os.path.join(b_dir, fname)).read() if os.path.exists(os.path.join(b_dir, fname)) else None
    kf = open(os.path.join(k_dir, fname)).read() if os.path.exists(os.path.join(k_dir, fname)) else None
    expect(rb.returncode == rk.returncode and bf == kf, f"redir {script!r}: koa={kf!r} != bash={bf!r}")
    shutil.rmtree(b_dir)
    shutil.rmtree(k_dir)

# 3. Native Koa superpower #1: structured tables flow inside if/for/functions without bash fallback!
res = run(
    [
        koa,
        "-c",
        "pick() { if [[ -d $1 ]]; then ls $1; fi; }; pick . | where name == a.txt | select name | to json",
    ],
    root,
)
rows = json.loads(res.stdout) if res.returncode == 0 and res.stdout.strip() else []
expect(
    rows == [{"name": "a.txt"}],
    f"table output from native function+if failed: rc={res.returncode} out={res.stdout!r} err={res.stderr!r}",
)

# 4. Native Koa superpower #2: CoW undo reverts an ENTIRE native for-loop in one undo!
for fname in ("u1.txt", "u2.txt", "u3.txt"):
    with open(os.path.join(root, fname), "w") as fh:
        fh.write(f"data-{fname}\n")
res = run(
    [
        koa,
        "-c",
        "for f in u1.txt u2.txt u3.txt; do rm $f; done; ls u*.txt; undo; cat -r u1.txt u2.txt u3.txt",
    ],
    root,
)
expect(
    res.returncode == 0
    and "data-u1.txt\ndata-u2.txt\ndata-u3.txt\n" in res.stdout
    and all(os.path.exists(os.path.join(root, f)) for f in ("u1.txt", "u2.txt", "u3.txt")),
    f"atomic for-loop undo failed: rc={res.returncode} out={res.stdout!r} err={res.stderr!r}",
)

# 5. Native Koa superpower #3: RPC policy checks inside native if/for AND provenance tracks `source`!
proc = subprocess.Popen(
    [koa, "--rpc"],
    cwd=root,
    env=ENV,
    stdin=subprocess.PIPE,
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    text=True,
    bufsize=1,
)
proc.stdin.write(json.dumps({"id": 1, "method": "session.create", "params": {"cwd": root}}) + "\n")
proc.stdin.flush()
sid = json.loads(proc.stdout.readline())["result"]["session_id"]


def rpc_exec(req_id, cmd, policy=None):
    params = {"session_id": sid, "command": cmd}
    if policy is not None:
        params["policy"] = policy
    proc.stdin.write(json.dumps({"id": req_id, "method": "exec", "params": params}) + "\n")
    proc.stdin.flush()
    ev = []
    while True:
        msg = json.loads(proc.stdout.readline())
        ev.append(msg)
        if msg.get("event") == "completed":
            return ev


ev_src = rpc_exec(
    2,
    "source ./lib.sh; greet agent",
    {"writable_paths": [root], "allow_network": False},
)
comp_src = ev_src[-1]
expect(
    comp_src["exit_code"] == 0
    and any(p.endswith("/lib.sh") for p in comp_src.get("read_files_manifest", []))
    and any(e.get("stdout") == "hi agent from loaded\n" for e in ev_src),
    f"RPC source provenance failed: {ev_src}",
)

ev_blk = rpc_exec(
    3,
    "for x in 1; do rm /tmp/should_never_happen; done",
    {"writable_paths": [root], "allow_network": False},
)
expect(
    any(e.get("event") == "policy_blocked" for e in ev_blk),
    f"RPC policy failed to inspect inside native for loop: {ev_blk}",
)

proc.stdin.close()
proc.wait(timeout=5)

shutil.rmtree(root)
print(f"checked {checked} native control flow, function, test, and source cases")
for line in bad:
    print("FAIL:", line)
sys.exit(1 if bad else 0)
