#!/usr/bin/env python3
from verify_harness import *

POISON = {
    "KOA_SOCK": "/nonexistent/parent.sock",
    "KOA_SESSION": "parent",
    "KOA_DRY_RUN": "1",
    "KOA_WRITABLE_PATHS": "/nonexistent",
}
PROBE = "echo \"${KOA_SOCK-unset} ${KOA_SESSION-unset} ${KOA_DRY_RUN-unset} ${KOA_WRITABLE_PATHS-unset}\""

expect(
    os.path.samestat(os.fstat(0), os.stat("/dev/null")),
    "run-verify.py must start every verify script with stdin from /dev/null",
)
leaked = sorted(k for k in os.environ if k.startswith("KOA_"))
expect(not leaked, f"run-verify.py leaked {leaked} into a verify script")

os.environ.update(POISON)
root = fixture()
run = run_koa(PROBE, root)
expect(run.stdout.decode() == "unset unset unset unset\n", f"run_koa passed a parent KOA_ variable to koa: {run.stdout!r} {run.stderr!r}")

pid, fd = spawn(["/usr/bin/env"], root)
seen = clean(pump(fd, quiet=0.5, limit=5))
reap(pid)
os.close(fd)
passed = [line.split("=")[0] for line in seen.splitlines() if line.startswith("KOA_")]
expect(not passed, f"spawn passed parent variables {passed} to its child")
dispose(root)
finish("checked {checked} hermetic spawn cases")
