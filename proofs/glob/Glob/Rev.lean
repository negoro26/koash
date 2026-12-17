import Glob.Greedy

namespace Glob

theorem M_snoc_star {ts : List Tok} {s : List Char} :
    M (ts ++ [.star]) s ↔ ∃ u v, s = u ++ v ∧ M ts u := by
  induction ts generalizing s with
  | nil =>
    simp only [List.nil_append, M_star_split, M_nil_left]
    constructor
    · rintro ⟨u, v, rfl, rfl⟩; exact ⟨[], u, by simp, rfl⟩
    · rintro ⟨u, v, rfl, rfl⟩; exact ⟨v, [], by simp, rfl⟩
  | cons t ts ih =>
    rw [List.cons_append]
    cases t with
    | star =>
      rw [M_star_split]
      simp only [ih]
      constructor
      · rintro ⟨a, b, rfl, u, v, rfl, h⟩
        exact ⟨a ++ u, v, by simp, M_star_append h⟩
      · rintro ⟨u, v, rfl, hu⟩
        obtain ⟨a, b, rfl, hb⟩ := M_star_split.1 hu
        exact ⟨a, b ++ v, by simp, b, v, rfl, hb⟩
    | _ =>
      rw [M_cons (by simp [Tok.isStar])]
      simp only [ih]
      constructor
      · rintro ⟨c, s', rfl, ht, u, v, rfl, h⟩
        exact ⟨c :: u, v, rfl, .one ht h⟩
      · rintro ⟨u, v, rfl, h⟩
        rw [M_cons (by simp [Tok.isStar])] at h
        obtain ⟨c, u', rfl, ht, h⟩ := h
        exact ⟨c, u' ++ v, rfl, ht, u', v, rfl, h⟩

theorem M_snoc_tok {ts : List Tok} {s : List Char} {t : Tok} (ht : t.isStar = false) :
    M (ts ++ [t]) s ↔ ∃ s' c, s = s' ++ [c] ∧ t.test c = true ∧ M ts s' := by
  induction ts generalizing s with
  | nil =>
    simp only [List.nil_append, M_cons ht, M_nil_left]
    constructor
    · rintro ⟨c, s', rfl, h, rfl⟩; exact ⟨[], c, rfl, h, rfl⟩
    · rintro ⟨s', c, rfl, h, rfl⟩; exact ⟨c, [], by simp, h, rfl⟩
  | cons t0 ts ih =>
    rw [List.cons_append]
    by_cases h0 : t0.isStar = true
    · have : t0 = .star := by cases t0 <;> simp_all [Tok.isStar]
      subst this
      rw [M_star_split]
      simp only [ih]
      constructor
      · rintro ⟨a, b, rfl, b', c, rfl, hc, h⟩
        exact ⟨a ++ b', c, by simp, hc, M_star_append h⟩
      · rintro ⟨s', c, rfl, hc, hs⟩
        obtain ⟨a, b, rfl, hb⟩ := M_star_split.1 hs
        exact ⟨a, b ++ [c], by simp, b, c, rfl, hc, hb⟩
    · have h0' : t0.isStar = false := by simpa using h0
      rw [M_cons h0']
      simp only [ih]
      constructor
      · rintro ⟨c0, s0, rfl, h1, s', c, rfl, hc, h⟩
        exact ⟨c0 :: s', c, rfl, hc, .one h1 h⟩
      · rintro ⟨s', c, rfl, hc, hs⟩
        rw [M_cons h0'] at hs
        obtain ⟨c0, s0, rfl, h1, h⟩ := hs
        exact ⟨c0, s0 ++ [c], rfl, h1, s0, c, rfl, hc, h⟩

theorem M_rev {ts : List Tok} {s : List Char} : M ts s ↔ M ts.reverse s.reverse := by
  induction ts generalizing s with
  | nil => simp [M_nil_left]
  | cons t ts ih =>
    rw [List.reverse_cons]
    by_cases h0 : t.isStar = true
    · have : t = .star := by cases t <;> simp_all [Tok.isStar]
      subst this
      rw [M_star_split, M_snoc_star]
      constructor
      · rintro ⟨a, b, rfl, h⟩
        exact ⟨b.reverse, a.reverse, by simp, ih.1 h⟩
      · rintro ⟨u, v, hs, h⟩
        refine ⟨v.reverse, u.reverse, ?_, ih.2 (by simpa using h)⟩
        have := congrArg List.reverse hs
        simpa using this
    · have h0' : t.isStar = false := by simpa using h0
      rw [M_cons h0', M_snoc_tok h0']
      constructor
      · rintro ⟨c, s0, rfl, h1, h⟩
        exact ⟨s0.reverse, c, by simp, h1, ih.1 h⟩
      · rintro ⟨s', c, hs, h1, h⟩
        have hs' := congrArg List.reverse hs
        simp at hs'
        exact ⟨c, s'.reverse, hs', h1, ih.2 (by simpa using h)⟩

end Glob
