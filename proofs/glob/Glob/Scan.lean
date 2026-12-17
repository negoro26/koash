import Glob.Nfa

namespace Glob

def firstSat (p : Nat → Bool) (n : Nat) : Option Nat := (List.range (n + 1)).find? p

def lastSat (p : Nat → Bool) : Nat → Option Nat
  | 0 => if p 0 then some 0 else none
  | n + 1 => if p (n + 1) then some (n + 1) else lastSat p n

theorem firstSat_zero (p : Nat → Bool) : firstSat p 0 = if p 0 then some 0 else none := by
  simp [firstSat]

theorem firstSat_succ (p : Nat → Bool) (n : Nat) :
    firstSat p (n + 1) = if p 0 then some 0 else (firstSat (fun j => p (j + 1)) n).map (· + 1) := by
  unfold firstSat
  rw [List.range_succ_eq_map, List.find?_cons, List.find?_map]
  cases h : p 0 <;> simp [Function.comp_def]

theorem lastSat_succ (p : Nat → Bool) (n : Nat) :
    lastSat p (n + 1) = match lastSat (fun j => p (j + 1)) n with
      | some j => some (j + 1)
      | none => if p 0 then some 0 else none := by
  induction n with
  | zero => cases h0 : p 0 <;> cases h1 : p 1 <;> simp [lastSat, h0, h1]
  | succ n ih =>
    rw [lastSat, ih]
    cases h : p (n + 2) <;> simp [lastSat, h]

theorem lastSat_le (p : Nat → Bool) (n : Nat) {j : Nat} (h : lastSat p n = some j) : j ≤ n := by
  induction n with
  | zero => simp [lastSat] at h; omega
  | succ n ih =>
    simp only [lastSat] at h
    split at h
    · simp at h; omega
    · have := ih h; omega

theorem lastSat_false (n : Nat) : lastSat (fun _ => false) n = none := by
  induction n with
  | zero => simp [lastSat]
  | succ n ih => simp [lastSat, ih]

theorem firstSat_false (n : Nat) : firstSat (fun _ => false) n = none := by
  induction n with
  | zero => simp [firstSat_zero]
  | succ n ih => rw [firstSat_succ]; simp [ih]

theorem mirror (q : Nat → Bool) (n : Nat) :
    firstSat (fun b => q (n - b)) n = (lastSat q n).map (n - ·) := by
  induction n generalizing q with
  | zero => simp [firstSat_zero, lastSat]
  | succ n ih =>
    rw [firstSat_succ]
    have e : (fun j => q (n + 1 - (j + 1))) = fun j => q (n - j) := by
      funext j; simp
    simp only [Nat.sub_zero]
    rw [e, ih q, lastSat]
    cases h : q (n + 1) with
    | true => simp
    | false =>
      simp only [Bool.false_eq_true, ite_false]
      rcases hl : lastSat q n with _ | j
      · simp
      · have := lastSat_le q n hl
        simp; omega

def firstAcc (ts : List Tok) : List Char → List Nat → Nat → Option Nat
  | [], S, k => if acc ts S then some k else none
  | c :: cs, S, k =>
    if acc ts S then some k
    else if S.isEmpty then none
    else firstAcc ts cs (stepS ts c S) (k + 1)

def longAcc (ts : List Tok) : List Char → List Nat → Nat → Option Nat → Option Nat
  | [], S, k, best => if acc ts S then some k else best
  | c :: cs, S, k, best =>
    let best := if acc ts S then some k else best
    if S.isEmpty then best else longAcc ts cs (stepS ts c S) (k + 1) best

theorem stepS_nil (ts : List Tok) (c : Char) : stepS ts c [] = [] := by simp [stepS]

theorem runS_nil (ts : List Tok) (u : List Char) : runS ts [] u = [] := by
  induction u with
  | nil => rfl
  | cons c u ih => simp [runS, stepS, ih]

theorem acc_nil (ts : List Tok) : acc ts [] = false := by simp [acc]

theorem firstAcc_eq (ts : List Tok) (s : List Char) : ∀ (S : List Nat) (k : Nat),
    firstAcc ts s S k =
      (firstSat (fun j => acc ts (runS ts S (s.take j))) s.length).map (k + ·) := by
  induction s with
  | nil =>
    intro S k
    rw [List.length_nil, firstSat_zero]
    cases h : acc ts S <;> simp [firstAcc, h, runS]
  | cons c cs ih =>
    intro S k
    rw [List.length_cons, firstSat_succ]
    simp only [firstAcc, List.take_zero, runS, List.take_succ_cons]
    cases h : acc ts S
    · simp only [Bool.false_eq_true, ite_false]
      by_cases hS : S = []
      · subst hS
        simp [stepS_nil, runS_nil, acc_nil, firstSat_false]
      · have : S.isEmpty = false := by simpa using hS
        rw [this, ih]
        simp [Option.map_map, Function.comp_def]
        have e : (fun x => k + 1 + x) = fun x => k + (x + 1) := by funext x; omega
        rw [e]
    · simp

theorem longAcc_eq (ts : List Tok) (s : List Char) : ∀ (S : List Nat) (k : Nat) (best : Option Nat),
    longAcc ts s S k best =
      match lastSat (fun j => acc ts (runS ts S (s.take j))) s.length with
      | some j => some (k + j)
      | none => best := by
  induction s with
  | nil =>
    intro S k best
    cases h : acc ts S <;> simp [longAcc, lastSat, h, runS]
  | cons c cs ih =>
    intro S k best
    rw [List.length_cons, lastSat_succ]
    simp only [longAcc, List.take_zero, runS, List.take_succ_cons]
    by_cases hS : S = []
    · subst hS
      have e : (fun j => acc ts (runS ts (stepS ts c []) (List.take j cs))) = fun _ => false := by
        funext j; simp [stepS_nil, runS_nil, acc_nil]
      simp [e, lastSat_false, acc_nil]
    · have : S.isEmpty = false := by simpa using hS
      simp only [this, Bool.false_eq_true, ite_false]
      rw [ih]
      rcases hl : lastSat (fun j => acc ts (runS ts (stepS ts c S) (List.take j cs))) cs.length with _ | j
      · cases h : acc ts S <;> simp
      · simp; omega

def specPrefix (ts : List Tok) (s : List Char) (longest : Bool) : Option Nat :=
  if longest then lastSat (fun k => g0 ts (s.take k)) s.length
  else firstSat (fun k => g0 ts (s.take k)) s.length

def fastPrefix (ts : List Tok) (s : List Char) (longest : Bool) : Option Nat :=
  if longest then longAcc ts s (clo ts 0) 0 none else firstAcc ts s (clo ts 0) 0

theorem pred_eq (ts : List Tok) (s : List Char) :
    (fun j => acc ts (runS ts (clo ts 0) (s.take j))) = fun j => g0 ts (s.take j) := by
  funext j
  rw [Bool.eq_iff_iff, nfa_iff, g0_iff]

theorem prefix_ok (ts : List Tok) (s : List Char) (longest : Bool) :
    fastPrefix ts s longest = specPrefix ts s longest := by
  unfold fastPrefix specPrefix
  cases longest
  · simp [firstAcc_eq, pred_eq]
  · simp [longAcc_eq, pred_eq]
    cases lastSat (fun j => g0 ts (List.take j s)) s.length <;> rfl

end Glob
