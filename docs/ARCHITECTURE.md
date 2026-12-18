# Architecture

This document maps the code and records the decisions behind it. Read it before changing the executor or adding a command. `README.md` covers usage.

## Crates

A crate depends only on crates listed before it.

- `shell-syntax`: lexer, parser, alias pass, the AST, and the typed `Code` (diagnostic codes) and `Status` (exit statuses). `ast.rs` is the contract with the interpreter. The parser knows no command names and expands no words. Arithmetic is parsed here, once.
- `shell-value`: `Value` and its columnar `RecordBatch` (a schema, 16-byte cells and one text arena), `StructuredDiagnostic`, the JSON encoder `Records`, and the Hashline tags.
- `shell-kernel`: `Session` and everything it owns: variables, scopes, file descriptors, jobs, the kill switch and the tx ledger. It also holds the engines that need no executor: pattern matching, brace and pathname expansion, `printf`, `test`, and process spawning.
- `shell-surface` renders a `Value` for a terminal, for Tern Surface Protocol frames and in the compact format.
- `shell-builtins`: the executor and every builtin command.
- `shell-rpc`: NDJSON-RPC over stdio or a socket. A monitor routes by session id and runs no shell code. Each session lives in its own worker process, `koa --worker`, which runs the same executor with a capturing `Sink`.
- `shell-tui`: line editor, highlighter, completer. `shell-cli`: the `koa` binary, which picks a mode.

## Parse, then run

`Session::parse` expands aliases, then calls `shell_syntax::parse`. The alias pass is textual, over the lexer's tokens, as in bash. It stops at the first token the lexer rejects and leaves the rest of the text as written. `-c` and a script file parse the whole text and run nothing if it fails. Stdin, the startup file and the interactive loop parse one chunk at a time. Stdin appends lines until the error code says the input is incomplete (`is_incomplete` in `shell-cli/src/run.rs`).

`run_program` installs the sink's endpoints as the base file descriptors and walks the list items. `run_list` applies `&&`, `||`, `;` and `&` against `last_status`. A depth counter on the session marks conditions, so `errexit` can skip them. `run_pipeline` calls `build_stages`, which expands each command's words and gives each a `Kind`. A function, compound command or `SoleStage` builtin is inline.

A single foreground inline stage runs in the shell and opens no tx entry. `Flow` carries `break`, `continue`, `return` and `exit` up the walk. `Flow::Abort` skips the rest of the source line after an expansion error. The interpreter polls the kill switch before every command and loop iteration and returns status 124 from any depth.

`( )` and `$( )` run in `Session::scoped`. It saves and restores variables, positional parameters, functions, cwd, directory stack, options, traps, aliases and file descriptors. Jobs, the kill switch and the tx ledger stay shared because their effects are real.

## Stages and pipes

`run_stages` links stages with a `Link`: nothing, a `Value`, or a pipe. A builtin takes the previous value whole and returns a `Value`, so pipelines of builtins do not stream. External stages start in one process group, joined by pipes, and run at the same time. A value going into an external stage becomes text. Text coming out of an external stage into a builtin is read in full first.

A builtin hands the stage to a real program in three cases. An option outside `Signature::flags` on a `strict_options` builtin runs the program found on `PATH`, with one notice per command. `head -N` on a live pipe runs the real `head`, because buffering `yes | head -3` never ends. A builtin with a `text_writes` hook (`tee`, `uniq`) runs the real program when its input is text, and its output files are recorded in the tx ledger first. `fuse::apply` rewrites `cat FILE... | first|last|skip N`, `head -n N`, `tail -n N` and `tail -n +N` when `cat` has file operands and no options or redirections. The `cat` stage carries a `Window` and reads only the lines it keeps: `last` scans each file backwards from its end, and `first` stops after N lines.

A command that fails on one operand reports it with `Session::report` and carries on. The executor prints the reports and sets status 1. A usage error is returned as `Err` before any operand is touched, and exits 2.

### Child koa stages

A compound command or function in a multi-stage pipeline, a background compound command or function, a background pipeline with a builtin stage, a `SoleStage` builtin that is not alone, and a process substitution each run as `koa --state-fd 63 -c 'TEXT'`. `detach::stage` writes a `SessionSnapshot` as JSON into a memfd: variables including unexported ones, functions as source text, options, cwd and aliases. The child reads it at startup, which gives bash's rule that every stage of a pipeline is a subshell. It streams, it is killable by process group, and its changes never come back. It marks the tx ledger opaque like any external program. `procsubst::spawn` gives the child one end of a pipe and keeps the other in the session's `Fds` at a free number above 2. The word expands to `/dev/fd/N`, and the list item closes the number when it ends.

## IO frames

File descriptors belong to the session, never to the process, because a library user can run many sessions in one process. `Fds` maps a descriptor number to an `Endpoint`. Each stage clones `Fds`, and `redirect::apply` edits the clone. `Sink` is the view of descriptors 0 to 2 that output goes through. On a terminal it renders tables. On an RPC channel it sends the batch itself. Elsewhere it writes the text form.

A background child never gets the terminal's stdin, and its RPC output is dropped.

## Variables

`Vars` holds scalar, indexed and associative values with exported, readonly and integer flags. The process environment is imported once at startup. Scopes are dynamic, as in bash: a frame saves the previous value of a name the first time the frame writes it, and popping restores it. A `Function` frame backs `local`. An `Isolated` frame backs subshells and restores every name it touched.

`umask` is a `Session` field, not a variable. Builtins create files through `creation_mode`, which applies the session's mask. The process mask only loses bits, so it never masks more than any session's does, and a spawned program gets its session's mask in `pre_exec` when the two differ.

