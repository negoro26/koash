import Glob.Greedy

namespace Glob

theorem lt_of_get {ts : List Tok} {i : Nat} {t : Tok} (h : ts[i]? = some t) : i < ts.length :=
  (List.getElem?_eq_some_iff.1 h).1

def clo (ts : List Tok) (i : Nat) : List Nat :=
  match h : ts[i]? with
  | some .star => i :: clo ts (i + 1)
  | _ => [i]
termination_by ts.length - i
decreasing_by
  have := lt_of_get h
  omega

def stepI (ts : List Tok) (c : Char) (i : Nat) : List Nat :=
  match ts[i]? with
  | none => []
  | some .star => clo ts i
  | some t => if t.test c then clo ts (i + 1) else []

def stepS (ts : List Tok) (c : Char) (S : List Nat) : List Nat :=
  (S.flatMap (stepI ts c)).eraseDups

def runS (ts : List Tok) : List Nat → List Char → List Nat
  | S, [] => S
  | S, c :: cs => runS ts (stepS ts c S) cs

def acc (ts : List Tok) (S : List Nat) : Bool := S.contains ts.length

def Ms (ts : List Tok) (S : List Nat) (w : List Char) : Prop :=
  ∃ i ∈ S, M (ts.drop i) w

def Good (ts : List Tok) (S : List Nat) : Prop :=
  (∀ i ∈ S, ts[i]? = some .star → i + 1 ∈ S) ∧ (∀ i ∈ S, i ≤ ts.length)

theorem drop_star {ts : List Tok} {i : Nat} (h : ts[i]? = some .star) :
    ts.drop i = .star :: ts.drop (i + 1) := by
  have hi := lt_of_get h
  rw [List.drop_eq_getElem_cons hi]
  have : ts[i] = .star := by simpa [List.getElem?_eq_getElem hi] using h
  rw [this]

theorem drop_tok {ts : List Tok} {i : Nat} {t : Tok} (h : ts[i]? = some t) :
    ts.drop i = t :: ts.drop (i + 1) := by
  have hi := lt_of_get h
  rw [List.drop_eq_getElem_cons hi]
  have : ts[i] = t := by simpa [List.getElem?_eq_getElem hi] using h
  rw [this]

theorem clo_self (ts : List Tok) (i : Nat) : i ∈ clo ts i := by
  rw [clo]; split <;> simp

theorem clo_closed {ts : List Tok} {i j : Nat} (hj : j ∈ clo ts i) (hs : ts[j]? = some .star) :
    j + 1 ∈ clo ts i := by
  induction i using clo.induct ts with
  | case1 i h ih =>
    rw [clo, h] at hj ⊢
    simp only [List.mem_cons] at hj ⊢
    rcases hj with rfl | hj
    · exact .inr (clo_self ts _)
    · exact .inr (ih hj)
  | case2 i hn =>
    rw [clo] at hj ⊢
    split at hj
    · rename_i h; exact absurd h (hn)
    · simp at hj; subst hj; simp_all

theorem clo_ge {ts : List Tok} {i j : Nat} (hj : j ∈ clo ts i) : i ≤ j := by
  induction i using clo.induct ts with
  | case1 i h ih =>
    rw [clo, h] at hj
    simp only [List.mem_cons] at hj
    rcases hj with rfl | hj
    · exact Nat.le_refl _
    · have := ih hj; omega
  | case2 i hn =>
    rw [clo] at hj
    split at hj
    · rename_i h; exact absurd h hn
    · simp at hj; omega

theorem clo_le {ts : List Tok} {i j : Nat} (hi : i ≤ ts.length) (hj : j ∈ clo ts i) :
    j ≤ ts.length := by
  induction i using clo.induct ts with
  | case1 i h ih =>
    have := lt_of_get h
    rw [clo, h] at hj
    simp only [List.mem_cons] at hj
    rcases hj with rfl | hj
    · exact hi
    · exact ih (by omega) hj
  | case2 i hn =>
    rw [clo] at hj
    split at hj
    · rename_i h; exact absurd h hn
    · simp at hj; omega

