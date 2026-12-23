# Table pipelines and fusion

`ls`, `find`, `stat`, `ps`, `cat`, `grep` and `env` return tables, and `where`, `select`, `sort-by`, `first`, `last`, `skip`, `count` and `to` reshape them. Off a terminal a table turns into the text of its marked column; `ls -l`, `cat -n` and `stat FILE` print the GNU text there. `cat FILE | first|last|skip N` is fused into the read, so it touches only the lines it keeps.

## Sub-features

- `table-verbs` filters, sorts and projects columns.
- `table-text` writes the marked text column through a redirect, and every cell tab-separated once `select` has cleared the mark.
- `table-format` renders `to md`, `to csv` and `to compact`.
- `fusion-window` returns the same rows and the true line numbers as an unfused pipeline.
- `fusion-head` does the same for `head` and `tail` with a line count, at least 10 times faster than the unfused path.
- `fusion-speed` finishes a fused `first` on a 1,000,000-line file at least 10 times faster than the unfused path.

## How to get to it (user POV)

- Type a pipeline at the prompt, or give it to `koa -c`.
- `help` lists the commands with their columns, `help ls` shows one.

## Driving it with koactl

`python3 .omp/skills/verify-koa/koactl.py verify tables-fusion`. The fusion timings are in `steps.jsonl` as `elapsed_ms`.

## Gotchas

- Fusion needs `cat` with file operands and no options or redirections directly before `first`, `last`, `skip`, or `head` and `tail` with a line count (not `-c`); `where` or `select` in between stops it. The journey's control uses `where line > 0`.
- `skip N` still counts N lines from the start. `last` reads backwards from the end.
- The compact form separates cells with `¦`.
- A debug build is slower in absolute numbers; the check is a ratio.
