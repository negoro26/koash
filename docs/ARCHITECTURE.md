# Architecture

This document maps the code and records the decisions behind it. Read it before changing the executor or adding a command. `README.md` covers usage.

## Crates

Each crate depends only on the ones above it. `shell-syntax` has no dependencies. `shell-value` and `shell-kernel` each add one layer. `shell-builtins` also uses `shell-surface`, `shell-rpc` and `shell-tui` build on `shell-builtins`, and `shell-cli` uses all of them.

- `shell-syntax`: lexer, parser, alias pass and the AST. `ast.rs` is the contract with the interpreter. The parser knows no command names and expands no words. Arithmetic is parsed here, once.
- `shell-value`: `Value` (`Empty`, `Bytes`, `Batch`), `RecordBatch` (a schema, 16-byte cells and one text arena), `StructuredDiagnostic` (code, message, span, hint), the JSON encoder `Records`, and the Hashline tags.
- `shell-kernel`: `Session` and everything it owns: variables, scopes, file descriptors, jobs, the kill switch and the tx ledger. It also holds the engines that need no executor: pattern matching, brace and pathname expansion, `printf`, `test`, and process spawning.
- `shell-surface` renders a `Value` for a terminal, for Tern Surface Protocol frames and in the compact format.
- `shell-builtins`: the executor and every builtin command.
- `shell-rpc`: NDJSON-RPC over stdio or a socket. It runs the same executor with a capturing `Sink`.
- `shell-tui`: line editor, highlighter, completer. `shell-cli`: the `koa` binary, which picks a mode and calls the crates above.

## Parse, then run

`Session::parse` expands aliases, then calls `shell_syntax::parse`. The alias pass is textual, over the lexer's tokens, as in bash. It stops at the first token the lexer rejects and leaves the rest of the text as written.

`-c` and a script file parse the whole text and run nothing if it fails. Stdin, the startup file and the interactive loop parse one chunk at a time. Stdin appends lines until the error code says the input is incomplete (`is_incomplete` in `shell-cli/src/run.rs`).

`run_program` installs the sink's endpoints as the base file descriptors and walks the list items. `run_list` applies `&&`, `||`, `;` and `&` against `last_status`. A depth counter on the session marks conditions, so `errexit` can skip them. `run_pipeline` calls `build_stages`, which expands each command's words and gives it a `Kind`: assignment, `exec` with only redirections, inline (function, compound command, function definition, or a builtin with `Placement::SoleStage`), builtin, external, or detached.

A single foreground inline stage runs in the shell and opens no tx entry. Control flow is `Flow` (`Next`, `Break`, `Continue`, `Return`, `Exit`), returned up the walk. The interpreter polls the kill switch before every command and loop iteration and returns status 124 from any depth.

`( )` and `$( )` run in `Session::scoped`. It saves and restores variables, positional parameters, functions, cwd, directory stack, options, traps, aliases and file descriptors. Jobs, the kill switch and the tx ledger stay shared on purpose, because their effects are real.

## Stages and pipes

`run_stages` runs stages in order and links them with a `Link`: nothing, a `Value`, or a pipe. A builtin takes the previous value whole and returns a `Value`, so pipelines of builtins do not stream. External stages start in one process group, joined by pipes, and run at the same time. A value going into an external stage becomes text. Text coming out of an external stage into a builtin is read in full first. `diag_status` maps a diagnostic code to an exit status.

A builtin hands the stage to a real program in three cases. An option outside `Signature::flags` on a `strict_options` builtin runs the program found on `PATH`, with one notice per command. `head -N` on a live pipe runs the real `head`, because buffering `yes | head -3` never ends. A builtin with a `text_writes` hook (`tee`, `uniq`) runs the real program when its input is text, and its output files are recorded in the tx ledger first.

A command that fails on one operand reports it with `Session::report` and carries on. The executor prints the reports and sets status 1. A usage error is returned as `Err` before any operand is touched, and exits 2.

### Child koa stages

A compound command or function that is one stage of a multi-stage pipeline, any background compound command or function, a background pipeline with a builtin stage, and a `SoleStage` builtin that is not alone each run as `koa --state-fd 63 -c 'TEXT'`. `detach::stage` writes a `SessionSnapshot` as JSON into a memfd: variables including unexported ones, functions as source text, options, positional parameters, cwd, directory stack and aliases. The child reads it at startup, which gives bash's rule that every stage of a pipeline is a subshell. It streams, it is killable by process group, and its changes never come back. It marks the tx ledger opaque like any external program.

## IO frames

File descriptors belong to the session, never to the process, because RPC runs many sessions in one process. `Fds` maps a descriptor number to an `Endpoint`: closed, null, the terminal, an RPC channel, an in-memory buffer, a file descriptor, or a byte cursor. Each stage clones `Fds`, and `redirect::apply` edits the clone. `exec` with only redirections replaces the session's own. `Sink` is the view of descriptors 0 to 2 that output goes through. On a terminal it renders tables. On an RPC channel it sends the batch itself. Everywhere else it writes the text form.

