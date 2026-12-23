# Exit statuses, pipes and patterns

koa reports failures the way bash does: a builtin that writes into a closed pipe ends its stage with status 141, a builtin whose output cannot be written reports the error and fails with 1 (`grep` and `ls` with 2, like GNU), and `nocasematch` folds literals and ranges. Each check except the `grep` and `cat` ones runs the same script in bash and in koa and compares their stdout.

## Sub-features

- `pipe-sigpipe` ends a builtin loop feeding `head -1` with status 141 in `PIPESTATUS`, as bash does.
- `pipe-write-error` reports a write error to `/dev/full` and sets status 1.
- `pipe-nocasematch` folds `[[ ABC == abc ]]` and `case` under `shopt -s nocasematch` leaves POSIX classes such as `[[:lower:]]` unfolded, and stops folding after `shopt -u`.
- `pipe-failed-stage` reports one error for a stage whose words fail to expand, and the pipeline goes on.
- `pipe-grep-error` names an invalid regular expression as the user wrote it, with `E_GREP` and status 2.
- `pipe-grep-conflict` refuses two different ones of `-E`, `-F`, `-G` and `-P` with status 2.
- `pipe-cat-stream` passes a 100 MB file from `cat` to the next command within 50 MB of memory, and lets `yes | cat | head` end.
- `pipe-cat-same-file` keeps `cat F | head -n 3 > F` correct; bash empties the file first.

## How to get to it (user POV)

- Pipelines and redirections in the prompt, `koa -c` or a script; `shopt -s nocasematch`; `grep PATTERN FILE`.

## Driving it with koactl

`python3 .omp/skills/verify-koa/koactl.py verify status-and-pipes`. Broader bash comparisons live in `scripts/posix-cases/` and `scripts/verify-posix.py`.

## Gotchas

- `cat` streams files of 1 MB or more in total. It reads them whole when a later stage redirects its output to a file.
- The differential needs bash on `PATH` and compares stdout only; stderr wording differs.
