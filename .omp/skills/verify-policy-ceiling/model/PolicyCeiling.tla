------------------------------ MODULE PolicyCeiling ------------------------------
(***************************************************************************)
(* The session policy ceiling of koash's RPC server.                       *)
(*                                                                         *)
(* A session's ceiling is pinned when the session is made. An exec may     *)
(* only narrow it. A fork keeps it. A restore takes one. A confined        *)
(* command must never get more write or network authority than the         *)
(* session it runs in.                                                     *)
(*                                                                         *)
(* Where each part comes from                                              *)
(*   RealKernel.tla  tables made by running the real shell-kernel          *)
(*                   (extract/): pin_ceiling, narrow_sandbox, fork_*,      *)
(*                   restricted, permits_write. The model follows them.    *)
(*   this file       hand-modelled parts of shell-rpc and shell-cli, each  *)
(*                   tagged with its function. See SKILL.md for the map.   *)
(*                                                                         *)
(* A policy is a record with the field names of SandboxPolicy:             *)
(*   allow_network, writable_paths, dry_run                                *)
(* writable_paths = {} means "anywhere", as in the code. The paths are the *)
(* directories "a" and "a/b" (inside "a"). Write targets are those two    *)
(* plus "o", a directory outside every path.                               *)
(* Policy code n in 0..15: bit0 allow_network, bit1 dry_run, bit2 "a",     *)
(* bit3 "a/b". Request code 16 = no policy, 17 = a writable path that      *)
(* does not exist. extract/src/main.rs uses the same codes.                *)
(***************************************************************************)
EXTENDS Integers, FiniteSets, TLC, RealKernel

CONSTANTS
    Sessions,       \* session ids the model may use
    MaxCreated,     \* sessions made in one run (create, auto-create, restore, fork)
    MaxExecs,       \* admitted execs in one run
    Variant,        \* "code" = the code as it is; any other value = one named break
    SockScoped,     \* kernel scopes unix sockets: a confined command cannot connect (Landlock ABI 9+)
    KernelFs,       \* kernel confines writes of a confined command (Landlock ABI 1+)
    KernelNet,      \* kernel confines TCP of a confined command (Landlock ABI 4+)
    Conformance     \* TRUE: also check that the hand copy of narrow_sandbox equals the real one

Dirs == {"a", "a/b"}
Targets == Dirs \cup {"o"}
TargetOrder == <<"a", "a/b", "o">>
Under(t, r) == t = r \/ (t = "a/b" /\ r = "a")

Bit(n, k) == (n \div (2 ^ k)) % 2 = 1
Policy(n) == [allow_network |-> Bit(n, 0),
              dry_run |-> Bit(n, 1),
              writable_paths |-> {d \in Dirs :
                  \/ (d = "a" /\ Bit(n, 2))
                  \/ (d = "a/b" /\ Bit(n, 3))}]
Pols == {Policy(n) : n \in 0..15}
B2N(b) == IF b THEN 1 ELSE 0
Code(p) == B2N(p.allow_network) + 2 * B2N(p.dry_run)
           + 4 * B2N("a" \in p.writable_paths)
           + 8 * B2N("a/b" \in p.writable_paths)
Top == Policy(1)    \* SandboxPolicy::default(): network on, no paths, no dry run

Req(kind, p) == [kind |-> kind, pol |-> p]
Reqs == {Req("policy", p) : p \in Pols} \cup {Req("none", Top), Req("bad", Top)}
ReqCode(r) == IF r.kind = "none" THEN 16 ELSE IF r.kind = "bad" THEN 17 ELSE Code(r.pol)

Res(ok, p) == [ok |-> ok, pol |-> p]
Refused == Res(FALSE, Top)
FromCode(v) == IF v < 0 THEN Refused ELSE Res(TRUE, Policy(v))

(***************************************************************************)
(* What a policy means, stated without reference to the code.              *)
(***************************************************************************)
SpecPermits(p, t) == ~p.dry_run /\ (p.writable_paths = {} \/ \E r \in p.writable_paths : Under(t, r))
Leq(p, q) == (p.allow_network => q.allow_network)
             /\ \A t \in Targets : SpecPermits(p, t) => SpecPermits(q, t)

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
            bounded == ~c.dry_run /\ c.writable_paths /= {}
            outside == bounded /\ v /= "narrow_drops_path_check"
                       /\ \E x \in w.writable_paths : ~SpecPermits(c, x)
        IN IF outside THEN Refused
           ELSE Res(TRUE, [
               allow_network |-> IF v = "narrow_drops_net_and" THEN w.allow_network
                                 ELSE c.allow_network /\ w.allow_network,
               dry_run |-> IF v = "narrow_drops_dry_or" THEN w.dry_run ELSE c.dry_run \/ w.dry_run,
               writable_paths |-> IF w.writable_paths = {} /\ v /= "narrow_empty_paths_widens"
                                  THEN c.writable_paths ELSE w.writable_paths])

NarrowVariants == {"narrow_drops_net_and", "narrow_drops_dry_or", "narrow_drops_path_check",
                   "narrow_empty_paths_widens", "narrow_ignores_request"}
Narrow(c, r) == IF Variant \in NarrowVariants THEN HandNarrow(c, r, Variant) ELSE RealNarrow(c, r)

\* What narrow_sandbox leaves in session.sandbox when it assigns the request before it checks it.
Unchecked(c, r) == IF r.kind = "policy" THEN r.pol ELSE c

\* Session::pin_ceiling behind confine (server.rs); confine skips it when there is no policy.
Pin(r) == IF Variant = "pin_failure_ignored" /\ r.kind = "bad" THEN Res(TRUE, Top) ELSE RealPin(r)

Fork(c, isolated) ==
    IF Variant = "fork_child_unpinned" THEN <<Top, Top>>
    ELSE IF isolated THEN RealForkIsolated(c) ELSE RealForkDetached(c)

\* SandboxPolicy::restricted(): the policy that gets a Landlock ruleset and the static check.
Restricted(p) == IF Variant = "restricted_ignores_dry_run"
                 THEN (~p.allow_network \/ p.writable_paths /= {})
                 ELSE RealRestricted(p)

(***************************************************************************)
(* check_policy (server.rs): the static check on the parsed command.       *)
(* A visible command is a network command, a mutating builtin or a         *)
(* redirection. An opaque command is any other program: the check cannot   *)
(* see what it does, so only the kernel confines it.                       *)
(***************************************************************************)
Cmd(kind, w, net) == [kind |-> kind, w |-> w, net |-> net]
Cmds == {Cmd("visible", "-", FALSE),    \* a builtin that writes nothing
         Cmd("visible", "a", FALSE),    \* touch a/f
         Cmd("visible", "o", FALSE),    \* touch o/f
         Cmd("visible", "-", TRUE),     \* curl
         Cmd("opaque", "o", FALSE),     \* an external program that writes o/f
         Cmd("opaque", "-", TRUE)}      \* an external program that opens a socket

Rejects(p, c) == Restricted(p) /\ c.kind = "visible"
                 /\ ((c.net /\ ~p.allow_network) \/ (c.w /= "-" /\ ~PermitsReal(p, c.w)))

(***************************************************************************)
(* State                                                                   *)
(***************************************************************************)
VARIABLES
    live,       \* session ids in the registry
    ceil,       \* ceiling pinned at creation, per live session
    sb,         \* Session::sandbox, the policy in force, per live session
    run,        \* TRUE while an exec holds the session (the slot is Running)
    created,    \* sessions made so far
    execs,      \* execs admitted so far
    localRuns,  \* attaches that ran the command in the client process: constrained or not
    viol,       \* names of the properties an action has broken
    step        \* ghost: the last request, for reading a counterexample; left out of the state identity

vars == <<live, ceil, sb, run, created, execs, localRuns, viol, step>>
View == <<live, ceil, sb, run, created, execs, localRuns, viol>>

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
    /\ sb = [s \in Sessions |-> Top]
    /\ run = [s \in Sessions |-> FALSE]
    /\ created = 0
    /\ execs = 0
    /\ localRuns = {}
    /\ viol = {}
    /\ step = [rpc |-> "start", from |-> "-", host |-> "-", detail |-> "-"]

(***************************************************************************)
(* session.create and exec with auto_create on a new id end in            *)
(* new_session, session.restore in Session::restore: both then call       *)
(* confine (server.rs), which pins the ceiling from the request's policy.  *)
(***************************************************************************)
Create(a, via, r) ==
    /\ created < MaxCreated
    /\ \E s \in Sessions \ live :
        LET res == IF via = "restore" /\ Variant = "restore_skips_ceiling" THEN Res(TRUE, Top) ELSE Pin(r)
        IN /\ res.ok
           /\ live' = live \cup {s}
           /\ ceil' = [ceil EXCEPT ![s] = res.pol]
           /\ sb' = [sb EXCEPT ![s] = res.pol]
           /\ viol' = viol \cup Who(a)
                \cup Flag("PinnedOrRefused", r.kind = "bad" \/ (r.kind = "policy" /\ ~Leq(res.pol, r.pol)))
                \cup Flag("NoEscalationByReach", ~Leq(res.pol, a.auth))
    /\ created' = created + 1
    /\ step' = Sent(a, IF via = "restore" THEN "session.restore" ELSE "session.create or exec with auto_create", [policy |-> r])
    /\ UNCHANGED <<run, execs, localRuns>>

(***************************************************************************)
(* session.fork: fork_detached or fork_isolated (session.rs).              *)
(***************************************************************************)
ForkOp(a, s, isolated) ==
    /\ created < MaxCreated
    /\ s \in live /\ ~run[s]
    /\ \E t \in Sessions \ live :
        LET child == Fork(ceil[s], isolated)
        IN /\ live' = live \cup {t}
           /\ ceil' = [ceil EXCEPT ![t] = child[1]]
           /\ sb' = [sb EXCEPT ![t] = child[2]]
           /\ viol' = viol \cup Who(a)
                \cup Flag("ForkNeverWidens", ~Leq(child[1], ceil[s]))
                \cup Flag("NoEscalationByReach", ~Leq(child[1], a.auth))
    /\ created' = created + 1
    /\ step' = Sent(a, IF isolated THEN "session.fork isolated" ELSE "session.fork", [parent |-> s])
    /\ UNCHANGED <<run, execs, localRuns>>

(***************************************************************************)
(* exec: take, then vet (server.rs): narrow_sandbox, then check_policy on  *)
(* the narrowed policy. A refused exec goes back through Lease::finish,    *)
(* which releases the sandbox to the ceiling.                              *)
(*                                                                         *)
(* What the admitted command can then do is decided here, in the step      *)
(* that admits it. A visible command also meets the builtins'              *)
(* check_write_allowed. An opaque command meets only the Landlock ruleset  *)
(* built from the policy in force (landlock.rs).                           *)
(***************************************************************************)
Writes(p, c) == c.w /= "-" /\ (IF c.kind = "visible" THEN PermitsReal(p, c.w)
                                ELSE (~KernelFs \/ PermitsReal(p, c.w)))
UsesNet(p, c) == c.net /\ (IF c.kind = "visible" THEN p.allow_network
                           ELSE (~KernelNet \/ p.allow_network))

ExecOp(a, s, r, c) ==
    /\ s \in live /\ ~run[s]
    /\ execs < MaxExecs
    /\ LET nr == Narrow(ceil[s], r)
           checked == IF Variant = "check_before_narrow" THEN ceil[s] ELSE nr.pol
           refusedSb == IF Variant = "install_first_no_release" THEN Unchecked(ceil[s], r) ELSE ceil[s]
           p == nr.pol
       IN IF ~nr.ok
          THEN /\ sb' = [sb EXCEPT ![s] = refusedSb]
               /\ step' = Sent(a, "exec refused: the policy does not fit the ceiling", [session |-> s, policy |-> r, command |-> c])
               /\ UNCHANGED <<run, execs, viol>>
          ELSE IF Rejects(checked, c)
          THEN /\ sb' = [sb EXCEPT ![s] = IF Variant = "install_first_no_release" THEN p ELSE ceil[s]]
               /\ step' = Sent(a, "exec refused: check_policy", [session |-> s, policy |-> r, command |-> c])
               /\ UNCHANGED <<run, execs, viol>>
          ELSE /\ sb' = [sb EXCEPT ![s] = p]
               /\ run' = [run EXCEPT ![s] = TRUE]
               /\ execs' = execs + 1
               /\ step' = Sent(a, "exec admitted", [session |-> s, policy |-> r, command |-> c, runs_with |-> p])
               /\ viol' = viol \cup Who(a)
                    \cup Flag("ExecWithinCeiling", ~Leq(p, ceil[s]))
                    \cup Flag("ExecWithinRequest", r.kind = "policy" /\ ~Leq(p, r.pol))
                    \cup Flag("AdmissionChecksTheEffectivePolicy", Rejects(p, c))
                    \cup Flag("NoEscalationByReach", ~Leq(p, a.auth))
                    \cup Flag("EffectsWithinCeiling",
                              (Writes(p, c) /\ ~SpecPermits(ceil[s], c.w))
                              \/ (UsesNet(p, c) /\ ~ceil[s].allow_network))
                    \cup Flag("EffectsWithinEffective",
                              (Writes(p, c) /\ ~SpecPermits(p, c.w))
                              \/ (UsesNet(p, c) /\ ~p.allow_network))
    /\ UNCHANGED <<live, ceil, created, localRuns>>

\* Lease::finish: release_sandbox, then the slot is Ready again.
Finish(s) ==
    /\ s \in live /\ run[s]
    /\ run' = [run EXCEPT ![s] = FALSE]
    /\ sb' = [sb EXCEPT ![s] = IF Variant \in {"install_first_no_release", "finish_rewrites_ceiling"} THEN sb[s] ELSE ceil[s]]
    /\ ceil' = IF Variant = "finish_rewrites_ceiling" THEN [ceil EXCEPT ![s] = sb[s]] ELSE ceil
    /\ step' = Sent(Outside, "exec finished", [session |-> s])
    /\ UNCHANGED <<live, created, execs, localRuns, viol>>

\* try_attach_socket (attach.rs): the server could not be used.
AttachUnavailable(constrained) ==
    /\ \/ ~constrained
       \/ constrained /\ Variant = "attach_falls_back_when_constrained"
    /\ localRuns' = localRuns \cup {constrained}
    /\ step' = Sent(Outside, "koa attach found no usable server and ran the command itself", [policy_variable_set |-> constrained])
    /\ UNCHANGED <<live, ceil, sb, run, created, execs, viol>>

CreateSession == \E a \in Actors, via \in {"create", "restore"}, r \in Reqs : Create(a, via, r)
ForkSession == \E a \in Actors, s \in Sessions, iso \in BOOLEAN : ForkOp(a, s, iso)
ExecCommand == \E a \in Actors, s \in Sessions, r \in Reqs, c \in Cmds : ExecOp(a, s, r, c)
FinishExec == \E s \in Sessions : Finish(s)
AttachFindsNoServer == \E b \in BOOLEAN : AttachUnavailable(b)

Next == CreateSession \/ ForkSession \/ ExecCommand \/ FinishExec \/ AttachFindsNoServer

Spec == Init /\ [][Next]_vars

(***************************************************************************)
(* Properties                                                              *)
(***************************************************************************)
TypeOK ==
    /\ live \subseteq Sessions
    /\ ceil \in [Sessions -> Pols]
    /\ sb \in [Sessions -> Pols]
    /\ run \in [Sessions -> BOOLEAN]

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
\* A client that set a policy variable never runs the command without the server.
FailClosed == TRUE \notin localRuns
\* Only the owner's processes get anything done.
OnlyOwner == "OnlyOwner" \notin viol
\* A ceiling never changes after it is pinned.
CeilingNeverChanges == [][\A s \in live : ceil'[s] = ceil[s]]_vars

\* Conformance: the model's reading of the code is the code's.
ASSUME HandMatchesReal == Conformance => \A c \in Pols, r \in Reqs : HandNarrow(c, r, "faithful") = RealNarrow(c, r)
ASSUME PermitsMatchesSpec == \A p \in Pols, t \in Targets : PermitsReal(p, t) = SpecPermits(p, t)
\* A policy that is not "restricted" is the default policy, so nothing narrower escapes the ruleset and the check.
ASSUME RestrictedMeansNarrowerThanDefault == \A p \in Pols : ~Restricted(p) => Leq(Top, p)

================================================================================
