---
name: verify-koa
description: "Drive the real koa binary the way a user or an agent does and capture proof: the interactive prompt in a PTY, `koa -c` and scripts, and the RPC server (`koa --rpc`, `koa --socket`). Use to verify a change to koash end to end (hashline cat and patch, undo and redo, RPC exec under a policy, table pipelines and fusion, prompt autosuggest), to reproduce a reported koa bug, or to back a PR's Verification section with artifacts."
disable-model-invocation: true
---

# Verify koa

koa is a shell. A user touches it three ways: the interactive prompt (a PTY line editor), `koa -c STRING` or a script file, and a JSON-lines RPC server (`koa --rpc` on stdio, `koa --socket PATH`). `koactl.py` drives all three against a throwaway scratch directory and records evidence. The repo's own harnesses (`scripts/verify-*.py`, `scripts/verify_harness.py`, `scripts/harness_proc.py`, and `RpcClient` in `crates/shell-cli/tests/cli/common.rs`) are regression checks run by `scripts/check.sh`. This skill is for proving one feature by hand, with artifacts.

```bash
KC="python3 $(git rev-parse --show-toplevel)/.omp/skills/verify-koa/koactl.py"
```

## Launch

There is no server to keep up. Build the binary once, then every drive starts its own process:

```bash
cargo build --locked --bin koa        # target/debug/koa, or $CARGO_TARGET_DIR/debug/koa
R=$($KC new --id)             # scratch dir + evidence dir for this run
```

`new` prints the run id, the scratch directory (the working directory and `HOME` of every koa this run starts) and the evidence directory. Use `--koa PATH` on `new` and `doctor` to test another binary, for example `target/release/koa`.

Ready means `doctor` exits 0. Two runs side by side are safe: each has its own scratch directory, history, undo ledger and socket. The helper strips every `KOA_*` variable from the environment of the koa it starts. Without that, `koa -c` with `KOA_SOCK` set attaches to someone else's server and tests the wrong binary. Never drive a koa you did not start: not the user's terminal, not a daemon behind their `KOA_SOCK`.

## Doctor

```bash
$KC doctor                            # exit 0 = worth driving
```

Read-only on the repo. It checks the binary exists and prints its version, that it is newer than every file under `crates/` (a stale binary is the usual cause of "my fix does nothing"), the Landlock ABI of the kernel, then a smoke test of each surface: `koa -c`, `koa --rpc` (`session.create`, `exec`), and the interactive prompt in a PTY. Run it first, and again whenever a result looks wrong. A confining policy needs ABI 3 (writes, `dry_run`) or 4 (`allow_network: false`); below that those journeys cannot pass.

## Drive

Pick the journey in [`features/README.md`](features/README.md) and follow its file. The commands, all taking the run id `R` first:

```bash
$KC sh   $R --feature F --label L "bash script"           # seed files, take a second view
$KC koa  $R --feature F --label L "koa -c script"         # one koa -c process, scratch cwd
$KC rpc  $R --feature F --label L '[{"method":"exec","params":{"session_id":"$SID","command":"ls"}}]'
$KC pty  $R --feature F --label L --steps '[["echo hi\r",0.5]]'
```

- `koa` takes `--env K=V` (repeatable) for `KOA_FORMAT`, `KOA_DRY_RUN` and the like. `--timeout SECONDS` defaults to 30.
- `rpc` sends the array in order over one server. `$SID` becomes the id returned by `session.create` (added when you send none) and `$SCRATCH` the scratch path. `--transport socket` starts `koa --socket` in the scratch directory and connects to it. `@FILE` reads the array from a file.
- `pty` runs `koa --norc` on a 100-column terminal (`--cols`). Each step is `[text, seconds]`: the text is typed, then the helper listens for that long. JSON escapes write control keys: `\r` Enter, `\t` Tab, `\u001b[C` Right, `\u0005` Ctrl-E. `--settle` is the wait for the first prompt.
- Every command accepts `--expect TEXT` (repeatable; exit 1 if the text is absent from stdout, stderr or the raw PTY stream, escape codes included) and `--expect-exit N` (a deliberate failure must exit with N). Without `--expect-exit`, `sh` and `koa` return the command's own exit code.
- `$KC report $R` lists every recorded step.

## Evidence

Everything goes to `${KOA_VERIFY_EVIDENCE:-~/.local/state/koa-verify}/<run id>/`:

- `steps.jsonl`: one line per step with the feature, label, command, exit code, elapsed milliseconds, stdout, stderr and each `--expect` result.
- `<feature>/<label>.rpc.jsonl`: each request, then every event the server sent for it.
- `<feature>/<label>.pty.raw` and `.pty.txt`: the PTY stream with escape codes, and the same with them stripped.

A proof has the action and the resulting state. Run the real user path (a `patch` command, an exec with a policy, keystrokes in a PTY), never an internal setter. Check the side effect with a second view that does not go through koa (`$KC sh $R ... "cat file"`). For a refusal, capture both the error and the unchanged file. A dry run or a policy is verified by looking at the files after, not by trusting its name.

State the binary, its version and `git rev-parse --short HEAD`, and cite artifact paths in the PR's Verification section.

## Cleanup

```bash
$KC cleanup $R                        # kills what is left in the scratch dir, deletes it, lists the evidence
```

It removes the scratch directory and kills any process whose working directory is inside it, nothing else. It never touches the evidence directory. After a failed or interrupted run, call it before starting again. Delete old evidence runs yourself when they are no longer needed.

## Helpers

- `koactl.py`: the only helper. `$KC --help` and `$KC SUBCOMMAND --help` show every option. It reuses `scripts/harness_proc.py` for PTY reading and stray-process reaping, so the same child-subreaper rules as `scripts/verify-*.py` apply.
- Beyond what the map covers, `python3 scripts/run-verify.py target/debug/koa [verify-X.py]` runs the repo's regression harnesses. `scripts/verify-koa-sock.py` covers the `KOA_SOCK` auto-attach path that `koactl.py` does not drive.

## Maintenance

When a feature changes, update its file under `features/` in the same PR. Run `/skill:maintain-verification-skill` to check the map against the app.
