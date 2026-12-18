# RPC exec under a policy

An agent drives koa over `koa --rpc` (stdio) or `koa --socket PATH`. A policy on `session.create` or `exec` confines what the command may write: `writable_paths` lists the directories it may change, `dry_run` allows no writes, `allow_network: false` denies TCP. Anything the policy forbids is answered with `policy_blocked` and nothing runs.

## Sub-features

- `policy-allow` runs a write inside `writable_paths` and lists it in `mutated_files_manifest`.
- `policy-block` blocks a builtin write outside `writable_paths` before it runs.
- `policy-landlock` stops an external program from writing outside `writable_paths` (`landlock_status: fully_enforced`).
- `policy-dry-run` blocks every mutating command under `dry_run`.
- `policy-ceiling` refuses an exec whose `writable_paths` is wider than the session's first policy.
- `policy-socket` serves the same protocol over `koa --socket`.

## How to get to it (user POV)

- Send `{"id":N,"method":"session.create","params":{"policy":{...}}}`, then `exec` requests with `session_id` and `command`, optionally a narrower `policy`.
- The agent's own commands reach the same server through `KOA_SOCK` and the `KOA_WRITABLE_PATHS`, `KOA_DRY_RUN`, `KOA_ALLOW_NETWORK` variables. `scripts/verify-koa-sock.py` covers that path.

## Driving it with koactl

Preconditions: a new run `$R`; the helper's Landlock ABI line from `doctor` is 3 or higher (4 for `allow_network`); the directory `out` exists: `$KC sh $R --feature rpc-policy --label seed "mkdir out"`.

- **One session, five execs.** Send all requests in one `rpc` call so they share a session:

  ```
  $KC rpc $R --feature rpc-policy --label confined --expect policy_blocked --expect fully_enforced '[
   {"method":"session.create","params":{"policy":{"writable_paths":["$SCRATCH/out"]}}},
   {"method":"exec","params":{"session_id":"$SID","command":"echo ok > out/a.txt; ls out | select name"}},
   {"method":"exec","params":{"session_id":"$SID","command":"echo no > outside.txt"}},
   {"method":"exec","params":{"session_id":"$SID","command":"python3 -c \"open(\u0027py-outside.txt\u0027,\u0027w\u0027).write(\u0027x\u0027)\""}},
   {"method":"exec","params":{"session_id":"$SID","command":"rm out/a.txt","policy":{"dry_run":true}}},
   {"method":"exec","params":{"session_id":"$SID","command":"echo wide > outside.txt","policy":{"writable_paths":["$SCRATCH"]}}}]'
  ```

  Expected events, in order: request 2 completes with exit 0, `mutated_files_manifest` holding `$SCRATCH/out/a.txt` and `landlock_status` `fully_enforced`; request 3 sends `policy_blocked` with `outside writable_paths` and `completed` exit 1; request 4 spawns python, whose stderr says `PermissionError: [Errno 13]`, with exit 1; request 5 sends `policy_blocked` with ``mutating operation `rm` blocked in dry_run mode``; request 6 sends `policy_blocked` with `is outside the session's policy`.
- **Second view.** `$KC sh $R --feature rpc-policy --label view "ls -R; cat out/a.txt"`. `out/a.txt` exists and contains `ok`; neither `outside.txt` nor `py-outside.txt` was created. (After the socket run, `koa.sock` files sit in the scratch directory too.)
- **Socket transport.** Repeat the first two requests with `--transport socket --label confined-socket`. The events match the stdio run.

## Gotchas

- The first policy a session sees is its ceiling, and later execs can only narrow it. Put the policy on `session.create`. The helper adds a policy-less `session.create` when the request list has none.
- A `writable_paths` entry that does not exist is an error, not a block. Create the directory first.
- A blocked exec still ends with a `completed` event, exit code 1. Look for `policy_blocked` before it, not for a JSON-RPC error.
- Under `dry_run`, `tee`, `uniq` and a builtin given an option koa leaves to the real program are refused too. Reads still work.
- On a kernel older than Landlock ABI 3 a confining policy is refused with the reason, and the journey reports a failure. Do not weaken it.
- The helper starts the server per `rpc` call and ends it afterwards. Sessions do not survive between calls.
