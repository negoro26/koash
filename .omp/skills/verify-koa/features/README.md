# koa verification map

This directory is the maintained source for verifying what a user of `koa` sees. Read this index, then the feature file that matches the change.

## Baseline preconditions

- `python3 .omp/skills/verify-koa/koactl.py doctor` exits 0 for the binary under test.
- Every journey starts from `R=$($KC new --id)`: an empty scratch directory used as the working directory and `HOME` of every koa started by the run. `KC` and `R` are defined in SKILL.md.
- A journey seeds its own files with `$KC sh $R ...` (real bash) and reads the result back with bash or coreutils, never only through koa.
- The environment of every drive holds no `KOA_*` variable except the ones a journey passes with `--env`.
- Never drive a koa you did not start in this run.

## Driving conventions

- Quote each koa command string literally. koa parses the whole `-c` text before it runs anything, so one `koa -c` is one parse.
- One `koa -c` is one process: its undo ledger and variables die with it. Anything that spans two commands goes through `rpc`, where a session lives until the helper exits.
- Table output off a terminal is text. End a pipeline in `to json` or `to compact` to see columns, or `| to json` for a stable machine-readable proof.
- `--expect TEXT` fails the step (exit 1) when `TEXT` is absent from the output. `--expect-exit N` states the exit code a deliberate failure must have.
- Label every step. The label names the artifact and the line in `steps.jsonl`.

## Proof and skip reporting

- Capture the command, stdout, stderr, exit code, and for rpc the request and every event. The helper records all of them in `steps.jsonl`.
- Prove a write with a second view that does not go through the feature: `cat`, `ls -l`, `stat` run with `$KC sh`.
- Prove a refusal twice: the refusal message, and the unchanged file.
- Report an unreachable journey with the failing command and the precondition that was missing (for example Landlock ABI below 3). Do not report it as verified through another path.

## Feature entry contract

Each feature file starts with an H1 and one paragraph of user-visible behavior, then four H2 sections in this order: `Sub-features`, `How to get to it (user POV)`, `Driving it with koactl`, `Gotchas`.

## Features

- [Hashline cat and patch](./hashline.md): line hashes from `cat`, hash-checked `patch`, stale-anchor refusal.
- [Undo and redo](./undo-redo.md): `undo`, `redo`, `tx-log`, `rollback`, opaque programs, undo across RPC execs.
- [RPC exec under a policy](./rpc-policy.md): `writable_paths`, `dry_run`, the session ceiling, Landlock on external programs.
- [Table pipelines and fusion](./tables-fusion.md): table verbs, the text form, and `cat | first/last/skip` windows.
- [Interactive prompt](./prompt.md): the PTY line editor, autosuggest, colored command names, Tab completion.
