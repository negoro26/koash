#!/usr/bin/env python3
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = subprocess.run(
    ["git", "-C", HERE, "rev-parse", "--show-toplevel"], capture_output=True, text=True, check=True
).stdout.strip()
RUN = os.path.join(HERE, "run.sh")

BREAKS = {
    "match-tail": (
        "glob",
        "crates/shell-core/src/sys/pattern.rs",
        "return tokens[p..].iter().all(|token| matches!(token, Token::Star));",
        "return p >= tokens.len();",
    ),
    "lit-case-fold": (
        "glob",
        "crates/shell-core/src/sys/pattern.rs",
        "letter == c || (self.fold",
        "letter.eq_ignore_ascii_case(&c) || (self.fold",
    ),
    "fold-dropped": (
        "glob",
        "crates/shell-core/src/sys/pattern.rs",
        "self.fold = fold;",
        "self.fold = false;",
    ),
    "fold-lit": (
        "glob",
        "crates/shell-core/src/sys/pattern.rs",
        "letter.to_lowercase().eq(c.to_lowercase())",
        "letter.to_lowercase().eq(c.to_uppercase())",
    ),
    "tag-last-wins": (
        "glob",
        "crates/shell-core/src/sys/pattern.rs",
        "self.tag[state] = self.tag[state].min(tag);",
        "self.tag[state] = tag;",
    ),
    "probe-order": (
        "glob",
        "crates/shell-core/src/sys/pattern.rs",
        "probe(s, !longest, |end| self.matches(&s[..end]))",
        "probe(s, longest, |end| self.matches(&s[..end]))",
    ),
    "lean-find-tie": (
        "glob",
        "proofs/glob/Glob/Find.lean",
        "if t ≤ t0 then some (t, k) else some (t0, e0)",
        "if t < t0 then some (t, k) else some (t0, e0)",
    ),
    "lean-parse-negation": (
        "glob",
        "proofs/glob/Main.lean",
        'let neg := (w.drop 1).startsWith "1"',
        'let neg := (w.drop 1).startsWith "0"',
    ),
    "last-off-by-one": (
        "window",
        "crates/shell-builtins/src/builtins/common.rs",
        "return Ok(pos + at as u64 + 1);",
        "return Ok(pos + at as u64);",
    ),
    "skip-miscount": (
        "window",
        "crates/shell-builtins/src/builtins/cat.rs",
        "Ok((skip >= rows).then_some(rows))",
        "Ok((skip >= rows).then_some(rows.saturating_sub(1)))",
    ),
    "last-line-number": (
        "window",
        "crates/shell-builtins/src/builtins/cat.rs",
        "count_newlines(s, start)? + 1\n",
        "count_newlines(s, start)?\n",
    ),
    "lean-skip-boundary": (
        "window",
        "proofs/fusion/Fusion/Files.lean",
        "if 0 < s ∧ ls.length ≤ s then fusedSkip",
        "if 0 < s ∧ ls.length < s then fusedSkip",
    ),
    "grep-window-from": (
        "grep",
        "crates/shell-builtins/src/builtins/grep.rs",
        "if self.seen >= from {",
        "if self.seen > from {",
    ),
    "grep-dialect-G": (
        "grep",
        "crates/shell-builtins/src/fuse/grep_rule.rs",
        "'G' => plan.pattern.extended = false,",
        "'G' => plan.pattern.extended = true,",
    ),
    "lean-hit-line": (
        "grep",
        "proofs/fusion/Fusion/Grep.lean",
        "else hitsFrom p file (i + 1) ls",
        "else hitsFrom p file (i + 2) ls",
    ),
    "compound-where": (
        "late",
        "crates/shell-builtins/src/builtins/where_.rs",
        ".flatten()\n            .all(|clause| columns.contains(&clause.field))",
        ".flatten()\n            .take(1)\n            .all(|clause| columns.contains(&clause.field))",
    ),
    "lean-reads": (
        "late",
        "proofs/fusion/Fusion/Late.lean",
        "(∀ b, p (f b) = p' b) → Reads f (.filter p) (.filter p')",
        "True → Reads f (.filter p) (.filter p')",
    ),
}


def rebuild_lean(path: str) -> None:
    if path.startswith("proofs/"):
        project = os.path.join(ROOT, *path.split("/")[:2])
        command = f'export PATH="$HOME/.elan/bin:$PATH"; cd {project} && lake build'
        subprocess.run(["bash", "-c", command], capture_output=True, check=False)


def run_break(name: str) -> bool:
    check, path, old, new = BREAKS[name]
    full = os.path.join(ROOT, path)
    with open(full, "rb") as fh:
        original = fh.read()
    text = original.decode()
    if text.count(old) != 1:
        print(f"{name}: the text to break appears {text.count(old)} times in {path}; the code moved, rewrite this break", file=sys.stderr)
        return False
    with open(full, "wb") as fh:
        fh.write(text.replace(old, new).encode())
    try:
        result = subprocess.run([RUN, check], capture_output=True, text=True, check=False)
    finally:
        with open(full, "wb") as fh:
            fh.write(original)
        rebuild_lean(path)
    output = result.stdout + result.stderr
    if re.search(r"could not compile|error\[E", output):
        print(f"{name}: the broken code does not compile; rewrite this break", file=sys.stderr)
        return False
    caught = result.returncode != 0
    print(f"{name}: run.sh {check} {'CAUGHT' if caught else 'MISSED'} the break in {path}")
    if caught:
        evidence = re.compile(r"MISMATCH|panicked|assertion|left:|right:|FAIL|FAILED|^error:|logged failures|^\s+- (Glob|Fusion)\.")
        shown = [line for line in output.splitlines() if evidence.search(line)][:4]
        for line in shown:
            print(f"    {line.strip()[:200]}")
    return caught


def verify() -> int:
    stale = 0
    for name, (_, path, old, _) in BREAKS.items():
        with open(os.path.join(ROOT, path), encoding="utf-8") as fh:
            count = fh.read().count(old)
        if count != 1:
            print(f"FAIL: break {name}: its text appears {count} times in {path}; the code moved, rewrite BREAKS[{name!r}] from the new code", file=sys.stderr)
            stale += 1
    return 1 if stale else 0


def main() -> int:
    names = sys.argv[1:]
    if names == ["verify"]:
        return verify()
    if not names or names == ["list"]:
        for name, (check, path, _, _) in BREAKS.items():
            print(f"{name}\t{check}\t{path}")
        return 0
    everything = names == ["all"]
    if everything:
        names = list(BREAKS)
    unknown = [n for n in names if n not in BREAKS]
    if unknown:
        print(f"unknown break: {' '.join(unknown)}", file=sys.stderr)
        return 2
    missed = [n for n in names if not run_break(n)]
    if missed:
        print(f"missed or unusable: {' '.join(missed)}", file=sys.stderr)
        return 1
    if everything:
        subprocess.run([RUN, "stamp", "breaks"], check=True)
    return 0


sys.exit(main())
