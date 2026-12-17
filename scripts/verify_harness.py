import fcntl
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
bad = []
checked = 0
ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")


def expect(ok, message):
    global checked
    checked += 1
    if not ok:
        bad.append(message)


def finish(summary, limit=None, width=400):
    print(summary.format(checked=checked))
    for line in bad[:limit]:
        print(line[:width])
    sys.exit(1 if bad else 0)


def require_gnu(script):
    version = subprocess.run(["ls", "--version"], capture_output=True, text=True).stdout
    if "GNU coreutils" not in version:
        sys.exit(f"{script} compares koa with GNU coreutils, but ls is: {version.splitlines()[:1]}")


def sh(script, cwd=None, argv0="bash", **kw):
    return subprocess.run([argv0, "-c", script], cwd=cwd, capture_output=True, text=True, timeout=30, **kw)


def run_koa(script, cwd=None, stdin=None, **kw):
    return subprocess.run([koa, "-c", script], cwd=cwd, input=stdin, capture_output=True, timeout=30, **kw)


def koa_json(script, cwd=None, stdin=None):
    out = run_koa(script, cwd, stdin)
    if out.returncode != 0:
        bad.append(f"koa -c {script!r} exited {out.returncode}: {out.stderr.decode(errors='replace').strip()}")
        return None
    return json.loads(out.stdout or "[]")


def spawn(argv, cwd, env_extra=None, cols=None, stdout_fd=None):
    pid, fd = pty.fork()
    if pid == 0:
        if cols is not None:
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 50, cols, 0, 0))
        os.chdir(cwd)
        if stdout_fd is not None:
            os.dup2(stdout_fd, 1)
        env = {k: v for k, v in os.environ.items() if k not in ("COLUMNS", "TERM_PROGRAM")}
        env.update({"TERM": "xterm-256color", "HOME": cwd, **(env_extra or {})})
        os.execve(argv[0], argv, env)
    return pid, fd


def drain(fd, quiet, limit):
    out = b""
    end = time.time() + limit
    while time.time() < end:
        if not select.select([fd], [], [], quiet)[0]:
            return out
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            return out
        if not chunk:
            return out
        out += chunk
    return out


def reap(pid):
    try:
        os.kill(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    os.waitpid(pid, 0)


def clean(raw):
    return ANSI.sub("", raw.decode(errors="replace").replace("\r\n", "\n"))


def repl(cwd, steps, env_extra=None, settle=1.0):
    pid, fd = spawn([koa], cwd, env_extra)
    out = drain(fd, settle, settle)
    for data, wait in steps:
        os.write(fd, data)
        out += drain(fd, wait, wait)
    os.write(fd, b"exit\r")
    out += drain(fd, 0.3, 1.0)
    reap(pid)
    os.close(fd)
    return clean(out)


def fixture(files=(), dirs=()):
    root = os.path.realpath(tempfile.mkdtemp())
    for name in dirs:
        os.makedirs(os.path.join(root, name))
    for name in files:
        path = os.path.join(root, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        open(path, "w").close()
    return root


def dispose(*roots):
    for root in roots:
        shutil.rmtree(root, ignore_errors=True)
