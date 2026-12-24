#!/usr/bin/env python3
import hashlib
import os

from verify_harness import *

require_gnu("verify-gnu-bytes.py")

SYSTEM_DIRS = ("/usr/bin", "/bin")

INPUTS = {
    "lf": b"a\nb\n",
    "crlf": b"a\r\nb\r\n",
    "cr": b"a\rb\rc\r",
    "nonl": b"a\nb",
    "crlf-nonl": b"a\r\nb\r",
    "empty": b"",
    "blank": b"\n\n",
    "nul": b"a\x00b\nc\n",
    "nul-lead": b"\x00\x00\na\n",
    "bad-utf8": b"a\xff\xfe\nb\xc3\x28\n\xe2\x82",
    "utf16-bom": b"\xff\xfea\x00\n\x00",
    "bom": b"\xef\xbb\xbfa\nb\n",
    "long": b"a" * 300000 + b"\nb\n",
    "long-nonl": b"b\n" + b"a" * 300000,
    "mixed": b"a\r\nb\nc\r\nd",
    "binary": bytes(range(256)) * 8,
}
PARTNERS = ("lf", "nonl")

SINGLE = [
    "cat {f}",
    "cat < {f}",
    "head -n 1 {f}",
    "head -n 2 {f}",
    "head -n 100 {f}",
    "head -n 0 {f}",
    "head -c 3 {f}",
    "head -n 1 < {f}",
    "tail -n 1 {f}",
    "tail -n 2 {f}",
    "tail -n 100 {f}",
    "tail -n +2 {f}",
    "tail -c 3 {f}",
    "tail -n 1 < {f}",
    "grep a {f}",
    "grep -v a {f}",
    "grep -c a {f}",
    "grep -i A {f}",
    "grep 'a$' {f}",
    "grep '^$' {f}",
    "grep -e b -e c {f}",
    "grep a < {f}",
    "grep -n a {f}",
    "grep -nv a {f}",
    "grep -H a {f}",
    "grep -nH b {f}",
    "cat {f} | cat",
    "cat {f} | grep a",
    "cat {f} | grep -v a",
    "cat {f} | head -n 1",
    "cat {f} | tail -n 1",
    "cat {f} | head -c 3",
    "cat {f} | tail -c 3",
    "cat {f} | cat -",
    "cat {f} | head -n 1 -",
    "cat {f} | tail -n 1 -",
    "cat {f} | uniq",
    "cat {f} | tee sink",
    "head -n 2 {f} | cat",
    "tail -n 2 {f} | tail -n 1",
    "grep a <(cat {f})",
    "grep -c a <(cat {f})",
    "grep -v a <(cat {f})",
    "cat <(cat {f})",
    "cat <(cat {f}) | grep a",
    "cat <(cat {f}) | cat",
    "head -n 1 <(cat {f})",
    "cat {f} > fifo & grep a fifo",
    "cat {f} > fifo & grep -c a fifo",
    "cat {f} > fifo & cat fifo | grep a",
    "cat {f} > fifo & cat fifo",
]
PAIRED_PROCSUBST = [
    "grep a {f} <(cat {g})",
    "cat {f} <(cat {g}) | grep b",
]
BIG_BYTES = 1 << 20
PAST_GNU_BUFFERS = 3 << 20
BIG = {
    "big-nul-lead": b"\0" + b"abc\n" * (BIG_BYTES // 4),
    "big-nul-after-head": b"abc\n" * (PAST_GNU_BUFFERS // 4) + b"\0abc\n",
    "big-text": b"abc\n" * (BIG_BYTES // 4),
    "big-crlf": b"abc\r\n" * (BIG_BYTES // 5),
}
BIG_COMMANDS = [
    "grep -q a {big}",
    "grep -l a {big}",
    "grep -c a {big}",
    "grep a {big}",
    "grep -v a {big}",
    "cat {big} | grep -c a",
    "cat {big} | grep -q a",
    "grep a <(cat {big})",
]
PAIRED = [
    "cat {f} {g}",
    "cat {g} {f}",
    "cat {f} {g} {f}",
    "head -n 1 {f} {g}",
    "tail -n 1 {f} {g}",
    "head -q -n 1 {f} {g}",
    "tail -q -n 1 {f} {g}",
    "grep a {f} {g}",
    "grep -n a {f} {g}",
    "grep -c a {f} {g}",
    "cat {f} {g} | grep b",
    "cat {f} {g} | cat",
]

ENV = dict(scrubbed_environ(), LC_ALL="C", LANG="C")
for var in ("COLUMNS", "TERM_PROGRAM"):
    ENV.pop(var, None)

SINKS = ("stdout", "redirect", "pipe", "subst")


def system_path(name):
    for directory in SYSTEM_DIRS:
        candidate = os.path.join(directory, name)
        if os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return candidate
    return None


PROGRAMS = re.compile(r"(?<![\w./-])(cat|head|tail|grep|uniq|tee)(?=[ |;<>)]|$)")


def gnu_form(cmd):
    return PROGRAMS.sub(lambda m: system_path(m.group(0)), cmd)


def script_for(cmd, gnu):
    cmd = (gnu_form(cmd) if gnu else cmd) + " 2>/dev/null"
    return (
        f"{cmd}\n"
        f"echo $? > st-stdout\n"
        f"{cmd} > out-redirect\n"
        f"echo $? > st-redirect\n"
        f"{cmd} | /usr/bin/cat > out-pipe\n"
        f"echo $? > st-pipe\n"
        f"x=$({cmd})\n"
        f"printf '%s' \"$x\" > out-subst\n"
    )


def fixture():
    root = os.path.realpath(tempfile.mkdtemp())
    os.mkfifo(os.path.join(root, "fifo"))
    for name, data in INPUTS.items():
        with open(os.path.join(root, name), "wb") as fh:
            fh.write(data)
    return root


def run(argv, root):
    try:
        out = run_with_case_id(argv, root, ENV, timeout=20, capture_output=True, stdin=subprocess.DEVNULL)
    except subprocess.TimeoutExpired:
        return {key: b"<hung>" for key in ("stdout", "redirect", "pipe", "subst", "status-stdout", "status-redirect", "status-pipe")}
    got = {"stdout": FD_NAME.sub(b"/dev/fd/N", out.stdout)}
    for sink in ("redirect", "pipe", "subst"):
        got[sink] = read_back(root, f"out-{sink}")
    for sink in ("stdout", "redirect", "pipe"):
        got["status-" + sink] = read_back(root, f"st-{sink}").strip()
    return got


FD_NAME = re.compile(rb"/dev/fd/\d+")


def read_back(root, name):
    path = os.path.join(root, name)
    if not os.path.exists(path):
        return b"<missing>"
    with open(path, "rb") as fh:
        return FD_NAME.sub(b"/dev/fd/N", fh.read())


def show(data):
    if len(data) > 48:
        return f"{len(data)} bytes {data[:20]!r}..{data[-12:]!r} sha1 {hashlib.sha1(data).hexdigest()[:8]}"
    return repr(data)


# Shell variables hold UTF-8 text, so $( ) turns each invalid sequence into U+FFFD where bash keeps the bytes.
# Rows keep each file's lines apart: a file without a final newline does not fuse with the first line of
# the next one in `cat a b | grep`, as it does in the byte stream a GNU grep reads.


def judge(cmd, g, k, f, g_name):
    for sink in SINKS:
        want = g[sink]
        if sink == "subst":
            want = want.decode("utf-8", "replace").encode()
        if want != k[sink]:
            joins = cmd.endswith("| grep b") and g_name is not None and INPUTS[f] and not INPUTS[f].endswith(b"\n")
            reason = f"{sink}: gnu {show(g[sink])}, koa {show(k[sink])}"
            return reason, bool(joins) and sink == "stdout"
    for sink in ("stdout", "redirect", "pipe"):
        if g["status-" + sink] != k["status-" + sink]:
            return f"status of {sink}: gnu {g['status-' + sink]!r}, koa {k['status-' + sink]!r}", False
    return None, False


def drive(cmd, f, g_name=None):
    gnu_root, koa_root = fixture(), fixture()
    try:
        g = run(["bash", "-c", script_for(cmd, True)], gnu_root)
        k = run([koa, "-c", script_for(cmd, False)], koa_root)
    finally:
        dispose(gnu_root, koa_root)
    reason, allowed = judge(cmd, g, k, f, g_name)
    if reason and not allowed:
        bad.append(f"[{cmd.split()[0]}] {cmd!r} {reason}")


jobs = []
bigdir = tempfile.mkdtemp()
BIG_PATHS = {}
for name, data in BIG.items():
    BIG_PATHS[name] = os.path.join(bigdir, name)
    with open(BIG_PATHS[name], "wb") as fh:
        fh.write(data)
for name, path in BIG_PATHS.items():
    for template in BIG_COMMANDS:
        jobs.append((drive, template.format(big=path), "lf"))
for name in INPUTS:
    for template in SINGLE:
        jobs.append((drive, template.format(f=name), name))
    for partner in PARTNERS:
        for template in PAIRED + PAIRED_PROCSUBST:
            jobs.append((drive, template.format(f=name, g=partner), name, partner))


def binary_fixture():
    root = os.path.realpath(tempfile.mkdtemp())
    files = {}
    for i in range(1, 66):
        files[f"f{i:02d}"] = b"\0secret in 65\n" if i == 65 else f"secret in {i}\n".encode()
    files["deepnul"] = b"x\n" * 200000 + b"\0secret\n"
    long = bytearray(b"q" * 300000)
    long[100:102] = b"zz"
    long[280000] = 0
    files["longline"] = bytes(long) + b"\n"
    files["lastbuf"] = b"secret\n" + b"x\n" * 200000 + b"\0secret\n"
    for name, data in files.items():
        with open(os.path.join(root, name), "wb") as fh:
            fh.write(data)
    return root


def drive_bin(cmd):
    gnu_root, koa_root = binary_fixture(), binary_fixture()
    try:
        g = run(["bash", "-c", script_for(cmd, True)], gnu_root)
        k = run([koa, "-c", script_for(cmd, False)], koa_root)
    finally:
        dispose(gnu_root, koa_root)
    reason, _ = judge(cmd, g, k, "lf", None)
    if reason:
        bad.append(f"[binary] {cmd!r} {reason}")


for cmd in (
    "grep secret < deepnul",
    "cat deepnul | grep secret",
    "cat longline | grep zz",
    "grep zz longline",
    "grep secret lastbuf",
):
    jobs.append((drive_bin, cmd))


def drive_fused(cmd):
    gnu_root, koa_root = binary_fixture(), binary_fixture()
    try:
        g = run_with_case_id(["bash", "-c", gnu_form(cmd)], gnu_root, ENV, timeout=20, capture_output=True, stdin=subprocess.DEVNULL)
        k = run_with_case_id([koa, "-c", cmd], koa_root, ENV, timeout=20, capture_output=True, stdin=subprocess.DEVNULL)
        hung = False
    except subprocess.TimeoutExpired:
        hung = True
    dispose(gnu_root, koa_root)
    if hung:
        bad.append(f"[fused] {cmd!r} hung")
    elif g.stdout != k.stdout:
        bad.append(f"[fused] {cmd!r} stdout: gnu {show(g.stdout)}, koa {show(k.stdout)}")


def drive_fd_limit():
    gnu_root, koa_root = fixture(), fixture()
    try:
        for root in (gnu_root, koa_root):
            for i in range(2000):
                with open(os.path.join(root, f"h{i:04d}"), "wb") as fh:
                    fh.write(b"hello world\n")
        gnu = run_with_case_id(
            ["bash", "-c", "ulimit -n 256; " + gnu_form("cat h* | grep hello")],
            gnu_root, ENV, timeout=60, capture_output=True, stdin=subprocess.DEVNULL)
        k = run_with_case_id(
            ["bash", "-c", 'ulimit -n 256; exec "$0" -c "$1"', koa, "cat h* | grep hello"],
            koa_root, ENV, timeout=60, capture_output=True, stdin=subprocess.DEVNULL)
        hung = False
    except subprocess.TimeoutExpired:
        hung = True
    dispose(gnu_root, koa_root)
    if hung:
        bad.append("[fd] fused grep under ulimit -n 256 hung")
    elif gnu.stdout != k.stdout:
        bad.append(f"[fd] fused grep under ulimit -n 256: gnu {len(gnu.stdout.splitlines())} lines, koa {len(k.stdout.splitlines())} lines")
    elif gnu.returncode != k.returncode:
        bad.append(f"[fd] fused grep under ulimit -n 256: status gnu {gnu.returncode}, koa {k.returncode}")

# The fused 65-operand case lives in bytes.txt: GNU's own output there depends on
# pipe-read timing (0, partial and full pre-NUL output all occur); bytes.txt pins the
# full pre-NUL output, one of GNU's outputs. The long-line shape is deterministic.
jobs.append((drive_fused, "cat longline | grep zz"))
jobs.append((drive_fd_limit,))


def attempt(job):
    bad.clear()
    drive_one, *args = job
    drive_one(*args)
    return list(bad)


bad = [line for lines in parallel(attempt, jobs) for line in lines]
shutil.rmtree(bigdir, ignore_errors=True)
sys.modules["verify_harness"].bad = bad
finish(f"checked {len(jobs)} commands on {len(INPUTS)} inputs through stdout, a redirect, a pipe and $( ) against the system programs", limit=None, width=330)
