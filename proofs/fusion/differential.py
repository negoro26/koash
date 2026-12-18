import os
import random
import subprocess
import sys
import tempfile

koa = os.path.abspath(sys.argv[1])
ref = os.path.join(os.path.dirname(os.path.abspath(__file__)), ".lake/build/bin/fusion-ref")
cases = int(sys.argv[2]) if len(sys.argv) > 2 else 300
rng = random.Random(int(sys.argv[3]) if len(sys.argv) > 3 else 1)
alphabet = "abc xyz 019"
env = {k: v for k, v in os.environ.items() if not k.startswith("KOA_")}


def make_file(rng):
    kind = rng.choice(["empty", "short", "short", "medium", "big", "longline"])
    if kind == "empty":
        return b""
    count = {"short": rng.randint(1, 6), "medium": rng.randint(7, 200), "big": rng.randint(2000, 6000), "longline": rng.randint(1, 4)}[kind]
    width = 150_000 if kind == "longline" else rng.choice([0, 3, 40])
    eol = rng.choice(["\n", "\n", "\r\n"])
    body = eol.join("".join(rng.choice(alphabet) for _ in range(rng.randint(0, width))) if width < 1000 else "q" * rng.randint(0, width) for _ in range(count))
    if rng.random() < 0.7:
        body += eol
    if rng.random() < 0.15:
        body += eol
    return body.encode()


failures = 0
with tempfile.TemporaryDirectory() as tmp:
    for case in range(cases):
        names = []
        for i in range(rng.randint(1, 4)):
            name = f"f{i}"
            with open(os.path.join(tmp, name), "wb") as fh:
                fh.write(make_file(rng))
            names.append(name)
        verb = rng.choice(["first", "last", "skip"])
        n = rng.choice([0, 1, 2, 3, 5, 10, 50, 500, 5000, rng.randint(0, 9000)])
        files = " ".join(names)
        script = f"cat {files} | {verb} {n} | select file line text | to tsv"
        run = subprocess.run([koa, "-c", script], cwd=tmp, env=env, capture_output=True)
        want = subprocess.run([ref, verb, str(n), *names], cwd=tmp, capture_output=True).stdout
        got = run.stdout.split(b"\n", 1)[1] if b"\n" in run.stdout else b""
        if run.returncode != 0 or got != want:
            failures += 1
            print(f"MISMATCH case {case}: {script}", file=sys.stderr)
            if failures >= 5:
                break
print(f"{cases} cases, {failures} mismatches")
sys.exit(1 if failures else 0)
