#!/usr/bin/env python3
from verify_harness import *

RIGHT = b"\x1b[C"
END = b"\x1b[F"
CTRL_E = b"\x05"
ALT_F = b"\x1bf"
TAB = b"\t"
GHOST = "\x1b[90m"
GREEN = "\x1b[32m"
RED = "\x1b[31m"


def run_pty(steps):
    home = tempfile.mkdtemp()
    buf = converse(home, steps, {"TERM": "xterm", "HISTFILE": "/dev/null"}, [koa, "--norc"])
    files = {}
    for name in os.listdir(home):
        path = os.path.join(home, name)
        if os.path.isfile(path):
            with open(path, "rb") as f:
                files[name] = f.read()
    shutil.rmtree(home, ignore_errors=True)
    return files, bytes(buf).decode("utf-8", "replace")


def case(label, steps, check):
    files, raw = run_pty(steps)
    problem = check(files, raw)
    if problem:
        bad.append(f"{label}: {problem}")


def wrote(name, want):
    return lambda files, raw: None if files.get(name) == want else f"{name}={files.get(name)!r}, want {want!r}"


def absent(name):
    return lambda files, raw: None if name not in files else f"{name} exists: {files[name]!r}"


def both(*checks):
    def run(files, raw):
        for check in checks:
            problem = check(files, raw)
            if problem:
                return problem
        return None

    return run


def shows(text):
    return lambda files, raw: None if text in raw else f"{text!r} was not drawn"


def hides(text):
    return lambda files, raw: None if text not in raw else f"{text!r} was drawn"


HISTORY = [
    b"echo hello_fish > m1\r",
    b"rm m1\r",
    b"echo hello_",
]

case("Right accepts the whole suggestion", [*HISTORY, RIGHT + b"\r"],
     both(wrote("m1", b"hello_fish\n"), shows(f"{GHOST}fish > m1\x1b[0m")))
case("End accepts the whole suggestion", [*HISTORY, END + b"\r"], wrote("m1", b"hello_fish\n"))
case("Ctrl-E accepts the whole suggestion", [*HISTORY, CTRL_E + b"\r"], wrote("m1", b"hello_fish\n"))
case("Enter does not run unaccepted ghost text", [*HISTORY, b"\r"], absent("m1"))
case("Alt-F accepts one word",
     [b"echo alpha beta > m3\r", b"rm m3\r", b"echo al", ALT_F + b" > m3\r"],
     wrote("m3", b"alpha\n"))
case("the most recent matching line is suggested",
     [b"echo pick_a > m4\r", b"echo pick_b > m4\r", b"rm m4\r", b"echo pick_",
      RIGHT + b"\r"],
     wrote("m4", b"pick_b\n"))
case("an empty line has no suggestion",
     [b"echo hello_empty > m5\r", b"\r"], hides(f"{GHOST}echo hello_empty"))

case("an undefined name is red",
     [b"kzqalias"], both(shows(f"{RED}kzqalias"), hides(f"{GREEN}kzqalias")))
case("an alias is green",
     [b"alias kzqalias='echo ran'\r", b"kzqalias > m6\r"],
     both(shows(f"{GREEN}kzqalias"), wrote("m6", b"ran\n")))
case("Tab completes an alias name",
     [b"alias zzalias='echo tab_ran > m7'\r", b"zzal" + TAB + b"\r"], wrote("m7", b"tab_ran\n"))
case("Tab does not invent an alias name", [b"zzal" + TAB], hides("zzalias"))

SEED = b"echo x > seed_col\r"
case("Tab completes a column after select", [SEED, b"ls | select na" + TAB + b" > m8\r"],
     lambda files, raw: None if b"seed_col" in files.get("m8", b"") else f"m8={files.get('m8')!r}")
case("Tab completes a column after sort-by",
     [b"echo x > aaa_col\r", b"echo x > zzz_col\r",
      b"ls | sort-by --desc na" + TAB + b" | select name > m9\r"],
     wrote("m9", b"zzz_col\naaa_col\n"))
case("Tab completes a column after where",
     [SEED, b"ls | where na" + TAB + b" == seed_col | select name > m10\r"],
     lambda files, raw: None if b"seed_col" in files.get("m10", b"") else f"m10={files.get('m10')!r}")

finish("checked 14 interactive suggestion, alias and column completion cases in a pty")
