#!/usr/bin/env python3
from verify_harness import *

cases = [
    (
        "a double-quoted python program over several lines",
        [(b"python3 -c \"\rimport pathlib\rpathlib.Path('py.txt').write_text('ok')\r\"\r", 2.0)],
        {"py.txt": "ok"},
    ),
    (
        "a quoted here-document keeps its body",
        [(b"/bin/cat > here.txt <<'EOF'\rone\r  two $HOME\rEOF\r", 1.5)],
        {"here.txt": "one\n  two $HOME\n"},
    ),
    (
        "a for loop split across lines",
        [(b"for f in a b\rdo /usr/bin/touch loop-$f\rdone\r", 1.5)],
        {"loop-a": "", "loop-b": ""},
    ),
    (
        "a pipeline that ends a line with |",
        [(b"echo piped |\r/usr/bin/tee pipe.txt\r", 1.5)],
        {"pipe.txt": "piped\n"},
    ),
    (
        "Ctrl-C drops the unfinished command",
        [(b'/usr/bin/touch "dropped\r', 0.5), (b"\x03", 0.5), (b"/usr/bin/touch after-c\r", 1.0)],
        {"after-c": ""},
    ),
    (
        "Ctrl-D on a continuation line reports the error and keeps the shell",
        [(b"for x in a\r", 0.5), (b"\x04", 0.5), (b"/usr/bin/touch alive\r", 1.0)],
        {"alive": ""},
    ),
]
for label, steps, want in cases:
    home = fixture()
    repl(home, steps)
    got = {name: open(os.path.join(home, name)).read() for name in sorted(os.listdir(home)) if not name.startswith(".")}
    expect(got == want, f"{label}: files {got!r}, expected {want!r}")
    dispose(home)
finish("checked {checked} continuation cases")
