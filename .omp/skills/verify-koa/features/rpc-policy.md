# RPC exec under a policy

An agent drives koa over `koa --rpc` (stdio) or `koa --socket PATH`. A policy on `session.create` or `exec` confines what the command may write: `writable_paths` lists the directories it may change, `dry_run` allows no writes, `allow_network: false` denies TCP. A refused exec gets `policy_blocked` and nothing runs.

## Sub-features

- `policy-allow` runs a write inside `writable_paths` and lists it in `mutated_files_manifest`.
- `policy-block` blocks a builtin write outside `writable_paths` before it runs.
- `policy-landlock` stops an external program from writing outside `writable_paths` (`landlock_status: fully_enforced`).
- `policy-dry-run` blocks every mutating command under `dry_run`.
- `policy-ceiling` refuses an exec whose `writable_paths` is wider than the policy of `session.create`.
- `policy-socket` answers the same requests over `koa --socket` with the same statuses.
- `policy-read-only` allows no writes, from a builtin or a program, when `writable_paths` is an empty list. Reads still work.
- `policy-one-exec` applies a policy given on one `exec` to that command only.

## How to get to it (user POV)

- `{"id":N,"method":"session.create","params":{"policy":{...}}}`, then `exec` with `session_id`, `command` and optionally a narrower `policy`.
- `koa -c` reaches the same server through `KOA_SOCK` with `KOA_WRITABLE_PATHS`, `KOA_DRY_RUN` and `KOA_ALLOW_NETWORK`; `scripts/verify-koa-sock.py` covers that path.

## Driving it with koactl

`python3 .omp/skills/verify-koa/koactl.py verify rpc-policy`. Needs Landlock ABI 3; below that every sub-feature fails with the unmet precondition, which is the correct report. The request list is `policy_requests()` in `journeys.py`; `$KC rpc` sends any list of your own.

## Gotchas

- Only the policy of `session.create` is the ceiling of a session. A policy on `exec` ends with that command.
- A `writable_paths` entry that does not exist is an error on `session.create` and a `policy_blocked` on `exec`.
- A blocked exec still ends with `completed` and exit code 1. Look for `policy_blocked` before it.
- Under `dry_run`, `tee`, `uniq` and a builtin given an option koa leaves to the real program are refused too. Reads still work.
- Sessions do not survive between `koactl.py rpc` calls: each starts its own server.
