---
name: verify-policy-ceiling
description: Model-check koash's RPC session policy ceiling (pinned at create, narrowed per exec, kept by fork, taken by restore, never wider for a confined command). Run it after any change to session create, auto-create, restore, fork, exec admission, SandboxPolicy or the Landlock ruleset, the socket peer check, or koa attach's policy variables.
disable-model-invocation: true
---

# Verify the policy ceiling

A session's policy ceiling is pinned when the session is made. An exec can only narrow it. A fork keeps it. A restore takes one. A confined command never gets more write or network authority than the exec it runs in.

If this breaks, a command the operator confined to a directory, to dry run, or to no network gets out of that confinement through the server, a fork, a restore, or a refused request that left a wider policy in force.

The check uses TLA+ with TLC v1.8.0, pinned. Tests miss the order of requests from several clients and confined commands, and a small model covers every order. The kernel parts of the model are not typed by hand. `extract/` runs the real `shell-kernel` and writes its answers into `model/RealKernel.tla`, so a break in `narrow_sandbox`, `fork_detached`, `restricted` or `permits_write` reaches the model with no remodelling. The server and `koa` attach parts are typed by hand, and the replay against a built `koa` guards them.

## Run it

```sh
python3 .omp/skills/verify-policy-ceiling/run.py
```

