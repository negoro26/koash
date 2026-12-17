import Fusion.Main

namespace Fusion.Grep

open Fusion

variable {H L : Type}

abbrev Hit (L : Type) := String × Nat × L

def hitsFrom (p : L → Bool) (file : String) : Nat → List L → List (Hit L)
  | _, [] => []
  | i, l :: ls =>
    if p l then (file, i, l) :: hitsFrom p file (i + 1) ls else hitsFrom p file (i + 1) ls

def hits (p : L → Bool) (fs : List (File L)) : List (Hit L) :=
  fs.flatMap fun (f, ls) => hitsFrom p f 1 ls

def rowOf (h : L → H) : Hit L → Row H L := fun (f, i, l) => ⟨f, i, h l, l⟩

def unfused (h : L → H) (p : L → Bool) (fs : List (File L)) : List (Row H L) :=
  (catRows h fs).filter fun r => p r.text

def fused (h : L → H) (p : L → Bool) (fs : List (File L)) : List (Row H L) :=
  (hits p fs).map (rowOf h)

@[simp] theorem hits_nil (p : L → Bool) : hits p ([] : List (File L)) = [] := rfl

@[simp] theorem hits_cons (p : L → Bool) (f : String) (ls : List L) (fs : List (File L)) :
    hits p ((f, ls) :: fs) = hitsFrom p f 1 ls ++ hits p fs := by
  simp [hits]

theorem hitsFrom_rows (h : L → H) (p : L → Bool) (file : String) (i : Nat) (ls : List L) :
    (hitsFrom p file i ls).map (rowOf h) = (rowsFrom h file i ls).filter fun r => p r.text := by
  induction ls generalizing i with
  | nil => simp [hitsFrom, rowsFrom]
  | cons l ls ih =>
    by_cases hl : p l = true
    · simp [hitsFrom, rowsFrom, hl, ih, rowOf]
    · simp [hitsFrom, rowsFrom, hl, ih]

theorem cat_grep_fusion (h : L → H) (p : L → Bool) (fs : List (File L)) :
    fused h p fs = unfused h p fs := by
  induction fs with
  | nil => simp [fused, unfused]
  | cons r fs ih =>
    obtain ⟨f, ls⟩ := r
    simp only [fused, unfused] at ih ⊢
    rw [hits_cons, List.map_append, catRows_cons, List.filter_append, ih, hitsFrom_rows]

theorem cat_grep_invert (h : L → H) (p : L → Bool) (fs : List (File L)) :
    fused h (fun l => !p l) fs = (catRows h fs).filter fun r => !p r.text :=
  cat_grep_fusion h (fun l => !p l) fs

theorem cat_grep_count (h : L → H) (p : L → Bool) (fs : List (File L)) :
    (hits p fs).length = (unfused h p fs).length := by
  rw [← cat_grep_fusion h p fs]
  simp [fused]

theorem first_map (f : α → β) (n : Nat) (xs : List α) :
    first n (xs.map f) = (first n xs).map f := by
  simp [first, List.map_take]

theorem skip_map (f : α → β) (n : Nat) (xs : List α) :
    skip n (xs.map f) = (skip n xs).map f := by
  simp [skip, List.map_drop]

theorem last_map (f : α → β) (n : Nat) (xs : List α) :
    last n (xs.map f) = (last n xs).map f := by
  simp [last, List.map_drop]

theorem cat_grep_first (h : L → H) (p : L → Bool) (n : Nat) (fs : List (File L)) :
    first n (unfused h p fs) = (first n (hits p fs)).map (rowOf h) := by
  rw [← cat_grep_fusion, fused, first_map]

theorem cat_grep_last (h : L → H) (p : L → Bool) (n : Nat) (fs : List (File L)) :
    last n (unfused h p fs) = (last n (hits p fs)).map (rowOf h) := by
  rw [← cat_grep_fusion, fused, last_map]

theorem cat_grep_skip (h : L → H) (p : L → Bool) (n : Nat) (fs : List (File L)) :
    skip n (unfused h p fs) = (skip n (hits p fs)).map (rowOf h) := by
  rw [← cat_grep_fusion, fused, skip_map]

