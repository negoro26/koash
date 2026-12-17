import Glob.Scan
import Glob.Rev

namespace Glob

theorem firstSat_congr {p q : Nat → Bool} (n : Nat) (h : ∀ j, j ≤ n → p j = q j) :
    firstSat p n = firstSat q n := by
  induction n generalizing p q with
  | zero => rw [firstSat_zero, firstSat_zero, h 0 (Nat.le_refl _)]
  | succ n ih =>
    rw [firstSat_succ, firstSat_succ, h 0 (by omega), ih (fun j hj => h (j + 1) (by omega))]

def specSuffix (ts : List Tok) (s : List Char) (longest : Bool) : Option Nat :=
  if longest then firstSat (fun b => g0 ts (s.drop b)) s.length
  else lastSat (fun b => g0 ts (s.drop b)) s.length

def fastSuffix (ts : List Tok) (s : List Char) (longest : Bool) : Option Nat :=
  (fastPrefix ts.reverse s.reverse longest).map (s.length - ·)

theorem rev_pred (ts : List Tok) (s : List Char) (b : Nat) :
    g0 ts (s.drop b) = g0 ts.reverse (s.reverse.take (s.length - b)) := by
  rw [Bool.eq_iff_iff, g0_iff, g0_iff, M_rev, List.reverse_drop]

theorem suffix_ok (ts : List Tok) (s : List Char) (longest : Bool) :
    fastSuffix ts s longest = specSuffix ts s longest := by
  unfold fastSuffix specSuffix
  rw [prefix_ok]
  unfold specPrefix
  simp only [List.length_reverse]
  cases longest
  · simp only [Bool.false_eq_true, ite_false]
    have h3 : firstSat (fun j => g0 ts.reverse (s.reverse.take j)) s.length =
        firstSat (fun b => g0 ts (s.drop (s.length - b))) s.length := by
      refine firstSat_congr _ (fun j hj => ?_)
      show _ = g0 ts (List.drop (s.length - j) s)
      rw [rev_pred ts s (s.length - j), Nat.sub_sub_self hj]
    have h4 := mirror (fun b => g0 ts (s.drop b)) s.length
    rw [h3, h4]
    rcases hl : lastSat (fun b => g0 ts (s.drop b)) s.length with _ | j
    · simp
    · have := lastSat_le _ _ hl
      simp; omega
  · simp only [ite_true]
    have h1 : firstSat (fun b => g0 ts (s.drop b)) s.length =
        firstSat (fun b => g0 ts.reverse (s.reverse.take (s.length - b))) s.length :=
      firstSat_congr _ (fun j _ => rev_pred ts s j)
    rw [h1]
    exact (mirror (fun j => g0 ts.reverse (s.reverse.take j)) s.length).symm

end Glob