## Word expansion

`Expander` turns a command's words into its argv in bash's order: braces, then variables and `~`, then pathname expansion. A `Field` is the expanded text plus a run for each byte: literal, unquoted variable, or quoted. Only literal bytes open a brace group, and quoted bytes never act as a pattern. `shell-kernel/src/pattern.rs` is the one matcher behind pathname expansion, `case`, `[[ ]]` and `${x#pat}`. Pathname expansion sorts bytewise within a directory and leaves a pattern with no match as typed. Assignment values and redirection targets expand without brace and pathname steps. `expand_words_without_effects` expands words for the RPC policy without running substitutions.

## Registry

Every builtin is a unit struct implementing `Builtin`, built with the `builtin!`, `simple!` or `alone!` macro. Its `Signature` is the one description of the command: name, flags, output columns, `InputMode`, `Placement`, `TxPolicy` and `strict_options`. `REGISTRY` in `builtins/mod.rs` lists them all. The executor, `help`, `session.schemas`, completion and highlighting all read the signature. `Args::parse` is the only option parser: POSIX clusters plus exact GNU long names. A table's text form comes from the schema. A `record!` field marked `#[text]` is the column written to a pipe or a file, and `#[detail]` marks a column the terminal drops first when the table is too wide.

### Adding a command

Add `crates/shell-builtins/src/builtins/<name>.rs` with a `static SIGNATURE` and one of the macros, then add `mod <name>;` and `&<name>::<Struct>` to `REGISTRY`. Declare every option as a `Flag` and read it with `Args::parse`. Override `reads_input` when the command reads stdin only without file operands. Write rows with `Rows`: `Rows::of::<R>` over a `record!` struct, or `Rows::new` with a `Schema` built at run time. A command that changes files calls `record_preimage` or `record_tree` before the change.

## Tx ledger

`run_pipeline` opens an entry with `begin_tx` and closes it with `finish_tx`, which drops an entry that captured nothing. `Skip` commands (`undo`, `redo`, `rollback`, `tx-log`) open no entry, so they are not in the ledger they read. An external or child koa stage can change files the ledger cannot see, so it sets `opaque_after` on the newest entry. `undo` then refuses with `E_TX_OPAQUE`, and `rollback ID` still works. An entry is also opaque when capture fails or goes over the limits, because a partial restore is worse than a refusal.

A preimage is a snapshot file in `.koa/undo/<pid>-<session>/`, never bytes in memory. `UndoStore` clones with a reflink where it can. Dropping a `Snapshot` deletes its file, so evicting an entry from the ledger of 50 frees its snapshots. `sweep_orphans` removes the stores of dead processes.

`undo` and `rollback` first save what they overwrite, then restore. The removed entries and the saved state become a `RedoRecord`, which `redo` restores. Any new capture or `mark_opaque` clears the redo stack, because the saved state would no longer match the disk.

## Verification

`scripts/check.sh` runs every layer except deeper fuzzer runs and the proofs.

- `cargo nextest run`: unit tests, parser property tests, the undo ledger exhaustive test (`scripts/verify-undo.sh`), and `crates/shell-cli/tests`, which drive the built binary and the RPC server. Cases for koa's own commands are `crates/shell-cli/tests/cases/*.txt`.
- The bash-oracle corpus, `scripts/posix-cases/*.sh`. `scripts/verify-posix.py` runs every case under bash and koa and compares stdout and exit status. A deliberate difference needs a `## koa-divergence:` line with the reason, and the runner fails once koa stops differing.
- `scripts/verify-*.py` run the real binary. They compare builtin options with GNU coreutils and drive the terminal through a pty.
- `scripts/fuzz-posix.py KOA` runs seeded snippets under bash and koa, compares stdout and exit status, and shrinks a failing snippet by delta debugging. A divergence it finds becomes a case in `scripts/posix-cases/`.
- `scripts/fuzz-gate.py KOA` runs the fuzzer at a fixed seed and count inside `check.sh`. Every divergence class it finds must be in `scripts/fuzz-known.json`, keyed by the class signature the fuzzer prints, with a one-line reason. A listed class that stops reproducing also fails the gate, so fixing a bug means deleting its entry. An entry with a `bash` list applies only to those bash series, because bash 5.2 and 5.3 differ.
- `proofs/fusion` is a Lean 4 model of `cat FILE... | first|last|skip N`. Its proofs, which use only the standard axioms, show that for any byte-cut function that meets the stated cut conditions the fused window equals `cat` followed by the window. The Rust code that finds the cuts is not proven. `proofs/fusion/differential.py KOA [CASES [SEED]]` compares it with `fusion-ref` (`lake build fusion-ref`), built from the Lean spec, on random files. The model takes the hash as a parameter, so neither layer checks hash values.
- `proofs/glob` is a Lean 4 model of `shell_kernel::pattern`: greedy `matches` equals the match relation, and the position-set NFA behind `match_prefix`, `match_suffix` and `find` equals the boundary-testing definitions (standard axioms only). The Rust NFA mirrors the model and is differential-tested against the boundary-testing spec in `crates/shell-kernel/src/pattern/spec.rs` (`pattern/equiv.rs`, 100k pairs, `KOA_PAIRS` for more) and against `globref` built from the Lean model (`KOA_LEAN_REF`); `nocasematch` folded patterns reach the model as the characters they accept.

## Release build

`scripts/pgo.sh` builds the release binary from an instrumented build, a training run (shell, RPC and `verify-posix.py` workloads), and an optimized build from the profiles. On `*-linux-gnu` the optimized build links statically with no PIE. The instrumented build stays dynamic because the profiling runtime does not link against static glibc.
