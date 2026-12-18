# Worker processes

`koa --rpc` and `koa --socket` run a monitor that routes requests by session id and runs no shell code. Each session lives in its own `koa --worker` child of the monitor. `session.fork` starts the fork in a second worker. A worker that dies answers its pending requests with `E_SESSION_LOST` and its session is removed.

## Sub-features

- `worker-tree` shows the monitor with one `koa --worker` child per session, all children of the monitor.
- `worker-pid` makes the `pid` of `process_spawned` the session's worker, the same number `$$` prints.
- `worker-isolation` leaves other sessions working after one worker is killed with SIGKILL.
- `worker-lost` answers a pending exec with `E_SESSION_LOST`, then `E_SESSION_NOT_FOUND` for the removed session.
- `worker-fork` starts a fork with the parent's variables, functions and directory in its own worker, and the two diverge.
- `worker-reap` leaves no worker running after the monitor exits, on stdio and on a socket.

## How to get to it (user POV)

- Start `koa --rpc` or `koa --socket PATH` and open several sessions.
- A `ps` or `pstree` shows `koa --rpc` with `koa --worker` children (the process name is `exe`, the command line is `koa --worker`).

## Driving it with koactl

`python3 .omp/skills/verify-koa/koactl.py verify workers`. The helper adds three request kinds to `rpc` lists: `{"action":"tree"}` records the monitor's descendants, `{"action":"kill","pid":"$a_PID"}` sends SIGKILL and records which children of the killed process stayed alive, `{"action":"wait","for":"NAME"}` waits for a request sent with `"detach": true`. `"as":"NAME"` on a request names its session and pid as `$NAME_SID` and `$NAME_PID`. After every `rpc` call the helper checks that no worker outlived its monitor and kills any that did.

## Gotchas

- `process_spawned.pid` is the worker, also for external programs. The program's own pid is a child of the worker.
- SIGKILL on a worker does not stop the programs it was running: the `children_alive_after` list in `helper_kill` shows them. `cleanup` kills them by working directory.
- Only requests pending at the moment of the kill get `E_SESSION_LOST`. Later ones get `E_SESSION_NOT_FOUND`.
- A session-less helper worker also exists, for `session.schemas` and the startup sweeps, so the worker count is the session count plus one or more.