theorem clo_drop {ts : List Tok} {i j : Nat} {w : List Char} (hj : j ∈ clo ts i)
    (h : M (ts.drop j) w) : M (ts.drop i) w := by
  induction i using clo.induct ts with
  | case1 i hs ih =>
    rw [clo, hs] at hj
    simp only [List.mem_cons] at hj
    rw [drop_star hs]
    rcases hj with rfl | hj
    · rw [drop_star hs] at h; exact h
    · exact .skip (ih hj)
  | case2 i hn =>
    rw [clo] at hj
    split at hj
    · rename_i h; exact absurd h hn
    · simp at hj; subst hj; exact h

theorem mem_stepI {ts : List Tok} {c : Char} {i j : Nat} (h : j ∈ stepI ts c i) :
    (ts[i]? = some .star ∧ j ∈ clo ts i) ∨
    (∃ t, ts[i]? = some t ∧ t.isStar = false ∧ t.test c = true ∧ j ∈ clo ts (i + 1)) := by
  unfold stepI at h
  split at h
  · simp at h
  · exact .inl ⟨by assumption, h⟩
  · rename_i t hne heq
    split at h
    · rename_i ht
      refine .inr ⟨t, heq, ?_, ht, h⟩
      cases t <;> simp_all [Tok.isStar]
    · simp at h

theorem good_clo {ts : List Tok} {i : Nat} (hi : i ≤ ts.length) : Good ts (clo ts i) :=
  ⟨fun _ hj hs => clo_closed hj hs, fun _ hj => clo_le hi hj⟩

theorem stepI_star {ts : List Tok} {c : Char} {i : Nat} (h : ts[i]? = some .star) :
    stepI ts c i = clo ts i := by
  unfold stepI; rw [h]

theorem stepI_tok {ts : List Tok} {c : Char} {i : Nat} {t : Tok} (h : ts[i]? = some t)
    (hs : t.isStar = false) (ht : t.test c = true) : stepI ts c i = clo ts (i + 1) := by
  unfold stepI
  rw [h]
  cases t <;> simp_all [Tok.isStar]

theorem good_stepS {ts : List Tok} {c : Char} {S : List Nat} (hS : Good ts S) :
    Good ts (stepS ts c S) := by
  unfold stepS
  constructor
  · intro j hj hs
    rw [List.mem_eraseDups, List.mem_flatMap] at hj ⊢
    obtain ⟨i, hi, hj⟩ := hj
    refine ⟨i, hi, ?_⟩
    rcases mem_stepI hj with ⟨h1, h2⟩ | ⟨t, h1, h3, h4, h2⟩
    · rw [stepI_star h1] at hj ⊢; exact clo_closed h2 hs
    · rw [stepI_tok h1 h3 h4]; exact clo_closed h2 hs
  · intro j hj
    rw [List.mem_eraseDups, List.mem_flatMap] at hj
    obtain ⟨i, hi, hj⟩ := hj
    have hile := hS.2 i hi
    rcases mem_stepI hj with ⟨h1, h2⟩ | ⟨t, h1, _, _, h2⟩
    · exact clo_le hile h2
    · exact clo_le (lt_of_get h1) h2