About 15 seconds with a warm `target/`, 35 seconds cold. Needs `git`, `cargo` (the repo's pinned toolchain), `java` and `python3`. The first run downloads `tla2tools-1.8.0.jar` to `~/.local/lib` and checks its sha256. A default run does four things: reports covered code that changed since `sync.json`, rebuilds the kernel tables from the real `shell-kernel` and probes Landlock on this machine, replays 18 scenarios against a freshly built `koa` (`replay.py`), and model-checks the ceiling.

| Exit | Meaning |
| --- | --- |
| 0 | Passes and no covered code changed since `sync.json`. |
| 1 | A property is violated. Report it as a finding. |
| 2 | The tool, the model, or an expectation is broken. Fix that first. |
| 3 | Passes, but covered code changed since `sync.json`, or it does not exist. Do "When the code changes". |

Flags: `--sync` (rewrite `sync.json`), `--mutants` (every model variant must be caught, about 40 seconds), `--known` (known kernel gaps must reproduce), `--breaks` (the real-code edits in `breaks.json` applied to scratch copies of the working tree; each must be flagged by the drift report and caught by the tables, the model, the probe or the replay; about 3 minutes, more the first time), `--all` (all three), `--deep` (3 sessions, 5.1 million states, about 20 minutes), `--no-extract` (skip cargo for the tables, use the committed ones), `--no-replay` (skip building `koa`).

## Does my change touch it?

Run the command. The first section lists every covered function that differs from `sync.json` and every policy call site that appeared or went away. If it prints a change, the change is covered. A new call site of `Session::new`, `Session::restore`, `pin_ceiling`, `narrow_sandbox`, `fork_*`, `build_ruleset` or an assignment to `.sandbox` means a new actor or step the model does not have.

## What is checked

Authority means write and network authority. A policy `p` is no wider than `q` when it allows no network that `q` forbids and no write that `q` forbids. `model/PolicyCeiling.tla` defines this in `Leq`, without reference to the code.

| Property | One sentence | Fails when |
| --- | --- | --- |
| `NoEscalationByReach` | A confined command that sends a request to the server never gets a session, fork or exec wider than its own exec. | A confined command can reach the socket and omit or widen a policy. This is I1. |
| `PinnedOrRefused` | A session made from a policy has a ceiling no wider than that policy, and a policy that cannot be resolved makes no session. | create, auto-create or restore drops the ceiling or ignores a refused pin. |
| `ForkNeverWidens` | A fork's ceiling is no wider than its parent's. | `fork_detached` or `fork_isolated` stops copying the ceiling. |
| `ExecWithinCeiling` | An exec runs with a policy no wider than its session's ceiling. | `narrow_sandbox` stops intersecting. |
| `ExecWithinRequest` | An exec runs with a policy no wider than the one it asked for. | `narrow_sandbox` ignores the request. |
| `AdmissionChecksTheEffectivePolicy` | An admitted command passes the static check made against the policy it runs with. | `vet` checks before it narrows. |
| `SandboxWithinCeiling` | In every state, a session's policy in force is no wider than its ceiling, so a refused install leaves nothing wider. | A refused request leaves its policy installed. |
| `EffectsWithinCeiling`, `EffectsWithinEffective` | What a running command does stays inside the ceiling and inside the policy of the exec. | The kernel does not confine an opaque program as the model assumes. |
| `FailClosed` | A client with a policy variable set never runs the command without the server. | `try_attach_socket` falls back to a local run. |
| `OnlyOwner` | Only the owner's processes get requests served. | `serve_socket` loses its `same_user` check. |
| `CeilingNeverChanges` | A ceiling is fixed once pinned. | Any step rewrites it. |

Three facts are checked at load as `ASSUME`: `PermitsMatchesSpec` (the real `permits_write` means what `SpecPermits` says), `RestrictedMeansNarrowerThanDefault` (a policy that the real `restricted()` calls unrestricted is the default policy, so nothing narrower escapes the ruleset and the check) and, in a separate run, `HandMatchesReal` (the hand copy of `narrow_sandbox` that the variants are built on equals the real one; a mismatch prints STALE).

## Reading a result

A violation prints the numbered requests that lead to it, as the shortest path. Each `step` is one request in the code's words: `rpc` is the RPC (`session.create or exec with auto_create`, `session.restore`, `session.fork`, `exec admitted`, ...), `from` is `outside` (an unconfined same-user process), `command` (a confined command; `host` is its session) or `stranger`, and `detail` holds the policy asked for, the command and what the exec runs with. Read every result with `/skill:statechart`: it shows a violation as its shortest path, and when the check passes it draws how the system moves between states.

Telling a bug from a modelling error: the replay section runs the real server. If a replay scenario fails, the real server does not do what the model says; the scenario name says which request. If the model reports a violation and the replay passes, replay the model's steps by hand against `koa --rpc` (sessions, forks, restores) or `koa --socket` (a command reaching the socket): if the real server does not do it, the model is wrong. The usual causes are a hand-modelled part that no longer mirrors its function and a `RealKernel.tla` change (`git diff`).

## Findings at the last sync

At Landlock ABI 11 (this machine, probed by running real children through `spawn_external`) every property holds and all 18 replay scenarios pass. Two gaps appear when the kernel is weaker. `run.py --known` reproduces each; the replay reports I1 live (R11) on the machine it runs on.

- **I1: a confined command can reach the server socket below Landlock ABI 9.** `build_ruleset` handles `FS_RESOLVE_UNIX` only from ABI 9 and never grants it, so on ABI 9 or later a restricted exec cannot `connect()` to any unix socket (measured: R11 and `extract probe` on ABI 11). Below ABI 9 the kernel has no such access right, so the connect is not restricted; this machine cannot show that, the model does. The model run with `SockScoped = FALSE` gives this path: (1) a client creates a session with `allow_network` false, (2) it execs a command in it, (3) that command sends `session.restore` (or `session.create`) with a policy that allows the network, and gets a session with network. The code relies on the kernel, not on a server-side check: `KOA_SOCK` is removed from the child's environment, but a same-user process can find the socket path.
- **Network confinement needs ABI 4.** Below it, an external program under `allow_network: false` is stopped only if the static check recognizes its name (`NETWORK_COMMANDS`); `build_ruleset` returns `PartiallyEnforced`. The model run with `KernelNet = FALSE` breaks `EffectsWithinCeiling` and `EffectsWithinEffective`.

Design facts the model encodes, not findings: the ceiling binds execs, not clients. Any same-user process may create or restore a session with no policy (R4a), so the promise holds only because a confined command cannot reach the socket. A restore does not carry the ceiling of the session its snapshot came from: it takes the one in its request. `narrow_sandbox` installing before it checks is harmless today because `Lease::finish` and the next `narrow_sandbox` both reset the sandbox to the ceiling; the variant `install_first_no_release` removes both and shows what the invariant `SandboxWithinCeiling` protects against.

## Model and code

Sync record: `sync.json` (the hash of each covered item and the policy call sites; `run.py --sync` rewrites it, refused unless `run.py --all` passed on this exact content).

Third column is the part of `model/PolicyCeiling.tla` or `RealKernel.tla` that stands for the code. Tables come from the real code; everything else is typed by hand and must be changed by hand.

| File | Covered items | Model part |
| --- | --- | --- |
| `crates/shell-kernel/src/session.rs` | `struct Session`, `Session::blank`, `Session::fork_detached`, `Session::fork_isolated`, `Session::rooted`, `Session::pin_ceiling`, `Session::release_sandbox`, `Session::narrow_sandbox`, `Session::check_write_allowed` | `PinTab`, `NarrowTab`, `ForkDetachedTab`, `ForkIsolatedTab` (real); `HandNarrow`, `Unchecked` (hand copies for variants) |
| `crates/shell-kernel/src/scope.rs` | `Session::snapshot`, `Session::restore`, `Session::adopt`, `struct SessionSnapshot`, `struct SessionState` | `Create` with `via = "restore"`; a snapshot carries no policy, so a restore gets the ceiling of its request |
| `crates/shell-kernel/src/landlock.rs` | `struct SandboxPolicy`, `SandboxPolicy::default`, `SandboxPolicy::restricted`, `SandboxPolicy::permits_write`, `SandboxPolicy::check_write`, `SandboxPolicy::build_ruleset`, `fn add_rule`, `fn resolved` | `RestrictedTab`, `PermitsTab` (real); `SockScoped`, `KernelFs`, `KernelNet` (probed by `extract probe`) |
| `crates/shell-kernel/src/exec.rs` | `fn prepare`, `fn prepare_child` | the ruleset reaches an external child; `KOA_SOCK` is removed |
| `crates/shell-rpc/src/server.rs` | `RpcServer::serve_socket`, `RpcServer::handle_request`, `RpcServer::register`, `RpcServer::create`, `RpcServer::fork`, `RpcServer::restore`, `RpcServer::snapshot`, `RpcServer::with_session`, `RpcServer::handle_exec`, `RpcServer::reserve`, `Lease::finish`, `fn new_session`, `fn confine`, `fn take`, `fn vet`, `fn admit`, `fn check_policy`, `fn check_redirections`, `fn check_command`, `fn check_path`, `const MUTATING_COMMANDS`, `const DYNAMIC_COMMANDS` | `CreateSession` (`Create`, `Pin`), `ForkSession` (`ForkOp`), `ExecCommand` (`ExecOp`, `Rejects`, `Narrow`), `FinishExec` (`Finish`), `Actors`, `OnlyOwner` |
| `crates/shell-rpc/src/protocol.rs` | `struct ExecParams`, `struct CreateParams`, `struct ForkParams`, `struct RestoreParams` | which requests carry a policy: create, restore, exec; fork carries none |
| `crates/shell-rpc/src/socket.rs` | `fn bind_private`, `fn peer_uid`, `fn same_user`, `fn check_server` | `Stranger` actor, present only in variant `no_peer_check` |
| `crates/shell-cli/src/attach.rs` | `fn refuse_unattachable`, `fn policy_variable_set`, `const POLICY_VARIABLES`, `Settings::from_env`, `Settings::request`, `fn attach`, `fn try_attach_socket` | `AttachFindsNoServer`, `FailClosed`; the policy `request` sends is a `Reqs` element |
| `crates/shell-builtins/src/pipeline.rs` | `const NETWORK_COMMANDS` | `Cmds`: a visible command with `net` |
| `crates/shell-builtins/src/builtins/fs_ops.rs` | `fn allow_write` | the builtins' write guard in `Writes` (visible commands) |

`run.py` compares the hash of each item with `sync.json`, and compares the policy call sites too. It reads the table above from this file: keep every row starting with `| ` and a backticked `crates/` path.

### What the model treats as one step

Each RPC is one step, because the server holds the registry lock or owns the taken session for its whole body: `Create` (`session.create`, `session.restore`, and `exec` with `auto_create` on an id that does not exist: new_session or restore, then confine; on an id that exists the policy only narrows, in `ExecOp`), `ForkOp` (fork under `with_session`), `ExecOp` (`take`, `vet`, and for an admitted exec the effects its command can have), `Finish` (`Lease::finish`). A running exec is `run[s]`; between `ExecOp` and `Finish` other clients act, including a confined command of that exec.

### Bounds and assumptions

- 2 sessions, at most 2 creations (forks count), at most 2 admitted execs; `--deep` uses 3. 16 policies (`allow_network`, `dry_run`, any subset of the paths `a` and `a/b`), 18 requests (those 16, no policy, an unresolvable path), 6 commands, write targets `a`, `a/b` and `o` outside every path.
- A command is visible (the static check sees it: network command, mutating builtin, redirection) or opaque (any other program: only the Landlock ruleset confines it).
- Kernel constants, default all `TRUE`: `SockScoped` (ABI 9), `KernelNet` (ABI 4), `KernelFs` (ABI 1). `extract probe` runs real children under real rulesets and `run.py` reports a finding if a machine claims an ABI and the child escapes.
- A confined command can find the socket path, so `KOA_SOCK` removal is not a barrier.
- The model's write targets are real directories in `extract`; paths are absolute, so `origin` and relative-path anchoring are not exercised.

## When the code changes

1. Run `run.py`. For each item it flags, read the code and the model part in its row.
2. If a kernel function changed, `RealKernel.tla` follows it already. Read the result; a new violation is either a finding (the change widened something) or the model's property needs the new rule.
3. If a hand-modelled function changed, edit `model/PolicyCeiling.tla` to match, and add a variant to the `Variant` constant (and to `MUTANTS` in `run.py`) if the change adds a step that can go wrong.
4. Run `run.py --all`. Every model variant must still be caught, every known gap must still reproduce, every break in `breaks.json` must still be flagged by the drift check and caught.
5. If a change in `breaks.json` is stale (`the text to break is not in ... exactly once`), update that edit to the new code.
6. Run `run.py --sync` only after steps 1 to 4 pass and the model describes the code. Commit `sync.json` and `RealKernel.tla` together: its diff is how the kernel's behaviour changed.

A scratch break is the test of this skill: apply one edit from `breaks.json` to the real code, run `run.py`, expect exit 1 or 3 with the property named in `breaks.json`, then undo it.

## Not covered

- Symlink and `..` resolution (`resolved`), relative writable paths, `origin`, sibling directories, and paths created after the ceiling was pinned.
- Timeouts, kill, abandoned runs, idle expiry and reuse of a session id, isolated forks' `protected_root`.
- `eval`, `source` and `.`: blocked by name in `check_command`; the model has no dynamic command.
- Background children that outlive their exec, jobs, and anything in `serve_stdio` mode (one trusted client, no socket).
- Whether `check_command` recognizes every visible command; the model takes the visible/opaque split as given.
- Landlock itself. `extract probe` tests three behaviours on one machine; it does not prove the kernel.
- Time of check to time of use between `check_policy` and the run.
- Other users beyond the peer uid check; the 0700 socket directory and 0600 socket file are a second layer outside the model.
