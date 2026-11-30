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
ENV = {"PATH": os.environ["PATH"], "LC_ALL": "C.UTF-8", "HOME": "/nonexistent"}
MEM_CAP = 512 * 1024 * 1024


def cap_mem():
    resource.setrlimit(resource.RLIMIT_AS, (MEM_CAP, MEM_CAP))


def run(script, cwd, data=None, timeout=3):
    start = time.monotonic()
    try:
        out = subprocess.run(
            [koa, "-c", script],
            cwd=cwd,
            env=ENV,
            input=data,
            capture_output=True,
            timeout=timeout,
            preexec_fn=cap_mem,
        )
        return out.returncode, out.stdout, out.stderr, time.monotonic() - start
    except subprocess.TimeoutExpired:
        return -1, b"", b"TIMEOUT", time.monotonic() - start


def run_bash(script, cwd):
    out = subprocess.run(
        ["bash", "-c", script],
        cwd=cwd,
        env=ENV,
        capture_output=True,
        timeout=3,
        preexec_fn=cap_mem,
    )
    return out.returncode, out.stdout, out.stderr


root = tempfile.mkdtemp()
bad = []
checked = 0


def check(label, script, want_rc, want_out=None, want_len=None, want_json=None, want_err=b""):
    global checked
    checked += 1
    rc, out, err, elapsed = run(script, root)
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


check("yes | head -n 1", "yes | head -n 1", 0, want_out=b"y\n")
check("yes | head -1", "yes | head -1", 0, want_out=b"y\n")
check("yes | head (default 10)", "yes | head", 0, want_out=b"y\n" * 10)
check("yes | head -n 0", "yes | head -n 0", 0, want_out=b"")
check("yes | head -c 5", "yes | head -c 5", 0, want_out=b"y\ny\ny")
check("yes | head -c 0", "yes | head -c 0", 0, want_out=b"")
check("yes | head -r -n 1 -", "yes | head -r -n 1 -", 0, want_out=b"y\n")
check("yes | head -n 1 - (table)", "yes | head -n 1 - | select file line text | to json", 0, want_json=[{"file": "standard input", "line": 1, "text": "y"}])
check("yes | head -n abc (invalid)", "yes | head -n abc", 2, want_out=b"", want_err=None)
check("yes | first 1", "yes | first 1 | to json", 0, want_json=[{"line": "y"}])
check("yes | first 3", "yes | first 3 | to json", 0, want_json=[{"line": "y"}, {"line": "y"}, {"line": "y"}])
check("yes | first 0", "yes | first 0 | to json", 0, want_json=[])
check("yes | echo hi", "yes | echo hi", 0, want_out=b"hi\n")
check("yes | true", "yes | true", 0, want_out=b"")
check("head -c 16 /dev/urandom", "head -c 16 /dev/urandom", 0, want_len=16)
check("head -c 16 /dev/zero", "head -c 16 /dev/zero", 0, want_out=b"\x00" * 16)
check("head -c 16 < /dev/urandom", "head -c 16 < /dev/urandom", 0, want_len=16)
check("head -c 16 < /dev/zero", "head -c 16 < /dev/zero", 0, want_out=b"\x00" * 16)
check("cat /dev/urandom | head -c 16", "cat /dev/urandom | head -c 16", 0, want_len=16)
check("cat /dev/zero | head -c 16", "cat /dev/zero | head -c 16", 0, want_out=b"\x00" * 16)
check("echo hi < /dev/zero", "echo hi < /dev/zero", 0, want_out=b"hi\n")
check("echo hi < /nonexistent", "echo hi < /nonexistent", 1, want_out=b"", want_err=None)

b_rc, b_out, b_err = run_bash("set -o pipefail; yes | head -n 1", root)
check("pipefail yes | head -n 1", "set -o pipefail; yes | head -n 1", b_rc, want_out=b_out, want_err=b_err)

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
check("head -n 2 fifo", f"head -r -n 2 {fifo}", 0, want_out=b"row-0\nrow-1\n")
stop_writer.set()
writer.join(timeout=2)

shutil.rmtree(root)
print(f"checked {checked} streaming pipeline cases")
for line in bad:
    print(line)
sys.exit(1 if bad else 0)