An external child gets a real descriptor for a file endpoint and the terminal, a feeder for a byte cursor, and a pipe drained by a thread for an RPC or buffer endpoint. A background child never gets the terminal's stdin, and its RPC output is dropped. `read` consumes from the stdin endpoint's cursor.

## Variables

`Vars` holds scalar, indexed and associative values with exported, readonly and integer flags. The process environment is imported once at startup. An unexported variable never reaches a child. Scopes are dynamic, as in bash: a frame saves the previous value of a name the first time the frame writes it, and popping restores it. A `Function` frame backs `local`. An `Isolated` frame backs subshells and restores every name it touched. The exported environment is cached until a variable changes.

## Word expansion

`Expander` turns a command's words into its argv in bash's order: braces, then variables and `~`, then pathname expansion. A `Field` is the expanded text plus a run for each byte: literal, unquoted variable, or quoted. Only literal bytes open a brace group, and quoted bytes never act as a pattern. A word with no `{`, `*`, `?` or `[` outside quotes skips all of this. `shell-kernel/src/pattern.rs` is the one matcher behind pathname expansion, `case`, `[[ ]]` and `${x#pat}`. Pathname expansion sorts bytewise within a directory, like the C locale, and leaves a pattern with no match as typed.

Assignment values and redirection targets expand without brace and pathname steps. `expand_words_without_effects` expands words for the RPC policy without running substitutions.

## Registry

Every builtin is a unit struct implementing `Builtin`, built with the `builtin!`, `simple!` or `alone!` macro. Its `Signature` is the one description of the command: name, aliases, flags, output columns, `InputMode`, `Placement`, `TxPolicy` and `strict_options`. `REGISTRY` in `builtins/mod.rs` lists them all. The executor, `help`, `session.schemas`, completion and highlighting all read the signature, and `catalog()` leaves out `SoleStage` commands because they are shell control, not tools. `Args::parse` is the only option parser: POSIX clusters plus exact GNU long names. `Flag::predicate` declares `find -name` and `Flag::numeric` lets `-5` stand for the flag's value.

A table's text form comes from the schema. A `record!` field marked `#[text]` is the column written to a pipe or a file, and `#[detail]` marks a column the terminal drops first when the table is too wide.

### Adding a command

1. Add `crates/shell-builtins/src/builtins/<name>.rs` with a `static SIGNATURE` and one of the macros.
2. Add `mod <name>;` and `&<name>::<Struct>` to `REGISTRY`.

Help, schemas, completion, tx handling and stdin handling follow from the signature. Declare every option as a `Flag` and read it with `Args::parse`. Override `reads_input` when the command reads stdin only without file operands. Write rows with `Rows` over a `record!` struct, or `DynRows` when the columns are known only at run time. A command that changes files calls `record_preimage` or `record_tree` before the change.

## Tx ledger

`run_pipeline` opens an entry with `begin_tx` and closes it with `finish_tx`, which drops an entry that captured nothing. A command saves the old state of a path with `record_preimage` or `record_tree` before changing it. `Skip` commands (`undo`, `redo`, `rollback`, `tx-log`) open no entry, so they are not in the ledger they read.

An external or child koa stage can change files the ledger cannot see, so it sets `opaque_after` on the newest entry. `undo` then refuses with `E_TX_OPAQUE`, and `rollback ID` still works. With an empty ledger the session keeps the marker itself until the next entry captures a path. An entry is also opaque when capture fails or goes over the limits, because a partial restore is worse than a refusal.

A preimage is a snapshot file in `.koa/undo/<pid>-<session>/`, never bytes in memory. `UndoStore` clones with a reflink where the filesystem allows it and copies where it does not. Only copied bytes count against the 64 MiB limit per entry. Dropping a `Snapshot` deletes its file, so evicting an entry from the ledger of 50 frees its snapshots. The store holds a lock for the life of the session. `sweep_orphans` removes the stores of dead processes, and script and RPC startup call it.

`undo` and `rollback` first save what they overwrite, then restore. The removed entries and the saved state become a `RedoRecord`. `redo` restores the saved state and puts the entries back. Any new capture or `mark_opaque` clears the redo stack, because the saved state would no longer match the disk.

## Verification

Each layer catches what the one before cannot, so a change runs through all of them in `scripts/check.sh`.

- `cargo nextest run`: unit tests, parser property tests (random and corrupted input never panics, spans stay in bounds), the undo ledger exhaustive test (`scripts/verify-undo.sh`), and `crates/shell-cli/tests`, which drive the built binary and the RPC server. Cases for koa's own commands are `crates/shell-cli/tests/cases/*.txt`.
- The bash-oracle corpus, `scripts/posix-cases/*.sh`. `scripts/verify-posix.py` runs every case under bash and koa and compares stdout and exit status. A deliberate difference needs a `## koa-divergence:` line with the reason, and the runner fails once koa stops differing.
- `scripts/verify-*.py` run the real binary. They compare builtin options with GNU coreutils and drive the terminal through a pty.
- `scripts/parse-corpus.py` parses real bash scripts and groups the failures by error code. It is a measurement and is not part of `check.sh`.
- `scripts/hard-constraints.sh` and the comment budget state their rules in their failure messages.
