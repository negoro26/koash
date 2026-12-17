import Fusion.Files
import Fusion.Bytes

namespace Fusion

variable {H L : Type}

theorem length_lines (bs : List Byte) :
    (lines bs).length = bs.count nl + (if bs = [] ∨ bs.getLast? = some nl then 0 else 1) := by
  rcases List.eq_nil_or_concat bs with rfl | ⟨p, x, rfl⟩
  · simp [lines, rawLines]
  · by_cases hx : x = nl
    · subst hx
      simp [lines, length_rawLines_terminated]
    · have hbody : body (p ++ [x]) = p ++ [x] := by simp [body, hx]
      simp [lines, rawLines, hbody, length_splitNL, hx]

theorem lines_split (bs : List Byte) (k : Nat) (ht : NlTerminated (bs.take k)) :
    lines bs = lines (bs.take k) ++ lines (bs.drop k) := by
  have := lines_append (bs.take k) (bs.drop k) ht
  rwa [List.take_append_drop] at this

def LastCut (n : Nat) (bs : List Byte) (k : Nat) : Prop :=
  NlTerminated (bs.take k) ∧ ((lines (bs.drop k)).length = n ∨ (k = 0 ∧ (lines bs).length ≤ n))

def FirstCut (n : Nat) (bs : List Byte) (k : Nat) : Prop :=
  (NlTerminated (bs.take k) ∧ (lines (bs.take k)).length = n) ∨
    (k = bs.length ∧ (lines bs).length ≤ n)

def SkipCut (s : Nat) (bs : List Byte) (k : Nat) : Prop :=
  NlTerminated (bs.take k) ∧ (lines (bs.take k)).length = s

theorem last_cut_rows (h : List Byte → H) (f : String) (n : Nat) (bs : List Byte) (k : Nat)
    (hc : LastCut n bs k) :
    rowsFrom h f ((bs.take k).count nl + 1) (lines (bs.drop k)) =
      last n (rowsFrom h f 1 (lines bs)) := by
  obtain ⟨ht, hl⟩ := hc
  have hsplit := lines_split bs k ht
  have hlen := length_lines_terminated _ ht
  rw [last_rows]
  rcases hl with hl | ⟨rfl, hle⟩
  · rw [hsplit, last_append]
    have e1 : n - (lines (bs.drop k)).length = 0 := by omega
    have e2 : (lines (bs.take k) ++ lines (bs.drop k)).length - n = (lines (bs.take k)).length := by
      simp only [List.length_append]; omega
    rw [e1, e2, hlen, Nat.add_comm 1]
    simp [last, hl]
  · have e : (lines bs).length - n = 0 := by omega
    simp [last, e]

theorem first_cut_lines (n : Nat) (bs : List Byte) (k : Nat) (hc : FirstCut n bs k) :
    lines (bs.take k) = first n (lines bs) := by
  rcases hc with ⟨ht, hl⟩ | ⟨rfl, hle⟩
  · have hsplit := lines_split bs k ht
    rw [hsplit]
    simp [first, hl.symm]
  · simp [first, List.take_of_length_le hle]

