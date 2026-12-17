import unicodedata

from verify_harness import *

WIDTHS = [40, 80, 120]
LONG = "an-extraordinarily-long-file-name-that-goes-on-and-on-and-on-forever-and-ever-amen.txt"
CJK = "日本語のとても長いファイル名がここにあります日本語のとても長いファイル名がここにあります.md"
EMOJI = "😀emoji-😀-name-😀-and-a-lot-more-😀-text-to-be-sure-it-is-cut-😀.txt"


def width(text):
    total = 0
    for ch in text:
        if unicodedata.category(ch) in ("Cc", "Cf", "Mn", "Me"):
            continue
        total += 2 if unicodedata.east_asian_width(ch) in ("W", "F") else 1
    return total


def on_tty(script, cols, cwd, env_extra=None):
    pid, fd = spawn([koa, "-c", script], cwd, env_extra, cols)
    out = drain(fd, 5, 30)
    reap(pid)
    return clean(out)


def on_split_tty(script, control_cols, stdout_cols, cwd):
    master, slave = os.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 50, stdout_cols, 0, 0))
    pid, fd = spawn([koa, "-c", script], cwd, cols=control_cols, stdout_fd=slave)
    os.close(slave)
    out = drain(master, 5, 30)
    reap(pid)
    os.close(master)
    os.close(fd)
    return clean(out)


def read_until(fd, buf, ready, limit=60):
    end = time.time() + limit
    while time.time() < end and not ready(buf):
        if select.select([fd], [], [], 0.5)[0]:
            try:
                chunk = os.read(fd, 65536)
            except OSError:
                break
            if not chunk:
                break
            buf += chunk
    return buf


def synced(fd, buf, line, mark):
    start = len(buf)
    os.write(fd, f"{line}; echo {mark}".encode() + b"\r")
    pattern = re.compile(rb"\n" + mark.encode() + rb"\r?\n")

    def done(data):
        found = pattern.search(data, start)
        return found is not None and b"koa> " in data[found.end() :]

    return read_until(fd, buf, done), start


def on_tty_repl(script, cols, cwd, env_extra=None, before=(), resize=None):
    pid, fd = spawn([koa], cwd, env_extra, cols)
    buf = read_until(fd, b"", lambda data: b"koa> " in data)
    for n, line in enumerate(before):
        buf, _ = synced(fd, buf, line, f"before{n}")
    if resize:
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 50, resize, 0, 0))
    buf, start = synced(fd, buf, script, "after")
    reap(pid)
    lines = clean(buf[start:]).split("\n")
    typed = max((i for i, line in enumerate(lines) if "koa>" in line and line.rstrip().endswith("echo after")), default=-1)
    return "\n".join(line for line in lines[typed + 1 :] if "koa>" not in line and line.strip() != "after")


def piped(script, cwd):
    return subprocess.run([koa, "-c", script], cwd=cwd, capture_output=True, text=True).stdout


def widest(text):
    return max((width(line) for line in text.split("\n")), default=0)


root = tempfile.mkdtemp()
for name in ("a.txt", "b.txt", LONG, CJK, EMOJI):
    open(os.path.join(root, name), "w").close()

grep_row = json.loads(piped("help grep | to json", root))[0]
flags = grep_row["flags"].split()
description_words = grep_row["description"].split()

for cols in WIDTHS:
    for script in ["help", "help grep", "ls", "ps", "env", "help | select command flags"]:
        out = on_tty(script, cols, root)
        expect(out.strip() != "", f"{cols} cols {script!r}: no output")
        expect(widest(out) <= cols, f"{cols} cols {script!r}: widest line is {widest(out)}")

    out = on_tty("help", cols, root)
    expect("description" in out.split("\n")[0], f"{cols} cols 'help': no description column")
    expect("--ignore-case" not in out, f"{cols} cols 'help': prints flags")
    expect("grep" in out and "sort" in out, f"{cols} cols 'help': commands missing")

    tokens = on_tty("help grep", cols, root).split()
    for word in [*flags, *description_words]:
        expect(word in tokens, f"{cols} cols 'help grep': {word!r} missing")

    out = on_tty("ls", cols, root)
    expect("…" in out, f"{cols} cols 'ls': no cut cell")
    expect("a.txt" in out and "b.txt" in out, f"{cols} cols 'ls': short names cut")
    expect(LONG not in out and CJK not in out, f"{cols} cols 'ls': long names not cut")

