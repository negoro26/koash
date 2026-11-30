#!/usr/bin/env python3
import json
import os
import resource
import shutil
import subprocess
import sys
import tempfile
import threading
import time

koa = os.path.abspath(sys.argv[1])
bash = shutil.which("bash")
ENV = {"PATH": os.environ["PATH"], "LC_ALL": "C.UTF-8", "HOME": "/nonexistent"}
MEM_CAP = 512 * 1024 * 1024
MAX_RSS_KIB = 64 * 1024
MAX_ELAPSED_S = 2.0


def cap_mem():
    resource.setrlimit(resource.RLIMIT_AS, (MEM_CAP, MEM_CAP))


def run_measured(argv, cwd, timeout=3):
    start = time.monotonic()
    proc = subprocess.Popen(
        argv,
        cwd=cwd,
        env=ENV,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        preexec_fn=cap_mem,
    )
    out_chunks = []
    err_chunks = []

    def reader(stream, sink):
        sink.append(stream.read())
        stream.close()

    t_out = threading.Thread(target=reader, args=(proc.stdout, out_chunks))
    t_err = threading.Thread(target=reader, args=(proc.stderr, err_chunks))
    t_out.start()
    t_err.start()

    deadline = start + timeout
    rss_kib = 0
    rc = -1
    timed_out = False
    while True:
        pid, status, rusage = os.wait4(proc.pid, os.WNOHANG)
        if pid != 0:
            rss_kib = rusage.ru_maxrss
            if os.WIFEXITED(status):
                rc = os.WEXITSTATUS(status)
            elif os.WIFSIGNALED(status):
                rc = 128 + os.WTERMSIG(status)
            break
        if time.monotonic() >= deadline:
            proc.kill()
            _, _, rusage = os.wait4(proc.pid, 0)
            rss_kib = rusage.ru_maxrss
            timed_out = True
            break
        time.sleep(0.005)
    t_out.join(timeout=1)
    t_err.join(timeout=1)
    elapsed = time.monotonic() - start
    out = b"".join(out_chunks)
    err = b"TIMEOUT" if timed_out else b"".join(err_chunks)
    return rc, out, err, elapsed, rss_kib


root = tempfile.mkdtemp()
bad = []
checked = 0
peak_rss = 0


def record_bounds(label, elapsed, rss_kib):
    global peak_rss
    peak_rss = max(peak_rss, rss_kib)
    if rss_kib > MAX_RSS_KIB:
        bad.append(f"{label}: peak RSS {rss_kib} KiB exceeds {MAX_RSS_KIB} KiB")
    if elapsed > MAX_ELAPSED_S:
        bad.append(f"{label}: took {elapsed:.2f}s exceeds {MAX_ELAPSED_S:.1f}s")


def agree_bash(label, script):
    global checked
    checked += 1
    b_rc, b_out, b_err, _, _ = run_measured([bash, "-c", script], root)
    k_rc, k_out, k_err, elapsed, rss_kib = run_measured([koa, "-c", script], root)
    record_bounds(label, elapsed, rss_kib)
    if (k_rc, k_out, k_err) != (b_rc, b_out, b_err):
        bad.append(
            f"{label}: koa (rc={k_rc}, out={len(k_out)}B, err={k_err[:100]!r}) "
            f"!= bash (rc={b_rc}, out={len(b_out)}B, err={b_err[:100]!r})"
        )


def check(label, script, want_rc, want_out=None, want_len=None, want_json=None, want_err=b""):
    global checked
    checked += 1
    rc, out, err, elapsed, rss_kib = run_measured([koa, "-c", script], root)
    record_bounds(label, elapsed, rss_kib)
    if rc != want_rc:
        bad.append(f"{label}: rc={rc} want {want_rc} ({elapsed:.2f}s) err={err[:120]!r}")
        return
    if want_out is not None and out != want_out:
        bad.append(f"{label}: out={out[:80]!r} want {want_out[:80]!r}")
    if want_len is not None and len(out) != want_len:
        bad.append(f"{label}: len={len(out)} want {want_len}")
    if want_json is not None:
        try:
            got_json = json.loads(out)
        except ValueError as exc:
            bad.append(f"{label}: invalid json {exc}: {out[:80]!r}")
        else:
            if got_json != want_json:
                bad.append(f"{label}: json={got_json!r} want {want_json!r}")
    if want_err is not None and err != want_err:
        bad.append(f"{label}: err={err[:120]!r} want {want_err!r}")