theorem skip_cut_rows (h : List Byte → H) (f : String) (s : Nat) (bs : List Byte) (k : Nat)
    (hc : SkipCut s bs k) :
    rowsFrom h f (s + 1) (lines (bs.drop k)) = skip s (rowsFrom h f 1 (lines bs)) := by
  obtain ⟨ht, hl⟩ := hc
  have hsplit := lines_split bs k ht
  rw [skip_rows, hsplit]
  have : skip s (lines (bs.take k) ++ lines (bs.drop k)) = lines (bs.drop k) := by
    simp [skip, List.drop_left', hl]
  rw [this, Nat.add_comm]

theorem skip_cut_lines (s : Nat) (bs : List Byte) (k : Nat) (hc : SkipCut s bs k) :
    lines (bs.drop k) = skip s (lines bs) := by
  obtain ⟨ht, hl⟩ := hc
  rw [lines_split bs k ht]
  simp [skip, List.drop_left', hl]

abbrev Source := String × List Byte

def asLines (fs : List Source) : List (File (List Byte)) := fs.map fun (f, bs) => (f, lines bs)

def fuseLastBytes (h : List Byte → H) (cut : Nat → List Byte → Nat) :
    Nat → List Source → List (List (Row H (List Byte)))
  | _, [] => []
  | 0, _ :: _ => []
  | n + 1, (f, bs) :: fs =>
    let rows := rowsFrom h f ((bs.take (cut (n + 1) bs)).count nl + 1) (lines (bs.drop (cut (n + 1) bs)))
    rows :: fuseLastBytes h cut (n + 1 - rows.length) fs

def fuseFirstBytes (h : List Byte → H) (cut : Nat → List Byte → Nat) :
    Nat → List Source → List (Row H (List Byte))
  | _, [] => []
  | 0, _ :: _ => []
  | n + 1, (f, bs) :: fs =>
    let rows := rowsFrom h f 1 (lines (bs.take (cut (n + 1) bs)))
    rows ++ fuseFirstBytes h cut (n + 1 - rows.length) fs

def fuseSkipBytes (h : List Byte → H) (cut : Nat → List Byte → Nat) :
    Nat → List Source → List (Row H (List Byte))
  | _, [] => []
  | s, (f, bs) :: fs =>
    if 0 < s ∧ (lines bs).length ≤ s then fuseSkipBytes h cut (s - (lines bs).length) fs
    else rowsFrom h f (s + 1) (lines (bs.drop (cut s bs))) ++ fuseSkipBytes h cut 0 fs

theorem last_part (h : L → H) (f : String) (m : Nat) (ls : List L) :
    rowsFrom h f (ls.length - min m ls.length + 1) (ls.drop (ls.length - min m ls.length)) =
      last m (rowsFrom h f 1 ls) := by
  rw [last_rows]
  have : ls.length - min m ls.length = ls.length - m := by omega
  rw [this, Nat.add_comm]
  rfl

theorem fuseLastBytes_eq (h : List Byte → H) (cut : Nat → List Byte → Nat)
    (hcut : ∀ n bs, LastCut (n + 1) bs (cut (n + 1) bs)) (n : Nat) (fs : List Source) :
    fuseLastBytes h cut n fs = fuseLastRev h n (asLines fs) := by
  induction fs generalizing n with
  | nil => simp [fuseLastBytes, fuseLastRev, asLines]
  | cons r fs ih =>
    obtain ⟨f, bs⟩ := r
    cases n with
    | zero => simp [fuseLastBytes, fuseLastRev, asLines]
    | succ n =>
      have part := last_cut_rows h f (n + 1) bs _ (hcut n bs)
      have hlen : (last (n + 1) (rowsFrom h f 1 (lines bs))).length = min (n + 1) (lines bs).length := by
        simp [last]; omega
      simp only [fuseLastBytes, fuseLastRev, asLines, List.map_cons] at ih ⊢
      rw [part, last_part, hlen]
      rw [ih]

theorem fuseFirstBytes_eq (h : List Byte → H) (cut : Nat → List Byte → Nat)
    (hcut : ∀ n bs, FirstCut (n + 1) bs (cut (n + 1) bs)) (n : Nat) (fs : List Source) :
    fuseFirstBytes h cut n fs = fusedFirst h n (asLines fs) := by
  induction fs generalizing n with
  | nil => simp [fuseFirstBytes, fusedFirst, asLines]
  | cons r fs ih =>
    obtain ⟨f, bs⟩ := r
    cases n with
    | zero => simp [fuseFirstBytes, fusedFirst, asLines]
    | succ n =>
      have part := first_cut_lines (n + 1) bs _ (hcut n bs)
      have e : (lines bs).take (min (n + 1) (lines bs).length) = (lines bs).take (n + 1) := by
        by_cases hl : (lines bs).length ≤ n + 1
        · simp [Nat.min_eq_right hl, List.take_of_length_le hl]
        · simp [Nat.min_eq_left (Nat.le_of_not_le hl)]
      simp only [fuseFirstBytes, fusedFirst, asLines, List.map_cons] at ih ⊢
      rw [part, e, first]
      simp only [length_rowsFrom, List.length_take]
      rw [ih]

theorem fuseSkipBytes_eq (h : List Byte → H) (cut : Nat → List Byte → Nat)
    (hcut : ∀ s bs, (s = 0 ∨ s < (lines bs).length) → SkipCut s bs (cut s bs)) (s : Nat)
    (fs : List Source) : fuseSkipBytes h cut s fs = fusedSkip h s (asLines fs) := by
  induction fs generalizing s with
  | nil => simp [fuseSkipBytes, fusedSkip, asLines]
  | cons r fs ih =>
    obtain ⟨f, bs⟩ := r
    simp only [fuseSkipBytes, fusedSkip, asLines, List.map_cons] at ih ⊢
    by_cases hs : 0 < s ∧ (lines bs).length ≤ s
    · simp only [hs, and_self, ite_true]
      exact ih _
    · simp only [hs, ite_false]
      have : s = 0 ∨ s < (lines bs).length := by omega
      rw [skip_cut_lines s bs _ (hcut s bs this), ih]
      rfl

theorem cat_last_fusion (h : List Byte → H) (cut : Nat → List Byte → Nat)
    (hcut : ∀ n bs, LastCut (n + 1) bs (cut (n + 1) bs)) (n : Nat) (fs : List Source) :
    last n (fuseLastBytes h cut n fs.reverse |>.reverse |>.flatten) =
      last n (catRows h (asLines fs)) := by
  have hmap : asLines fs.reverse = (asLines fs).reverse := List.map_reverse
  rw [fuseLastBytes_eq h cut hcut, hmap, fuseLastRev_correct, List.reverse_reverse, last_last]

theorem cat_first_fusion (h : List Byte → H) (cut : Nat → List Byte → Nat)
    (hcut : ∀ n bs, FirstCut (n + 1) bs (cut (n + 1) bs)) (n : Nat) (fs : List Source) :
    first n (fuseFirstBytes h cut n fs) = first n (catRows h (asLines fs)) := by
  rw [fuseFirstBytes_eq h cut hcut, fusedFirst_eq_first, first_first]

theorem cat_skip_fusion (h : List Byte → H) (cut : Nat → List Byte → Nat)
    (hcut : ∀ s bs, (s = 0 ∨ s < (lines bs).length) → SkipCut s bs (cut s bs)) (s : Nat)
    (fs : List Source) :
    skip 0 (fuseSkipBytes h cut s fs) = skip s (catRows h (asLines fs)) := by
  rw [fuseSkipBytes_eq h cut hcut, fusedSkip_eq_skip, skip_zero]

theorem cat_last_hashes_at_most (h : List Byte → H) (n : Nat) (fs : List Source) :
    (fusedLast h n (asLines fs)).length ≤ n := by
  rw [fusedLast_eq_last]
  exact length_last_le _ _

theorem cat_first_hashes_at_most (h : List Byte → H) (n : Nat) (fs : List Source) :
    (fusedFirst h n (asLines fs)).length ≤ n := by
  rw [fusedFirst_eq_first]
  exact length_first_le _ _

theorem cat_last_exact (h : List Byte → H) (cut : Nat → List Byte → Nat)
    (hcut : ∀ n bs, LastCut (n + 1) bs (cut (n + 1) bs)) (n : Nat) (fs : List Source) :
    (fuseLastBytes h cut n fs.reverse).reverse.flatten = last n (catRows h (asLines fs)) := by
  have hmap : asLines fs.reverse = (asLines fs).reverse := List.map_reverse
  rw [fuseLastBytes_eq h cut hcut, hmap, fuseLastRev_correct, List.reverse_reverse]

end Fusion
