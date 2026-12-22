# Architecture

Judgment only: what the code and `scripts/check.sh` cannot say. Layer order, the monitor's imports, the parser's command names and the ledger's `Skip` commands are enforced by `scripts/hard-constraints.sh` and `crates/shell-cli/tests/cli/architecture.rs`.

## Where code goes

- `shell-syntax` is grammar only: it expands no words. `select` and `where` appear in the parser for diagnostics, and `declare`, `typeset`, `local`, `export`, `readonly` for assignment arguments. Any other command-specific rule belongs in `shell-builtins`.
- `shell-core` holds values (`value/`), confinement and Landlock policy (`policy/`), `Session` state (`state/`), OS/pattern/expansion engines (`sys/`), and the executor (`exec/`), taking the builtin `Registry` by trait.
- `shell-builtins` holds leaf commands and pipeline fusion rules. A command is one `Signature` plus a `run`; the executor, `help`, `session.schemas`, completion and highlighting all read the signature, so describe the command there and nowhere else.
- `shell-rpc` owns the wire protocol and the process model below, depending only on `shell-core` and `shell-syntax`.
- `shell-cli` owns the `koa` binary, terminal rendering (`surface`) and the line editor (`tui`).
- Test code lives in `crates/*/tests`, never in `src`. Unit tests of private code are in `tests/unit`, at the path of the file they test, and stay child modules of it through `#[path]`.

## Process model

One worker process per session, started by the monitor as `/proc/self/exe --worker`; each is a supervisor that forks the session's body and becomes its subreaper. The monitor routes by session id and relays lines; it parses no shell text and holds no session. A crashed or killed worker takes only its own session with it. Ending a session kills everything it started, because leaked sessions exhausted the host; the idle timeout is the knob for long-running jobs.

- A client connection gets a socketpair to each worker it addresses, passed by `SCM_RIGHTS`. A worker that dies answers its in-flight requests with `SessionLost`.
- A helper worker with no session serves `session.schemas`.
- `session.fork` is not a Unix fork. The monitor tells the parent worker to serialize a `ForkImage` into a socketpair; a new worker adopts it. The copy is size-capped, and a fork that is not acknowledged revokes its token. An isolated fork records its parent; the worker is told when the parent dies and drops the isolated session.
- Change `ForkImage` and `SessionSnapshot` together with `Session`: a field a copy must keep has to travel in them.

## Running a program

- `( )` and `$( )` run in `Session::scoped`. Jobs, the kill switch and the tx ledger stay shared across it because their effects are real.
- A builtin takes the previous stage's `Value` whole, so pipelines of builtins do not stream. External stages run together in one process group. Text between a builtin and an external stage is converted in full.
- A line cell keeps the ending it had and, when it is not UTF-8, its bytes, so the text form of a batch is the input byte for byte. When a program, a file or `$( )` reads a builtin's stdout (`Fds::wants_text`), `cat`, `head`, `tail` and `grep` write bytes and build no table. Never rebuild output text from the display column.
- A builtin hands the stage to the real program where buffering would hang (`yes | head -3`), where it does not know an option, or where it writes text it cannot capture first (`text_writes`: record the output files in the ledger before the program runs).
- A compound command or function that must stream or run in the background becomes a child `koa --state-fd 63 -c`, fed a `SessionSnapshot`. That gives bash's rule that every pipeline stage is a subshell. Its changes never come back, and it marks the ledger opaque like any external program.
- File descriptors belong to the `Session`, because a library user runs many sessions in one process. Never touch process-wide descriptors, cwd, environment or umask from a session. Clippy's `disallowed-methods` enforces most of this.
- `umask` is a session field. The process mask can only lose bits, so it never masks more than a session's does; a spawned program gets its session's mask in `pre_exec`.
- `shell-core/src/sys/pattern.rs` is the one matcher; do not add a second.

## Adding a command

Override `reads_input` when the command reads stdin only without file operands. A command that changes files calls `record_preimage` or `record_tree` before the change.

## Tx ledger

- An external or child koa stage can change files the ledger cannot see, so the newest entry becomes opaque: `undo` refuses with `E_TX_OPAQUE`, `rollback ID` still works. An entry is also opaque when capture fails or exceeds its limits, because a partial restore is worse than a refusal.
- A preimage is a snapshot file under `.koa/undo/`, never bytes in memory.
- Any new capture or `mark_opaque` clears the redo stack, because the saved state would no longer match the disk.

## Proofs

`proofs/fusion` and `proofs/glob` prove models, not the Rust code. Fusion takes the hash as a parameter, so no layer checks hash values, and the Rust code that finds byte cuts is only differential-tested. `nocasematch` patterns reach the glob model as the characters they accept.

## Release build

The instrumented PGO build stays dynamic because the profiling runtime does not link against static glibc; the optimized build is static on `*-linux-gnu`.
