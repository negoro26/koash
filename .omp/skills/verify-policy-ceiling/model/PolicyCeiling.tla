------------------------------ MODULE PolicyCeiling ------------------------------
(***************************************************************************)
(* The session policy ceiling of koash's RPC server.                       *)
(*                                                                         *)
(* A session's ceiling is pinned when the session is made. An exec may     *)
(* only narrow it. A fork keeps it. A restore takes one. A confined        *)
(* command must never get more write or network authority than the         *)
(* session it runs in.                                                     *)
(*                                                                         *)
(* The server is a monitor that routes by session id and one worker        *)
(* process per session. A session is born in its worker (Order::Birth for  *)
(* create, restore and exec with auto_create; Order::Adopt for a fork),    *)
(* an exec runs in the worker, and a worker that ends frees its id.        *)
(*                                                                         *)
(* Where each part comes from                                              *)
(*   RealKernel.tla  tables made by running the real shell-kernel          *)
(*                   (extract/): pin_ceiling, narrow_sandbox, the fork     *)
(*                   image, restricted, permits_write, Gate::at,           *)
(*                   enforceable_at. The model follows them.               *)
(*   this file       hand-modelled parts of shell-rpc and shell-cli, each  *)
(*                   tagged with its function. See SKILL.md for the map.   *)
(*                                                                         *)
(* A policy is a record with the field names of SandboxPolicy:             *)
(*   allow_network, dry_run, and write_access as limited + writable_paths  *)
(* limited = FALSE is WriteAccess::Unrestricted; limited with no paths is  *)
(* WriteAccess::ReadOnly; otherwise WriteAccess::Roots. The paths are the  *)
(* directories "a" and "a/b" (inside "a"). Write targets are those two    *)
(* plus "o", a directory outside every path.                               *)
(* Policy code n in 0..19: bit0 allow_network, bit1 dry_run, bit2 "a",     *)
(* bit3 "a/b", 16..19 read-only. Request code 20 = no policy, 21 = a       *)
(* writable path that does not exist. extract/src/main.rs uses the same    *)
(* codes.                                                                  *)
(***************************************************************************)
EXTENDS Integers, FiniteSets, TLC, RealKernel

CONSTANTS
    Sessions,       \* session ids the model may use
    MaxCreated,     \* sessions born in one run (create, auto-create, restore, fork, rebirth)
    MaxExecs,       \* admitted execs in one run
    Variant,        \* "code" = the code as it is; any other value = one named break
    Abi,            \* the kernel's Landlock ABI, 0 to 11
    SocketsClosed,  \* TRUE: assume a confined command cannot reach the server socket whatever the ABI
    StableIds,      \* TRUE: also check that an id keeps its ceiling after its worker ends
    Conformance     \* TRUE: also check that the hand copy of narrow_sandbox equals the real one

Dirs == {"a", "a/b"}
Targets == Dirs \cup {"o"}
TargetOrder == <<"a", "a/b", "o">>
Under(t, r) == t = r \/ (t = "a/b" /\ r = "a")

Bit(n, k) == (n \div (2 ^ k)) % 2 = 1
Policy(n) == [allow_network |-> Bit(n, 0),
              dry_run |-> Bit(n, 1),
              limited |-> n >= 4,
              writable_paths |-> {d \in Dirs :
                  \/ (d = "a" /\ Bit(n, 2))
                  \/ (d = "a/b" /\ Bit(n, 3))}]
Pols == {Policy(n) : n \in 0..19}
B2N(b) == IF b THEN 1 ELSE 0
Code(p) == B2N(p.allow_network) + 2 * B2N(p.dry_run)
           + 4 * B2N("a" \in p.writable_paths)
           + 8 * B2N("a/b" \in p.writable_paths)
           + 16 * B2N(p.limited /\ p.writable_paths = {})
Top == Policy(1)    \* SandboxPolicy::default(): network on, writes unrestricted, no dry run
Deny == Policy(18)  \* SandboxPolicy::deny_all(): network off, read-only, dry run

Req(kind, p) == [kind |-> kind, pol |-> p]
Reqs == {Req("policy", p) : p \in Pols} \cup {Req("none", Top), Req("bad", Top)}
ReqCode(r) == IF r.kind = "none" THEN 20 ELSE IF r.kind = "bad" THEN 21 ELSE Code(r.pol)

Res(ok, p) == [ok |-> ok, pol |-> p]
Refused == Res(FALSE, Top)
FromCode(v) == IF v < 0 THEN Refused ELSE Res(TRUE, Policy(v))

(***************************************************************************)
(* What a policy means, stated without reference to the code.              *)
(***************************************************************************)
SpecPermits(p, t) == ~p.dry_run /\ (~p.limited \/ \E r \in p.writable_paths : Under(t, r))
Leq(p, q) == (p.allow_network => q.allow_network)
             /\ \A t \in Targets : SpecPermits(p, t) => SpecPermits(q, t)

\* The README's table: write confinement needs Landlock ABI 3, allow_network false needs ABI 4.
SpecEnforceable(p, abi) ==
    /\ (p.dry_run \/ p.limited) => abi >= 3
    /\ ~p.allow_network => abi >= 4

\* The kernel refuses a restricted exec a pathname unix socket from ABI 9. Below it the monitor refuses the peer, which holds
\* from ABI 6: before that the command can kill its supervisor and lose its link to the session. SocketsClosed assumes some other fix.
PeerRefused == Abi >= 6 /\ Variant /= "confined_peer_admitted"
SockScoped == Abi >= 9 \/ PeerRefused \/ SocketsClosed

(***************************************************************************)
(* Real kernel functions, read from RealKernel.tla                         *)
(***************************************************************************)
TargetIdx(t) == CHOOSE i \in 1..3 : TargetOrder[i] = t
RealPin(r) == IF r.kind = "none" THEN Res(TRUE, Top) ELSE FromCode(PinTab[ReqCode(r) + 1])
RealNarrow(c, r) == FromCode(NarrowTab[Code(c) + 1][ReqCode(r) + 1])
RealForkDetached(c) == LET row == ForkDetachedTab[Code(c) + 1] IN <<Policy(row[1]), Policy(row[2])>>
RealForkIsolated(c) == LET row == ForkIsolatedTab[Code(c) + 1] IN <<Policy(row[1]), Policy(row[2])>>
RealRestricted(p) == RestrictedTab[Code(p) + 1]
PermitsReal(p, t) == PermitsTab[Code(p) + 1][TargetIdx(t)]
GateReal(p, t) == GateTab[Code(p) + 1][TargetIdx(t)]
Enforceable(p) == EnforceTab[Abi + 1][Code(p) + 1]

(***************************************************************************)
(* Hand copy of Session::narrow_sandbox (session.rs), used only to build   *)
(* the broken variants. HandMatchesReal checks it against the real code.   *)
(***************************************************************************)
HandNarrow(c, r, v) ==
    IF r.kind = "none" THEN Res(TRUE, c)
    ELSE IF r.kind = "bad" THEN Refused
    ELSE IF v = "narrow_ignores_request" THEN Res(TRUE, c)
    ELSE
        LET w == r.pol
            bounded == ~c.dry_run /\ c.limited
            inherits == ~w.limited /\ v /= "narrow_empty_paths_widens"
            outside == bounded /\ v /= "narrow_drops_path_check"
                       /\ \E x \in w.writable_paths : ~SpecPermits(c, x)
        IN IF outside THEN Refused
           ELSE Res(TRUE, [
               allow_network |-> IF v = "narrow_drops_net_and" THEN w.allow_network
                                 ELSE c.allow_network /\ w.allow_network,
               dry_run |-> IF v = "narrow_drops_dry_or" THEN w.dry_run ELSE c.dry_run \/ w.dry_run,
               limited |-> IF inherits THEN c.limited ELSE w.limited,
               writable_paths |-> IF inherits THEN c.writable_paths ELSE w.writable_paths])

NarrowVariants == {"narrow_drops_net_and", "narrow_drops_dry_or", "narrow_drops_path_check",
                   "narrow_empty_paths_widens", "narrow_ignores_request"}
Narrow(c, r) == IF Variant \in NarrowVariants THEN HandNarrow(c, r, Variant) ELSE RealNarrow(c, r)

\* What narrow_sandbox leaves in session.sandbox when it assigns the request before it checks it.
Unchecked(c, r) == IF r.kind = "policy" THEN r.pol ELSE c

\* Session::pin_ceiling behind confine (server.rs); confine skips it when there is no policy.
Pin(r) == IF Variant = "pin_failure_ignored" /\ r.kind = "bad" THEN Res(TRUE, Top) ELSE RealPin(r)

\* Session::fork_image on the parent, the image through handoff.rs, Session::from_fork_image in the child worker.
Fork(c, isolated) ==
    IF Variant \in {"fork_child_unpinned", "fork_trusts_image"} THEN <<Top, Top>>
    ELSE IF isolated THEN RealForkIsolated(c) ELSE RealForkDetached(c)

\* The pin each birth path makes. Order::Birth runs RpcServer::birth: new_session for create and for exec, Session::restore then confine for restore.
PinBy(via, r) == IF \/ (via = "restore" /\ Variant = "restore_skips_ceiling")
                    \/ (via = "create" /\ Variant = "create_skips_ceiling")
                    \/ (via = "exec_auto_create" /\ Variant = "auto_create_skips_ceiling")
                 THEN Res(TRUE, Top) ELSE Pin(r)

Birth(via, floor, r) ==
    IF floor = Top THEN PinBy(via, r)
    ELSE IF Variant = "rebirth_pins_request" THEN PinBy(via, r)
    ELSE IF via = "exec_auto_create" /\ Variant = "auto_create_skips_ceiling" THEN Res(TRUE, Top)
    ELSE Narrow(floor, r)

\* SandboxPolicy::restricted(): the policy that gets a Landlock ruleset and the static check.
Restricted(p) == IF Variant = "restricted_ignores_dry_run"
                 THEN (~p.allow_network \/ p.limited)
                 ELSE RealRestricted(p)

(***************************************************************************)
(* The kernel refuses what it cannot confine, in two places: check_policy  *)
(* at admission (server.rs) and SandboxPolicy::ruleset_at when an          *)
(* external program is spawned (landlock.rs). Either one is enough.        *)
(***************************************************************************)
Unconfined(p) == Restricted(p) /\ ~Enforceable(p)
AdmissionRefusesUnenforceable ==
    Variant \notin {"admission_skips_enforceable", "kernel_refusal_removed"}
SpawnRefusesUnenforceable ==
    Variant \notin {"spawn_skips_enforceable", "kernel_refusal_removed"}

(***************************************************************************)
(* check_policy (server.rs): the static check on the parsed command.       *)
(* A visible command is a network command, a mutating builtin or a         *)
(* redirection. An opaque command is any other program: the check cannot   *)
(* see what it does, so only the kernel confines it, and under dry_run     *)
(* koa starts no external program at all. A usefd command writes through a *)
(* descriptor that an earlier exec left open (echo >&3); the check sees no *)
(* path in it.                                                             *)
(***************************************************************************)
Cmd(kind, w, net, keep) == [kind |-> kind, w |-> w, net |-> net, keep |-> keep]
Cmds == {Cmd("visible", "-", FALSE, FALSE),   \* a builtin that writes nothing
         Cmd("visible", "a", FALSE, FALSE),   \* touch a/f
         Cmd("visible", "o", FALSE, FALSE),   \* touch o/f
         Cmd("visible", "-", TRUE, FALSE),    \* curl
         Cmd("opaque", "o", FALSE, FALSE),    \* an external program that writes o/f
         Cmd("opaque", "-", TRUE, FALSE),     \* an external program that opens a socket
         Cmd("visible", "a", FALSE, TRUE),    \* exec 3>a/f: leaves a descriptor open
         Cmd("usefd", "-", FALSE, FALSE)}     \* echo >&3

Rejects(p, c) == Restricted(p)
                 /\ \/ (c.kind = "opaque" /\ p.dry_run)
                    \/ (c.kind = "visible"
                        /\ ((c.net /\ ~p.allow_network) \/ (c.w /= "-" /\ ~PermitsReal(p, c.w))))

(***************************************************************************)
(* Descriptors a session keeps between execs: Session::fds, with           *)
(* fds_opened_under. reconcile_descriptors drops them when the write scope *)
(* (dry_run, writable_paths) of the next exec differs.                     *)
(***************************************************************************)
HeldNone == [t |-> "-", dry_run |-> FALSE, limited |-> FALSE, writable_paths |-> {}]
HeldAt(t, p) == [t |-> t, dry_run |-> p.dry_run, limited |-> p.limited, writable_paths |-> p.writable_paths]
HeldSet == {HeldNone} \cup {HeldAt("a", p) : p \in Pols}
SameScope(h, p) == h.dry_run = p.dry_run /\ h.limited = p.limited /\ h.writable_paths = p.writable_paths
Reconcile(h, p) == IF h.t = "-" \/ Variant = "fds_carried_across_policies" \/ SameScope(h, p)
                   THEN h ELSE HeldNone

(***************************************************************************)
(* State                                                                   *)
(***************************************************************************)
VARIABLES
    live,       \* session ids with a worker in the monitor's table
    ceil,       \* ceiling pinned at birth, per live session
    mem,        \* monitor's stored ceiling token per id (tombstone), survives WorkerEnds and CloseEnds
    sb,         \* Session::sandbox, the policy in force, per live session
    run,        \* TRUE while an exec holds the session (the slot is Running)
    held,       \* the descriptor a session keeps open between execs, per live session
    isoKids,    \* isolated children of a session: the tree session.close releases
    closing,    \* sessions whose worker began shutting down: the id is let go, no more work
    created,    \* sessions born so far
    execs,      \* execs admitted so far
    localRuns,  \* attaches that ran the command in the client process: constrained or not
    viol,       \* names of the properties an action has broken
    step        \* ghost: the last request, for reading a counterexample; left out of the state identity

vars == <<live, ceil, mem, sb, run, held, isoKids, closing, created, execs, localRuns, viol, step>>
MemView == IF created < MaxCreated
           THEN [s \in Sessions |-> IF s \in live THEN Top ELSE mem[s]]
           ELSE [s \in Sessions |-> Top]
View == <<live, ceil, MemView, sb, run, held, isoKids, closing, created, execs, localRuns, viol>>

Sent(a, rpc, detail) == [rpc |-> rpc, from |-> a.who, host |-> a.host, detail |-> detail]

Flag(name, cond) == IF cond THEN {name} ELSE {}

(***************************************************************************)
(* Who can send a request.                                                 *)
(* outside:   a same-user process that is not confined.                    *)
(* stranger:  a process of another user, only when the peer check is gone. *)
(* command:   a confined command of a running exec. It holds the policy    *)
(*            the exec runs with. It can reach the socket unless the       *)
(*            kernel scopes unix sockets (SockScoped).                     *)
(***************************************************************************)
Outside == [who |-> "outside", host |-> "-", auth |-> Top]
Stranger == [who |-> "stranger", host |-> "-", auth |-> Top]
Actors ==
    {Outside}
    \cup (IF Variant = "no_peer_check" THEN {Stranger} ELSE {})
    \cup {[who |-> "command", host |-> s, auth |-> sb[s]] :
              s \in {x \in live : run[x] /\ Restricted(sb[x]) /\ ~SockScoped}}

Who(a) == Flag("OnlyOwner", a.who = "stranger")

Init ==
    /\ live = {}
    /\ ceil = [s \in Sessions |-> Top]
    /\ mem = [s \in Sessions |-> Top]
    /\ sb = [s \in Sessions |-> Top]
    /\ run = [s \in Sessions |-> FALSE]
    /\ held = [s \in Sessions |-> HeldNone]
    /\ isoKids = [s \in Sessions |-> {}]
    /\ closing = {}
    /\ created = 0
    /\ execs = 0
    /\ localRuns = {}
    /\ viol = {}
    /\ step = [rpc |-> "start", from |-> "-", host |-> "-", detail |-> "-"]

(***************************************************************************)
(* session.create and exec with auto_create on an id with no worker: the   *)
(* monitor claims the id, starts a worker and sends it Order::Birth; the   *)
(* worker runs RpcServer::birth, which calls new_session. session.restore  *)
(* is the same order and calls Session::restore. Both then call confine    *)
(* (server.rs), which pins the ceiling from the request's policy.          *)
(***************************************************************************)
Create(a, via, r) ==
    /\ created < MaxCreated
    /\ \E s \in Sessions \ live :
        /\ (via \in {"create", "restore"} => mem[s] = Top)
        /\ LET floor == mem[s]
               res == Birth(via, floor, r)
           IN /\ res.ok
              /\ live' = live \cup {s}
              /\ ceil' = [ceil EXCEPT ![s] = res.pol]
              /\ sb' = [sb EXCEPT ![s] = res.pol]
              /\ mem' = [mem EXCEPT ![s] = res.pol]
              /\ viol' = viol \cup Who(a)
                   \cup Flag("PinnedOrRefused", r.kind = "bad" \/ (r.kind = "policy" /\ ~Leq(res.pol, r.pol)))
                   \cup Flag("NoEscalationByReach", ~Leq(res.pol, a.auth))
                   \cup Flag("RebirthKeepsCeiling", StableIds /\ floor /= Top /\ ~Leq(res.pol, floor))
    /\ created' = created + 1
    /\ step' = Sent(a, CASE via = "restore" -> "session.restore"
                          [] via = "create" -> "session.create"
                          [] OTHER -> "exec with auto_create on an id with no worker", [policy |-> r])
    /\ UNCHANGED <<run, held, execs, localRuns, isoKids, closing>>

(***************************************************************************)
(* session.fork: the monitor sends worker.fork to the parent's worker,     *)
(* which answers with Session::fork_image; a new worker gets Order::Adopt  *)
(* and builds the child with Session::from_fork_image. The parent must be  *)
(* idle (lock_ready waits for its run). The image carries the ceiling.     *)
(***************************************************************************)
ForkOp(a, s, isolated) ==
    /\ created < MaxCreated
    /\ s \in live /\ ~run[s]
    /\ \E t \in Sessions \ live :
        /\ mem[t] = Top
        /\ LET child == Fork(ceil[s], isolated)
           IN /\ live' = live \cup {t}
              /\ ceil' = [ceil EXCEPT ![t] = child[1]]
              /\ sb' = [sb EXCEPT ![t] = child[2]]
              /\ mem' = [mem EXCEPT ![t] = child[1]]
              /\ isoKids' = IF isolated THEN [isoKids EXCEPT ![s] = @ \cup {t}] ELSE isoKids
              /\ viol' = viol \cup Who(a)
                   \cup Flag("ForkNeverWidens", ~Leq(child[1], ceil[s]))
                   \cup Flag("NoEscalationByReach", ~Leq(child[1], a.auth))
    /\ created' = created + 1
    /\ step' = Sent(a, IF isolated THEN "session.fork isolated" ELSE "session.fork", [parent |-> s])
    /\ UNCHANGED <<run, held, execs, localRuns, closing>>

(***************************************************************************)
(* exec: the monitor routes it to the worker of the id. In the worker,     *)
(* take, then vet (server.rs): narrow_sandbox, reconcile_descriptors,      *)
(* check_policy on the narrowed policy, install_policy (which opens the    *)
(* writable roots; inst is FALSE when a root cannot be opened). A refused  *)
(* exec goes back through Lease::finish, which releases the sandbox to the *)
(* ceiling.                                                                *)
(*                                                                         *)
(* What the admitted command can then do is decided here, in the step      *)
(* that admits it. A visible command also meets the builtins' write gate   *)
(* (Gate::at). An opaque command meets only the Landlock ruleset built     *)
(* from the policy in force, and is not started at all under dry_run or    *)
(* when the kernel cannot give the ruleset.                                *)
(***************************************************************************)
SpawnOk(p) == ~p.dry_run /\ ~(Unconfined(p) /\ SpawnRefusesUnenforceable)

Writes(p, c) == c.w /= "-" /\ (IF c.kind = "visible" THEN GateReal(p, c.w)
                                ELSE (SpawnOk(p) /\ (Unconfined(p) \/ PermitsReal(p, c.w))))
UsesNet(p, c) == c.net /\ (IF c.kind = "visible" THEN p.allow_network
                           ELSE (SpawnOk(p) /\ (Unconfined(p) \/ p.allow_network)))

ExecOp(a, s, r, c, inst) ==
    /\ s \in live /\ ~run[s]
    /\ (Variant = "ending_admits_work" \/ s \notin closing)
    /\ execs < MaxExecs
    /\ LET nr == Narrow(ceil[s], r)
           p == nr.pol
           checked == IF Variant = "check_before_narrow" THEN ceil[s] ELSE p
           refusedSb == IF Variant = "install_first_no_release" THEN Unchecked(ceil[s], r)
                        ELSE IF Variant = "refusal_keeps_narrowed" THEN p
                        ELSE Deny
           h1 == Reconcile(held[s], p)
           refuses == Rejects(checked, c) \/ (Unconfined(checked) /\ AdmissionRefusesUnenforceable)
           rootsFail == ~p.dry_run /\ p.writable_paths /= {} /\ ~inst
           fdWrites == c.kind = "usefd" /\ h1.t /= "-"
       IN IF ~nr.ok
          THEN /\ sb' = [sb EXCEPT ![s] = refusedSb]
               /\ step' = Sent(a, "exec refused: the policy does not fit the ceiling", [session |-> s, policy |-> r, command |-> c])
               /\ UNCHANGED <<run, held, execs, viol>>
          ELSE IF refuses
          THEN /\ sb' = [sb EXCEPT ![s] = IF Variant \in {"install_first_no_release", "refusal_keeps_narrowed"} THEN p ELSE Deny]
               /\ held' = [held EXCEPT ![s] = h1]
               /\ step' = Sent(a, "exec refused: check_policy", [session |-> s, policy |-> r, command |-> c])
               /\ UNCHANGED <<run, execs, viol>>
          ELSE IF rootsFail
          THEN /\ sb' = [sb EXCEPT ![s] = IF Variant = "refusal_keeps_narrowed" THEN p ELSE Deny]
               /\ held' = [held EXCEPT ![s] = h1]
               /\ step' = Sent(a, "exec refused: a writable root cannot be opened", [session |-> s, policy |-> r, command |-> c])
               /\ UNCHANGED <<run, execs, viol>>
          ELSE /\ sb' = [sb EXCEPT ![s] = p]
               /\ run' = [run EXCEPT ![s] = TRUE]
               /\ held' = [held EXCEPT ![s] = IF c.keep THEN HeldAt(c.w, p) ELSE h1]
               /\ execs' = execs + 1
               /\ step' = Sent(a, "exec admitted", [session |-> s, policy |-> r, command |-> c, runs_with |-> p])
               /\ viol' = viol \cup Who(a)
                    \cup Flag("EndingRefusesWork", s \in closing)
                    \cup Flag("ExecWithinCeiling", ~Leq(p, ceil[s]))
                    \cup Flag("ExecWithinRequest", r.kind = "policy" /\ ~Leq(p, r.pol))
                    \cup Flag("AdmissionChecksTheEffectivePolicy", Rejects(p, c))
                    \cup Flag("NoEscalationByReach", ~Leq(p, a.auth))
                    \cup Flag("EffectsWithinCeiling",
                              (Writes(p, c) /\ ~SpecPermits(ceil[s], c.w))
                              \/ (UsesNet(p, c) /\ ~ceil[s].allow_network)
                              \/ (fdWrites /\ ~SpecPermits(ceil[s], h1.t)))
                    \cup Flag("EffectsWithinEffective",
                              (Writes(p, c) /\ ~SpecPermits(p, c.w))
                              \/ (UsesNet(p, c) /\ ~p.allow_network))
                    \cup Flag("HeldDescriptorsStayInScope", fdWrites /\ ~SpecPermits(p, h1.t))
    /\ UNCHANGED <<live, ceil, mem, created, localRuns, isoKids, closing>>

\* Lease::finish: release_sandbox, then the slot is Ready again.
Finish(s) ==
    /\ s \in live /\ run[s]
    /\ run' = [run EXCEPT ![s] = FALSE]
    /\ sb' = [sb EXCEPT ![s] = IF Variant \in {"install_first_no_release", "finish_rewrites_ceiling"} THEN sb[s] ELSE ceil[s]]
    /\ ceil' = IF Variant = "finish_rewrites_ceiling" THEN [ceil EXCEPT ![s] = sb[s]] ELSE ceil
    /\ step' = Sent(Outside, "exec finished", [session |-> s])
    /\ UNCHANGED <<live, mem, held, created, execs, localRuns, viol, isoKids, closing>>

(***************************************************************************)
(* A worker ends: its reaper found the session expired (RpcServer::reap    *)
(* shuts the control stream when the registry is empty), or the process    *)
(* died. Monitor::retire removes the id from the table. The id is free.    *)
(***************************************************************************)
WorkerEnds(s) ==
    /\ s \in live /\ ~run[s]
    /\ live' = live \ {s}
    /\ ceil' = [ceil EXCEPT ![s] = Top]
    /\ sb' = [sb EXCEPT ![s] = Top]
    /\ held' = [held EXCEPT ![s] = HeldNone]
    /\ closing' = closing \ {s}
    /\ step' = Sent(Outside, "the worker of the session ended", [session |-> s])
    /\ UNCHANGED <<mem, run, created, execs, localRuns, viol, isoKids>>

(***************************************************************************)
(* exec with auto_create after the worker of the id ended: Monitor::claim  *)
(* finds no entry, a new worker is born with the exec's own policy as its  *)
(* ceiling. The id then has a new ceiling. This is WorkerEnds followed by  *)
(* Create, in one step, so that the ceiling of the old session can be      *)
(* compared with the new one.                                              *)
(***************************************************************************)
Rebirth(a, s, r) ==
    /\ created < MaxCreated
    /\ s \in live /\ ~run[s]
    /\ LET floor == mem[s]
           res == Birth("exec_auto_create", floor, r)
       IN /\ res.ok
          /\ ceil' = [ceil EXCEPT ![s] = res.pol]
          /\ sb' = [sb EXCEPT ![s] = res.pol]
          /\ mem' = [mem EXCEPT ![s] = res.pol]
          /\ viol' = viol \cup Who(a)
               \cup Flag("PinnedOrRefused", r.kind = "bad" \/ (r.kind = "policy" /\ ~Leq(res.pol, r.pol)))
               \cup Flag("NoEscalationByReach", ~Leq(res.pol, a.auth))
               \cup Flag("RebirthKeepsCeiling", StableIds /\ ~Leq(res.pol, floor))
    /\ held' = [held EXCEPT ![s] = HeldNone]
    /\ closing' = closing \ {s}
    /\ created' = created + 1
    /\ step' = Sent(a, "exec with auto_create after the worker of the session ended", [session |-> s, policy |-> r])
    /\ UNCHANGED <<live, run, execs, localRuns, isoKids>>

(***************************************************************************)
(* session.close. Conn::close looks the id up; Monitor::release removes   *)
(* it and its isolated descendants (isolated_under walks the parent       *)
(* relation), the links are flushed, the workers are dismissed and the    *)
(* reply waits briefly for them to exit. In the worker, serve_orders ends *)
(* when the control stream closes and RpcServer::shutdown sets closing:   *)
(* reserve and take then answer "is ending" (fn ending), and              *)
(* kill_own_children sweeps what the worker started. The model splits     *)
(* this into CloseBegins, the close is requested and no more work is      *)
(* admitted, and CloseEnds, the worker exited and the session is gone     *)
(* with its isolated descendants. A later auto_create exec on the freed   *)
(* id is a rebirth: Create, with the ceiling of the new request.          *)
(***************************************************************************)
IsoKidsOf(p) == {t \in isoKids[p] : t \in live}
CloseRelease(s) ==
    LET k1 == IsoKidsOf(s)
        k2 == {t \in Sessions : \E p \in k1 : t \in isoKids[p] /\ t \in live}
        k3 == {t \in Sessions : \E p \in k2 : t \in isoKids[p] /\ t \in live}
    IN {s} \cup k1 \cup k2 \cup k3

CloseBegins(a, s) ==
    /\ s \in live
    /\ closing' = closing \cup {s}
    /\ viol' = viol \cup Who(a)
    /\ step' = Sent(a, "session.close begins: the worker is dismissed and takes no more work", [session |-> s])
    /\ UNCHANGED <<live, ceil, mem, sb, run, held, isoKids, created, execs, localRuns>>

CloseEnds(s) ==
    /\ s \in closing
    /\ LET rel == CloseRelease(s)
           kept == IF Variant = "close_keeps_isolated" THEN {s} ELSE rel
       IN /\ live' = live \ kept
          /\ ceil' = [x \in Sessions |-> IF x \in kept THEN Top ELSE ceil[x]]
          /\ sb' = [x \in Sessions |-> IF x \in kept THEN Top ELSE sb[x]]
          /\ held' = [x \in Sessions |-> IF x \in kept THEN HeldNone ELSE held[x]]
          /\ run' = [x \in Sessions |-> IF x \in kept THEN FALSE ELSE run[x]]
          /\ closing' = closing \ {s}
          /\ viol' = viol \cup Flag("CloseReleasesIsolated", \E t \in rel \ {s} : t \in live')
          /\ step' = Sent(Outside, "session.close ended: the worker exited", [session |-> s, released |-> kept])
    /\ UNCHANGED <<mem, created, execs, localRuns, isoKids>>

\* try_attach_socket (attach.rs): the server could not be used.
AttachUnavailable(constrained) ==
    /\ \/ ~constrained
       \/ constrained /\ Variant = "attach_falls_back_when_constrained"
    /\ localRuns' = localRuns \cup {constrained}
    /\ step' = Sent(Outside, "koa attach found no usable server and ran the command itself", [policy_variable_set |-> constrained])
    /\ UNCHANGED <<live, ceil, mem, sb, run, held, created, execs, viol, isoKids, closing>>

CreateSession == \E a \in Actors, via \in {"create", "restore", "exec_auto_create"}, r \in Reqs : Create(a, via, r)
ForkSession == \E a \in Actors, s \in Sessions, iso \in BOOLEAN : ForkOp(a, s, iso)
ExecCommand == \E a \in Actors, s \in Sessions, r \in Reqs, c \in Cmds, i \in BOOLEAN : ExecOp(a, s, r, c, i)
FinishExec == \E s \in Sessions : Finish(s)
WorkerEndsOnItsOwn == \E s \in Sessions : WorkerEnds(s)
ExecAutoCreateAfterEnd == \E a \in Actors, s \in Sessions, r \in Reqs : Rebirth(a, s, r)
AttachFindsNoServer == \E b \in BOOLEAN : AttachUnavailable(b)
SessionCloseBegins == \E a \in Actors, s \in Sessions : CloseBegins(a, s)
SessionCloseEnds == \E s \in Sessions : CloseEnds(s)

Next == CreateSession \/ ForkSession \/ ExecCommand \/ FinishExec
        \/ WorkerEndsOnItsOwn \/ ExecAutoCreateAfterEnd \/ AttachFindsNoServer
        \/ SessionCloseBegins \/ SessionCloseEnds

Spec == Init /\ [][Next]_vars

(***************************************************************************)
(* Properties                                                              *)
(***************************************************************************)
TypeOK ==
    /\ live \subseteq Sessions
    /\ ceil \in [Sessions -> Pols]
    /\ mem \in [Sessions -> Pols]
    /\ sb \in [Sessions -> Pols]
    /\ run \in [Sessions -> BOOLEAN]
    /\ held \in [Sessions -> HeldSet]
    /\ isoKids \in [Sessions -> SUBSET Sessions]
    /\ closing \subseteq Sessions

\* A confined command that reaches the server never obtains a policy wider than its own.
NoEscalationByReach == "NoEscalationByReach" \notin viol
\* A session made from a policy has a ceiling no wider than that policy; a refused policy makes no session.
PinnedOrRefused == "PinnedOrRefused" \notin viol
\* A fork has a ceiling no wider than its parent's.
ForkNeverWidens == "ForkNeverWidens" \notin viol
\* An exec runs with a policy no wider than its session's ceiling.
ExecWithinCeiling == "ExecWithinCeiling" \notin viol
\* An exec runs with a policy no wider than the one it asked for.
ExecWithinRequest == "ExecWithinRequest" \notin viol
\* An admitted command passes the check made against the policy it runs with.
AdmissionChecksTheEffectivePolicy == "AdmissionChecksTheEffectivePolicy" \notin viol
\* No policy in force, in any state, is wider than its session's ceiling (a refused install leaves none).
SandboxWithinCeiling == \A s \in live : Leq(sb[s], ceil[s])
\* What a running command actually does stays inside its session's ceiling.
EffectsWithinCeiling == "EffectsWithinCeiling" \notin viol
\* ... and inside the policy the exec ran with.
EffectsWithinEffective == "EffectsWithinEffective" \notin viol
\* A write through a descriptor an earlier exec left open stays inside the policy of the exec that writes.
HeldDescriptorsStayInScope == "HeldDescriptorsStayInScope" \notin viol
\* A client that set a policy variable never runs the command without the server.
FailClosed == TRUE \notin localRuns
\* Only the owner's processes get anything done.
OnlyOwner == "OnlyOwner" \notin viol
\* A ceiling never changes while its session lives. A new worker for the same id is a new session.
CeilingNeverChanges == [][\A s \in live \cap live' : ceil'[s] = ceil[s]
                          \/ step'.rpc = "exec with auto_create after the worker of the session ended"]_vars
\* An id keeps its ceiling after its worker ended via the monitor's tombstone map.
RebirthKeepsCeiling == "RebirthKeepsCeiling" \notin viol
\* A close released the session and every isolated descendant of it.
CloseReleasesIsolated == "CloseReleasesIsolated" \notin viol
\* No work is admitted to a session whose worker is already shutting down.
EndingRefusesWork == "EndingRefusesWork" \notin viol

\* Conformance: the model's reading of the code is the code's.
ASSUME HandMatchesReal == Conformance => \A c \in Pols, r \in Reqs : HandNarrow(c, r, "faithful") = RealNarrow(c, r)
ASSUME PermitsMatchesSpec == \A p \in Pols, t \in Targets : PermitsReal(p, t) = SpecPermits(p, t)
ASSUME GateMatchesSpec == \A p \in Pols, t \in Targets : GateReal(p, t) = SpecPermits(p, t)
ASSUME EnforceMatchesSpec == \A p \in Pols, abi \in 0..11 : EnforceTab[abi + 1][Code(p) + 1] = SpecEnforceable(p, abi)
\* A policy that is not "restricted" is the default policy, so nothing narrower escapes the ruleset and the check.
ASSUME RestrictedMeansNarrowerThanDefault == \A p \in Pols : ~Restricted(p) => Leq(Top, p)

================================================================================
