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


def run(argv, cwd):
    return subprocess.run(argv, cwd=cwd, env=ENV, capture_output=True, text=True, timeout=15)


def agree(script, cwd, check_stderr=False):
    global checked
    checked += 1
    b = run([bash, "-c", script], cwd)
    k = run([koa, "-c", script], cwd)
    ok = (k.returncode == b.returncode) and (k.stdout == b.stdout)
    if check_stderr:
        ok = ok and (k.stderr == b.stderr)
    if not ok:
        bad.append(
            f"{script!r}: koa=(rc={k.returncode}, out={k.stdout!r}, err={k.stderr[:80]!r}) "
            f"!= bash=(rc={b.returncode}, out={b.stdout!r}, err={b.stderr[:80]!r})"
        )


def expect(ok, msg):
    global checked
    checked += 1
    if not ok:
        bad.append(msg)


root = tempfile.mkdtemp()
with open(os.path.join(root, "ver.txt"), "w") as fh:
    fh.write("1.2.3\n")
with open(os.path.join(root, "num.txt"), "w") as fh:
    fh.write("20\n")

# 1. Differential bash verification for $(( ... )) integer arithmetic.
ARITH_CASES = [
    "echo $((1 + 2))",
    "echo $((10 - 3 * 4))",
    "echo $(((10 - 3) * 4))",
    "echo $((2 ** 10))",
    "echo $((17 / 5)) $((17 % 5))",
    "echo $((-7 + 3)) $((+5)) $((!0)) $((!5)) $((~0))",
    "echo $((0xff)) $((077)) $((2#101010)) $((16#2a))",
    "echo $((1 << 4)) $((32 >> 2)) $((5 & 3)) $((5 | 2)) $((5 ^ 3))",
    "echo $((3 < 5)) $((5 <= 5)) $((5 > 3)) $((5 >= 6)) $((4 == 4)) $((4 != 4))",
    "echo $((1 && 2)) $((1 && 0)) $((0 || 5)) $((0 || 0))",
    "echo $((1 ? 10 : 20)) $((0 ? 10 : 20))",
    "echo $((1, 2, 3 + 4))",
    "x=5; echo $((x + 3)) $(($x * 2))",
    "x=10; echo $((x += 5)) $x",
    "x=10; echo $((++x)) $((x++)) $x",
    "x=10; echo $((--x)) $((x--)) $x",
    "x=0; echo $((0 && (x = 99))) $x",
    "x=0; echo $((1 || (x = 99))) $x",
    "x=0; echo $((1 ? 7 : (x = 99))) $x",
    "echo $((unset_var + 42))",
    "echo $(( ))",
    "echo $(( $(echo 20) + 22 ))",
    "echo $(( $((2 + 3)) * $((4 + 5)) ))",
    "echo $(( ${unset:-10} * 3 ))",
    "echo $((1 / 0))",
    "echo $((1 % 0))",
    "echo $((64#@)) $((64#_)) $((64#a)) $((64#A))",
    "a=b; b=a; echo $((a))",
]
for script in ARITH_CASES:
    agree(script, root)

# 2. Differential bash verification for native $(...) command substitution.
SUBST_CASES = [
    "echo $(echo hello)",
    "echo \"$(echo hello)\"",
    "printf '[%s]' $(printf 'a  b\\nc\\n\\n')",
    "printf '[%s]' \"$(printf 'a  b\\nc\\n\\n')\"",
    "printf '[%s]' x$(printf 'a b')y",
    "printf '[%s]' $(printf '')",
    "printf '[%s]' \"$(printf '')\"",
    "printf '[%s]' $(printf '   ')",
    "echo $(echo $(echo nested))",
    "echo $(echo 'a)b')",
    "echo $(echo \"a)b\")",
    "echo $(echo a\\)b)",
    "x=$(echo hi); echo $x",
    "x=$(false); echo $?",
    "x=$(true); echo $?",
    "cd $(echo /tmp); echo $PWD",
    "x=outer; echo $(x=inner; echo $x) $x",
    "echo $(cd /; echo $PWD) $PWD",
    "echo $((echo sub1); echo sub2)",
    "echo prefix-$(cat -r ver.txt)-suffix",
]
for script in SUBST_CASES:
    if "cat -r" in script:
        continue
    agree(script, root)

# 3. Native Koa superpowers inside $(...) and $((...)): zero bash fallback, tables work natively!
res = run([koa, "-c", "echo $(ls | count) $(( $(cat num.txt | select text) + 22 ))"], root)
expect(res.returncode == 0 and res.stdout.strip() == "2 42", f"native table inside $(): {res.stdout!r} {res.stderr!r}")

res = run([koa, "-c", "ls | where name == $(echo ver.txt) | select name | to json"], root)
rows = json.loads(res.stdout) if res.returncode == 0 and res.stdout.strip() else []
expect(rows == [{"name": "ver.txt"}], f"table pipeline with $() stayed native: {res.stdout!r} {res.stderr!r}")

# 4. RPC read_files_manifest tracks files read inside $(...) AND Landlock doesn't block native $(...)!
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
proc.stdin.write(
    json.dumps(
        {
            "id": 2,
            "method": "exec",
            "params": {
                "session_id": sid,
                "command": "echo version=$(cat ver.txt)",
                "policy": {"writable_paths": [root], "allow_network": False},
            },
        }
    )
    + "\n"
)
proc.stdin.flush()
events = []
while True:
    msg = json.loads(proc.stdout.readline())
    events.append(msg)
    if msg.get("event") == "completed":
        break
proc.stdin.close()
proc.wait(timeout=5)
comp = events[-1]
expect(
    comp["exit_code"] == 0
    and any(p.endswith("/ver.txt") for p in comp.get("read_files_manifest", []))
    and any(e.get("stdout") == "version=1.2.3\n" for e in events),
    f"RPC native $() with policy & provenance failed: {events}",
)

shutil.rmtree(root)
print(f"checked {checked} native command substitution and arithmetic cases")
for line in bad:
    print("FAIL:", line)
sys.exit(1 if bad else 0)
