# Undo and redo

Before a builtin changes a file, koa saves the old one in a per-directory ledger. `undo` reverts the last entry, `redo` reapplies it, `rollback ID` reverts one entry and everything after it, and a program koa cannot see into makes the ledger opaque.

## Sub-features

- `undo-rm` restores a removed file.
- `undo-redo` reapplies an undone entry.
- `undo-log` lists entries with `tx-log`.
- `undo-rollback` reverts an entry and every later one.
- `undo-opaque` refuses `undo` after an unknown program ran, with `E_TX_OPAQUE`.
- `undo-rpc` keeps the ledger across `exec` calls of one RPC session.

## How to get to it (user POV)

- `undo`, `redo`, `tx-log` and `rollback ID` typed in the interactive shell, in `koa -c`, or in a script.
- The ledger covers `rm`, `cp`, `mv`, `mkdir`, `patch`, `tee` and the `>` and `>>` redirects.

## Driving it with koactl

Preconditions: a new run `$R` and `keep.txt` seeded with the single line `one`.

- **Undo a remove.** `$KC koa $R --feature undo-redo --label undo-rm "rm keep.txt; ls | select name | to json; undo; cat keep.txt" --expect one`. The first listing has no `keep.txt`, the last command prints `one`. The whole sequence is one `-c` because the ledger dies with the process.
- **Redo.** `$KC koa $R --feature undo-redo --label redo "rm keep.txt; undo; redo; ls | select name | to json"`. `keep.txt` is absent from the final listing. Confirm with `$KC sh $R --feature undo-redo --label redo-view "ls"`.
- **Reseed.** Run `$KC sh $R --feature undo-redo --label reseed "printf 'one\n' > keep.txt"` before every step below that writes `keep.txt`, so each starts from `one`.
- **Log.** `$KC koa $R --feature undo-redo --label log "echo two > keep.txt; echo three >> keep.txt; tx-log | to json"`. Two rows, `tx_001` and `tx_002`, each with `files` 1. Reseed again.
- **Rollback.** `$KC koa $R --feature undo-redo --label rollback "echo two > keep.txt; echo three >> keep.txt; rollback tx_001; cat keep.txt" --expect one`. Both writes are reverted. Rollback restores the state at the start of that entry, so without the reseed it would print the previous run's `two` and `three`.
- **Opaque.** (needs no reseed) `$KC koa $R --feature undo-redo --label opaque "touch x; undo" --expect E_TX_OPAQUE --expect-exit 1`. `touch` is not a builtin that records its change.
- **Across RPC execs.** `$KC rpc $R --feature undo-redo --label rpc '[{"method":"exec","params":{"session_id":"$SID","command":"rm keep.txt"}},{"method":"exec","params":{"session_id":"$SID","command":"undo"}}]' --expect restored_files`. The `completed` event of the first exec lists `keep.txt` in `mutated_files_manifest`. Then `$KC sh $R --feature undo-redo --label rpc-view "cat keep.txt"` prints `one`.

## Gotchas

- Each `koa -c` starts an empty ledger: `koa -c 'rm f'` followed by `koa -c 'undo'` finds nothing to undo. Use one command string or an RPC session.
- After a program koa does not know, `undo` refuses but `rollback ID` still works.
- A change over 64 MiB or 10,000 paths makes the entry opaque. The ledger holds 50 entries.
- Snapshots live in `.koa/undo/` in the directory koa started in. The scratch directory takes them away at cleanup.
- `tx-log` prints a trailing row for redo entries with only `files` and `redo` filled in. Read the `command` rows for the history.
