# Architecture

This document maps the code. Read it before changing the executor or adding a command.
`README.md` covers usage.

## Crates

`shell-builtins` builds on `shell-syntax`, `shell-value`, `shell-kernel`, and `shell-surface`.
`shell-rpc`, `shell-tui`, and `shell-cli` build on `shell-builtins`.

- `shell-syntax` parses a script into a `Program`: list items, pipelines, simple commands, redirections.
  It does not expand words or know any command names.
- `shell-value` defines `Value` (`Empty`, `Bytes`, `Batch`), `RecordBatch`, `StructuredDiagnostic`, Hashline tags, and taint levels.
  A batch is a `Schema`, a vector of 16-byte `Cell`s, and one text arena. A consumer reads it through `Row` and `Datum`, and reshapes it with `retain_rows`, `order_by` and `take_rows`, and `select_columns`.
  A builtin writes rows with `Rows` over a `record!` struct, which fixes the columns and their order, or with `DynRows` when the columns are only known at run time.
  `Records` is the one JSON encoder: `to json`, ACP, TSP and RPC records all use it, with sorted keys and no null cells.
  An external stage gets `RecordBatch::write_lines` instead: the column a `record!` field marks `#[text]` (`text` for Hashline rows, `name` for `ls`, `path` for `find`), else a lone column, else tab-separated cells with `\t`, `\n`, `\r` and `\\` escaped. `select` clears the mark, so picked columns arrive as picked. A `>` redirect still writes JSON lines.
  The builtin `grep` matches a table row against that same text (`Row::write_line`), with a column named `text` standing in when none is marked, and keeps whole matching rows.
- `shell-kernel` owns `Session`: cwd, environment, jobs, the kill switch, the tx ledger, and the copy-on-write overlay.
  It also spawns and waits for process groups, and owns `History`, the `~/.koa_history` file the line editor appends to and the `history` builtin lists.
- `shell-builtins` is the executor and every builtin command.
- `shell-surface` renders a `Value` for a terminal, for TSP frames, and in the compact sigil format.
  The width is the last stage's own `COLUMNS` assignment, else the session's `COLUMNS`, else the size of stdout's terminal (80 when that reports 0 columns), and `None` unless stdout is a terminal.
- `shell-rpc` serves NDJSON-RPC and ACP over stdio or a socket. It runs the same executor with a capturing `Sink`.
- `shell-tui` is the line editor, highlighter, and completer.
- `shell-cli` is the `koa` binary. It picks a mode and calls into the crates above.

## Executor flow

`Session::parse` first expands aliases, then calls `shell_syntax::parse`; the CLI and both RPC servers use it, so a session's aliases apply in every mode.
`expand_aliases` in `shell-syntax` is a textual pass over the lexer's tokens, as in bash: a word in command position (the start of the line, after `|`, `&&`, `||`, `;`, `&`, a newline, `(`, a keyword such as `then`, an `X=1` prefix or a leading redirect target) that is a bare, unquoted alias name is replaced by its value.
The value is scanned the same way with that name marked active, which stops recursion, and a value that ends in a blank makes the next word eligible too.
It stops at the first token the lexer rejects (`$(`, `${x:-y}`) or at a here-document, and leaves the rest of the line as written.
`Session` holds the table (`aliases`), so a forked session starts with its parent's aliases and each RPC session has its own.
Then `parse` turns the script into a `Program`.
`run_program` walks the list items and applies `&&`, `||`, and `;` against the last status.
`run_pipeline` handles one item.
If the item is a single foreground simple command whose name has `Placement::SoleStage`, it runs through `Builtin::run_alone` and returns.
Otherwise `run_pipeline` opens a tx ledger entry, builds one `Stage` per command, runs the stages, and closes the entry.

`build_stages` expands each word and classifies the stage.

- An assignment-only command sets session variables.
- A name found in the registry with `Placement::Any` is a builtin stage.
- A function name is a function call; a compound command runs in the shell; a `SoleStage` name that is not alone runs in a detached child.
- Everything else is an external process.

Compound commands, function definitions and function calls run in the shell itself (`compound.rs`): `if`, loops, `case`, `[[ ]]`, `(( ))`, brace groups and subshells (a scoped copy of the shell state), with `Flow` (`Break`, `Continue`, `Return`, `Exit`) unwinding through them. The `errexit` exemptions (conditions, non-final `&&`/`||` members, `!`) are a condition depth on the session that `run_list` consults. A compound command or function that is one stage of a multi-stage pipeline, and any background compound or function, runs in a child `koa -c '<source>'` instead: `detach::stage` serializes variables (unexported ones too), functions as source text, options, positional parameters, cwd and aliases into an anonymous memfd that the child reads from `--state-fd 63`, so the stage streams and a kill reaches its process group. `source` and `eval` parse at run time; `trap` supports `EXIT` and `ERR`; `exec cmd` replaces the process under `koa -c`, `koa FILE` and `koa -s`, and still runs the command and exits under RPC.

