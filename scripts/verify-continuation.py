#!/usr/bin/env python3
from verify_harness import *

cases = [
    (
        "a double-quoted python program over several lines",
        [b"python3 -c \"\rimport pathlib\rpathlib.Path('py.txt').write_text('ok')\r\"\r"],
        {"py.txt": "ok"},
    ),
    (
        "a quoted here-document keeps its body",
        [b"/bin/cat > here.txt <<'EOF'\rone\r  two $HOME\rEOF\r"],
        {"here.txt": "one\n  two $HOME\n"},
    ),
    (
        "a for loop split across lines",
        [b"for f in a b\rdo /usr/bin/touch loop-$f\rdone\r"],
        {"loop-a": "", "loop-b": ""},
    ),
    (
        "a pipeline that ends a line with |",
        [b"echo piped |\r/usr/bin/tee pipe.txt\r"],
        {"pipe.txt": "piped\n"},
    ),
    (
        "Ctrl-C drops the unfinished command",
        [b'/usr/bin/touch "dropped\r', b"\x03", b"/usr/bin/touch after-c\r"],
        {"after-c": ""},
    ),
    (
        "Ctrl-D on a continuation line reports the error and keeps the shell",
        [b"for x in a\r", b"\x04", b"/usr/bin/touch alive\r"],
        {"alive": ""},
    ),
]
for label, steps, want in cases:
    home = fixture()
    converse(home, steps)
    got = {name: open(os.path.join(home, name)).read() for name in sorted(os.listdir(home)) if not name.startswith(".")}
    expect(got == want, f"{label}: files {got!r}, expected {want!r}")
    dispose(home)
finish("checked {checked} continuation cases")
