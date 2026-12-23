# Interactive prompt

`koa` with no arguments on a terminal is a line editor. The prompt reads `DIR koa> `. As the user types, koa colors the command name (green for a known command or alias, red for an undefined name), shows a grey ghost suggestion from history, and completes commands, aliases, flags, table columns and paths with Tab.

## Sub-features

- `prompt-ready` draws the prompt and exits on `exit`.
- `prompt-suggest` shows the ghost text of a matching history line and Right accepts it.
- `prompt-no-accept` does not run ghost text that was not accepted.
- `prompt-color` draws an undefined command name in red.
- `prompt-alias` draws an alias in green and runs it.
- `prompt-tab` completes a table column after `select`.
- `prompt-continue` asks for the rest of an unfinished command on a `> ` line and runs both lines as one.
- `prompt-cancel` drops an unfinished command on Ctrl-C.
- `prompt-history` records each line, with its working directory and exit code, in `~/.koa_history`.

## How to get to it (user POV)

- Run `koa` in a terminal. `--norc` skips `~/.koarc`; `KOA_RC` names another file.
- Up, Down and Ctrl-R browse history. Right, End and Ctrl-E accept the suggestion, Alt-F one word.

## Driving it with koactl

`python3 .omp/skills/verify-koa/koactl.py verify prompt`. The helper starts `koa --norc` in a 100-column PTY with `HOME` set to the scratch directory. `$KC pty $R --steps '[["text", seconds]]'` sends your own keys: JSON escapes write control keys (`\r`, `\t`, `\u001b[C` Right, `\u0005` Ctrl-E).

## Gotchas

- The transcript is every redraw: the line is drawn again after each key, so `.pty.txt` repeats the prompt. Assert on the raw escape sequences (`ESC[90m` grey, `ESC[31m` red, `ESC[32m` green) or on files the command wrote.
- A step's wait is how long the helper listens after sending. Below 0.3 s a redraw can be missed; raise the wait before calling a failure.
- The helper ends every session with `exit`, then kills what is left in the scratch directory.
