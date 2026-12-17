namespace Fusion

structure Row (H L : Type) where
  file : String
  line : Nat
  hash : H
  text : L
deriving DecidableEq

variable {H L : Type}

def rowsFrom (h : L → H) (file : String) : Nat → List L → List (Row H L)
  | _, [] => []
  | i, l :: ls => ⟨file, i, h l, l⟩ :: rowsFrom h file (i + 1) ls

def first (n : Nat) (xs : List α) : List α := xs.take n
def last (n : Nat) (xs : List α) : List α := xs.drop (xs.length - n)
def skip (n : Nat) (xs : List α) : List α := xs.drop n

@[simp] theorem length_rowsFrom (h : L → H) (file : String) (i : Nat) (ls : List L) :
    (rowsFrom h file i ls).length = ls.length := by
  induction ls generalizing i with
  | nil => simp [rowsFrom]
  | cons l ls ih => simp [rowsFrom, ih]

theorem rowsFrom_append (h : L → H) (file : String) (i : Nat) (xs ys : List L) :
    rowsFrom h file i (xs ++ ys) = rowsFrom h file i xs ++ rowsFrom h file (i + xs.length) ys := by
  induction xs generalizing i with
  | nil => simp [rowsFrom]
  | cons x xs ih =>
    have := ih (i + 1)
    simp only [List.cons_append, rowsFrom, this, List.length_cons]
    congr 3
    omega

theorem drop_rowsFrom (h : L → H) (file : String) (k i : Nat) (ls : List L) :
    (rowsFrom h file i ls).drop k = rowsFrom h file (i + k) (ls.drop k) := by
  induction ls generalizing i k with
  | nil => simp [rowsFrom]
  | cons l ls ih =>
    cases k with
    | zero => simp
    | succ k =>
      have e : i + 1 + k = i + (k + 1) := by omega
      simp [rowsFrom, ih, e]

theorem take_rowsFrom (h : L → H) (file : String) (k i : Nat) (ls : List L) :
    (rowsFrom h file i ls).take k = rowsFrom h file i (ls.take k) := by
  induction ls generalizing i k with
  | nil => simp [rowsFrom]
  | cons l ls ih =>
    cases k with
    | zero => simp [rowsFrom]
    | succ k => simp [rowsFrom, ih]

theorem first_rows (h : L → H) (file : String) (n i : Nat) (ls : List L) :
    first n (rowsFrom h file i ls) = rowsFrom h file i (first n ls) :=
  take_rowsFrom h file n i ls

theorem skip_rows (h : L → H) (file : String) (n i : Nat) (ls : List L) :
    skip n (rowsFrom h file i ls) = rowsFrom h file (i + n) (skip n ls) :=
  drop_rowsFrom h file n i ls

theorem last_rows (h : L → H) (file : String) (n i : Nat) (ls : List L) :
    last n (rowsFrom h file i ls) = rowsFrom h file (i + (ls.length - n)) (last n ls) := by
  simp [last, drop_rowsFrom]

theorem last_append (n : Nat) (xs ys : List α) :
    last n (xs ++ ys) = last (n - ys.length) xs ++ last n ys := by
  unfold last
  rw [List.length_append, List.drop_append]
  congr 1
  · by_cases hn : n ≤ ys.length
    · rw [List.drop_eq_nil_of_le (by omega), List.drop_eq_nil_of_le (by omega)]
    · congr 1
      omega
  · congr 1
    omega

end Fusion
