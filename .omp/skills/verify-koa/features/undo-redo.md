# Undo and redo

Before a builtin changes a file, koa saves the old one in the ledger of its session. `undo` reverts the last entry, `redo` reapplies it, `rollback ID` reverts one entry and everything after it. `undo` refuses when a program koa cannot see into changed a file of the last entry.

## Sub-features

- `undo-rm` restores a removed file.
- `undo-redo` reapplies an undone entry.
- `undo-log` lists entries with `tx-log`.
- `undo-rollback` reverts an entry and every later one.
- `undo-rollback-redo` brings back a whole rollback with one `redo`.
- `undo-opaque` refuses `undo` with `E_TX_OPAQUE` when an unknown program ran and nothing was recorded before it.
- `undo-external` refuses `undo` with `E_TX_OPAQUE` when a program changed the recorded file, and reverts it with `undo --force`. A program that left the file alone does not stop `undo`.
- `undo-empty` exits 0 and prints nothing when there is nothing to undo or redo.
- `undo-rpc` keeps the ledger across `exec` calls of one RPC session.

## How to get to it (user POV)

- `undo`, `redo`, `tx-log` and `rollback ID` in the prompt, `koa -c`, a script, or an RPC `exec`.
- The ledger covers `rm`, `cp`, `mv`, `mkdir`, `patch`, `tee` and the `>` and `>>` redirects.

## Driving it with koactl

`python3 .omp/skills/verify-koa/koactl.py verify undo-redo`.

## Gotchas

- Each `koa -c` starts an empty ledger, so `koa -c 'rm f'` then `koa -c 'undo'` finds nothing. Use one command string or an RPC session.
- When `undo` refuses, the error names the file and offers `undo --force` and `rollback ID`; both overwrite the program's change.
- A change over 64 MiB or 10,000 paths makes the entry opaque. The ledger holds 50 entries.
- `undo` prints `restored_files` and `tx_id` as a text row; `tx-log | to json` has a `redo` column, and only a `redo` and a `files` cell when every entry is undone.
- Snapshots live in files without a name on the filesystem of the changed file, so `ls -A` and `find` never show them and nothing is left when koa is killed.
