import Fusion.Basic

namespace Fusion

variable {H L : Type}

abbrev File (L : Type) := String × List L

def catRows (h : L → H) (fs : List (File L)) : List (Row H L) :=
  fs.flatMap fun (f, ls) => rowsFrom h f 1 ls

@[simp] theorem catRows_nil (h : L → H) : catRows h ([] : List (File L)) = [] := rfl

@[simp] theorem catRows_cons (h : L → H) (f : String) (ls : List L) (fs : List (File L)) :
    catRows h ((f, ls) :: fs) = rowsFrom h f 1 ls ++ catRows h fs := by
  simp [catRows]

theorem catRows_append (h : L → H) (as bs : List (File L)) :
    catRows h (as ++ bs) = catRows h as ++ catRows h bs := by
  simp [catRows]

def fuseLastRev (h : L → H) : Nat → List (File L) → List (List (Row H L))
  | _, [] => []
  | 0, _ :: _ => []
  | n + 1, (f, ls) :: fs =>
    let k := min (n + 1) ls.length
    rowsFrom h f (ls.length - k + 1) (ls.drop (ls.length - k)) :: fuseLastRev h (n + 1 - k) fs

def fusedLast (h : L → H) (n : Nat) (fs : List (File L)) : List (Row H L) :=
  (fuseLastRev h n fs.reverse).reverse.flatten

def fusedFirst (h : L → H) : Nat → List (File L) → List (Row H L)
  | _, [] => []
  | 0, _ :: _ => []
  | n + 1, (f, ls) :: fs =>
    let k := min (n + 1) ls.length
    rowsFrom h f 1 (ls.take k) ++ fusedFirst h (n + 1 - k) fs

def fusedSkip (h : L → H) : Nat → List (File L) → List (Row H L)
  | _, [] => []
  | s, (f, ls) :: fs =>
    if 0 < s ∧ ls.length ≤ s then fusedSkip h (s - ls.length) fs
    else rowsFrom h f (s + 1) (ls.drop s) ++ fusedSkip h 0 fs

theorem last_nil (n : Nat) : last n ([] : List α) = [] := by simp [last]

theorem fuseLastRev_correct (h : L → H) (n : Nat) (rs : List (File L)) :
    (fuseLastRev h n rs).reverse.flatten = last n (catRows h rs.reverse) := by
  induction rs generalizing n with
  | nil => simp [fuseLastRev, last]
  | cons r rs ih =>
    obtain ⟨f, ls⟩ := r
    cases n with
    | zero => simp [fuseLastRev, last]
    | succ n =>
      simp only [fuseLastRev, List.reverse_cons, catRows_append, catRows_cons, catRows_nil,
        List.append_nil, last_append, length_rowsFrom, List.reverse_cons, List.flatten_append,
        List.flatten_cons, List.flatten_nil]
      rw [ih, last_rows]
      have e1 : ls.length - min (n + 1) ls.length = ls.length - (n + 1) := by omega
      have e2 : n + 1 - min (n + 1) ls.length = n + 1 - ls.length := by omega
      rw [e1, e2, Nat.add_comm (ls.length - (n + 1)) 1]
      rfl

theorem fusedLast_eq_last (h : L → H) (n : Nat) (fs : List (File L)) :
    fusedLast h n fs = last n (catRows h fs) := by
  simpa [fusedLast] using fuseLastRev_correct h n fs.reverse

theorem fusedFirst_eq_first (h : L → H) (n : Nat) (fs : List (File L)) :
    fusedFirst h n fs = first n (catRows h fs) := by
  induction fs generalizing n with
  | nil => simp [fusedFirst, first]
  | cons r fs ih =>
    obtain ⟨f, ls⟩ := r
    cases n with
    | zero => simp [fusedFirst, first]
    | succ n =>
      simp only [fusedFirst, catRows_cons, ih, first, List.take_append, length_rowsFrom,
        take_rowsFrom]
      have e : n + 1 - min (n + 1) ls.length = n + 1 - ls.length := by omega
      rw [e]
      by_cases hl : ls.length ≤ n + 1
      · simp [Nat.min_eq_right hl, List.take_of_length_le hl]
      · simp [Nat.min_eq_left (Nat.le_of_not_le hl)]

theorem fusedSkip_eq_skip (h : L → H) (s : Nat) (fs : List (File L)) :
    fusedSkip h s fs = skip s (catRows h fs) := by
  induction fs generalizing s with
  | nil => simp [fusedSkip, skip]
  | cons r fs ih =>
    obtain ⟨f, ls⟩ := r
    unfold fusedSkip
    split
    · rename_i hs
      simp only [catRows_cons, ih, skip, List.drop_append, length_rowsFrom, List.drop_eq_nil_of_le (by simp; omega : (rowsFrom h f 1 ls).length ≤ s)]
      rfl
    · rename_i hs
      have hs' : s = 0 ∨ s < ls.length := by omega
      have ih0 := ih 0
      simp only [skip, List.drop_zero] at ih0
      simp only [catRows_cons, ih0, skip, List.drop_append, length_rowsFrom, drop_rowsFrom]
      have e : s - ls.length = 0 := by omega
      rw [e, List.drop_zero, Nat.add_comm 1 s]

theorem last_last (n : Nat) (xs : List α) : last n (last n xs) = last n xs := by
  simp [last]
  omega

theorem first_first (n : Nat) (xs : List α) : first n (first n xs) = first n xs := by
  simp [first, List.take_take]

theorem skip_zero (xs : List α) : skip 0 xs = xs := by simp [skip]

theorem length_last_le (n : Nat) (xs : List α) : (last n xs).length ≤ n := by
  simp [last]
  omega

theorem length_first_le (n : Nat) (xs : List α) : (first n xs).length ≤ n := by
  simp [first]
  omega

end Fusion