out = on_tty("ls", 120, root, {"COLUMNS": "60"})
expect(widest(out) <= 60, f"COLUMNS=60 on 120 cols: widest line is {widest(out)}")
out = on_tty("ls", 80, root, {"COLUMNS": "200"})
expect(80 < widest(out) <= 200 and LONG in out, f"COLUMNS=200 on 80 cols: widest line is {widest(out)}")

out = on_tty_repl("ls", 80, root)
expect("…" in out and widest(out) <= 80, f"repl at 80 cols: widest line is {widest(out)}")
out = on_tty_repl("help", 40, root)
expect("description" in out and widest(out) <= 40, f"repl at 40 cols: widest line is {widest(out)}")

out = on_tty("export COLUMNS=40; ls", 80, root)
expect(widest(out) <= 40 and "…" in out, f"export COLUMNS=40 in the session: widest line is {widest(out)}")
out = on_tty("COLUMNS=40 ls", 80, root)
expect(widest(out) <= 40 and "…" in out, f"COLUMNS=40 prefix: widest line is {widest(out)}")
out = on_tty("COLUMNS=40 ls", 80, root, {"COLUMNS": "100"})
expect(widest(out) <= 40, f"prefix COLUMNS over inherited 100: widest line is {widest(out)}")
out = on_tty_repl("ls", 80, root, {"COLUMNS": "100"})
expect(widest(out) <= 100 and widest(out) > 80, f"inherited COLUMNS=100 in the repl: widest line is {widest(out)}")
out = on_tty_repl("ls", 80, root, {"COLUMNS": "100"}, before=["unset COLUMNS"], resize=40)
expect(0 < widest(out) <= 40, f"unset COLUMNS then resize to 40: widest line is {widest(out)}")

out = on_split_tty("ls", 100, 40, root)
expect(0 < widest(out) <= 40 and "…" in out, f"stdout 40 cols, controlling terminal 100: widest line is {widest(out)}")
out = on_tty("ls", 0, root)
expect(0 < widest(out) <= 80 and "…" in out, f"terminal reporting 0 columns: widest line is {widest(out)}")

one = tempfile.mkdtemp()
open(os.path.join(one, CJK), "w").close()
for cols in [1, 2, 3, 5, 10]:
    for script, cwd in [("ls", root), ("ls", one), ("help grep", root), ("help", root)]:
        out = on_tty(script, cols, cwd)
        expect(out.strip() != "" and widest(out) <= cols, f"{cols} cols {script!r}: widest line is {widest(out)}")
    out = on_tty("ls", cols, root, {"TERM_PROGRAM": "Tern"})
    preview = re.sub(r"\x1b\]9001;.*?\x07", "", out)
    expect(widest(preview) <= cols, f"{cols} cols tern preview: widest line is {widest(preview)}")

out = piped("COLUMNS=40 ls", root)
expect(LONG in out and "…" not in out, "piped ls with COLUMNS=40 must not cut")
out = piped("help", root)
expect("--files-with-matches" in out and widest(out) > 200, "piped help must keep every flag")
out = piped("ls", root)
expect(LONG in out and CJK in out and "…" not in out, "piped ls must not cut")
expect(
    sorted(row["name"] for row in json.loads(piped("ls | to json", root)))
    == sorted(["a.txt", "b.txt", LONG, CJK, EMOJI]),
    "ls | to json lost a name",
)

dispose(root, one)
finish("checked {checked} terminal fit forms")
