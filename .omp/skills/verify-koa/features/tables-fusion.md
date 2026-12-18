# Table pipelines and fusion

`ls`, `find`, `stat`, `ps`, `cat`, `grep` and `env` return tables, and `where`, `select`, `sort-by`, `first`, `last`, `skip`, `count` and `to` reshape them. Off a terminal a table turns into the text of its marked column. `cat FILE | first|last|skip N` is fused into the read, so it only touches the lines it keeps.

## Sub-features

- `table-verbs` filters, sorts and projects columns.
- `table-text` writes the text column through a pipe or redirect, not the whole table.
- `table-format` renders `to json`, `to compact`, `to csv` and `to md`.
- `fusion-window` returns the same rows and the true line numbers as an unfused pipeline.
- `fusion-speed` finishes a `first` or `last` window on a large file much faster than the unfused path.

## How to get to it (user POV)

- Type a pipeline at the prompt, or give it to `koa -c`.
- `help` lists the commands with their columns, `help ls` shows one.

## Driving it with koactl

Preconditions: a new run `$R`.

- **Seed.** `$KC sh $R --feature tables-fusion --label seed "printf 'x\n' > a10; head -c 300 /dev/zero | tr '\0' b > b300; head -c 200 /dev/zero | tr '\0' c > c200"`.
- **Verbs.** `$KC koa $R --feature tables-fusion --label verbs "ls | where size > 100 | sort-by --desc size | select name size | to compact" --expect $'b300¦300\nc200¦200'`. Two rows, largest first, no `a10`.
- **Formats.** `$KC koa $R --feature tables-fusion --label formats "ls | where name == b300 | select name size | to md"` prints a markdown table; swap `to json` for the JSON records.
- **Text form.** `$KC koa $R --feature tables-fusion --label text "ls | to json > files.json; cat files.json | count | to json"`, then `$KC sh $R --feature tables-fusion --label text-view "head -3 files.json"`. The file holds JSON, because the redirect came after `to json`.
- **Seed a large file.** `$KC sh $R --feature tables-fusion --label seed-big "yes 'some padded line of text for the fusion check' | head -n 3000000 > huge.txt"` (138 MB).
- **Fused window.** `$KC koa $R --feature tables-fusion --label fused-first "cat huge.txt | first 2 | to compact" --expect $'huge.txt¦2¦'` and `... --label fused-last "cat huge.txt | last 2 | to compact" --expect $'huge.txt¦3000000¦'`. Line numbers are the real ones, 1 and 2, then 2999999 and 3000000.
- **Unfused control.** `$KC koa $R --feature tables-fusion --label control-first "cat huge.txt | where line > 0 | first 2 | to compact" --expect $'huge.txt¦2¦'`. Same rows. Compare `elapsed_ms` in `$KC report $R`: the fused `first` takes tens of milliseconds, the control reads all 3 million lines and is at least 10 times slower. A fused `first` that is as slow as the control means the fusion no longer applies.

## Gotchas

- Fusion needs `cat` with file operands and no options or redirections directly before `first`, `last` or `skip`. `where` or `select` in between stops it.
- `skip N` still has to count N lines from the start, so only `first` is near-instant. `last` reads backwards from the end.
- The compact form separates cells with `¦`, not a pipe character.
- A debug build is slower in absolute numbers. Judge by the ratio to the control, not by a fixed budget.
- `select` clears the text-column mark, so `ls | select name size > f` writes tab-separated cells.
