# Interactive prompt

`koa` with no arguments on a terminal is a line editor. The prompt reads `DIR koa> `. As the user types, koa draws the line in color (green for a known command or alias, red for an undefined name), shows a grey ghost suggestion from history, and completes commands, aliases, flags, table columns and paths with Tab.

## Sub-features

- `prompt-ready` draws the prompt and exits on `exit`.
- `prompt-suggest` shows a ghost suggestion after a matching history line and accepts it with Right, End or Ctrl-E (one word with Alt-F); Enter does not run unaccepted ghost text.
- `prompt-color` colors command names: red for undefined, green for an alias.
- `prompt-tab` completes aliases and table columns.
- `prompt-history` writes each line to `~/.koa_history`.

## How to get to it (user POV)

- Run `koa` in a terminal. `--norc` skips `~/.koarc`.
- Up, Down and Ctrl-R browse history. Right, End, Ctrl-E and Alt-F accept the suggestion.

## Driving it with koactl

Preconditions: a new run `$R`. The helper starts `koa --norc` in a PTY with `HOME` set to the scratch directory, so history and the undo ledger stay there.

- **Suggest and accept.**

  ```
  $KC pty $R --feature prompt --label suggest --steps '[["echo hello_fish > m1\r",0.5],["rm m1\r",0.4],["echo hello_",0.3],["\u001b[C",0.3],["\r",0.5]]' --expect $'\x1b[90mfish > m1'
  ```

  The raw transcript (`prompt/suggest.pty.raw`) holds the ghost text `fish > m1` drawn in grey (`ESC[90m`). Right accepts it and Enter runs it.
- **Second view.** `$KC sh $R --feature prompt --label suggest-view "cat m1; cat .koa_history"`. `m1` was written again with `hello_fish`, and the history has the three commands. If Enter ran without accepting, `m1` would stay absent.
- **Not accepted.** Drop the Right step: `--label no-accept` with steps `[["echo hello_fish > m2\r",0.5],["rm m2\r",0.4],["echo hello_",0.3],["\r",0.5]]`. `m2` must be absent afterwards, since `echo hello_` prints a line and writes nothing.
- **Colors.** `$KC pty $R --feature prompt --label color --steps '[["kzqalias",0.3]]' --expect $'\x1b[31mkzqalias'`. An undefined name is drawn in red (`ESC[31m`).
- **Alias.** `$KC pty $R --feature prompt --label alias --steps '[["alias kzqalias='"'"'echo ran > m3'"'"'\r",0.5],["kzqalias\r",0.5]]' --expect $'\x1b[32mkzqalias'`, then `$KC sh $R --feature prompt --label alias-view "cat m3"` prints `ran`. The alias name is green.
- **Tab.** `$KC pty $R --feature prompt --label tab --steps '[["echo x > seed_col\r",0.5],["ls | select na\t",0.4],[" > m4\r",0.6]]'`, then `$KC sh $R --feature prompt --label tab-view "cat m4" --expect seed_col` lists `seed_col`. Tab completed `na` to the column `name`; without it `select na` fails and `m4` stays empty.

## Gotchas

- The PTY transcript is the stream of every redraw: the line is drawn again after each key, so the cleaned `.pty.txt` repeats the prompt many times. Assert on raw escape sequences or on files the command wrote, not on one screen.
- Timing matters. A step's wait is how long the helper listens after sending, and a wait below 0.3 s can miss the redraw. Raise it before calling a failure.
- Colors and ghost text are visible only in the raw file (`ESC[90m` grey, `ESC[31m` red, `ESC[32m` green).
- `koa` shows each notice for a builtin that falls back to a system program once per command, on the terminal only.
- The helper ends every session with `exit`, then kills what is left in the scratch directory.
