<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/logo-dark.svg">
  <img src=".github/logo.svg" alt="" width="120">
</picture>

# koash

`koa` is a shell written in Rust. It runs bash syntax in its own interpreter and never hands a line to bash.

File and table commands such as `ls`, `cat` and `grep` return tables instead of text, builtin file changes can be undone, and a program can drive koa over JSON with sandbox policies. Linux is the supported platform. macOS is untested.

## Install

The release binary is statically linked and profile-guided (`scripts/pgo.sh`). The Arch package is static but not profile-guided, and a source build is neither.

### Release tarball

Each `v*` tag runs the release workflow. It publishes `koash-vX.Y.Z-TARGET.tar.gz` and a `.sha256` file for `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu` on the [Releases](https://github.com/negoro26/koash/releases) page. The archive holds `koa`, `README.md` and `LICENSE`.

```bash
sha256sum -c koash-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz.sha256
tar -xzf koash-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz
install -m755 koash-vX.Y.Z-x86_64-unknown-linux-gnu/koa ~/.local/bin/koa
```

### Arch Linux

The `PKGBUILD` in this repository builds the tag that matches its `pkgver` and installs `/usr/bin/koa`. It needs `cargo`.

```bash
makepkg -si
```

### From source

`rust-toolchain.toml` pins Rust 1.100.1, which rustup installs on the first build.

```bash
cargo install --git https://github.com/negoro26/koash --locked
```

To build in a clone instead, run `cargo build --release --locked --bin koa`. The binary is `target/release/koa`.

## Use koa

| Command | Effect |
| --- | --- |
| `koa` | Interactive shell. With piped stdin, runs stdin as a script. |
| `koa -c STRING [NAME [ARGS...]]` | Runs a command string. `$0` is `NAME`, `$1` is the first of `ARGS`. |
| `koa FILE [ARGS...]` | Runs a script. `$0` is `FILE`. |
| `koa -s < FILE` | Runs a script from stdin. |
| `koa -n FILE` | Parses only. Exits 0 if the text parses and 2 with `file:line:col` if not. `-n` also reads `-c STRING` or stdin. |
| `koa -euxf`, `-o NAME`, `-O SHOPT` | Start with options set. With `+` in place of `-` they are cleared. They combine in any order with each other and with `-c`, as in `koa -euo pipefail -c STRING`. `--` or `-` ends them. |
| `koa --norc`, `--rcfile FILE`, `--init-file FILE` | Skips the startup file, or reads `FILE` in its place. With `-c` or a script, `FILE` is read only if `-i` is given too. |
| `koa --login`, `-l`, `--noprofile`, `-i` | Accepted for scripts that call bash with them. koa has no profile files, and `-i` does not make a script interactive. |
| `koa --tsp` | Forces Tern Surface Protocol output: a JSON table frame in an OSC 9001 escape ahead of each table. koa does the same when `TERM_PROGRAM` is `Tern`. |
| `koa --rpc`, `koa --socket PATH` | Serve the [RPC protocol](#for-agents). |
| `koa -V`, `koa -h` | Print the version, or the usage. |

A script can start with `#!/usr/bin/env koa`. `koa -c` and `koa FILE` parse the whole text before they run anything. A syntax error prints `file:line:col: message (CODE)` and a hint, exits 2, and runs nothing. Piped stdin runs each complete command as it arrives. A missing script and an unknown command exit 127. An option that koa does not know or cannot honour, such as `--posix` or `-v`, exits 2 and runs nothing.

### Bash compatibility

Functions, arrays, associative arrays, `case`, `[[ ]]`, `(( ))`, here-documents, process substitution, `select`, `coproc`, `source`, `eval` and `trap` (`EXIT`, `ERR`, `RETURN`, `DEBUG` and signals) run inside koa. `time CMD` prints real, user and sys time on stderr. `$(...)` and `( )` run on a saved copy of the shell state.

These differences are deliberate:

| Area | koa | bash |
| --- | --- | --- |
| Syntax errors | Rejected at parse time. Nothing in the text runs. | Runs the lines before the error. |
| `declare -f`, `type` | Print a function as it was written. A one-line `{ a; b; }` gets one command per line. | Print it reformatted. |
| `select NAME [WORD]` without `in` or `do` | The [table command](#tables-and-formats). | A syntax error. |
| `select` menus | As wide as `COLUMNS`, or 80 columns. | As wide as the terminal. |
| Extended patterns (`@(a\|b)`, `!(x)`) | The syntax always parses. Outside `[[ ]]`, `shopt -s extglob` decides when the pattern runs whether it is extended or plain text. | `extglob` must be on when the line is read, or the line is a syntax error. |
| `!(cmd)` at the start of a command | Always a negated subshell. | With `extglob` on, a file name pattern. |
| `${x@P}` | Refuses `\!`, `\#`, `\j`, `\l`, `\v` and `\V` with `E_UNSUPPORTED`. `\s` is `koa`. | Supported. |
| `declare -n r='a[1]'` | Refused: a reference names a whole variable, not one element. | Supported. |
| `complete`, `compopt` | `complete` accepts rules and ignores them: Tab uses koa's own completion, and `complete -p` finds no rule. `compopt` returns 1. | Tab follows the rules. |
| `compgen` | `-a`, `-b`, `-c`, `-d`, `-e`, `-f`, `-k`, `-v`, `-A` with those kinds or `function`, `-G`, `-W`, `-X`, `-P` and `-S`. Names come sorted. Any other option is an error. | Also completes users, groups, jobs, signals and others, and runs `-F` and `-C`. |
| `enable`, `bind`, `fc`, `suspend`, `logout` | Not implemented (`command not found`). | Builtins. |
| `DEBUG` trap | Runs as in bash. The status of the trap never skips a command, because `extdebug` is not implemented. | With `extdebug`, a failing trap skips the command. |
| `CHLD` trap | Runs once for each background process, external command, `( )`, `$( )` and pipeline stage that ended. A program that koa builds in, such as `ls` or `cat`, ends no process when it runs alone. | Runs for those programs too. |
| `EXIT` trap | Runs as in bash, also when `HUP`, `INT` or `TERM` ends a script. A `( )` or `$( )` that koa is running at that moment ends too, after its own `EXIT` trap. Jobs get the signal when the trap is done. A builtin that a signal cannot interrupt, such as one that opens a FIFO nobody writes to, ends the shell after 2 seconds without the trap. | The subshell and the jobs go on. |
| `command_not_found_handle` | Runs as in bash. A handler that itself calls an unknown command is called again at most 8 levels deep. | No limit. |
| `BASHPID` | A `( )` or `$( )` that names `BASHPID`, or that runs while a function naming it is defined, gets its own process and its own number. Any other `( )` or `$( )` runs inside koa, so a `BASHPID` that only a sourced file or a computed `eval` text names there is the number of the shell. | Every subshell is a process. |
| `BASH_COMMAND` | A simple command has one space between its words, and every other command is as it was written. | Reformatted. |
| `set` and `shopt` options | `errexit`, `errtrace`, `functrace`, `nounset`, `noclobber`, `noglob`, `allexport`, `pipefail` and `xtrace` take effect, and so do the `shopt` options `nullglob`, `dotglob`, `globstar`, `failglob`, `nocaseglob`, `nocasematch`, `patsub_replacement`, `xpg_echo`, `shift_verbose`, `execfail`, `inherit_errexit`, `cdable_vars` and `extglob`. `shopt -p`, `-q` and `-o` work. Any other `shopt` option, such as `lastpipe`, `compat44` or `histappend`, can only stay in its starting state: turning it the other way prints `E_UNSUPPORTED` and returns 1. `expand_aliases` starts on, because aliases always expand. The other `set` options, such as `set -v`, print a warning and are ignored. | All implemented. |
| `set -x` | Traces as bash does, with `PS4` and `BASH_XTRACEFD`. An array assigned in `declare`, `local` or `readonly` is shown after the command, as it was written. A `BASH_XTRACEFD` that koa did not open itself, or that names no open descriptor, sends the trace to stderr. koa never closes the descriptor. | The array is shown before the command, expanded. An invalid descriptor prints an error, and an old one is closed. |
| `jobs` | The text of a job is as it was written, and a pipeline is one line under `-l`. A job that ended is shown one time, by `jobs`, `jobs -l` or `jobs -n` in the shell that started it; `-p`, `$(jobs)` and `jobs \| ...` list only jobs that still exist. A job that a signal ended shows `Exit` and 128 plus the signal. There is no `jobs -x`. | Prints the text reformatted, one line for each process under `-l`, and the name of the signal. |
| `globstar` | On by default, as in zsh. | Off by default. |
| Recursion without end | Stops with `E_NESTING`: functions at 2000 calls; `eval`, `source`, traps and expansions at a shared limit that a plain `eval` reaches after about 24000 levels. | Often crashes. |
| Brace expansion over 1048576 words | Fails with `E_EXPANSION`. | Leaves the word literal. |
| `printf %(...)T` | Implemented with the C library's `strftime`. A session `TZ` that differs from the `TZ` koa started with fails with `E_UNSUPPORTED` instead of printing the wrong time. | Follows `TZ` assignments. |

An alias applies only to text parsed after it is defined, so in a `-c` string or a script file it does not affect later lines. `ps` with any option or operand (`ps aux`, `ps -p PID`) runs the system `ps`. There is no `which` builtin: use `command -v`, `type -P` or the system `which`.

`set -C` makes `>` refuse an existing regular file with `cannot overwrite existing file` and status 1. `>|` overrides it. `set` with no arguments lists variables as `name=value`. `set -o`, piped or redirected, prints `name<TAB>on|off` lines. `umask` belongs to the session, so RPC sessions do not share a mask.

A builtin that gets an option it does not implement runs the system program of the same name. An interactive session prints one `koa: cmd: '-x' is not built in, running /path` notice per command. `tee` and `uniq` on text input also run the system program.

### Tables and formats

`ls`, `find`, `stat`, `ps`, `cat`, `grep`, `env`, `history` and `type` return tables. `where`, `select`, `reject`, `sort-by`, `reverse`, `first`, `last`, `skip`, `count`, `group-by`, `uniq`, `stats`, `schema`, `from` and `to` work on tables. `help` lists every builtin with its flags and columns. `help ls` shows one.

```bash
koa -c 'ls | where size > 1000 | sort-by size | select name size'
koa -c 'find src | where ext == rs | group-by ext'
```

`to json`, `to compact`, `to csv`, `to tsv` and `to md` print a table in another form. `from json`, `from csv`, `from tsv` and `from lines` read one. A column that the table does not have is an error, and so is input that `from json` cannot read. A command holds a whole table in memory before it passes it on. The exception is `cat FILE...`, or `cat FILE... | grep PATTERN`, followed by `first`, `last`, `skip`, `head` or `tail` with a line count. It holds only the lines it keeps, and with `first` or `head` it stops reading there.

On a terminal, a table fits the screen. koa reads the width from the terminal or `COLUMNS`, cuts the widest columns first, and ends a cut cell in `…`. A single row that does not fit prints as one `name  value` line per column.

Off a terminal, a table becomes text. That covers a pipe into a program, a file written with `>` or `>>`, `$( )` and redirected stdout. The text is the column marked as the line text: `name` for `ls`, `path` for `find`, `text` for `cat`. A table without a marked column prints every cell, tab-separated, with no header. `select` clears the mark. So `ls | wc -l` counts files and `ls | to json > files.json` writes JSON. `stat`, `cat -n`, `ls -l`, `ls -R` and `ls` with several operands as text are what the GNU programs print, since koa runs those programs, unless a later stage is a table command: `ls -l | head` prints modes and sizes, and `ls -l | where size > 1000` filters a table. In `dry_run` they stay builtins and print the text of the table.

`cat`, `head`, `tail` and `grep` keep the exact bytes of each line: its `\r\n`, a missing final newline, NUL bytes and invalid UTF-8. Their text is what the GNU program prints, so `cat a > b` copies a file and `cat a | cat > b` does too. The `text` column and the `hash` leave the line ending out, and the `text` column shows an invalid byte as `U+FFFD`. When a program, a file or `$( )` reads the output, these builtins print the bytes and build no table. They then add what GNU adds: `==> name <==` headers for `head` and `tail` with several files, and `name:` and `line:` prefixes for `grep` with several files or `-n`. `$( )` drops NUL bytes, as bash does. When the text goes to a program or to `head -c`, `cat` passes files of 1 MB or more in total on as it reads them, unless a later command redirects its output to a file.

`grep` on a table matches each row's text and keeps the whole row. The prefixes stay with the rows through `head`, `tail`, `cat` and another `grep`, and that `grep` matches them too, so `grep -rn x src | grep -v tests/` drops the matches under `tests/`. It matches the line with its `\r`, as GNU grep does, so `a$` does not match `a\r\n`. A file whose first 256 KiB hold a NUL byte is binary: `grep` prints `grep: NAME: binary file matches` on stderr instead of the lines, exits 0 and still counts with `-c`. `tee` and `uniq` on a table pass it through.

### Builtins and the system programs

A builtin that shares its name with a coreutils, grep, findutils or procps program exits with the status of that program, or with bash's own for a name bash implements itself, such as `test`, `printf`, `echo`, `pwd` and `kill`, for success, no match and failure alike. `grep` exits 0 when it selects a line, 1 when it selects none and 2 on an error, except that `-q` with a selected line exits 0 whatever else went wrong. The status belongs to the `grep` stage of a pipeline: `PIPESTATUS` shows it, a `where` or `first` after it does not change it, and `cat f | grep x` fuses without moving it to the `cat` stage.

`grep -c` returns one `file`, `count` row per operand, zero counts included, and prints the count the way GNU does: bare for one operand, `file:count` for several, with `-H` or with a directory under `-r`. `-l` names each file as you typed it, and `(standard input)` for input. `-` reads standard input. `-r` searches hidden files and ignores `.gitignore`, as GNU grep does, in name order, and `-R` follows symbolic links. An invalid pattern exits 2.

`scripts/verify-gnu-status.py` runs a matrix of cases under koa and under the reference program and compares exit status, `PIPESTATUS`, the files left behind and, where koa promises text, stdout. The script asks `/usr/bin/bash` which names are its builtins and uses bash as their reference, and the system program for the rest. It also fails when a builtin gains a system twin that the matrix does not cover. These differences are deliberate and the script lists each one:

| Area | koa | System program |
| --- | --- | --- |
| Usage errors (a missing operand, a bad number) | Exit 2. | Coreutils exits 1. |
| An option the builtin lacks, `head -n -N`, or any argument to `env` | Runs the system program, so the status is its own. | |
| `cat -r`, `cat -L` | koa options. | Errors. |
| `ls -a` on one directory | No `.` and `..` rows. | Lists `.` and `..`. |
| `patch` without a `line:hash` tag or a koa option, as in `patch -p1 < fix.patch` | Runs the system `patch`. `undo` does not cover it. | |
| `cp -r d d/sub` | Refuses before copying. | Copies part of the tree, then fails with the same status. |
| `dir` | Alias of `ls`. | Coreutils `dir` is `ls -C -b`. |

`scripts/verify-gnu-bytes.py` compares the bytes of `cat`, `head`, `tail` and `grep` with the system programs. The inputs are CRLF, CR, LF, a missing final newline, an empty file, NUL bytes, invalid UTF-8, a 300 KB line and mixed endings. Each case runs with stdout captured, with a redirect, with a pipe into `/usr/bin/cat` and inside `$( )`, and with one and with several files. Two differences are deliberate:

| Area | koa | System program |
| --- | --- | --- |
| `$( )` over invalid UTF-8 | A variable holds text, so each invalid sequence becomes `U+FFFD`. | bash keeps the bytes. |
| `BASH_FUNC_f%%` in the environment with another line after the function | Ignores the value and says so. | bash defines `f` and drops the other lines. |
| `cat a b \| grep x`, where `a` has no final newline | The rows of each file stay apart. | The last line of `a` and the first line of `b` are one line of the stream. |

### Safe edits with hashline

`cat`, `grep`, `head` and `tail` return `file`, `line`, `hash` and `text` columns. The `hash` is a 3-character tag of the line text. It uses the lowercase Crockford base32 alphabet (`0123456789abcdefghjkmnpqrstvwxyz`). `patch` compares tags without regard to case.

`patch` edits a line only if the line still has the tag you give. After a change by anyone else, it fails with `E_HASH_MISMATCH` and writes nothing. A tag holds 15 bits, so about 1 in 32768 changed lines keeps its tag.

`patch` keeps the ending of every line it does not touch, also in a file with CRLF, mixed endings or invalid UTF-8. A new line takes the ending of the line it replaces, and a last line without a newline stays without one.

```bash
koa -c 'cat main.rs | to json'                          # main.rs line 2 has hash x6k
koa -c 'patch main.rs 2:x6k "    let x = 2;"'          # replace one line
koa -c 'patch main.rs 1:127..2:x6k "one line"'          # replace a range
koa -c 'patch main.rs 2:x6k --delete'                   # delete a line or a range
koa -c 'printf "a\nb\n" | patch --stdin main.rs 2:x6k' # replacement text from stdin
koa -c 'patch --what-if main.rs 2:x6k "x"'              # check the tags, write nothing
```

`cat --raw` writes the bytes unchanged. `cat -L START:END` keeps an inclusive range of lines.

### Undo, redo and rollback

Before a builtin changes a file, koa saves the old one, and a symbolic link as its target. A write through a link saves the link and the file it leads to. That covers `rm`, `cp`, `mv`, `mkdir`, `patch`, `tee` and the `>` and `>>` redirects, also inside functions, loops and scripts. Each pipeline is one entry, and a compound command or function call is one entry.

```bash
koa -c 'rm notes.txt; tx-log; undo'
```

| Command | Effect |
| --- | --- |
| `tx-log` | Lists entries. Ids look like `tx_001`. |
| `undo` | Reverts the last entry. |
| `redo` | Reapplies what the last `undo` reverted, or everything the last `rollback` reverted. A new entry clears what `redo` can reapply. |
| `rollback ID` | Reverts that entry and every entry after it. |

`undo`, `redo` and `rollback` first save what they are about to replace or remove, so that the opposite command brings it back. An entry is reverted or reapplied completely or not at all: when a step fails, for example in a directory that takes no changes, koa puts back what it had changed and reports the error; a file that had to be recreated for that may have lost hard links or attributes. A `rollback` that stops names the entry that stayed and those already reverted. When they cannot keep a path, because it is larger than the limit below, unreadable or a FIFO, socket or device, they change nothing and say so. `-f` does the rest, leaves such a path and the directories that hold it, names what it left and exits 1. `redo` also refuses when a path it would change is no longer as the `undo` left it (edited, removed, or a directory with other entries), unless `-f` is given.

What a command changed but koa could not save is named by `undo`, which restores everything else and exits 1. An exit status of 0 means every file is as promised. If putting back after a failed step fails too, the message names those paths, and `tx-log` lists an entry `unfinished restore of tx_NNN` that `undo -f` restores. `rollback` reverts one entry after the other: when it stops at one, `redo` brings back those already reverted.

A restored file is written beside the old one and renamed over it, so restoring never writes through a symbolic link and a killed koa leaves the old file or the new one. A koa killed in the middle can leave some files of an entry restored and others not, and its unfinished copy beside a file, named `.koa-undo-*`. The new file takes the owner, group and extended attributes (ACLs among them) of the one it replaces; when they cannot be passed on to it, the command says so and exits 1. The saved file itself is written instead when it has other hard links, or when a new file cannot stand in for it; a killed koa can leave that one half written. A hard link that `rm` or `mv` broke is not made again, so two former names of one file can end with different content.

An external program such as `touch` or `sh` can change files that koa did not record. After one runs, `undo` refuses with `E_TX_OPAQUE` when it cannot show that the files of the last entry are unchanged. `undo -f` and `rollback ID` overwrite those changes; `redo` still brings them back. If an external program ran before anything was recorded, `undo` also refuses.

Snapshots live in private files without a name (`O_TMPFILE`) on the filesystem of the changed file, so no directory listing shows them and the kernel frees them when koa exits or is killed. When koa cannot make one beside the changed file, it keeps the copy without a name in the spill directory (see [Output limits and spills](#output-limits-and-spills)). On a filesystem with reflinks a snapshot costs no extra space. Otherwise koa copies, up to 64 MiB and 10,000 paths per entry, and what is beyond that is not saved. The ledger holds the last 50 entries.

### Jobs

End a line with `&` to run it in the background. `jobs`, `fg`, `bg`, `wait`, `kill %1` and Ctrl-Z work as in bash, and `$!` is the last background pid. A background command that uses a builtin or a compound command runs in a child `koa` that starts with a copy of the shell state and the sandbox policy. Its variable and directory changes do not come back, and over RPC its output is dropped. A compound command or function in a multi-stage pipeline also runs in a child `koa`.

`ulimit -u N` caps the processes of your whole user, so a runaway script stops before it fills the machine: `koa -c "ulimit -u 5000; ./agent-command"`. Without `-S` the limit can not be raised again.

### The interactive shell

Before the first prompt, koa runs `~/.koarc` one line at a time, so keep each `alias`, `export` or `source` on its own line. `KOA_RC=FILE` names another file. An empty `KOA_RC` runs none. `-c`, scripts and RPC never read it. koa reports a syntax error and still runs the rest of the file.

The prompt parses one line at a time, so put multi-line `if`, loops and functions in a file.

| Key | Effect |
| --- | --- |
| Up, Down | Walk the history. |
| Ctrl-R | Search the history. Ctrl-R again finds the next match. Enter runs the match, Esc or Ctrl-G cancels. |
| Right at the end of the line, End, Ctrl-E | Accept the grey suggestion from history. |
| Alt-F | Move one word right, or accept one word of the suggestion at the end of the line. |
| Alt-B | Move one word left. |
| Tab | Complete commands, aliases, flags, paths, and the columns of the previous builtin after a pipe. |
| Ctrl-A, Home | Move to the start of the line. |
| Ctrl-U, Ctrl-K, Ctrl-W | Delete to the start of the line, to the end, or the previous word. |
| Ctrl-C | Clear the line. |
| Ctrl-D | Exit on an empty line. |

History goes to `~/.koa_history` as one JSON object per line, with mode 0600, and koa never writes it through a symlink. `history [N]` prints it as a table.

## For agents

`koa --rpc` reads one JSON request per line on stdin and answers on stdout. `koa --socket PATH` speaks the same protocol on a Unix socket. Requests on one connection run in order. A request larger than 16 MiB gets `E_RPC_FRAME`.

The socket's directory must be yours with mode 0700. koa creates the socket with mode 0600 and serves only your own user. A second server refuses to start over a live socket, over a socket another server claims through its `PATH.lock` file, or over a file that is not a socket. A server serves at most 64 connections at once and closes the rest.

A response is `{"id":..,"result":{..}}` or `{"id":..,"error":{"code":"E_..","message":"..","span":..,"hint":..}}`. Unknown request fields and unknown `params` fields are an error.

### Methods

| Method | Params | Result |
| --- | --- | --- |
| `session.create` | `policy`, `memory_mb`, `idle_secs` | `session_id`, `landlock_abi`, `signal_scope`, `limits` |
| `session.fork` | `session_id`, `isolated`, `memory_mb`, `idle_secs` | The same fields, with a new `session_id`. |
| `session.snapshot` | `session_id` | `snapshot`, a JSON string. |
| `session.close` | `session_id` | `closed`: the ids ended, the session first, then its isolated forks. `still_running`: those whose process had not exited after 5 seconds. |
| `session.restore` | `snapshot`, `policy`, `memory_mb` | The same fields, with a new `session_id`. |
| `session.schemas` | none | `schemas`: name, description, flags, columns and `reads_input` of every builtin. |
| `exec` | see below | Events, ending in `completed`. |

Each session keeps its own directory, variables, functions, aliases, options and undo ledger. A fork copies directory, variables, functions, aliases and options into a new session that has its own undo ledger. Changes in the fork stay there. With `isolated: true` the fork also refuses to remove the parent's working directory and expires with the parent.

`session.close` ends the worker, deletes its undo store, and replies after the process has exited. It also ends the session's isolated forks, and their isolated forks in turn. Forks made without `isolated` keep running. If a worker has not exited after 5 seconds, `still_running` in the reply lists its id; the id is already gone either way. A request still in flight on a closed session gets `E_SESSION_LOST` or, if the kill finished it first, `completed`. Any later request to a closed id, including a second `session.close`, gets `E_SESSION_NOT_FOUND`. A client that makes many forks should close the ones it is done with: forks made faster than they expire can run the host out of processes, and `session.fork` then fails with `E_SPAWN` or `E_RPC_THREAD`.

### Session processes and limits

The server only routes requests. Each session runs in its own `koa --worker` process, started by `session.create`, `session.restore`, `session.fork` or an `exec` with `auto_create`, so one session's crash or memory blow-up cannot reach another. The `pid` in `process_spawned` is the worker's.

- **End of a session.** A session ends when it is closed, when it expires idle, when its worker dies (killed, crashed or out of memory) or when the server exits. koa then kills every command and background job it started, `setsid` and double-forked processes included. On SIGTERM or SIGINT the monitor does this for every session before it exits. At stdin EOF it first finishes the requests it has read, as long as the client still reads stdout; when stdout is closed too, it ends the sessions at once. A SIGKILLed monitor runs no handler: each worker ends its own session as the control socket closes and its supervisor sweeps the rest, and a worker that cannot exit takes the supervisor's two-second grace.
- **A builtin that waits to open a FIFO** cannot be interrupted. After a timeout such a session answers `E_SESSION_BUSY` until the other end is opened or the session is closed.
- **Expiry.** A session expires after 15 idle minutes. `KOA_SESSION_IDLE_SECS` at server start sets this in seconds (default 900). A fork expires after 5 idle minutes, or the server's value when that is shorter. `session.create` and `session.fork` may ask for a shorter `idle_secs`, never a longer one. Expiry also ends running jobs, so a job that must outlive the timeout needs a longer server value. The worker checks every quarter of the session's idle time, at most 30 seconds apart.
- **Worker loss.** If a worker is killed, aborts or hits its memory limit, its pending requests get `E_SESSION_LOST` (the message says how it ended), and later requests for the session get `E_SESSION_NOT_FOUND`.
- **Limits.** `session.create`, `session.fork` and `session.restore` answer with `limits`: `{"memory_mb": N, "idle_secs": N, "cgroup": true|false}`, what that session got. A session starts with the server's memory default, a quarter of the memory the monitor can use (total RAM, or the monitor's own `memory.max` when that is tighter), clamped to between 2 and 16 GiB; `KOA_SESSION_MEMORY_MB` at server start overrides it, and a value below 1 GiB refuses to start. A request only attenuates: `memory_mb` must be at most the server's value, or the parent's for a fork, and a larger request is refused with `E_PARAM` naming the ceiling; a fork that asks for nothing inherits its parent's value. Where cgroup v2 is delegated to you, the server gives each session its own cgroup: `memory.max` of that size, swap off, `pids.max` 1024 and a low `cpu.weight`, so a CPU bomb slows the session that is bombing but cannot starve the monitor, which keeps routing and answering for the others. The cgroup is then the limit: workers take no rlimit cap, and a session whose cgroup cannot be set up is refused rather than run unbounded. Without delegation the worker sets the data segment limit of every process in the session, itself included, to soft = hard = that size: the cap is per process, inherited by every child, and cannot be raised, since raising a hard limit needs a privilege the session does not have; set `KOA_SESSION_CGROUPS=off` to force this. The server logs the memory it resolved, where it came from, and the mechanism it found at start. When a worker dies or expires its cgroup is killed and removed, or, without cgroups, every process in its session is killed. A worker itself never leaves a core dump. Programs it starts follow the `ulimit -c` they inherit.
- **Accident containment, not a sandbox.** An unconfined session runs as your user and can leave the cgroup limit: it can write its own cgroup files and raise the `memory.max` they carry; the rlimit fallback cannot be lifted from inside a session. A session confined by `writable_paths` cannot write cgroupfs. A dedicated systemd unit for the server needs `OOMPolicy=continue`, or the first session that hits its memory limit makes systemd stop the unit.
- **Session count.** At most `KOA_MAX_SESSIONS` sessions (default 256) are live at once; `session.create`, an `exec` with `auto_create`, `session.fork` and `session.restore` beyond that get `E_SESSION_LIMIT`.
- **Stalled workers.** A worker that stops in the middle of a line for 30 seconds is ended with `E_SESSION_LOST`.
- **Ids.** A `session_id` that koa makes up holds 128 random bits, and nothing outside the server shows it. A client that picks its own id with `auto_create` shares that session with every process that can guess the name. A request id is at most 4096 bytes and a `session_id` at most 256. A request whose id is already in flight on the same session, or a second id-less request while one is in flight, is refused with `E_RPC_PARAMS`; reuse an id once its `completed` event or response has arrived.
- **Fork.** `session.fork` runs after the requests that came before it on that connection. The copy is at most 128 MiB: a larger session answers `E_SNAPSHOT` naming the limit and keeps running. More than 64 forks of one session outstanding at once get `E_SESSION_BUSY`.
- **Trust.** Any connection of your user can use any session id, as `KOA_SOCK` attach already does.

### exec

`exec` takes these params.

| Param | Meaning |
| --- | --- |
| `session_id`, `command` | Required. A syntax error returns an error with a code, a span and a hint, and runs nothing. |
| `policy` | `allow_network`, `writable_paths` and `dry_run`. See [policies](#policies). |
| `timeout_ms` | Stops the command and its child processes, then completes with exit code 124. |
| `max_output_bytes` | Cuts the output. See [output limits](#output-limits-and-spills). |
| `format` | `json` (default) sends tables as `records` in `stream_chunk`. `compact` sends one `compact` string. `text` sends `stdout` text. |
| `stream_rules` | List of `name`, `pattern` and `abort_on_match` (default `true`). A line that contains the pattern sends `rule_triggered`. With `abort_on_match` the run ends with exit code 1. |
| `auto_create` | Creates the session if `session_id` does not exist. See [policies](#policies) for its ceiling. |
| `initial_cwd` | Starting directory of an auto-created session. |

`exec` streams these events, each with the request `id`:

| Event | Fields |
| --- | --- |
| `process_spawned` | `pid` of the session's worker process, `argv` (the command text) and `cwd`. Sent once per exec. |
| `stream_chunk` | One of `records`, `compact`, `stdout` or `stderr`. |
| `policy_blocked` | `reason` and `command`. Nothing ran. `completed` follows with exit code 1. |
| `rule_triggered` | `rule` and `matched_line`. |
| `completed` | `exit_code`, `duration_ms`, `mutated_files_manifest` (files builtins changed), `read_files_manifest` (files builtins read, omitted when empty), `landlock_status` (`not_requested`, `fully_enforced` or `not_enforced`), `truncated` and `spill_uri`. |

Exit codes: 0 success, 1 failure, 2 syntax error or usage error, 124 timeout, 127 command not found.

### Policies

`policy` takes `allow_network` (default `true`), `writable_paths` and `dry_run` (default `false`). Leave `writable_paths` out, or send `null`, for no write limit. An empty list makes the session read-only. A list of directories limits writes to them. A writable path that does not exist is an error. A relative path resolves against the directory where the session started.

The first policy a session gets is its ceiling. That is the `policy` of `session.create`, the `policy` of `session.restore`, or the `policy` of the `exec` that creates it with `auto_create`. A session made without a policy has no ceiling. Forks keep the ceiling of their parent. A restore takes the ceiling in its own request, not the one of the session that made the snapshot. The monitor remembers each restricted session id's ceiling as an opaque tombstone (up to 65,536 entries, never evicted), so recreating the same id after worker death, idle expiry or `session.close` cannot widen it.

An exec can only narrow the ceiling:

- An exec with no policy gets the ceiling.
- `allow_network` is true only if the ceiling and the exec both allow it.
- `dry_run` is true if the ceiling or the exec sets it.
- Every `writable_paths` entry of the exec must lie under a ceiling path, or the exec is blocked. The exec's list replaces the ceiling's list, and an empty one makes the exec read-only. An exec that leaves the list out keeps the ceiling's.

koa checks every command in the parsed text, including loop and function bodies, and blocks by command name before anything runs. Dynamic commands such as `eval` and `source` are blocked under a confining policy. This check is [not the guarantee](#sandbox-guarantees-and-limits).

### Attach variables

`koa -c STRING` attaches to the server named by `KOA_SOCK`, runs the command there, and exits with its exit code. The command runs in the session `KOA_SESSION` (default `default`), which koa creates on first use in the current directory. These variables set the request:

| Variable | Meaning |
| --- | --- |
| `KOA_WRITABLE_PATHS` | Colon-separated directories. |
| `KOA_ALLOW_NETWORK`, `KOA_DRY_RUN` | Booleans: `1/true/yes/on` or `0/false/no/off`. |
| `KOA_TIMEOUT_MS`, `KOA_MAX_OUTPUT_BYTES` | Plain integers. |
| `KOA_FORMAT` | `text` (default), `json` or `compact`. |
| `KOA_META_LOG` | A file that receives each `completed` event as a JSON line, mode 0600. |

With only `KOA_SOCK` set, koa runs the command itself when the server is unreachable. When any of the five policy variables is set, koa never runs a command itself. It exits with code 2 and runs nothing when:

- The server is unreachable or busy, or another user runs it.
- A value is empty or does not parse, or `KOA_WRITABLE_PATHS` names no directory.
- The invocation cannot attach: `-e`, `-u`, `-f`, `-o`, `--tsp`, a script, a script name, `-s` or stdin.

Two runs are exempt: the interactive prompt, where a person is typing, and koa's own background children, which carry the policy of the session that started them. `-n` runs nothing and is also exempt. A confined child does not get `KOA_SOCK`.

The first command in a session sets its [ceiling](#policies), so give every `KOA_SESSION` the same policy variables each time.

### Output limits and spills

Without `max_output_bytes`, koa captures stdout and stderr up to 64 MiB each. It drops the rest, ends the output with `[koa: output truncated]` and sets `truncated: true`.

With `max_output_bytes`, koa cuts the output there, sets `truncated: true` and returns `spill_uri`. It points at a 0600 file that holds the full output, redacted and capped at 64 MiB. The file lives in `$XDG_RUNTIME_DIR/koa`, or in `koa-<uid>` under the temp directory when that variable is unset; restricted workers write inside a per-worker `w<pid>-<nonce>` subdirectory created and leased at birth. The directory is 0700 and owned by you. The monitor runs a periodic `koa --sweep` janitor (every 30 seconds by default, configured by `KOA_SWEEP_SECS`) that removes spill files older than an hour and unleased `w*` spill leaves.

### Redaction

After `curl`, `wget`, `nc`, `ssh`, `scp` or `rsync` runs, by name or path, the session stays tainted. From then on koa replaces secrets with `[REDACTED]` in every output path: records, text, stderr, spill files, rule matches and `session.snapshot`. It does this before `max_output_bytes` cuts the output.

A secret is the value, at least 8 bytes long, of an exported variable whose name ends in `_KEY`, `_TOKEN`, `_SECRET` or `_PASSWORD`, in any case. The values in koa's own startup environment count. The session remembers the values that leave its environment, so a value stays masked after you unset the variable or copy it into another one. It forgets the oldest values beyond 256 values or 64 KiB.

Redaction is a literal match, not a boundary. It matches the raw value and the encodings koa writes itself: JSON, CSV, TSV, Markdown, shell quoting, `printf %q`, and the escaped patterns that `set -x` prints for `[[ ]]`. A multi-line secret is also masked line by line, for each trimmed line of 8 or more bytes with at least 3 distinct bytes, so a command that cuts it into records or lines does not leak those lines. That masks the public lines of a secret too, such as the `BEGIN` and `END` lines of a PEM. At most 512 lines and 64 KiB of lines are masked in all. Half is kept for the values in koa's own startup environment and the rest is shared evenly between the session's values. Past that only the whole value is matched. Shorter lines are masked only in text and compact output, not in JSON records or spill files. These cases are not covered:

- A command that transforms the secret, such as `base64`, `rev` or `cut`.
- A number parsed from text. `from csv` reads `007654321` as `7654321`, which prints differently.
- An external program's own quoting of a value, for example the system `rm` echoing a path. Lines of 8 or more bytes of a multi-line secret are still masked inside that quoting.
- A tool's own JSON escapes such as uppercase `\u00E9` or PHP's `\/`, and a value trimmed to under 8 bytes.

## Sandbox guarantees and limits

A policy that confines anything (`writable_paths`, `dry_run` or `allow_network: false`) needs Landlock. If the kernel cannot enforce what the policy asks for, koa refuses session birth (`session.create`, `session.restore`, or `auto_create`) with `E_POLICY` and refuses any narrowing exec with `policy_blocked` and the reason, and nothing runs. A session with no policy runs on any kernel. `session.create`, `session.fork` and `session.restore` report the kernel's `landlock_abi` and `signal_scope` (`true` when the worker is confined with `LANDLOCK_SCOPE_SIGNAL`). `KOA_LANDLOCK_ABI_MAX=<n>` can cap the reported ABI downward for testing; it never widens capability.

| Feature | Landlock ABI | Linux | If the kernel is older |
| --- | --- | --- | --- |
| Write confinement (`writable_paths`, `dry_run`), including `truncate(2)` | 3 | 6.2 | Restricted birth / exec is refused. |
| `allow_network: false`, TCP bind and connect | 4 | 6.7 | Restricted birth / exec is refused. |
| `ioctl` commands specific to a device file the child opens, except on `/dev/null` and under `writable_paths` | 5 | | Device `ioctl`s are not restricted. |
| Abstract Unix sockets, and signals to processes outside the worker / exec (`signal_scope: true`) | 6 | 6.12 | Worker stays confined, `signal_scope: false`; signals to the monitor and sibling workers are not blocked. |
| Connecting to pathname Unix sockets | 9 | | Not restricted. See below. |

The kernel enforces this on the restricted worker process itself (applied on its main thread with `PR_SET_NO_NEW_PRIVS` before any command runs) and on every child process it spawns, background children included. The helper worker serving `session.schemas` confines itself with `dry_run: true` and `allow_network: false` on ABI >= 4 (or `dry_run: true` on ABI 3).

- For a restricted worker, writes, creation, removal, renames, links and truncation happen only under the `writable_paths` directories, plus the worker's own leased spill leaf. Output redirected to `/dev/null` is allowed too. Its children never receive the spill leaf. `dry_run` allows none, even when `writable_paths` is set, and koa refuses `> /dev/null` under it too. Reads are not confined.
- On Landlock ABI >= 6, restricted workers cannot signal the monitor or sibling sessions' workers (`signal_scope: true`), while still signalling their own jobs. Unrestricted sessions have no Landlock domain and can still signal same-uid processes.
- A file descriptor that `exec 3>file` left open is closed when a later exec has a different `dry_run` or `writable_paths`, so it cannot carry a write across policies.

Inside koa:

- Each writable root is opened when the exec is admitted and held until it ends. `cp`, `mv`, `rm`, `mkdir`, `tee`, `patch`, redirections and `undo` resolve their targets beneath it. A path that leaves the root by `..` or by an absolute symlink is refused. `cp -r` and `rm -r` never follow a link inside the tree.
- Under `dry_run`, koa starts no external program. The executor refuses each one where it would spawn it, so function names, `command`, `exec`, `trap` bodies and `$(...)` inside arithmetic cannot get one past it. Only koa's own child process for background jobs, pipeline stages and process substitutions still starts, with the same policy. `dry_run` also refuses `tee`, `uniq` and any builtin given an option that koa leaves to the real program. `cat` reads regular files, `/dev/null` and process substitutions (up to 16 MiB from a substitution) and refuses any other device, FIFO, `/dev/stdin` and `/dev/fd/N`.

The command-name check only gives an early, readable `policy_blocked`. The kernel, the in-process roots and the refusal to spawn under `dry_run` are the guarantee. The check reads names as written and is not a sandbox: `$cmd` with `cmd=source` passes it and runs, still held to the policy. `/usr/bin/touch` and `bash -c` pass it too, and with `writable_paths` only Landlock stops their writes.

Landlock cannot enforce these, so a policy does not stop them:

- `chmod`, `chown`, `utimes` and extended attributes on files the user owns. Under `dry_run` no external program starts, so this matters with `writable_paths`, where such a program can change modes outside the roots.
- UDP and every other non-TCP network traffic. `allow_network: false` covers TCP only.
- Reading any file the user can read, including `/proc` entries of the server.

`koa --socket` closes a connection that comes from inside a session with a policy. Landlock stops that connection from ABI 9. Below it, the server looks up the client's ancestors in `/proc` and refuses it when one of them supervises a session that was created with a restrictive policy or has run an `exec` with one. It also refuses a client under another koa server's session when `no_new_privs` is set on it. If it cannot trace the client, it refuses. A command without a policy can still attach.

Known gap, called I1: below ABI 6 a confined command can kill its own supervisor, after which nothing links it to its session, and connect. Do not rely on a confining policy next to a `koa --socket` server there. On any kernel the policy limits commands, not clients: any other process of your user can connect, use a session whose id it knows, or create a session with no policy.

## Development

`scripts/check.sh` runs what CI runs, in parallel. `check.sh lint`, `tests [N/M]`, `binary [N/M]`, `fuzz`, `platform` and `speed` run one part; CI runs each on its own machine. `platform` needs root to mount a btrfs volume and `speed` needs valgrind, so a plain `check.sh` leaves both out. `speed` counts the CPU instructions of 15 scripts and fails when one needs over 2% more than on `main`.

| Step | What it runs |
| --- | --- |
| Detectors | `scripts/hard-constraints.sh`: no `sh` or `bash` program names in `crates/*/src`, only allowlisted files at the repository root, no lint suppression except `clippy::disallowed_methods` with a reason, `unsafe` only in allowlisted files, no banned dependencies, and fixed direct dependencies for the core crates. `clippy.toml` disallows path-based writes and direct spawns outside the confinement and spawn modules. |
| Format and lint | `cargo fmt --check`, `taplo fmt --check`, `typos`, `cargo deny check`, `cargo machete`, `cargo clippy -D warnings`. |
| Tests | `cargo nextest run`. Flaky tests fail. `crates/shell-cli/tests/cli` drives the built binary and the RPC server, including a policy-by-effect-route matrix, secret canaries for redaction, and tests that compare duplicated facts such as option names and hashline tags. |
| Speed | `scripts/bench.py KOA --bash BASH` runs 33 everyday scripts in koa and bash and 14 operations at two sizes. It fails when koa is slower than bash or a cost grows faster than its input. Run by hand on a quiet machine, not in CI. |
| Real-binary checks | `scripts/run-verify.py` runs every `scripts/verify-*.py` against the built `koa`. They compare builtins with bash, Python and GNU coreutils, run the bash-oracle corpus in `scripts/posix-cases/`, and drive the terminal through a pty. |
| Fuzz gate | `scripts/fuzz-gate.py` runs `scripts/fuzz-posix.py` at seed 1 over 2000 snippets under bash and koa. Every divergence class must be in `scripts/fuzz-known.json` with a reason. A listed class that stops reproducing also fails the gate. `seen` holds a hash of the full scripts and outputs already explained, so the gate minimizes only a failure it has not seen in that exact form. |

`check.sh` needs `cargo-nextest`, `cargo-deny`, `cargo-machete`, `taplo`, `typos`, `python3`, bash and GNU coreutils. To run the corpus alone, or to search deeper:

```bash
python3 scripts/verify-posix.py target/debug/koa
python3 scripts/fuzz-posix.py target/debug/koa --count 1000
KOA_UNDO_DEPTH=5 cargo test -p shell-builtins --release --locked --test undo_ledger_exhaustive
```

### Proofs and model checks

`proofs/glob` and `proofs/fusion` are Lean 4 models of the pattern matcher and of the `cat | first|last|skip` window. Lean proves them for all inputs of the model. The Rust code is not proved. Differential tests compare it with the model, up to a count. `check.sh` and CI do not build the Lean proofs.

The skills in `.omp/skills/` say how to run the checks that `check.sh` leaves out. Use `verify-proofs` after a change to the pattern matcher or the fusion code, and `verify-policy-ceiling`, a TLA+ model of the session policy ceiling with a replay against a built `koa`, after a change to sessions, the policy or the socket. `verify-koa` shows how to drive koa over RPC by hand.

## License

MIT
