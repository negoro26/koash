# koash

`koa` is a shell for people and AI agents, written in Rust. It runs bash syntax in its own interpreter and never hands a line to bash. Its file and table commands pass tables instead of text, builtin file changes can be undone, and agents can drive it over JSON.

## Install

Download a binary for x86_64 or aarch64 from [Releases](https://github.com/negoro26/koash/releases). Release binaries are statically linked and profile-guided (`scripts/pgo.sh`). To build from source:

```bash
cargo install --git https://github.com/negoro26/koash
```

## Use

```bash
koa                          # interactive shell
koa -c 'ls | first 5'        # run a command string: koa -c STRING [NAME [ARGS...]]
koa deploy.sh arg1 arg2      # run a script: $0 is deploy.sh, $1 is arg1
koa -s < deploy.sh           # run a script from stdin
koa -n deploy.sh             # parse only: exit 0 if it parses, 2 with file:line:col if not
```

A script can start with `#!/usr/bin/env koa`. `-e`, `-u`, `-f` and `-o pipefail` set the matching shell options at startup. `--norc` skips the startup file, `--tsp` forces Tern Surface Protocol frames, and `-V` prints the version.

`koa -c` and `koa FILE` parse the whole text before they run anything, and `koa -n` also reads `-c STRING` or stdin. A syntax error prints `file:line:col: message (CODE)` and a hint, then exits 2 with nothing run. Piped stdin runs each complete command as it arrives. A missing script and an unknown command exit 127.

The interactive shell parses one line at a time, so put multi-line `if`, loops and functions in a file. It keeps history in `~/.koa_history` (mode 0600, never through a symlink). Up, Down and Ctrl-R browse it, ghost autosuggestions appear from history (Right, End or Ctrl-E accepts the line, Alt-F one word), Tab completes commands, aliases, flags, table columns and paths, and the usual readline keys work.

Before the first prompt it runs `~/.koarc` one line at a time, so keep each `alias`, `export` or `source` on its own line. `KOA_RC=FILE` names another file, an empty `KOA_RC` runs none, and `--norc` skips it. `-c`, scripts and RPC never read it. A syntax error prints `file:line:`, and the rest of the file still runs.

Functions, arrays, `case`, `[[ ]]`, `(( ))`, here-documents, process substitution, `source` and `eval` all run inside koa. `time CMD` prints real, user and sys time on stderr. `trap` handles `EXIT`, `ERR`, `RETURN` and signals. A `DEBUG` trap is accepted and never runs. `umask` is per session, so over RPC sessions do not share a mask. `$(...)` and `( )` run on a saved copy of the shell state. A builtin that gets an option it does not implement runs the system program of the same name instead; only an interactive session prints one `koa: cmd: '-x' is not built in, running /path` notice per command.

### Unsupported bash

These stop at parse time with `E_UNSUPPORTED`:

- `coproc` and `select` loops
- extglob patterns such as `@(a|b)` and `+(x)`, in words, `case` patterns and `[[ ]]`
- named file descriptors, `{fd}>file`
- `${x@op}` other than `@Q`

`set -C` (noclobber) makes `>` refuse an existing regular file with `cannot overwrite existing file` and status 1; `>|` overrides it. `set` with no arguments lists variables in bash's `name=value` form, and `set -o` lists the options as `name<TAB>on|off` lines when piped or redirected. Options koa does not implement, such as `set -x` and `set -a`, print a warning and are ignored. `declare -n` is rejected.

An alias applies only to text parsed after it is defined, so in a `-c` string or a script file it does not affect later lines.

## Tables

`ls`, `find`, `stat`, `ps`, `cat`, `grep` and `env` return tables. `where`, `select`, `reject`, `sort-by`, `reverse`, `first`, `last`, `skip`, `count`, `group-by`, `uniq`, `stats`, `schema`, `from` and `to` work on them. `help` lists every command with its columns, and `help ls` shows one in full.

```bash
koa -c 'ls | where size > 1000 | sort-by size | select name size'
koa -c 'find src | where ext == rs | group-by ext'
```

On a terminal a table fits the screen. The widest columns are cut first and a cut cell ends in `…`. koa reads the width from the terminal or `COLUMNS`. A single row that does not fit prints as one `name  value` line per column. `to json`, `to compact`, `to csv`, `to tsv` and `to md` print a table in another form.

Off a terminal a table becomes text: a pipe into a program, a file written with `>` or `>>`, or redirected stdout. The text is the one column marked as the line text (`name` for `ls`, `path` for `find`, `text` for `cat`). Without a marked column it is every cell, tab-separated, with no header. `ls | wc -l` counts files, `cat a > b` copies a file, and `ls | to json > files.json` writes JSON. `select` clears the mark, so picked columns arrive as picked.

`grep` on a table matches each row's text and keeps the whole row. `uniq` and `tee` work on tables. With text input they run the system programs. `ps` with any option or operand (`ps -p PID`, `ps -o pid`, `ps aux`) runs the system `ps`, and there is no `which` builtin: use `command -v`, `type -P` or the system `which`.

## Undo

Before a builtin changes a file, koa saves the old one. That covers `rm`, `cp`, `mv`, `mkdir`, `patch`, `tee` and the `>` and `>>` redirects, also inside functions, loops and scripts. Each pipeline is one entry.

```bash
koa -c 'rm notes.txt; undo'
```

`tx-log` lists entries, `undo` reverts the last one, `redo` reapplies it, and `rollback ID` reverts one entry and everything after it. A program koa does not know, such as `touch`, may change anything, so after it `undo` refuses with `E_TX_OPAQUE`. `rollback ID` still works.

Snapshots live in `.koa/undo/` under the directory where koa started and are removed when it exits. On a filesystem with reflinks a snapshot costs no extra space. Otherwise koa copies, up to 64 MiB and 10,000 paths per entry, and a larger change makes the entry opaque. The ledger holds the last 50 entries.

## Safe edits

`cat` shows a 3-character hash for each line, written in the lowercase Crockford base32 alphabet (`0123456789abcdefghjkmnpqrstvwxyz`). `patch` accepts it in either case. It changes a line only if it still has that hash, so an edit based on an old read fails with `E_HASH_MISMATCH` instead of overwriting newer text.

```bash
koa -c 'patch main.rs 12:4c7 "let x = 2;"'
```

## Jobs

End a line with `&` to run it in the background. `jobs`, `fg`, `bg`, `wait`, `kill %1` and Ctrl-Z work as in bash. `$!` is the last background pid. A background command that uses a builtin or a compound command runs in a child `koa` that starts with a copy of the shell state and the sandbox policy. Its variable and directory changes do not come back, `undo` refuses afterwards, and over RPC its output is dropped. A compound command or function in a multi-stage pipeline also runs in a child `koa`.

## For agents

`koa --rpc` reads one JSON request per line on stdin and answers on stdout. `koa --socket PATH` speaks the same protocol on a Unix socket. The socket's directory must be yours with mode 0700, the socket is created with mode 0600, only your own user may connect, and a second server refuses to start over a live socket, a socket another server claims through its `.lock` file, or any file that is not a socket. A server serves at most 64 connections at once and closes the rest. The methods are `session.create`, `session.fork`, `session.snapshot`, `session.restore`, `session.schemas` and `exec`.

Each session keeps its own directory, variables, functions, aliases and undo ledger, and expires after 15 idle minutes (5 for a fork). `session.fork` copies those into a new session whose changes stay there. With `isolated: true` the fork also refuses to remove the parent's working directory and expires with the parent.

`exec` takes `session_id` and `command`, and streams events: `process_spawned`, `stream_chunk`, `policy_blocked`, `rule_triggered` and `completed`. Tables arrive as records in `stream_chunk`, or as one compact string with `format: "compact"`. A syntax error is returned as a structured error with a code, a span and a hint, and nothing runs.

- `timeout_ms` stops the command, including its child processes, and completes with exit code 124.
- `max_output_bytes` cuts the output. `completed` then has `truncated: true` and a `spill_uri` that points at a 0600 file with the output (redacted, capped at 64 MiB) in `$XDG_RUNTIME_DIR/koa`, or in `koa-<uid>` under the temp directory when that variable is unset; the directory is 0700 and owned by you. The server removes spill files older than an hour, sweeping every 30 seconds. Without `max_output_bytes`, stdout and stderr are still captured only up to 64 MiB each; the rest is dropped and the output ends in a truncation marker.
- `policy` takes `allow_network`, `writable_paths` (directories) and `dry_run`; unknown fields are an error. A session's first policy, from `session.create`, `session.restore` or the `exec` that creates it, is its ceiling, and forks keep it. A writable path that does not exist is an error. Later execs can only narrow it: an exec without a policy gets the ceiling, and a writable path outside it blocks the exec. koa checks every command in the parsed text, including loop and function bodies, and blocks by command name before anything runs. A confined child does not get `KOA_SOCK`. [What a policy guarantees](#what-a-policy-guarantees) lists what the kernel enforces and what it cannot.
- `stream_rules` take a `name`, a `pattern` and `abort_on_match`. A line that contains the pattern sends `rule_triggered` and can end the run with exit code 1.
- `completed` lists the files builtins changed in `mutated_files_manifest`.
- After `curl`, `wget`, `nc`, `ssh`, `scp` or `rsync` runs (by name or path), the session stays tainted: from then on, values of 8 bytes or more of exported variables whose names end in `_KEY`, `_TOKEN`, `_SECRET` or `_PASSWORD` are replaced by `[REDACTED]` in every output path (records, text, stderr, spill files, rule matches and `session.snapshot`), before `max_output_bytes` cuts the output. The values in koa's own startup environment count too. The session remembers the values that leave its environment, so a value stays redacted after you unset the variable or copy it into another one.

`koa -c` attaches to the server named by `KOA_SOCK` and sends `KOA_WRITABLE_PATHS` (colon separated), `KOA_ALLOW_NETWORK`, `KOA_DRY_RUN`, `KOA_TIMEOUT_MS` and `KOA_MAX_OUTPUT_BYTES` as the policy. When any of them is set, koa never runs a command itself: an unreachable or busy server, a server run by another user, an unparsable or empty value, `KOA_WRITABLE_PATHS` without a directory, or any invocation that cannot attach (`-e`, `-u`, `-f`, `-o`, `--tsp`, a script, a script name or stdin) ends with exit code 2 and nothing runs. Two runs are exempt: the interactive prompt, where a person is typing, and koa's own background children, which carry the policy of the session that started them. Booleans are `1/true/yes/on` or `0/false/no/off`; limits are plain integers.

### What a policy guarantees

A policy that confines anything (`writable_paths`, `dry_run` or `allow_network: false`) needs Landlock. If the kernel cannot enforce what the policy asks for, the exec is refused with `policy_blocked` and the reason, and nothing runs. An exec with no policy runs on any kernel. Write confinement needs Landlock ABI 3 (Linux 6.2), because `truncate(2)` is a write. `allow_network: false` needs ABI 4 (Linux 6.7).

What the kernel enforces on every child process of a confined exec, including background children:

- Writes, creation, removal, renames, links and truncation happen only under the `writable_paths` directories. `dry_run` allows none, except `/dev/null`, even when `writable_paths` is set. A file descriptor that `exec 3>file` left open in the session is closed when a later exec has a different `dry_run` or `writable_paths`, so it cannot carry a write across policies. Reads are not confined.
- `allow_network: false` denies TCP bind and connect.
- Pathname Unix sockets cannot be connected to (ABI 9). Abstract Unix sockets and signals to processes outside the exec are denied from ABI 6.
- `ioctl` commands specific to a device file that the child opens are denied from ABI 5, except on `/dev/null` and under the `writable_paths` directories. Descriptors the child inherits from koa keep working. Below ABI 5 device `ioctl`s are not restricted.

Under `dry_run` koa starts no external program. The executor refuses each one at the point it would be spawned, so function names, `command`, `exec`, `trap` bodies and `$(...)` inside arithmetic cannot get one past it. Only koa's own child process for background jobs, pipeline stages and process substitutions still starts, with the same policy. `tee` and `uniq` run the real program on text input, so `dry_run` refuses them, and any builtin given an option koa leaves to the real program, with `policy_blocked` before anything runs. `cat` reads regular files, `/dev/null` and process substitutions, up to 16 MiB from a substitution, and refuses any other device, FIFO, `/dev/stdin` or `/dev/fd/N` path with `policy_blocked` before anything runs.

What builtins enforce in-process: each writable root is opened when the exec is admitted and held until it ends, and `cp`, `mv`, `rm`, `mkdir`, `tee`, `patch`, redirections and `undo` resolve their targets beneath it. A path that leaves the root by `..` or by an absolute symlink is refused, and `cp -r` and `rm -r` never follow a link inside the tree.

What Landlock cannot enforce, so a policy does not stop it:

- `chmod`, `chown`, `utimes` and extended attributes on files the user owns. Under `dry_run` no external program starts, so this only matters with `writable_paths`, where such a program can still change modes outside the roots.
- UDP and every other non-TCP network traffic. `allow_network: false` covers TCP only.
- Reading any file the user can read, including `/proc` entries of the server.

The command-name check that runs before anything starts only gives an early, readable `policy_blocked`. The kernel, the in-process roots and the refusal to spawn under `dry_run` are the guarantee.

## Limits

- A command holds a whole table in memory before it passes it on. Tables do not stream.
- The name check is not a sandbox. `/usr/bin/touch` and `bash -c` pass it. With `writable_paths` only Landlock stops their writes, and under `dry_run` koa refuses to start them.
- Redaction is a literal match of the secret values koa has seen and of the encodings koa itself writes (raw, JSON, CSV, TSV, Markdown, shell quoting, `printf %q`). It is not a boundary against a command that transforms a secret, such as `base64`, `rev` or `cut`, or that turns it into a number that prints differently (`from csv` reads `007654321` as `7654321`). The session forgets the oldest remembered values beyond 256 values or 64 KiB. A tool's own JSON escapes such as uppercase `\u00E9`, PHP's `\/` or a value trimmed of its trailing CR, LF or spaces are not matched.
- macOS is untested.

## Development

`scripts/check.sh` runs what CI runs, including checks that compare the built `koa` with bash, Python and GNU coreutils. `docs/ARCHITECTURE.md` lists the verification layers, including the fuzzer and the Lean proofs, and explains how to add a command.

```bash
python3 scripts/verify-posix.py target/debug/koa           # bash-oracle corpus
python3 scripts/fuzz-posix.py target/debug/koa --count 1000  # random snippets, compared with bash
scripts/verify-undo.sh                                      # undo rules, all short sequences
```

## License

MIT
