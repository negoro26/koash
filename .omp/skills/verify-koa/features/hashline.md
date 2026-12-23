# Hashline cat and patch

`cat` prints every line with a three-character tag. `patch` rewrites a line only when the tag the caller read still matches, so an edit built on a stale read fails with `E_HASH_MISMATCH` and leaves the file alone.

## Sub-features

- `hash-cat` shows `file`, `line`, `hash` and `text` for every line; the tag is three lowercase Crockford base32 characters and depends only on the line text.
- `hash-patch` replaces one line when `LINE:TAG` matches.
- `hash-case` accepts the tag in upper case.
- `hash-stale` refuses a stale tag and leaves the file untouched.
- `hash-whatif` previews an edit with `patch --what-if` and writes nothing.
- `hash-delete` removes a line with `patch FILE LINE:TAG --delete`.
- `hash-raw` reads the bytes unchanged with `cat -r`.
- `hash-copy` copies a file byte for byte with `cat FILE > OTHER`, also without a final newline.
- `hash-number` gives the GNU text when `cat -n` feeds a program.

## How to get to it (user POV)

- `koa -c 'cat FILE | to json'` for the columns, `koa -c 'patch FILE LINE:TAG TEXT'` to edit.
- `patch FILE LINE:TAG --stdin`, `--delete`, `patch --what-if FILE ...`, and `LINE:TAG..LINE:TAG` for a range.
- Over RPC, `exec` with the same text.

## Driving it with koactl

`python3 .omp/skills/verify-koa/koactl.py verify hashline`. Tags are read from `cat` in the run, never typed from this file. For one ad hoc edit, capture a tag with `$KC koa $R "cat notes.txt | grep beta | to json" --grab 'T="hash": "(\w+)"'` and use `%T%` in the next command.

## Gotchas

- Identical lines share a tag; the line number picks the line.
- An anchor whose line is past the end of the file fails with `E_HASH_MISMATCH`; text that is no anchor fails with `E_INVALID_ANCHOR`.
- `--what-if` prints `action`, `path` and `detail`, and its text form is only the path: end the pipeline in `to json`.
- `--what-if` goes anywhere before the replacement text, `--delete` after the anchor.