`run_stages` runs the stages in order.
A builtin stage receives the previous value as `Value`, or reads its input first: a stdin redirect, the shell's own stdin when `reads_input` says so, or the bytes of a pipe from an external process.
A builtin produces a `Value` for the next stage.
The last stage hands its value to the `Sink`.
External stages are launched in one process group and joined to their neighbours with pipes.
Output goes to the `Sink`, either the terminal or an RPC channel.
A background pipeline with a builtin stage does not run in the shell. `run_pipeline` replaces its stages with one detached stage, `koa --state-fd 63 -c '<pipeline source>'`. That stage runs through `launch_external` like any other background process: its own process group (every background job has one, also under `koa -c`, so jobs never collect each other's exit status), a job in `session.jobs`, and an opaque tx.
The child starts from a copy of the shell state; its variable and cwd changes do not come back.
`wait`, `fg`, `bg`, `jobs` and `kill %N` work on `session.jobs`. `reap_background_jobs` keeps the id, pid and status of finished jobs in `session.finished_jobs`, so `wait` still finds a job the prompt already reported. `$!` is the last background pid, kept in `SessionEnv`. A job remembers its last stage's pid and exit status, wherever that stage ended: in `reap_background_jobs`, in `wait`, or in the foreground before a Ctrl-Z. `wait` polls with `WNOHANG` so an RPC timeout, which trips the kill switch, ends only the wait and not the job.
Errors are `StructuredDiagnostic`s. The sink prints them, and `diag_status` maps them to an exit code.
On a terminal the table renderer gets that width (`shell-value`'s `fit.rs`) and measures cells in display width, not bytes.
A table that does not fit first drops its `#[detail]` columns (`help` marks `flags`), then cuts the widest columns with `…`.
A single row that does not fit prints one `name  value` line per column, wrapped.
Without a width the renderer is the old byte-width one, so pipes and files see the same bytes as before.
A builtin can also report failures that did not stop it; see Operand failures.

## Startup file

`shell-cli` runs the startup file only in the interactive branch of the REPL, before the first prompt (`rc.rs`).
`$KOA_RC` names the file (empty means none), else it is `~/.koarc`; `--norc` skips it. A missing default file is silent, a missing `$KOA_RC` file prints one line.
Each line, with `\`-continuations joined, goes through `Session::parse` and `run_program` like a typed line, so an `alias` line affects the lines after it and a bash-construct line goes through env capture. A syntax error prints with its file and line number and the next line still runs.
`koa -c`, the RPC servers and a script piped into `koa` never read it.

## Registry

Every builtin is a unit struct that implements `Builtin`.
Its `Signature` is the single description of the command: name, aliases, description, flags, output columns, `InputMode`, `Placement`, `TxPolicy`, and `strict_options`.
`REGISTRY` in `builtins/mod.rs` lists all commands. `lookup` finds one by name or alias.

Everything else is derived from the signature.

- The executor classifies stages with `lookup` and reads `placement`, `tx`, `strict_options`, and `reads_input`.
- `help`, `discover`, and the RPC `session.schemas` method iterate `catalog()`.
  The catalog is the registry without `SoleStage` commands, which are shell control rather than tools.
- Completion and highlighting use `lookup` and the signature's flag spellings and columns.

Invariants:

- A name or alias appears in exactly one signature.
- `catalog()` order is the order of `REGISTRY`. `discover` breaks score ties by that order.
- A `SoleStage` command implements `run_alone` and never runs as a pipeline stage.
- Builtins take `&mut Session`. They do no terminal I/O except through the `Value` they return, apart from `SoleStage` commands, which get the `Sink`.
- A builtin with `strict_options` owns exactly the options in its `flags`. When a stage uses another option and the session's `PATH` has an executable of that name, `build_stages` makes it an ordinary external stage with the original argv: text output, an opaque tx, policy and job control as for any external command. The first fallback of each command in a session prints one `koa: <cmd>: '<option>' is not built in, running <path>` line to stderr. A known option with a bad value stays `E_ARGS`, and a `SoleStage` command never falls back.

## Arguments

`Signature::flags` is a list of `Flag`s: a short name, a long name, whether it takes a value, and a help line.
`args::Args::parse` is the only parser. It follows POSIX utility syntax plus GNU long options:
short clusters (`-rf`), `-n5` and `-n 5`, exact long names (`--force`, never a prefix or a substring), `--long=value`, `--` to end options, and a lone `-` as an operand.
An unknown option or a missing value is `E_ARGS`, which `diag_status` maps to exit status 2, before the command touches anything.
`Args::unknown_option` runs the same parser and reports the first undeclared option, so the executor can tell it from a bad value and hand the stage to the real program (see Registry).
`Flag::predicate` declares a single-dash long option (`find -name`) and `Flag::numeric` lets `-5` stand for the flag's value (`head -5`, `kill -9`).
`Args::parse_leading` is the `echo` variant: options only before the first operand, and a dash word it does not know is text.
`help`, `discover`, the RPC `session.schemas` method, and Tab completion render the same list with `flag_spellings`.

## Word expansion

`word_expand::expand_words` turns a command's words into its argv, in bash's order: brace expansion, then variables and `~`, then pathname expansion.
`Field` holds one expanded word as text plus runs that record which bytes came from literal text, from an unquoted variable, or from a quote, a backslash escape or `~`.
Only the first kind opens a brace group, and quoted bytes never act as a pattern.
A word with no `{`, `*`, `?` or `[` outside quotes skips all of this and costs one string.

`brace` expands `{a,b}`, nested groups, and `{1..5}`, `{05..8}`, `{a..e}`, `{1..10..3}` sequences. A group that is not valid, such as `{a}` or `{`, stays literal.
`pathname` matches one path segment at a time against a `pattern::Pattern`, the same matcher `case`, `[[ ]]` and `${x#pat}` use, and reads each directory once.
Names are sorted bytewise within each directory, which is C-locale order, and a name that starts with `.` matches only a segment that starts with a literal `.`.
`.` and `..` never match. A pattern that matches nothing, or fails to compile, stays as the literal word. A trailing `/` keeps only directories.
`[` reads `[!x]` and `[^x]` as negation. `?` and a bracket match one Unicode scalar. POSIX classes such as `[[:alpha:]]` work.
A non-UTF-8 file name is never matched.

The expansion applies to command words only. Assignment values and redirection targets go through `expand_word`, which does neither.
`command_word` reads the first word without touching the file system, for the ledger summary.

## Operand failures

A command that takes many operands (`rm`, `cp`, `mv`, `mkdir`, `cat`, `head`, `tail`, `stat`, `ls`, `grep`, `kill`) does not stop at the first failure.
It calls `Session::report` for each operand that failed and carries on.
After the command returns, the executor prints every report to the sink's stderr and turns the stage status into 1.
A usage error is different: it is returned as `Err`, so it is fatal and exits 2 before any operand is processed.

## Tx ledger

`Session` keeps a bounded list of `TxRecord`s.
`run_pipeline` calls `begin_tx` before the stages and `finish_tx` after them.
A command that changes files calls `record_preimage` or `record_tree` before touching a path and `record_mutation` after.
`finish_tx` drops entries that captured nothing.
`undo` and `rollback <id>` restore preimages newest first.
Commands with `TxPolicy::Skip` (`undo`, `redo`, `rollback`, `tx-log`) do not open an entry, so they do not appear in the ledger they read.
An external process or a sub-kernel command (`@py`, `@js`) can change files the ledger cannot see.
It marks the newest entry `opaque_after`. `undo` then refuses, and `rollback <id>` still works.
With an empty ledger there is no entry to mark, so the session keeps the marker itself until the next transaction captures a path. `undo` refuses with `E_TX_OPAQUE` meanwhile.

### Snapshots

A preimage of a file is a snapshot file on disk, never bytes in memory.
The store is `<start cwd>/.koa/undo/<pid>-<session uid>/`, created on the first snapshot, in the directory that the CoW workspaces already use.
`undo_store::UndoStore` makes each snapshot with a reflink (`FICLONE`), which shares blocks and costs the same for a 1 MB file and a 10 GB file. Where the filesystem cannot clone (tmpfs, another mount), it copies instead.
Only copied bytes count against the 64 MiB per-record limit, and a record holds at most 10,000 paths. Over either limit the record is marked `opaque_after`, so `undo` refuses instead of restoring less than it should.
A `Snapshot` deletes its file when dropped, so evicting a record from the 50-entry ledger frees its snapshots.
The store holds an exclusive `flock` for the life of the session and is removed when the `Session` drops.
`CowWorkspace::sweep_orphans` removes the stores and CoW directories of dead processes. The CLI and the RPC servers call it at startup.
If the store cannot be created, the record is marked `opaque_after`; capture is never skipped silently.

### Redo

`rollback_tx` (and so `undo`) first saves what it is about to overwrite, then restores the preimages.
It keeps the removed records and that saved state as a `RedoRecord` on `Session`'s redo stack.
`redo` restores the saved state and puts the records back on the ledger, oldest first.
A new capture or `mark_opaque` clears the stack, because the saved state would no longer match the disk.
If the saved state does not fit the capture limits, the rollback still happens and `redo` has nothing to re-apply.
`tx-log` reports the number of pending redo records in its `redo` column.
When the ledger is empty but a redo is pending, it prints one row with null `tx_id` and `command`, so the pending redo is still visible.

## Adding a command

1. Add `crates/shell-builtins/src/builtins/<name>.rs` with a unit struct, a `static SIGNATURE`, and `impl Builtin`.
2. Add `mod <name>;` and `&<name>::<Struct>` to `REGISTRY` in `builtins/mod.rs`.

Nothing else changes.
Help, discovery, schemas, completion, highlighting, tx handling, and stdin handling follow from the signature.
Put code shared by several commands in `builtins/common.rs`, or in a module of its own when it serves a few of them (`fs_ops.rs` for `rm`, `cp`, `mv`; `slice.rs` for `head`, `tail`).
Declare every option as a `Flag` in the signature and read it through `Args::parse`. Do not write a flag loop.
Override `Builtin::reads_input` when the command reads stdin only without file operands.
