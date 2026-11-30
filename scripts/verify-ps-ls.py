#!/usr/bin/env python3
import fcntl
import fnmatch
import json
import os
import pty
import re
import select
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time

koa = os.path.abspath(sys.argv[1])
bash = shutil.which("bash")
ENV = {"PATH": os.environ["PATH"], "LC_ALL": "C.UTF-8", "HOME": "/nonexistent"}
ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")

bad = []
checked = 0


def run(argv, cwd):
    return subprocess.run(argv, cwd=cwd, env=ENV, capture_output=True, text=True, timeout=15)


def run_tty(script, cwd, cols=100, extra_env=None):
    pid, fd = pty.fork()
    if pid == 0:
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 40, cols, 0, 0))
        os.chdir(cwd)
        env = {**ENV, "TERM": "xterm-256color", **(extra_env or {})}
        os.execve(koa, [koa, "-c", script], env)
    out = b""
    end = time.time() + 10
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.5)
        if not r:
            break
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            break
        if not chunk:
            break
        out += chunk
    try:
        os.kill(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    os.waitpid(pid, 0)
    os.close(fd)
    return out.decode(errors="replace").replace("\r\n", "\n")


def expect(ok, msg):
    global checked
    checked += 1
    if not ok:
        bad.append(msg)


root = tempfile.mkdtemp()
os.makedirs(os.path.join(root, "src/nested/deep"))
os.makedirs(os.path.join(root, ".hidden_dir"))
with open(os.path.join(root, "readme.md"), "wb") as fh:
    fh.write(b"a" * 2048)
with open(os.path.join(root, "run.sh"), "wb") as fh:
    fh.write(b"#!/bin/sh\necho hi\n")
os.chmod(os.path.join(root, "run.sh"), 0o755)
with open(os.path.join(root, ".env"), "wb") as fh:
    fh.write(b"X=1\n")
with open(os.path.join(root, "src/lib.rs"), "wb") as fh:
    fh.write(b"pub fn f() {}\n")
with open(os.path.join(root, "src/nested/mod.rs"), "wb") as fh:
    fh.write(b"pub mod deep;\n")
with open(os.path.join(root, "src/nested/deep/leaf.rs"), "wb") as fh:
    fh.write(b"pub const X: u32 = 1;\n")
with open(os.path.join(root, ".hidden_dir/secret.rs"), "wb") as fh:
    fh.write(b"// hidden\n")
os.symlink("readme.md", os.path.join(root, "link.md"))
os.symlink(root, os.path.join(root, "src/loop_link"))

# 1. PowerShell aliases (ls, dir, gci) emit identical typed JSON data.
ls_json = json.loads(run([koa, "-c", "ls | to json"], root).stdout)
for alias in ("dir", "gci"):
    got = json.loads(run([koa, "-c", f"{alias} | to json"], root).stdout)
    expect(got == ls_json, f"{alias} | to json differs from ls")

# 2. Data layer stays typed bytes for math/sort, while external pipes stay POSIX text.
big = json.loads(run([koa, "-c", "ls | where size >= 2048 | select name size | to json"], root).stdout)
expect(any(r["name"] == "readme.md" and r["size"] == 2048 for r in big), f"typed size filter broken: {big}")
k_wc = run([koa, "-c", "ls | wc -l"], root).stdout.strip()
b_wc = run([bash, "-c", "ls | wc -l"], root).stdout.strip()
expect(k_wc == b_wc, f"ls | wc -l: koa={k_wc} bash={b_wc}")

# 3. Differential oracle against Python os.walk for --recurse, --depth, --file, --dir, --filter, --force, --name.
def py_walk(show_all=False, recurse=False, max_depth=None, only_files=False, only_dirs=False, filt=None):
    found = []
    def visit(d, prefix, depth):
        for entry in os.scandir(d):
            if not show_all and entry.name.startswith("."):
                continue
            shown = f"{prefix}/{entry.name}" if prefix else entry.name
            is_dir = entry.is_dir(follow_symlinks=False)
            is_link = entry.is_symlink()
            keep = True
            if only_files and is_dir:
                keep = False
            if only_dirs and not is_dir:
                keep = False
            if filt and not fnmatch.fnmatchcase(entry.name, filt):
                keep = False
            if keep:
                found.append(shown)
            if recurse and is_dir and not is_link and (max_depth is None or depth < max_depth):
                visit(entry.path, shown, depth + 1)
    visit(root, "", 0)
    return sorted(found)

for label, cmd, kw in [
    ("--force", "ls --force | to json", dict(show_all=True)),
    ("--file", "ls --file | to json", dict(only_files=True)),
    ("--dir", "ls --dir | to json", dict(only_dirs=True)),
    ("--filter '*.md'", "ls --filter '*.md' | to json", dict(filt="*.md")),
    ("-R", "ls -R | to json", dict(recurse=True)),
    ("--recurse --depth 0", "ls --recurse --depth 0 | to json", dict(recurse=True, max_depth=0)),
    ("--recurse --depth 1", "ls --recurse --depth 1 | to json", dict(recurse=True, max_depth=1)),
    ("--recurse --depth 2", "ls --recurse --depth 2 | to json", dict(recurse=True, max_depth=2)),
    ("-R --file --filter '*.rs'", "ls -R --file --filter '*.rs' | to json", dict(recurse=True, only_files=True, filt="*.rs")),
    ("-R --force --filter '*.rs'", "ls -R --force --filter '*.rs' | to json", dict(recurse=True, show_all=True, filt="*.rs")),
    ("--depth 1 implies recurse", "ls --depth 1 --dir | to json", dict(recurse=True, max_depth=1, only_dirs=True)),
]:
    res = run([koa, "-c", cmd], root)
    want = py_walk(**kw)
    got = sorted(r["name"] for r in json.loads(res.stdout or "[]")) if res.returncode == 0 else None
    expect(res.returncode == 0 and got == want, f"{label}: got={got} want={want} err={res.stderr!r}")

name_out = run([koa, "-c", "ls -R --file --filter '*.rs' --name"], root)
expect(
    name_out.returncode == 0 and name_out.stdout.splitlines() == py_walk(recurse=True, only_files=True, filt="*.rs"),
    f"--name mismatch: {name_out.stdout!r}",
)
expect(run([koa, "-c", "ls --depth nope"], root).returncode == 2, "invalid --depth must exit 2")
expect(run([koa, "-c", "ls --filter '[bad'"], root).returncode == 2, "invalid --filter must exit 2")

# 4. Real PTY PowerShell table view checks (headers, Unix modes, human sizes, blank dir sizes, clean colors).
tty_raw = run_tty("ls -a", root, cols=100)
tty_plain = ANSI.sub("", tty_raw)
header = tty_plain.splitlines()[0] if tty_plain.splitlines() else ""
expect(
    header.split() == ["mode", "modified", "size", "name"],
    f"unexpected PowerShell ls TTY header: {header!r}",
)
expect("drwxr-xr-x" in tty_plain or "drwxr" in tty_plain, f"missing unix dir mode in TTY:\n{tty_plain}")
expect("-rwxr-xr-x" in tty_plain, f"missing executable mode in TTY:\n{tty_plain}")
expect("2.0K" in tty_plain, f"missing human-readable size 2.0K in TTY:\n{tty_plain}")
expect("src/" in tty_plain, f"missing dir slash in TTY:\n{tty_plain}")
expect("\x1b[1;94msrc/" in tty_raw, f"missing crisp blue dir color in TTY")
expect("\x1b[1;32mrun.sh" in tty_raw, f"missing green exec color in TTY")
expect("\x1b[35mlink.md" in tty_raw, f"missing magenta link color in TTY")
expect(";42m" not in tty_raw and "[42m" not in tty_raw, f"ugly green background box found in TTY output")
tty_no_color = run_tty("ls -a", root, cols=100, extra_env={"NO_COLOR": "1"})
expect("\x1b[" not in tty_no_color, f"NO_COLOR=1 emitted ANSI escapes: {tty_no_color!r}")
for line in tty_plain.splitlines():
    if line.strip().endswith("src/"):
        parts = line.split()
        expect(len(parts) == 4, f"dir row should leave size blank (mode date time name): {line!r}")

# 5. Differential bash verification for zero-fork true, false, and : builtins.
for script in [
    "true",
    "false",
    ":",
    ": ignored args",
    "true && echo yes",
    "false || echo recovered",
    "false && echo no || echo yes",
    "! false",
    "! true",
    "false | true",
    "set -o pipefail; false | true",
    "type -t true false :",
]:
    b = run([bash, "-c", script], root)
    k = run([koa, "-c", script], root)
    expect(
        (k.returncode, k.stdout, k.stderr) == (b.returncode, b.stdout, b.stderr),
        f"truth {script!r}: koa={(k.returncode, k.stdout, k.stderr)} != bash={(b.returncode, b.stdout, b.stderr)}",
    )

shutil.rmtree(root)
print(f"checked {checked} PowerShell ls and core truth builtin cases")
for line in bad:
    print("FAIL:", line)
sys.exit(1 if bad else 0)
