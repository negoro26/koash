# Exit statuses, pipes and patterns

koa reports failures the way bash does: a builtin that writes into a closed pipe ends its stage with status 141, a builtin whose output cannot be written reports the error and fails with 1, and `nocasematch` folds literals and ranges. Each check runs the same script in bash and in koa and compares their stdout.

## Sub-features

- `pipe-sigpipe` ends a builtin loop feeding `head -1` with status 141 in `PIPESTATUS`, as bash does.
- `pipe-write-error` reports a write error to `/dev/full` and sets status 1.
- `pipe-nocasematch` folds `[[ ABC == abc ]]` and `case` under `shopt -s nocasematch` and stops folding after `shopt -u`.
- `pipe-grep-error` names an invalid regular expression as the user wrote it, with `E_REGEX`.

## How to get to it (user POV)

- Pipelines and redirections in the prompt, `koa -c` or a script; `shopt -s nocasematch`; `grep PATTERN FILE`.

## Driving it with koactl

`python3 .omp/skills/verify-koa/koactl.py verify status-and-pipes`. Broader bash comparisons live in `scripts/posix-cases/` and `scripts/verify-posix.py`.

## Gotchas

- Known gap on this build: koa folds POSIX classes under `nocasematch` (`[[ A == [[:lower:]] ]]` matches) and bash does not. A fix is in flight. Once it lands, add that test to the `nocasematch` script in `journeys.py`.
- The differential needs bash on `PATH` and compares stdout only; stderr wording differs.
