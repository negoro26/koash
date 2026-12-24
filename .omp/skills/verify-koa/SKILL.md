---
name: verify-koa
description: "Drive the real koa binary by hand over RPC to reproduce a bug or check a change end to end, and run tests that can run away under hard limits."
disable-model-invocation: true
---

# Drive koa by hand

`scripts/check.sh` holds the automatic checks. To send requests yourself, build koa and work in an empty directory. End of input ends every session, so keep stdin open until the replies are in:

```bash
cargo build --locked --bin koa
koa=$(realpath "${CARGO_TARGET_DIR:-target}")/debug/koa
cd "$(mktemp -d)" && mkdir box
{ cat <<'EOF'; sleep 2; } | env -u KOA_SOCK "$koa" --rpc
{"id":1,"method":"exec","params":{"session_id":"s","auto_create":true,"policy":{"writable_paths":["box"]},"command":"echo ok > box/a; cat box/a"}}
{"id":2,"method":"exec","params":{"session_id":"s","command":"echo no > outside"}}
EOF
```

Request 1 ends in `completed` with exit code 0, request 2 sends `policy_blocked`, and `outside` does not exist. `README.md` lists the methods, parameters and events. From Python, use `RpcClient` in `scripts/harness_proc.py`. Never drive a koa you did not start.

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
