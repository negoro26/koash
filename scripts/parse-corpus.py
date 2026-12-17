#!/usr/bin/env python3
"""Measure koa's parser against real-world shell code.

Collects every file under the corpus roots whose shebang names bash or sh,
plus every file under --include directories (scripts/posix-cases carries no
shebang), skipping files over --max-size and deduping by content hash, then
syntax-checks each with `bash -n FILE` and parses each with the parser
command from --parser, invoked as: PARSER FILE (exit 0 = parsed).
Optionally --batch-parser CMD is invoked once per chunk of paths with the
paths as arguments; it must print one TSV line per file, OK as `path, OK,
us` and ERR as `path, ERR, code, line, col, us, ...`, with us the
in-process parse microseconds. Nothing is ever executed: `bash -n` and the
parser only read the files.

Results are written as TSV to --out and a summary is printed: counts,
failures grouped by error code with two minimal excerpts each, split into
(a) constructs CONTRACT.md lists as unsupported and (b) real gaps.
"""

import argparse
import concurrent.futures
import hashlib
import os
import re
import shlex
import subprocess
import sys
import time

DEFAULT_ROOTS = [
    "/usr/bin",
    "/usr/lib",
    "/usr/share",
    "/etc",
    os.path.expanduser("~/.local"),
    os.path.expanduser("~/Projects"),
    os.path.expanduser("~/dev"),
]
SHELLS = {"bash", "sh"}
MAX_SIZE = 1024 * 1024
BASH_TIMEOUT = 20
PARSER_TIMEOUT = 20
BATCH_TIMEOUT = 300
CHUNK = 200
CODE_RE = re.compile(r"\((E_[A-Z0-9_]+)\)|\b(E_[A-Z0-9_]+)\b")
LINECOL_RE = re.compile(r":(\d+):(\d+):")
EXPECTED_MESSAGE = re.compile(r"extglob|coproc")
EXPECTED_WORD = re.compile(r"\b(select|coproc)\b")


def interpreter_name(head):
    if not head.startswith(b"#!"):
        return None
    first = head[2:].split(b"\n", 1)[0].decode("utf-8", "replace").strip()
    parts = first.split()
    if not parts:
        return None
    base = os.path.basename(parts[0])
    if base == "env":
        for tok in parts[1:]:
            if not tok.startswith("-"):
                base = os.path.basename(tok)
                break
    return base


def collect(roots, include, max_size):
    found = []
    sources = [(root, True) for root in roots]
    sources += [(directory, False) for directory in include]
    for source, filtered in sources:
        if not os.path.isdir(source):
            print(f"root missing: {source}", file=sys.stderr)
            continue
        for dirpath, dirnames, filenames in os.walk(source):
            dirnames.sort()
            filenames.sort()
            for name in filenames:
                path = os.path.join(dirpath, name)
                try:
                    if not os.path.isfile(path):
                        continue
                    size = os.path.getsize(path)
                    if size > max_size:
                        continue
                    if filtered:
                        with open(path, "rb") as handle:
                            head = handle.read(4096)
                        if interpreter_name(head) not in SHELLS:
                            continue
                    with open(path, "rb") as handle:
                        data = handle.read()
                except OSError:
                    continue
                found.append((path, size, data))
    seen = set()
    corpus = []
    dupes = 0
    for path, size, data in sorted(found, key=lambda item: item[0]):
        digest = hashlib.sha256(data).hexdigest()
        if digest in seen:
            dupes += 1
            continue
        seen.add(digest)
        corpus.append({"path": path, "size": size})
    return corpus, dupes


def bash_check(path):
    try:
        proc = subprocess.run(
            ["bash", "-n", path], capture_output=True, timeout=BASH_TIMEOUT
        )
    except subprocess.TimeoutExpired:
        return "TIMEOUT", ""
    if proc.returncode == 0:
        return "VALID", ""
    note = proc.stderr.decode("utf-8", "replace").strip()
    return "INVALID", note.splitlines()[0] if note else ""


