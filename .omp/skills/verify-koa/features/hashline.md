# Hashline cat and patch

`cat` prints every line with a three-character hash. `patch` rewrites a line only when the hash the caller read still matches, so an edit built on a stale read fails with `E_HASH_MISMATCH` and leaves the file alone.

## Sub-features

- `hash-cat` shows `file`, `line`, `hash` and `text` for every line.
- `hash-patch` replaces one line when `LINE:HASH` matches.
- `hash-stale` refuses a stale or wrong hash and leaves the file untouched.
- `hash-delete` removes a line with `patch FILE LINE:HASH --delete`.
- `hash-whatif` previews an edit with `patch --what-if` and writes nothing.
- `hash-raw` reads the bytes unchanged with `cat -r`.

## How to get to it (user POV)

- `koa -c 'cat FILE'` prints the text, `cat FILE | to json` prints the columns.
- `koa -c 'patch FILE LINE:HASH NEW-TEXT'`, or `patch FILE LINE:HASH --delete`, `patch FILE LINE:HASH --stdin`, and `patch --what-if FILE ...` for a preview. `LINE:HASH..LINE:HASH` names a range.
- Over RPC, `exec` with the same command text.

## Driving it with koactl

Preconditions: a new run `$R`, and a file `notes.txt` seeded as `alpha`, `beta`, `gamma` lines.

- **Seed.** `$KC sh $R --feature hashline --label seed "printf 'alpha\nbeta\ngamma\n' > notes.txt"`. Exit 0.
- **Read hashes.** `$KC koa $R --feature hashline --label cat "cat notes.txt | to json" --expect '"hash": "ey6"'`. Line 2 (`beta`) has hash `ey6`; the hash depends only on the line text.
- **Patch.** `$KC koa $R --feature hashline --label patch "patch notes.txt 2:ey6 BETA" --expect patched`. stdout is one row `notes.txt 2 99w ey6 patched` (new hash, old hash).
- **Second view.** `$KC sh $R --feature hashline --label view "cat notes.txt" --expect BETA`. The file reads `alpha`, `BETA`, `gamma`.
- **Stale anchor.** Repeat the patch with the old hash: `$KC koa $R --feature hashline --label stale "patch notes.txt 2:ey6 X" --expect E_HASH_MISMATCH --expect-exit 1`. stderr reads ``hash mismatch at notes.txt:2: expected `ey6`, found `99w` ``. Run the `view` step again: the file still reads `BETA`.
- **Preview.** `$KC koa $R --feature hashline --label what-if "patch --what-if notes.txt 3:d2v GAMMA | to json" --expect "line 3: d2v -> r6k"`, then `view`: line 3 is still `gamma`.
- **Delete.** `$KC koa $R --feature hashline --label delete "patch notes.txt 1:nnw --delete" --expect deleted`, then `view`: `alpha` is gone.

## Gotchas

- Hashes come from the line text, not its position. Two identical lines share a hash, so the line number is what picks the line.
- Every `koa -c` re-reads the file. Take the hash from a `cat` in the same run, after the last edit.
- `cat FILE > OTHER` writes the text column and ends the file with a newline even when the source had none. Use `cat -r` to copy bytes.
- `--what-if` prints `action`, `path` and `detail` columns, not the `patched` status, and its text form is only the path: end the pipeline in `to json`. The proof it wrote nothing is the unchanged file.
- `--what-if`, `--stdin` and `--delete` are exact spellings: `--delete` goes after the anchor, `--what-if` before the file.
