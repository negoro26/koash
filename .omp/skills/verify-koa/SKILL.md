---
name: verify-koa
description: "Drive the real koa binary the way a user or an agent does and capture proof: the interactive prompt in a PTY, `koa -c` and scripts, and the RPC server (`koa --rpc`, `koa --socket`) with its monitor and per-session worker processes. Use to verify a change to koash end to end (hashline cat and patch, undo and redo, RPC policy, workers, tables and fusion, prompt, exit statuses, redaction), to reproduce a reported koa bug, or to back a PR's Verification section with artifacts."
disable-model-invocation: true
---

# Verify koa

`koactl.py` builds on `scripts/harness_proc.py` and drives koa's three surfaces (prompt in a PTY, `koa -c`, RPC server) against a throwaway scratch directory. `journeys.py` holds one journey per feature in `features/`; each sub-feature ends in an assertion. The repo's `scripts/verify-*.py` and `crates/shell-cli/tests/cli` are the regression suite; this skill proves one feature by hand with artifacts.

```bash
KC="python3 $(git rev-parse --show-toplevel)/.omp/skills/verify-koa/koactl.py"
```

## Launch

```bash
cargo build --locked --bin koa        # target/debug/koa, or $CARGO_TARGET_DIR/debug/koa
$KC doctor                            # exit 0 = worth driving; --koa PATH tests another binary
```

No server stays up: every drive starts its own process in a per-run scratch directory, and `KOA_*` variables are stripped from its environment. Never drive a koa you did not start.

## Doctor

Run it first and after any surprising result. It fails on a missing or stale binary (older than any file under `crates/`) and on a surface that does not work: `koa -c`, `koa --rpc` and `koa --socket` (each must run its exec in the `koa --worker-body` of a `koa --worker` child of the monitor and leave no worker behind), and the prompt in a PTY. It prints the Landlock ABI: a write policy needs 3, `allow_network: false` needs 4.

## Drive

```bash
$KC verify                            # every journey, fresh run, PASS/FAIL per sub-feature
$KC verify workers hashline           # chosen features
$KC lint                              # map, docs and journeys agree (no binary needed)
```

`verify` exits 1 on any failed or unchecked sub-feature. One ad hoc step:

```bash
R=$($KC new --id)
$KC sh   $R --feature F --label L "bash script"                       # seed files, take a second view
$KC koa  $R --feature F --label L "koa -c script" --grab 'T=(\w+)'    # %T% in later commands
$KC rpc  $R --feature F --label L '[{"method":"exec","params":{"session_id":"$SID","command":"ls"}}]'
$KC pty  $R --feature F --label L --steps '[["echo hi\r",0.5]]'
```

`--expect TEXT`, `--expect-exit N`, `--env K=V` and `--timeout S` apply to all four. `rpc` takes `--transport socket`; `$SID` is the latest session, `$SCRATCH` the scratch path, `"as":"x"` names a request's `$x_SID` and `$x_PID`, `"detach":true` returns after `process_spawned`, and `{"action":"tree"|"kill"|"wait"}` records the process tree, kills a pid or waits for a detached request (see [features/workers.md](features/workers.md)). Read the feature file for what to prove and the traps.

## Tests that can run away

`timeout` stops one process, not its children, and a process that forks faster than you type cannot be stopped by hand. Run anything that recurses, forks in a loop, allocates without end, may hang or is meant to crash inside a scope with hard limits:

```bash
u=koa-probe-$$
timeout 330 systemd-run --user --scope -q --unit=$u -p TasksMax=512 -p MemoryMax=8G -p MemorySwapMax=0 -p RuntimeMaxSec=300 \
  sh -c 'ulimit -S -c 0; exec "$@"' sh koa -c '...'
systemctl --user kill -s KILL $u.scope 2>/dev/null
```

- Never run a real fork bomb (`f(){ f | f; }`), limited or not. A nesting limit bounds one chain, not a tree that doubles. For the process cap, start a counted number of `sleep`s, as `limits::heavy::a_fork_storm_hits_the_process_cap_and_leaves_the_monitor_and_other_sessions_alone` does.
- The cap on processes belongs to RPC sessions in a cgroup. Plain `koa -c` and scripts have none.
- When a limit is hit, find out why before raising it. `verify-posix.py` starts one worker per core and needs a higher `TasksMax` on a large machine.
- Afterwards, and always after a crash or a lost session, list every process of the user older than the run (`ps -u "$USER" -o pid,ppid,etimes,time,args`) and stop yours by PID. A search for `koa` misses helpers such as a stuck `bash`.

## Evidence

`${KOA_VERIFY_EVIDENCE:-~/.local/state/koa-verify}/<run id>/` holds `steps.jsonl` (command, exit, elapsed, stdout, stderr, every check and `--expect` result), `<feature>/<label>.rpc.jsonl` (requests and events) and `<feature>/<label>.pty.raw` and `.pty.txt`. `$KC report $R` lists them. Cite the binary version, `git rev-parse --short HEAD` and the artifact paths in the PR's Verification section.

## Cleanup

`verify` cleans up after itself. After an ad hoc run or an interrupted one: `$KC cleanup $R` kills every process whose working directory is in the scratch directory, including workers and orphaned children, and deletes it. Evidence stays.

## Maintenance

Change a feature, change its file under `features/` and its journey in the same PR; `$KC lint` fails otherwise. Run `/skill:maintain-verification-skill` to audit the map against the app.