def extract_error(out):
    code = line = col = ""
    for raw in out.splitlines():
        fields = raw.split("\t")
        for index, field in enumerate(fields):
            if re.fullmatch(r"E_[A-Z0-9_]+", field.strip()):
                code = field.strip()
                if (
                    index + 2 < len(fields)
                    and fields[index + 1].isdigit()
                    and fields[index + 2].isdigit()
                ):
                    line, col = fields[index + 1], fields[index + 2]
                break
        if code:
            break
    if not code:
        match = CODE_RE.search(out)
        if match:
            code = match.group(1) or match.group(2)
        match = LINECOL_RE.search(out)
        if match:
            line, col = match.group(1), match.group(2)
    return code or "UNKNOWN", line, col


def parser_check(cmd, path):
    started = time.monotonic()
    try:
        proc = subprocess.run(
            cmd + [path], capture_output=True, timeout=PARSER_TIMEOUT
        )
    except subprocess.TimeoutExpired:
        return "TIMEOUT", "", "", "", 0.0, ""
    wall = time.monotonic() - started
    out = (proc.stdout + proc.stderr).decode("utf-8", "replace")
    if proc.returncode == 0:
        return "OK", "", "", "", wall, ""
    code, line, col = extract_error(out)
    note = out.strip().splitlines()[0] if out.strip() else ""
    return "FAIL", code, line, col, wall, note


def batch_timing(cmd, paths):
    timings = {}
    for start in range(0, len(paths), CHUNK):
        chunk = paths[start : start + CHUNK]
        proc = subprocess.run(
            cmd + chunk, capture_output=True, timeout=BATCH_TIMEOUT
        )
        for raw in proc.stdout.decode("utf-8", "replace").splitlines():
            fields = raw.split("\t")
            if len(fields) < 3 or fields[1] not in ("OK", "ERR"):
                continue
            micros = 2 if fields[1] == "OK" else 5
            if len(fields) > micros and fields[micros].isdigit():
                timings[fields[0]] = int(fields[micros])
    return timings


def excerpt(path, line):
    try:
        with open(path, "rb") as handle:
            lines = handle.read().decode("utf-8", "replace").splitlines()
    except OSError:
        return ""
    if line.isdigit():
        index = int(line) - 1
        if 0 <= index < len(lines) and lines[index].strip():
            return lines[index].strip()[:240]
        for back in range(index - 1, max(-2, index - 6), -1):
            if 0 <= back < len(lines) and lines[back].strip():
                return lines[back].strip()[:240]
        return ""
    return lines[0].strip()[:240] if lines else ""


