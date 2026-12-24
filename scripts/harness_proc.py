import ctypes
import fcntl
import functools
import json
import multiprocessing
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

PR_SET_CHILD_SUBREAPER = 36


@functools.cache
def subreaper():
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) != 0:
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err))


def cores():
    return len(os.sched_getaffinity(0))


def parallel(work, jobs, workers=None):
    """Runs work over jobs in forked workers and yields the results in order. Each worker reaps only its own strays."""
    pool = multiprocessing.get_context("fork").Pool(workers or cores(), initializer=subreaper.cache_clear)
    with pool:
        yield from pool.imap(work, jobs)


def children():
    pids = []
    for tid in os.listdir("/proc/self/task"):
        try:
            with open(f"/proc/self/task/{tid}/children") as fh:
                pids.extend(map(int, fh.read().split()))
        except OSError:
            pass
    return pids


def belongs(pid, roots, marker):
    try:
        cwd = os.readlink(f"/proc/{pid}/cwd")
    except OSError:
        cwd = None
    if cwd is not None and any(cwd == root or cwd.startswith(root + os.sep) for root in roots):
        return True
    if marker is None:
        return False
    try:
        with open(f"/proc/{pid}/environ", "rb") as fh:
            return marker in fh.read()
    except OSError:
        return False


def reap_strays(roots=(), case_id=None):
    subreaper()
    marker = f"KOA_CASE_ID={case_id}".encode() if case_id else None
    while hits := [pid for pid in children() if belongs(pid, roots, marker)]:
        for pid in hits:
            try:
                os.kill(pid, signal.SIGKILL)
                os.waitpid(pid, 0)
            except (ProcessLookupError, ChildProcessError):
                pass


def scrubbed_environ():
    return {k: v for k, v in os.environ.items() if not k.startswith("KOA_")}


def hermetic_env(home="/nonexistent", **extra):
    return {"PATH": os.environ["PATH"], "LC_ALL": "C.UTF-8", "HOME": home, **extra}


def run_with_case_id(argv, cwd=None, env=None, timeout=30, **kw):
    subreaper()
    case_id = uuid.uuid4().hex
    env = dict(scrubbed_environ() if env is None else env, KOA_CASE_ID=case_id)
    try:
        return subprocess.run(argv, cwd=cwd, env=env, timeout=timeout, **kw)
    finally:
        reap_strays((), case_id)


class CaseDir:
    def __init__(self, root):
        subreaper()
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


class RpcClient:
    """One `koa --rpc` on stdio: call() returns every message up to and including the reply."""

    def __init__(self, koa, cwd, env=None):
        self.stderr = tempfile.TemporaryFile(mode="w+")
        self.proc = subprocess.Popen(
            [koa, "--rpc"],
            cwd=cwd,
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self.stderr,
            text=True,
            bufsize=1,
        )
        self.n = 0

    def call(self, method, params):
        self.n += 1
        self.proc.stdin.write(json.dumps({"id": self.n, "method": method, "params": params}) + "\n")
        self.proc.stdin.flush()
        events = []
        while True:
            line = self.proc.stdout.readline()
            if not line:
                self.stderr.seek(0)
                raise RuntimeError(f"RPC EOF: {self.stderr.read()}")
            msg = json.loads(line)
            events.append(msg)
            if "result" in msg or "error" in msg or msg.get("event") == "completed":
                return events

    def close(self):
        self.proc.stdin.close()
        self.proc.wait(timeout=5)
        self.stderr.close()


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
