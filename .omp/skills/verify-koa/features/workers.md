# Worker processes

`koa --rpc` and `koa --socket` run a monitor that routes requests by session id and runs no shell code. Each session has its own `koa --worker` child of the monitor, a supervisor whose `koa --worker-body` child runs the commands. `session.fork` starts the fork in a second worker. A worker that dies answers its pending requests with `E_SESSION_LOST` and its session is removed.

## Sub-features

- `worker-tree` shows one `koa --worker` child of the monitor per session, each with one `koa --worker-body` child.
- `worker-pid` makes the `pid` of `process_spawned` the session's worker body, the same number `$$` prints.
- `worker-ids` gives every session a random id, `sess-` and 32 hexadecimal digits.
- `worker-isolation` leaves other sessions working after one worker body is killed with SIGKILL.
- `worker-kill-tree` stops the programs the killed worker body was running.
- `worker-lost` answers a pending exec with `E_SESSION_LOST`, then `E_SESSION_NOT_FOUND` for the removed session.
- `worker-fork` starts a fork with the parent's variables, functions and directory in its own worker, and the two diverge.
- `worker-close` ends a session and its worker with `session.close`; a later exec gets `E_SESSION_NOT_FOUND`.
- `worker-reap` leaves no worker running after the monitor exits, on stdio and on a socket.

## How to get to it (user POV)

- Start `koa --rpc` or `koa --socket PATH` and open several sessions.
- A `ps` or `pstree` shows `koa --rpc`, below it `koa --worker`, and below that `koa --worker-body` (these are command lines, the process name is `exe`).

## Driving it with koactl

`python3 .omp/skills/verify-koa/koactl.py verify workers`. The helper adds three request kinds to `rpc` lists: `{"action":"tree"}` records the monitor's descendants, `{"action":"kill","pid":"$a_PID"}` sends SIGKILL and records which children of the killed process stayed alive, `{"action":"wait","for":"NAME"}` waits for a request sent with `"detach": true`. `"as":"NAME"` on a request names its session and pid as `$NAME_SID` and `$NAME_PID`. After every `rpc` call the helper checks that no worker outlived its monitor and kills any that did.

## Gotchas

- `process_spawned.pid` is the worker body, also for external programs. The program's own pid is a child of the worker body.
- `helper_kill` lists what the killed process was running in `children_before` and what outlived it in `children_alive_after`.
- Only requests pending at the moment of the kill get `E_SESSION_LOST`. Later ones get `E_SESSION_NOT_FOUND`.
- A session-less helper worker also exists, for `session.schemas`, so the worker count is the session count plus one or more.