def is_expected(note, text):
    return bool(EXPECTED_MESSAGE.search(note) or EXPECTED_WORD.search(text))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--parser", help="command invoked per file: PARSER FILE")
    parser.add_argument(
        "--batch-parser",
        help="command invoked per chunk of paths, printing TSV with per-file microseconds",
    )
    parser.add_argument("--roots", nargs="*", default=DEFAULT_ROOTS)
    parser.add_argument(
        "--include",
        nargs="*",
        default=[],
        help="directories collected unconditionally, without the shebang filter",
    )
    parser.add_argument("--max-size", type=int, default=MAX_SIZE)
    parser.add_argument("--jobs", type=int, default=8)
    parser.add_argument("--limit", type=int, default=0)
    parser.add_argument("--out", default="parse-corpus-results.tsv")
    args = parser.parse_args()

    roots = list(args.roots)
    include = list(args.include)
    own_cases = os.path.join(
        os.path.dirname(os.path.abspath(__file__)), "posix-cases"
    )
    if os.path.isdir(own_cases) and own_cases not in include:
        include.append(own_cases)

    corpus, dupes = collect(roots, include, args.max_size)
    if args.limit:
        corpus = corpus[: args.limit]
    total_bytes = sum(entry["size"] for entry in corpus)
    print(
        f"corpus: {len(corpus)} files, {total_bytes / 1e6:.1f} MB "
        f"({dupes} duplicates skipped)"
    )

    paths = [entry["path"] for entry in corpus]
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
        bash_results = dict(zip(paths, pool.map(bash_check, paths)))
    for entry in corpus:
        entry["bash"], entry["bashnote"] = bash_results[entry["path"]]

    if args.parser:
        cmd = shlex.split(args.parser)
        with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
            results = list(pool.map(lambda p: parser_check(cmd, p), paths))
        for entry, result in zip(corpus, results):
            (
                entry["koa"],
                entry["code"],
                entry["line"],
                entry["col"],
                entry["wall"],
                entry["note"],
            ) = result

    timings = {}
    if args.batch_parser:
        timings = batch_timing(
            shlex.split(args.batch_parser), paths
        )
    for entry in corpus:
        entry["us"] = timings.get(entry["path"], "")

    columns = [
        "path",
        "size",
        "bash",
        "bashnote",
        "koa",
        "code",
        "line",
        "col",
        "us",
        "wall",
        "note",
    ]
    with open(args.out, "w", encoding="utf-8") as out:
        out.write("\t".join(columns) + "\n")
        for entry in corpus:
            row = [entry.get(column, "") for column in columns]
            cleaned = [
                str(field).replace("\t", " ").replace("\n", " ") for field in row
            ]
            out.write("\t".join(cleaned) + "\n")

    valid = [entry for entry in corpus if entry["bash"] == "VALID"]
    invalid = [entry for entry in corpus if entry["bash"] == "INVALID"]
    timeouts = [entry for entry in corpus if entry["bash"] == "TIMEOUT"]
    print(
        f"bash -n: {len(valid)} valid, {len(invalid)} invalid, "
        f"{len(timeouts)} timeout"
    )

    if args.parser:
        ok = [entry for entry in valid if entry.get("koa") == "OK"]
        fail = [entry for entry in valid if entry.get("koa") == "FAIL"]
        skipped = len(valid) - len(ok) - len(fail)
        print(
            f"koa among bash-valid: {len(ok)} parse, {len(fail)} fail"
            + (f", {skipped} skipped/timeout" if skipped else "")
        )

        expected = []
        gaps = []
        for entry in fail:
            text = excerpt(entry["path"], entry.get("line", ""))
            entry["excerpt"] = text
            (expected if is_expected(entry.get("note", ""), text) else gaps).append(entry)

        def groups(entries):
            result = {}
            for entry in entries:
                result.setdefault(entry["code"], []).append(entry)
            return result

        sections = [
            ("(a) expected (CONTRACT.md unsupported)", expected),
            ("(b) real gaps", gaps),
        ]
        for label, entries in sections:
            print(f"\n{label}: {len(entries)} files")
            for code, members in sorted(
                groups(entries).items(), key=lambda item: -len(item[1])
            ):
                print(f"  {code}: {len(members)}")
                for entry in members[:2]:
                    where = f"{entry['path']}:{entry.get('line') or '?'}"
                    print(f"    {where}: {entry.get('excerpt', '')}")

    timed = [(entry["us"], entry) for entry in corpus if entry.get("us") != ""]
    if timed:
        us_sum = sum(micro for micro, _ in timed)
        timed_bytes = sum(entry["size"] for _, entry in timed)
        slowest_micro, slowest = max(timed, key=lambda item: item[0])
        print(
            f"slowest parse: {slowest['path']} "
            f"{slowest_micro / 1000:.1f} ms (in-process)"
        )
        print(
            f"throughput: {timed_bytes / (us_sum / 1e6) / 1e6:.1f} MB/s "
            f"(in-process, {len(timed)} files)"
        )
    if args.parser:
        wall_sum = sum(
            entry.get("wall", 0.0) for entry in corpus if entry.get("wall")
        )
        if wall_sum:
            print(
                f"wall throughput: {total_bytes / wall_sum / 1e6:.1f} MB/s "
                f"(incl. process spawn, {wall_sum:.1f} s total)"
            )
    print(f"results: {args.out}")


if __name__ == "__main__":
    main()