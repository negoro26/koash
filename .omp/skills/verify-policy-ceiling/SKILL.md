---
name: verify-policy-ceiling
description: Model-check koash's RPC session policy ceiling across the monitor and the per-session workers (pinned at birth, narrowed per exec, kept by fork, taken by restore, never wider for a confined command). Run it after any change to session birth, auto-create, restore, fork, exec admission, SandboxPolicy, the Landlock ruleset, the write gate, the socket peer check, the monitor or worker, or koa attach's policy variables.
disable-model-invocation: true
---

# Verify the policy ceiling

A session's policy ceiling is pinned when its worker is born. An exec can only narrow it. A fork keeps it. A restore takes one. A confined command never gets more write or network authority than the exec it runs in. If that breaks, a command the operator confined to a directory, to dry run or to no network gets out through the server, a fork, a restore, or a refused request that left a wider policy in force.

The check is a TLA+ model run by TLC v1.8.0. The kernel parts are tables that `extract/` reads from the real `shell-kernel`, so a break in those functions reaches the model with no remodelling. The monitor, worker, server and attach parts are typed by hand and guarded by the drift report and by `replay.py`, which runs scenarios against a built `koa`.

## Run it

```sh
python3 .omp/skills/verify-policy-ceiling/run.py
```

`run.py --help` lists the flags and the exit codes. It needs `git`, `cargo` (the repo's pinned toolchain), `java` and `python3`, and downloads the pinned TLC jar on first use. A violation prints the shortest counterexample TLC found: one line per state, the action that moved it and its `step` field, the request that moved it. Read the states in order as the request sequence.

If a replay scenario fails, the real server does not do what the model says, and the scenario id names the request. If the model fails and the replay passes, replay the model's steps by hand against `koa --rpc` or `koa --socket`. If the real server does not do it, the model is wrong.

The record of what was confirmed is `sync.json`. `run.py` lists every covered item and policy call site whose hash differs from it, and `run.py --drift` does only that. `scripts/check.sh` runs it and fails on any drift. `run.py --sync` rewrites it, and is refused unless `run.py --all` passed on this exact content.

## Findings at the last sync

`run.py` checks 17 properties, 8 known-gap and refusal configs (2 known, 6 that hold), 24 model variants and 27 real-code breaks; `replay.py` runs 34 scenarios against a built `koa`. Every property holds on this machine's kernel (Landlock ABI 8). Two behaviours are known, each reproduced by `run.py --known`:

- **I1.** From ABI 3 a confining exec runs. The kernel stops it from connecting to a pathname unix socket from ABI 9, and below that the monitor refuses its connection (`Monitor::may_be_confined`). Below ABI 6 the command can still kill its own supervisor, lose its link to the session and connect. The README states it as known. Below ABI 3 every confining exec is refused, so no confined command exists. `koa --rpc` has no socket.
- **The ceiling binds execs, not clients.** Any same-user process may create or restore a session with no policy (R4a). A restore takes the ceiling in its request, not the one of the session its snapshot came from.

A session id now keeps its ceiling across worker death, idle expiry and `session.close` via the monitor's opaque tombstone table (`Table.ended`, capped at `MAX_TOMBSTONES` without eviction; replay R14b, R15b, R16c; model invariant `RebirthKeepsCeiling` with `StableIds = TRUE`).

Promises that changed on purpose, with their evidence in the README "Sandbox guarantees and limits" section and in #79: a policy the kernel cannot confine is refused at admission and again when an external program is spawned (the model keeps both layers, and either alone holds), and under `dry_run` koa starts no external program. A descriptor that `exec 3>file` left open is closed when the next exec has a different write scope (R13).

## Model and code

The third column is the part of `model/PolicyCeiling.tla` or `model/RealKernel.tla` that stands for the code. Tables come from the real code. Everything else is typed by hand and must be changed by hand. `run.py` reads this table.

| File | Covered items | Model part |
| --- | --- | --- |
| `crates/shell-core/src/state/session.rs` | `struct Session`, `Session::blank`, `Session::fork_image`, `Session::from_fork_image`, `Session::ceiling`, `Session::set_ceiling`, `Session::deny_all`, `Session::seal_deny_all`, `Session::admit_policy`, `Session::gate`, `Session::landlock_ruleset`, `Session::confine_process`, `Session::reconcile_descriptors`, `Session::end_exec` | `PinTab`, `NarrowTab`, `ForkDetachedTab`, `ForkIsolatedTab`, `GateTab` (real); `HandNarrow`, `Unchecked`, `Reconcile`, `held`, `Deny` (hand); restricted workers confine themselves via `confine_process` with one private spill leaf |
| `crates/shell-core/src/state/scope.rs` | `Session::snapshot`, `Session::restore`, `Session::adopt`, `Session::handoff`, `Session::adopt_handoff`, `struct SessionSnapshot`, `struct ForkImage`, `ForkImage::origin`, `struct SessionState` | `Create` with `via = "restore"`: a snapshot carries no ceiling; `ForkImage` carries no ceiling (the monitor passes it on `Order::Adopt`); a handoff reaches only a `koa --state-fd` child process and fails closed to `deny_all` |
| `crates/shell-core/src/policy/landlock.rs` | `struct SandboxPolicy`, `SandboxPolicy::default`, `SandboxPolicy::deny_all`, `SandboxPolicy::restricted`, `SandboxPolicy::same_write_scope`, `SandboxPolicy::confines_writes`, `SandboxPolicy::permits_write`, `SandboxPolicy::requirements`, `SandboxPolicy::enforceable_at`, `SandboxPolicy::enforceable`, `SandboxPolicy::ruleset_at`, `SandboxPolicy::ruleset_with_leaves`, `SandboxPolicy::ruleset`, `fn add_rule`, `fn resolved`, `fn cap_abi`, `fn probe_landlock_abi`, `fn confine_process` | `RestrictedTab`, `PermitsTab`, `EnforceTab` (real); `Abi`, `SockScoped`, `Unconfined`, `SpawnOk` (probed by `extract probe`); `ruleset_at` ignores `roots` under `dry_run`; `confine_process` requires single-threaded main thread and returns `signal_scope` (ABI >= 6) |
| `crates/shell-core/src/policy/write_access.rs` | `enum WriteAccess`, `WriteAccess::roots`, `WriteAccess::is_restricted`, `From::from`, `Option::from` | `limited` and `writable_paths` in `Policy(n)`; replay R2e, R2f and R2g send the empty list to a real server |
| `crates/shell-core/src/policy/confine.rs` | `struct Confinement`, `Confinement::pin`, `Confinement::pin_under`, `Confinement::narrow`, `Confinement::write_roots`, `Confinement::gate`, `Confinement::ruleset`, `struct WriteRoots`, `WriteRoots::open`, `enum Gate`, `Gate::at`, `fn open_dir_no_symlinks`, `fn open_beneath_ceiling`, `fn select_for_narrow` | `PinTab`, `NarrowTab`, `GateReal`: held-descriptor ceiling pinned with `RESOLVE_NO_SYMLINKS` and narrowed with `RESOLVE_BENEATH`; `rootsFail` in `ExecOp` |
| `crates/shell-core/src/sys/exec.rs` | `fn prepare`, `fn prepare_child` | `SpawnOk`: the ruleset reaches an external child, under `dry_run` none starts, `KOA_SOCK` is removed |
| `crates/shell-rpc/src/server.rs` | `RpcServer::birth`, `RpcServer::adopt`, `RpcServer::deliver_copy`, `RpcServer::register_as`, `RpcServer::snapshot`, `RpcServer::with_session`, `RpcServer::handle_exec`, `RpcServer::handle_request`, `RpcServer::reserve`, `RpcServer::reap`, `RpcServer::shutdown`, `Lease::finish`, `fn format_ceiling_text`, `fn pin_ceiling`, `fn new_session`, `fn confine`, `fn take`, `fn ending`, `fn vet`, `fn admit` | `CreateSession` (`Create`, `Birth`, `PinBy`, `Pin`), `ForkSession` (`ForkOp`), `ExecCommand` (`ExecOp`, `Rejects`, `Narrow`), `FinishExec` (`Finish`), `WorkerEndsOnItsOwn`, `ExecAutoCreateAfterEnd` (`Rebirth`); worker-side auto-create in `reserve` is removed; the closing phase is `closing`: `ExecCommand` refuses work to a session that is closing, guarded by `EndingRefusesWork` |
| `crates/shell-rpc/src/server/policy.rs` | `fn check_policy`, `fn check_redirections`, `fn check_command`, `fn unvouched_command`, `fn check_path`, `const MUTATING_COMMANDS`, `const DYNAMIC_COMMANDS`, `const RUNS_PROGRAMS` | same as `server.rs` |
| `crates/shell-rpc/src/monitor.rs` | `enum Role`, `fn serve_socket`, `Monitor::may_be_confined`, `Monitor::claim`, `Monitor::allocate`, `Monitor::retire`, `Monitor::release`, `Monitor::start_worker`, `Monitor::take_ceiling_and_with_limits`, `Monitor::settle`, `Monitor::lookup`, `Monitor::full`, `fn tombstone`, `fn group_name`, `fn start_sweeper`, `fn run_sweep`, `fn isolated_under`, `fn serve_socket`, `fn serve_stdio`, `fn start_process` | `live` is the monitor's live table and `mem` is its opaque tombstone map (`Table.ended`, never evicted, cap `MAX_TOMBSTONES`); `allocate` skips `live` and `ended`; `Role::Helper` uses the reserved `_helper-<birth>` cgroup leaf; a timer thread runs `koa --sweep`; `Actors` and `OnlyOwner` (the `same_user` check); a fork is `ForkOp` passing `parent.ceiling` on `Order::Adopt`; a worker death is `WorkerEnds` preserving `mem`; a close is `CloseBegins` then `CloseEnds`, preserving `mem` and releasing isolated descendants (`isoKids`), guarded by `CloseReleasesIsolated`, `RebirthKeepsCeiling` and replay R14-R16 |
| `crates/shell-rpc/src/monitor/connection.rs` | `Conn::route`, `Conn::deliver`, `Conn::exec`, `Conn::create`, `Conn::fork`, `Conn::snapshot`, `Conn::close` | same as `monitor.rs` |
| `crates/shell-rpc/src/worker.rs` | `fn run`, `fn confine_helper`, `fn report_birth`, `fn reap_when_done`, `fn serve_orders`, `fn kill_own_children` | the worker runs `Order::Birth` (with optional `floor`), `Order::Adopt` (with monitor `ceiling`), `Order::ConfineHelper` (helper dry-run domain) and execs; restricted workers confine themselves before registering or starting threads and exit on failed birth; `kill_own_children` kills what the worker started — outside the model (kill is not modelled), guarded by the integration tests in `crates/shell-cli/tests/cli/rpc.rs` |
| `crates/shell-rpc/src/handoff.rs` | `fn send`, `fn receive` | the fork image crosses to the child worker whole, with no ceiling |
| `crates/shell-rpc/src/link.rs` | `enum Order` | the orders a monitor can give a worker, carrying opaque `floor` (`Birth`) and `ceiling` (`Adopt`) tokens |
| `crates/shell-rpc/src/protocol.rs` | `struct CeilingText`, `struct ExecParams`, `struct CreateParams`, `struct ForkParams`, `struct RestoreParams`, `Envelope::route` | opaque `CeilingText` token and which requests carry a policy: create, restore, exec; fork carries none |
| `crates/shell-rpc/src/peer.rs` | `fn origin`, `fn trace`, `fn has_no_new_privs`, `fn birth`, `fn is_supervisor`, `fn supervisors` | `PeerRefused`; replay R11 |
| `crates/shell-rpc/src/socket.rs` | `fn bind_private`, `fn peer_uid`, `fn same_user`, `fn check_server` | `Stranger`, present only in variant `no_peer_check` |
| `crates/shell-cli/src/attach.rs` | `fn refuse_unattachable`, `fn policy_variable_set`, `const POLICY_VARIABLES`, `Settings::from_env`, `Settings::request`, `fn attach`, `fn try_attach_socket` | `AttachFindsNoServer`, `FailClosed`; the policy `request` sends is a `Reqs` element |
| `crates/shell-core/src/exec/pipeline.rs` | `const NETWORK_COMMANDS` | `Cmds`: a visible command with `net` |
| `crates/shell-builtins/src/builtins/dry_read.rs` | `fn dry_run_read_refusal` | `Rejects`: under `dry_run` only koa's own builtins run |
| `crates/shell-core/src/exec/builtin.rs` | `Registry::would_defer`, `Registry::runs_system_program_on_text` | `Rejects`: an external program under `dry_run` |

Assumptions the model and the replay do not check:

- A command is visible (the static check sees it) or opaque (any other program: only the kernel confines it). The split is taken as given.
- A confined command can find the socket path, so removing `KOA_SOCK` is not a barrier.
- The monitor routes every request to the worker that was born for its id; the model has one `live` set and no routing step.

## When the code changes

1. Run `run.py`. For each item it flags, read the code and the model part in its row.
2. A kernel function that changed already reached `RealKernel.tla`. A new violation is a finding, or the property needs the new rule with evidence that the promise changed.
3. A hand-modelled function that changed means editing `model/PolicyCeiling.tla`, and adding a `Variant` plus its entries in `MUTANTS` and `breaks.json` when the change adds a step that can go wrong.
4. Run `run.py --all`. Every variant, known gap and break must still be caught, and a stale break (`not in ... exactly once`) is fixed by updating its edit.
5. `run.py --sync`, then commit `sync.json` and `RealKernel.tla` together.

A scratch break is this skill's own test: apply one edit from `breaks.json` to the real code, run `run.py`, expect exit 1 or 3 with the property named there, then undo it.

## Not covered

- Symlink and `..` resolution beyond what the real tables compute, relative writable paths, `origin`, sibling directories.
- Timeouts, kill, abandoned runs, `protected_root` of isolated forks, and children that outlive their exec or their worker.
- `eval`, `source` and `.` (blocked by name), and `serve_stdio` (one trusted client).
- Races in the monitor between claiming an id and a worker ending, and between a close and a fork settling (the real `settle` refuses a fork whose parent id is no longer live); the model joins a death and a re-birth into one step and a close into two.
- What Landlock cannot enforce (the README lists it): `chmod`, `chown`, `utimes`, UDP, reads.
- Landlock itself. `extract probe` tests four behaviours on one machine.
- Other users beyond the peer uid check; the 0700 socket directory is a second layer outside the model.