theorem step_iff {ts : List Tok} {c : Char} {S : List Nat} {w : List Char} (hS : Good ts S) :
    Ms ts (stepS ts c S) w ↔ Ms ts S (c :: w) := by
  unfold Ms stepS
  constructor
  · rintro ⟨j, hj, hm⟩
    rw [List.mem_eraseDups, List.mem_flatMap] at hj
    obtain ⟨i, hi, hj⟩ := hj
    refine ⟨i, hi, ?_⟩
    rcases mem_stepI hj with ⟨h1, h2⟩ | ⟨t, h1, h3, h4, h2⟩
    · have h5 := clo_drop h2 hm
      rw [drop_star h1]
      exact .eat (by rw [← drop_star h1]; exact h5)
    · have h5 := clo_drop h2 hm
      rw [drop_tok h1]
      exact .one h4 h5
  · rintro ⟨i, hi, hm⟩
    suffices H : ∀ n i, ts.length - i = n → i ∈ S → M (ts.drop i) (c :: w) →
        ∃ j ∈ (S.flatMap (stepI ts c)).eraseDups, M (ts.drop j) w from H _ i rfl hi hm
    intro n
    induction n using Nat.strongRecOn with
    | _ n ih =>
      intro i hn hi hm
      cases hti : ts[i]? with
      | none =>
        rw [List.drop_eq_nil_of_le (by simpa [List.getElem?_eq_none_iff] using hti)] at hm
        cases hm
      | some t =>
        by_cases hts : t.isStar = true
        · have ht : t = .star := by cases t <;> simp_all [Tok.isStar]
          subst ht
          rw [drop_star hti] at hm
          rcases M_star_iff.1 hm with hm | ⟨c', s', hs, hm'⟩
          · have := lt_of_get hti
            exact ih (ts.length - (i + 1)) (by omega) (i + 1) rfl (hS.1 i hi hti) hm
          · cases hs
            refine ⟨i, ?_, by rw [drop_star hti]; exact hm'⟩
            rw [List.mem_eraseDups, List.mem_flatMap]
            exact ⟨i, hi, by rw [stepI_star hti]; exact clo_self ts i⟩
        · have hts' : t.isStar = false := by simpa using hts
          rw [drop_tok hti, M_cons hts'] at hm
          obtain ⟨c', s', hs, h1, h2⟩ := hm
          cases hs
          refine ⟨i + 1, ?_, h2⟩
          rw [List.mem_eraseDups, List.mem_flatMap]
          exact ⟨i, hi, by rw [stepI_tok hti hts' h1]; exact clo_self ts _⟩

theorem run_iff {ts : List Tok} (u : List Char) : ∀ {S : List Nat} {w : List Char},
    Good ts S → (Ms ts (runS ts S u) w ↔ Ms ts S (u ++ w)) := by
  induction u with
  | nil => intro S w _; rfl
  | cons c u ih =>
    intro S w hS
    simp only [runS, List.cons_append]
    rw [ih (good_stepS hS), step_iff hS]

theorem good_run {ts : List Tok} (u : List Char) : ∀ {S : List Nat},
    Good ts S → Good ts (runS ts S u) := by
  induction u with
  | nil => intro S h; exact h
  | cons c u ih => intro S h; exact ih (good_stepS h)

theorem len_mem {ts : List Tok} {S : List Nat} (hS : Good ts S) {i : Nat} (hi : i ∈ S)
    (h : allStar (ts.drop i) = true) : ts.length ∈ S := by
  suffices H : ∀ n i, ts.length - i = n → i ∈ S → allStar (ts.drop i) = true → ts.length ∈ S from
    H _ i rfl hi h
  intro n
  induction n using Nat.strongRecOn with
  | _ n ih =>
    intro i hn hi h
    cases hti : ts[i]? with
    | none =>
      have : ts.length ≤ i := by simpa [List.getElem?_eq_none_iff] using hti
      have := hS.2 i hi
      have : i = ts.length := by omega
      exact this ▸ hi
    | some t =>
      have h' := h
      rw [drop_tok hti, allStar_cons] at h'
      have ht : t = .star := by
        cases t <;> simp_all [Tok.isStar]
      subst ht
      have := lt_of_get hti
      refine ih (ts.length - (i + 1)) (by omega) (i + 1) rfl (hS.1 i hi hti) ?_
      simp [Tok.isStar] at h'
      exact h'

theorem acc_iff {ts : List Tok} {S : List Nat} (hS : Good ts S) :
    acc ts S = true ↔ Ms ts S [] := by
  unfold acc Ms
  constructor
  · intro h
    refine ⟨ts.length, by simpa using h, ?_⟩
    simpa using M.nil
  · rintro ⟨i, hi, hm⟩
    simpa using len_mem hS hi (M_nil_right.1 hm)

theorem nfa_iff (ts : List Tok) (u : List Char) :
    acc ts (runS ts (clo ts 0) u) = true ↔ M ts u := by
  have h0 : Good ts (clo ts 0) := good_clo (Nat.zero_le _)
  rw [acc_iff (good_run u h0), run_iff u h0]
  unfold Ms
  constructor
  · rintro ⟨i, hi, hm⟩
    simpa using clo_drop hi (by simpa using hm)
  · intro h
    exact ⟨0, clo_self ts 0, by simpa using h⟩

end Glob
