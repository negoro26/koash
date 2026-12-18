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

- `undo`, `redo`, `tx-log` and `rollback ID` in the prompt, `koa -c`, a script, or an RPC `exec`.
- The ledger covers `rm`, `cp`, `mv`, `mkdir`, `patch`, `tee` and the `>` and `>>` redirects.

## Driving it with koactl

`python3 .omp/skills/verify-koa/koactl.py verify undo-redo`.

## Gotchas

- Each `koa -c` starts an empty ledger, so `koa -c 'rm f'` then `koa -c 'undo'` finds nothing. Use one command string or an RPC session.
- After a program koa does not know, `undo` refuses but `rollback ID` still works.
- A change over 64 MiB or 10,000 paths makes the entry opaque. The ledger holds 50 entries.
- `undo` prints `restored_files` and `tx_id` as a text row; `tx-log | to json` also lists a row for redo entries without a `command`.
- Snapshots live in `.koa/undo/` in the directory koa started in.
