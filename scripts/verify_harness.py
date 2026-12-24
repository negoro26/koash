import json
import os
import pty
import re
import shutil
import subprocess
import sys
import tempfile

from harness_proc import *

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
    return run_with_case_id([argv0, "-c", script], cwd, capture_output=True, text=True, **kw)


def run_koa(script, cwd=None, stdin=None, **kw):
    return run_with_case_id([koa, "-c", script], cwd, input=stdin, capture_output=True, **kw)


def koa_json(script, cwd=None, stdin=None):
    out = run_koa(script, cwd, stdin)
    if out.returncode != 0:
        bad.append(f"koa -c {script!r} exited {out.returncode}: {out.stderr.decode(errors='replace').strip()}")
        return None
    return json.loads(out.stdout or "[]")


def spawn(argv, cwd, env_extra=None, cols=None, stdout_fd=None):
    subreaper()
    pid, fd = pty.fork()
    if pid == 0:
        if cols is not None:
            set_winsize(0, cols)
        os.chdir(cwd)
        if stdout_fd is not None:
            os.dup2(stdout_fd, 1)
        env = {k: v for k, v in scrubbed_environ().items() if k not in ("COLUMNS", "TERM_PROGRAM")}
        env.update({"TERM": "xterm-256color", "HOME": cwd, **(env_extra or {})})
        os.execve(argv[0], argv, env)
    return pid, fd


def clean(raw):
    return ANSI.sub("", raw.decode(errors="replace").replace("\r\n", "\n"))


def repl(cwd, steps, env_extra=None, settle=1.0):
    pid, fd = spawn([koa], cwd, env_extra)
    out = pump(fd, quiet=settle, limit=settle)
    for data, wait in steps:
        os.write(fd, data)
        out = pump(fd, out, quiet=wait, limit=wait)
    os.write(fd, b"exit\r")
    out = pump(fd, out, quiet=0.3, limit=1.0)
    reap(pid)
    os.close(fd)
    return clean(out)


def converse(cwd, inputs, env_extra=None, argv=None):
    """Types each input and waits for koa's answer: the next prompt after a line, a redraw after keys."""
    pid, fd = spawn(argv or [koa], cwd, env_extra)

    def wait(until):
        nonlocal out
        out = pump(fd, out, until=until, limit=20)
        if not until(out):
            reap(pid)
            sys.exit(f"koa did not answer within 20 s; the last output was {out[-200:]!r}")

    out = b""
    wait(lambda seen: b"> " in seen)
    for data in [*inputs, b"\x15"]:
        sent = len(out)
        os.write(fd, data)
        if data[-1:] in b"\r\x03\x04":
            wait(lambda seen: b"\n" in seen[sent:] and b"> " in seen[seen.rfind(b"\n"):])
        else:
            wait(lambda seen: len(seen) > sent)
            out = pump(fd, out, quiet=0.1)
    os.write(fd, b"exit\r")
    out = pump(fd, out, limit=20)
    reap(pid)
    os.close(fd)
    return out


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
    reap_strays(roots)
    for root in roots:
        shutil.rmtree(root, ignore_errors=True)
