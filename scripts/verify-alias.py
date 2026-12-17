#!/usr/bin/env python3
from verify_harness import *

RC_FILES = {
    "comment line ending in a backslash": "# note \\\necho after-comment\n",
    "comment after a command ending in a backslash": "echo a # note \\\necho after-inline\n",
    "real continuation": "echo one \\\ntwo\n",
    "backslash inside single quotes": "echo 'q\\'\necho after-single\n",
    "continuation inside double quotes": "echo \"d\\\ne\"\n",
    "hash inside a word": "echo a#b \\\nc\n",
    "comment line inside a continued command": "echo one \\\n# two\necho three\n",
    "alias on a line ending in an escaped backslash": "alias q='echo Q' \\\\\nq after\n",
}



for name, text in RC_FILES.items():
    root = fixture()
    rc = os.path.join(root, "rc")
    with open(rc, "w") as fh:
        fh.write(text)
    want = subprocess.run(["bash", "-O", "expand_aliases", "-c", f"source {rc}"], cwd=root, capture_output=True, text=True).stdout.split("\n")[:-1]
    shown = repl(root, [], {"KOA_RC": rc, "TERM": "dumb"}, settle=1.5).split("koa>")[0].strip().splitlines()
    got = [line for line in shown if line.strip() != os.path.basename(root) and not line.startswith("koa: ")]
    expect(got == want, f"rc file, {name}: bash {want!r}, koa {got!r}")
    dispose(root)
finish("checked {checked} alias startup files against bash")