# Differential verification against bash across line, byte, buffer-boundary, and pipefail cases.
for label, script in [
    ("yes | head -n 1", "yes | head -n 1"),
    ("yes | head -1", "yes | head -1"),
    ("yes | head (default 10)", "yes | head"),
    ("yes | head -n 0", "yes | head -n 0"),
    ("yes | head -n 5000 (past 8KiB BufReader)", "yes | head -n 5000"),
    ("yes | head -c 0", "yes | head -c 0"),
    ("yes | head -c 5", "yes | head -c 5"),
    ("yes | head -c 70000 (past 64KiB pipe)", "yes | head -c 70000"),
    ("yes | head -n 1 | wc -l", "yes | head -n 1 | wc -l"),
    ("yes | echo hi", "yes | echo hi"),
    ("yes | true", "yes | true"),
    ("head -c 0 /dev/zero", "head -c 0 /dev/zero"),
    ("head -c 16 /dev/zero", "head -c 16 /dev/zero"),
    ("head -c 70000 /dev/zero", "head -c 70000 /dev/zero"),
    ("head -c 16 < /dev/zero", "head -c 16 < /dev/zero"),
    ("cat /dev/zero | head -c 16", "cat /dev/zero | head -c 16"),
    ("cat /dev/zero | head -c 70000", "cat /dev/zero | head -c 70000"),
    ("echo hi < /dev/zero", "echo hi < /dev/zero"),
    ("pipefail yes | head -n 1", "set -o pipefail; yes | head -n 1"),
    ("pipefail cat /dev/zero | head -c 16", "set -o pipefail; cat /dev/zero | head -c 16"),
]:
    agree_bash(label, script)

# Non-deterministic /dev/urandom and Koa-specific table/error contracts.
check("head -c 16 /dev/urandom", "head -c 16 /dev/urandom", 0, want_len=16)
check("head -c 70000 /dev/urandom", "head -c 70000 /dev/urandom", 0, want_len=70000)
check("head -c 16 < /dev/urandom", "head -c 16 < /dev/urandom", 0, want_len=16)
check("cat /dev/urandom | head -c 16", "cat /dev/urandom | head -c 16", 0, want_len=16)
check("yes | head -r -n 1 -", "yes | head -r -n 1 -", 0, want_out=b"y\n")
check(
    "yes | head -n 1 - (table)",
    "yes | head -n 1 - | select file line text | to json",
    0,
    want_json=[{"file": "standard input", "line": 1, "text": "y"}],
)
check("yes | head -n abc (invalid)", "yes | head -n abc", 2, want_out=b"", want_err=None)
check("yes | first 1", "yes | first 1 | to json", 0, want_json=[{"line": "y"}])
check(
    "yes | first 3",
    "yes | first 3 | to json",
    0,
    want_json=[{"line": "y"}, {"line": "y"}, {"line": "y"}],
)
check("yes | first 0", "yes | first 0 | to json", 0, want_json=[])
check("echo hi < /nonexistent", "echo hi < /nonexistent", 1, want_out=b"", want_err=None)

# Piped shell stdin into koa -c 'head -n 1'
checked += 1
yes_proc = subprocess.Popen(["yes"], stdout=subprocess.PIPE)
try:
    koa_proc = subprocess.Popen(
        [koa, "-c", "head -n 1"],
        cwd=root,
        env=ENV,
        stdin=yes_proc.stdout,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        preexec_fn=cap_mem,
    )
    yes_proc.stdout.close()
    try:
        out, err = koa_proc.communicate(timeout=3)
        if koa_proc.returncode != 0 or out != b"y\n" or err != b"":
            bad.append(f"yes | koa -c head -n 1: rc={koa_proc.returncode} out={out!r} err={err!r}")
    except subprocess.TimeoutExpired:
        koa_proc.kill()
        bad.append("yes | koa -c head -n 1: TIMEOUT")
finally:
    yes_proc.kill()
    yes_proc.wait()

# FIFO read with head -n 2
fifo = os.path.join(root, "stream.fifo")
os.mkfifo(fifo)
stop_writer = threading.Event()


def feed_fifo():
    try:
        fd = os.open(fifo, os.O_WRONLY)
    except OSError:
        return
    try:
        i = 0
        while not stop_writer.is_set():
            os.write(fd, f"row-{i}\n".encode())
            i += 1
    except OSError:
        pass
    finally:
        os.close(fd)


writer = threading.Thread(target=feed_fifo, daemon=True)
writer.start()
check("head -r -n 2 fifo", f"head -r -n 2 {fifo}", 0, want_out=b"row-0\nrow-1\n")
stop_writer.set()
writer.join(timeout=2)

shutil.rmtree(root)
print(f"checked {checked} streaming pipeline cases (peak RSS {peak_rss} KiB)")
for line in bad:
    print(line)
sys.exit(1 if bad else 0)
