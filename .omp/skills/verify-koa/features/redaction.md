# Secret redaction

After a session runs `curl`, `wget`, `nc`, `ssh`, `scp` or `rsync` by name or path, the session is tainted: values of 8 bytes or more of exported variables whose names end in `_KEY`, `_TOKEN`, `_SECRET` or `_PASSWORD` become `[REDACTED]` in everything its RPC server sends back except `process_spawned`. The prompt and `koa -c` mask nothing. Each line of a multi-line secret is masked on its own.

## Sub-features

- `redact-clean` prints the secret before the taint, which proves the later mask is the redactor's.
- `redact-tainted` masks the secret in text output, records and compact output after `curl` ran.
- `redact-lines` masks every line of a multi-line secret that was cut into records by `cat`.
- `redact-grep-error` masks a secret inside the pattern that `grep` echoes in a regex error.
- `redact-snapshot` masks the secret in the reply of `session.snapshot`.
- `redact-rpc-only` prints the secret from `koa -c`, where nothing is masked.

## How to get to it (user POV)

- RPC `exec` in a session whose environment holds a `*_TOKEN` or similar variable and that has run `curl`.

## Driving it with koactl

`python3 .omp/skills/verify-koa/koactl.py verify redaction`. Needs `curl` on `PATH`: `curl --version` runs offline and is what taints the session. The check looks only at `stream_chunk` and `completed` events; the `process_spawned` event repeats the command text you typed.

## Gotchas

- A secret shorter than 8 bytes, or an exported name outside the four suffixes, is not masked.
- Spill files are covered by `crates/shell-cli/tests/cli/canary.rs`, not by this journey. `~/.koa_history` holds commands as typed.
