import Glob.Suffix
import Glob.Tags

namespace Glob

def stepT (ts : List Tok) (c : Char) (T : List Tag) : List Tag :=
  dedupMin (T.flatMap (fun p => (stepI ts c p.1).map (fun j => (j, p.2))))

def candTag (m : Nat) : List Tag → Option Nat
  | [] => none
  | p :: T =>
    if p.1 == m then
      match candTag m T with
      | none => some p.2
      | some t => some (min p.2 t)
    else candTag m T

def upd (best : Option Tag) (cand : Option Nat) (k : Nat) : Option Tag :=
  match cand with
  | none => best
  | some t =>
    match best with
    | none => some (t, k)
    | some (t0, e0) => if t ≤ t0 then some (t, k) else some (t0, e0)

def prune (best : Option Tag) (T : List Tag) : List Tag :=
  match best with
  | none => T
  | some (t, _) => T.filter (fun p => p.2 ≤ t)

def findLoop (ts : List Tok) : List Char → List Tag → Nat → Option Tag → Option Tag
  | s, T, k, best =>
    let T1 := if best.isNone then dedupMin (T ++ (clo ts 0).map (fun i => (i, k))) else T
    let best1 := upd best (candTag ts.length T1) k
    match s with
    | [] => best1
    | c :: cs =>
      let T2 := prune best1 T1
      if T2.isEmpty then best1 else findLoop ts cs (stepT ts c T2) (k + 1) best1

def fastFind (ts : List Tok) (s : List Char) (lo : Nat) : Option Tag :=
  if lo ≤ s.length then findLoop ts (s.drop lo) [] lo none else none

def specFindAux (ts : List Tok) (s : List Char) (b : Nat) : Nat → Option Tag
  | 0 => none
  | cnt + 1 =>
    match specPrefix ts (s.drop b) true with
    | some e => some (b, b + e)
    | none => specFindAux ts s (b + 1) cnt

def specFind (ts : List Tok) (s : List Char) (lo : Nat) : Option Tag :=
  specFindAux ts s lo (s.length + 1 - lo)

end Glob