theorem cat_grep_first_hashes_at_most (n : Nat) (p : L → Bool) (fs : List (File L)) :
    (first n (hits p fs)).length ≤ n :=
  length_first_le n _

theorem cat_grep_last_hashes_at_most (n : Nat) (p : L → Bool) (fs : List (File L)) :
    (last n (hits p fs)).length ≤ n :=
  length_last_le n _

def hitsFirst (p : L → Bool) : Nat → List (File L) → List (Hit L)
  | _, [] => []
  | 0, _ :: _ => []
  | n + 1, (f, ls) :: fs =>
    let hs := first (n + 1) (hitsFrom p f 1 ls)
    hs ++ hitsFirst p (n + 1 - hs.length) fs

theorem hitsFirst_eq (p : L → Bool) (n : Nat) (fs : List (File L)) :
    hitsFirst p n fs = first n (hits p fs) := by
  induction fs generalizing n with
  | nil => simp [hitsFirst, first]
  | cons r fs ih =>
    obtain ⟨f, ls⟩ := r
    cases n with
    | zero => simp [hitsFirst, first]
    | succ n =>
      simp only [hitsFirst, hits_cons, ih, first, List.take_append]
      have e : n + 1 - (List.take (n + 1) (hitsFrom p f 1 ls)).length
          = n + 1 - (hitsFrom p f 1 ls).length := by
        simp [List.length_take]
        omega
      rw [e]

def scanLen (p : L → Bool) : Nat → List L → Nat
  | 0, _ => 0
  | _, [] => 0
  | k + 1, l :: ls => if p l then 1 + scanLen p k ls else 1 + scanLen p (k + 1) ls

theorem scanLen_le (p : L → Bool) (k : Nat) (ls : List L) : scanLen p k ls ≤ ls.length := by
  induction ls generalizing k with
  | nil => cases k <;> simp [scanLen]
  | cons l ls ih =>
    cases k with
    | zero => simp [scanLen]
    | succ k =>
      by_cases hl : p l = true
      · have := ih k
        simp [scanLen, hl]
        omega
      · have := ih (k + 1)
        simp [scanLen, hl]
        omega

theorem first_hitsFrom (p : L → Bool) (file : String) (k i : Nat) (ls : List L) :
    first k (hitsFrom p file i ls) = hitsFrom p file i (ls.take (scanLen p k ls)) := by
  induction ls generalizing k i with
  | nil => cases k <;> simp [first, hitsFrom, scanLen]
  | cons l ls ih =>
    cases k with
    | zero => simp [first, scanLen, hitsFrom]
    | succ k =>
      by_cases hl : p l = true
      · have := ih k (i + 1)
        simp only [first] at this ⊢
        simp [scanLen, hl, hitsFrom, this, Nat.add_comm 1]
      · have := ih (k + 1) (i + 1)
        simp only [first] at this ⊢
        simp [scanLen, hl, hitsFrom, this, Nat.add_comm 1]

theorem cat_grep_bytes (h : List Byte → H) (p : List Byte → Bool) (fs : List Source) :
    fused h p (asLines fs) = unfused h p (asLines fs) :=
  cat_grep_fusion h p (asLines fs)

end Fusion.Grep

#print axioms Fusion.Grep.cat_grep_fusion
#print axioms Fusion.Grep.cat_grep_invert
#print axioms Fusion.Grep.cat_grep_count
#print axioms Fusion.Grep.cat_grep_first
#print axioms Fusion.Grep.cat_grep_last
#print axioms Fusion.Grep.cat_grep_skip
#print axioms Fusion.Grep.cat_grep_first_hashes_at_most
#print axioms Fusion.Grep.cat_grep_last_hashes_at_most
#print axioms Fusion.Grep.cat_grep_bytes
#print axioms Fusion.Grep.hitsFirst_eq
#print axioms Fusion.Grep.first_hitsFrom
#print axioms Fusion.Grep.scanLen_le
