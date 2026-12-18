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
    "cat {f} > fifo & grep a fifo; wait",
    "cat {f} > fifo & grep -c a fifo; wait",
    "cat {f} > fifo & cat fifo | grep a; wait",
    "cat {f} > fifo & cat fifo; wait",
]
PAIRED_PROCSUBST = [
    "grep a {f} <(cat {g})",
    "cat {f} <(cat {g}) | grep b",
]
BIG_BYTES = 3 << 20
BIG = {
    "big-nul-lead": b"\0" + b"abc\n" * (BIG_BYTES // 4),
    "big-nul-after-head": b"abc\n" * (BIG_BYTES // 4) + b"\0abc\n",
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


total = 0
bigdir = tempfile.mkdtemp()
BIG_PATHS = {}
for name, data in BIG.items():
    BIG_PATHS[name] = os.path.join(bigdir, name)
    with open(BIG_PATHS[name], "wb") as fh:
        fh.write(data)
for name, path in BIG_PATHS.items():
    for template in BIG_COMMANDS:
        if name == "big-nul-after-head" and not any(flag in template for flag in (" -q", " -l", " -c")):
            continue
        total += 1
        drive(template.format(big=path), "lf")
shutil.rmtree(bigdir, ignore_errors=True)
for name in INPUTS:
    for template in SINGLE:
        total += 1
        drive(template.format(f=name), name)
    for partner in PARTNERS:
        for template in PAIRED:
            total += 1
            drive(template.format(f=name, g=partner), name, partner)
        for template in PAIRED_PROCSUBST:
            total += 1
            drive(template.format(f=name, g=partner), name, partner)

finish(f"checked {total} commands on {len(INPUTS)} inputs through stdout, a redirect, a pipe and $( ) against the system programs", limit=None, width=330)
