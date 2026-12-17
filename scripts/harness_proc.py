import fcntl
import os
import select
import shutil
import signal
import struct
import subprocess
import tempfile
import termios
import time
import uuid
from contextlib import contextmanager


def reap_strays(roots=(), case_id=None):
    prefixes = [root + os.sep for root in roots]
    marker = f"KOA_CASE_ID={case_id}".encode() if case_id else None
    for name in os.listdir("/proc"):
        if not name.isdigit():
            continue
        pid = int(name)
        try:
            cwd = os.readlink(f"/proc/{pid}/cwd")
        except OSError:
            cwd = None
        hit = cwd is not None and any(cwd == root or cwd.startswith(prefix) for root, prefix in zip(roots, prefixes))
        if not hit:
            if marker is None:
                continue
            try:
                with open(f"/proc/{pid}/environ", "rb") as fh:
                    hit = marker in fh.read()
            except OSError:
                continue
        if hit:
            try:
                os.kill(pid, signal.SIGKILL)
            except OSError:
                pass


def run_with_case_id(argv, cwd=None, env=None, timeout=30, **kw):
    case_id = uuid.uuid4().hex
    env = dict(os.environ if env is None else env, KOA_CASE_ID=case_id)
    try:
        return subprocess.run(argv, cwd=cwd, env=env, timeout=timeout, **kw)
    finally:
        reap_strays((cwd,) if cwd else (), case_id)


class CaseDir:
    def __init__(self, root):
        self.root = root
        self.case_id = uuid.uuid4().hex

    def write(self, body, name="case.sh"):
        path = os.path.join(self.root, name)
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(body)
        return path

    def env(self, base, **extra):
        return dict(base, **extra, KOA_CASE_ID=self.case_id)

    def reap(self):
        reap_strays((self.root,), self.case_id)


@contextmanager
def case_dir(prefix):
    case = CaseDir(tempfile.mkdtemp(prefix=prefix))
    try:
        yield case
    finally:
        case.reap()
        shutil.rmtree(case.root, ignore_errors=True)


def set_winsize(fd, cols, rows=50):
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))


def pump(fd, buf=b"", until=None, quiet=None, limit=60):
    end = time.time() + limit
    while time.time() < end and not (until and until(buf)):
        if not select.select([fd], [], [], 0.5 if quiet is None else quiet)[0]:
            if quiet is None:
                continue
            break
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            break
        if not chunk:
            break
        buf += chunk
    return buf


def reap(pid, kill=True):
    if kill:
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    try:
        os.waitpid(pid, 0)
    except ChildProcessError:
        pass
