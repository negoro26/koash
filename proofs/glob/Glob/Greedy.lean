import Glob.Basic

namespace Glob

set_option linter.unusedVariables false in
def g1 (pat : List Tok) (r : List Char) (k : Nat) : Bool :=
  match hr : r.drop k with
  | [] => allStar (pat.drop k)
  | c :: _ =>
    match hp : pat.drop k with
    | .star :: _ => g1 (pat.drop (k + 1)) (r.drop k) 0
    | t :: _ => if t.test c then g1 pat r (k + 1) else g1 pat r.tail 0
    | [] => g1 pat r.tail 0
termination_by (r.length, pat.length, pat.length - k)
decreasing_by
  all_goals simp_wf
  all_goals
    have h1 := congrArg List.length hr
    have h2 := congrArg List.length hp
    simp at h1 h2
    simp [Prod.lex_def]
    try omega

def g0 : List Tok → List Char → Bool
  | pat, [] => allStar pat
  | .star :: pat, c :: rest => g1 pat (c :: rest) 0
  | t :: pat, c :: rest => if t.test c then g0 pat rest else false
  | [], _ :: _ => false

theorem M_star_prefix {ts : List Tok} {w : List Char} (y : List Char)
    (h : M (.star :: ts) w) : M (.star :: ts) (y ++ w) := by
  induction y with
  | nil => exact h
  | cons c y ih => exact .eat ih

theorem M_append_starfree {seg q : List Tok} {w : List Char}
    (hs : seg.all (fun t => !t.isStar) = true) (h : M (seg ++ q) w) :
    ∃ w1 w2, w = w1 ++ w2 ∧ M seg w1 ∧ M q w2 := by
  induction seg generalizing w with
  | nil => exact ⟨[], w, rfl, .nil, by simpa using h⟩
  | cons t seg ih =>
    simp at hs
    obtain ⟨ht, hs⟩ := hs
    have ht' : t.isStar = false := by simpa using ht
    rw [List.cons_append, M_cons ht'] at h
    obtain ⟨c, s', rfl, h1, h2⟩ := h
    obtain ⟨w1, w2, rfl, h3, h4⟩ := ih (by simpa using hs) h2
    exact ⟨c :: w1, w2, rfl, .one h1 h3, h4⟩

theorem drop_succ_of_cons {α : Type} {l : List α} {k : Nat} {a : α} {t : List α}
    (h : l.drop k = a :: t) : l.drop (k + 1) = t := by
  have := List.drop_drop (l := l) (i := 1) (j := k)
  simp_all

theorem take_succ_of_cons {α : Type} {l : List α} {k : Nat} {a : α} {t : List α}
    (h : l.drop k = a :: t) : l.take (k + 1) = l.take k ++ [a] := by
  have hk : l[k]? = some a := by
    have := List.getElem?_drop (xs := l) (i := k) (j := 0)
    simp [h] at this
    simpa using this.symm
  rw [List.take_add_one, hk]; rfl

theorem L_end {seg q : List Tok} {u : List Char}
    (hs : seg.all (fun t => !t.isStar) = true) (hu : M seg u) :
    M (.star :: (seg ++ q)) u ↔ allStar q = true := by
  have hlen := M_seg_len hs hu
  rw [← M_nil_right, M_star_split]
  constructor
  · rintro ⟨x, w, hw, hm⟩
    have h1 := M_len_ge hs hm
    have h2 : w.length ≤ u.length := by
      have := congrArg List.length hw; simp at this; omega
    have hx : x = [] := by
      have := congrArg List.length hw
      simp at this
      exact List.eq_nil_of_length_eq_zero (by omega)
    subst hx
    simp at hw
    subst hw
    simpa using (M_split hs hu (v := [])).1 (by simpa using hm)
  · intro h
    exact ⟨[], u, rfl, by simpa using (M_split hs hu (v := [])).2 h⟩

theorem L_star {seg q : List Tok} {u v : List Char}
    (hs : seg.all (fun t => !t.isStar) = true) (hu : M seg u) :
    M (.star :: (seg ++ .star :: q)) (u ++ v) ↔ M (.star :: q) v := by
  have hlen := M_seg_len hs hu
  constructor
  · intro h
    rw [M_star_split] at h
    obtain ⟨x, w, hw, hm⟩ := h
    obtain ⟨w1, w2, rfl, h1, h2⟩ := M_append_starfree hs hm
    have hl1 := M_seg_len hs h1
    have hv : ∃ y, v = y ++ w2 := by
      rcases List.append_eq_append_iff.1 (show (x ++ w1) ++ w2 = u ++ v by simpa using hw.symm) with
        ⟨a', ha, hb⟩ | ⟨c', hc, hd⟩
      · have : a' = [] := List.eq_nil_of_length_eq_zero (by
          have := congrArg List.length ha; simp at this; omega)
        subst this
        exact ⟨[], by simpa using hb.symm⟩
      · exact ⟨c', hd⟩
    obtain ⟨y, rfl⟩ := hv
    exact M_star_prefix y h2
  · intro h
    exact .skip ((M_split hs hu).2 h)

theorem L_back {seg q : List Tok} {u : List Char} {c : Char} {tl : List Char}
    (hs : seg.all (fun t => !t.isStar) = true) (hu : M seg u)
    (hq : ¬ M q (c :: tl)) (head : Char) (r' : List Char) (hr : head :: r' = u ++ c :: tl) :
    M (.star :: (seg ++ q)) r' ↔ M (.star :: (seg ++ q)) (head :: r') := by
  constructor
  · exact .eat
  · intro h
    rcases M_star_iff.1 h with h | ⟨c', s', hs', h'⟩
    · rw [hr] at h
      exact absurd ((M_split hs hu).1 h) hq
    · cases hs'; exact h'

theorem g1_end {pat : List Tok} {r : List Char} {k : Nat} (h : r.drop k = []) :
    g1 pat r k = allStar (pat.drop k) := by
  rw [g1]; split <;> simp_all

theorem g1_star {pat : List Tok} {r : List Char} {k : Nat} {c : Char} {tl : List Char} {tl' : List Tok}
    (hr : r.drop k = c :: tl) (hp : pat.drop k = .star :: tl') :
    g1 pat r k = g1 (pat.drop (k + 1)) (r.drop k) 0 := by
  rw [g1]; split <;> simp_all <;> split <;> simp_all

theorem g1_step {pat : List Tok} {r : List Char} {k : Nat} {c : Char} {tl : List Char} {t : Tok}
    {tl' : List Tok} (hr : r.drop k = c :: tl) (hp : pat.drop k = t :: tl') (hne : t ≠ .star)
    (ht : t.test c = true) : g1 pat r k = g1 pat r (k + 1) := by
  rw [g1]; split <;> simp_all <;> split <;> simp_all

theorem g1_fail {pat : List Tok} {r : List Char} {k : Nat} {c : Char} {tl : List Char}
    (hr : r.drop k = c :: tl)
    (hp : pat.drop k = [] ∨ ∃ t tl', pat.drop k = t :: tl' ∧ t ≠ .star ∧ t.test c = false) :
    g1 pat r k = g1 pat r.tail 0 := by
  rw [g1]
  split
  · simp_all
  · rename_i c' tl2 heq1
    split
    · rename_i tl3 heq2
      rcases hp with hp | ⟨t, tl', hp, hne, ht⟩
      · rw [heq2] at hp; cases hp
      · rw [heq2] at hp; cases hp; exact absurd rfl hne
    · rename_i t tl3 heq2
      rcases hp with hp | ⟨t', tl', hp, hne, ht⟩
      · rw [heq2] at hp; cases hp
      · rw [heq2] at hp
        cases hp
        have hc : c' = c := by rw [hr] at heq1; cases heq1; rfl
        subst hc
        simp [ht]
    · rfl

theorem M_split_at (pat : List Tok) (r : List Char) (k : Nat) :
    M (.star :: pat) r = M (.star :: (pat.take k ++ pat.drop k)) (r.take k ++ r.drop k) := by
  rw [List.take_append_drop, List.take_append_drop]

theorem back_step {pat : List Tok} {r : List Char} {k : Nat} {c : Char} {tl : List Char}
    (hseg : (pat.take k).all (fun t => !t.isStar) = true) (hm : M (pat.take k) (r.take k))
    (hr : r.drop k = c :: tl) (hq : ¬ M (pat.drop k) (c :: tl)) :
    M (.star :: pat) r.tail ↔ M (.star :: pat) r := by
  obtain ⟨head, r', rfl⟩ : ∃ head r', r = head :: r' := by
    cases r with
    | nil => simp at hr
    | cons h t => exact ⟨h, t, rfl⟩
  have hr' : head :: r' = (head :: r').take k ++ c :: tl := by
    rw [← hr, List.take_append_drop]
  have := L_back hseg hm hq head r' hr'
  rw [List.take_append_drop] at this
  exact this

theorem g1_iff (pat : List Tok) (r : List Char) (k : Nat)
    (hseg : (pat.take k).all (fun t => !t.isStar) = true) (hm : M (pat.take k) (r.take k)) :
    g1 pat r k = true ↔ M (.star :: pat) r := by
  induction pat, r, k using g1.induct with
  | case1 pat r k hr =>
    rw [g1_end hr, M_split_at pat r k, hr, List.append_nil]
    exact (L_end hseg hm).symm
  | case2 pat r k c tl hr tl' hp ih =>
    rw [g1_star hr hp, drop_succ_of_cons hp]
    have h := ih (by simp) (by simpa using M.nil)
    rw [drop_succ_of_cons hp] at h
    have e : M (.star :: pat) r = M (.star :: (pat.take k ++ .star :: tl')) (r.take k ++ r.drop k) := by
      rw [M_split_at pat r k, hp]
    rw [h, e]
    exact (L_star hseg hm).symm
  | case3 pat r k c tl hr t tl' hne hp ht ih =>
    rw [g1_step hr hp hne ht]
    have hts : t.isStar = false := by cases t <;> simp_all [Tok.isStar]
    refine ih ?_ ?_
    · rw [take_succ_of_cons hp]; simp [hseg, hts]
    · rw [take_succ_of_cons hp, take_succ_of_cons hr]
      exact M_snoc hm hseg ht
  | case4 pat r k c tl hr t tl' hne hp ht ih =>
    have hfail : t.test c = false := by simpa using ht
    rw [g1_fail hr (.inr ⟨t, tl', hp, hne, hfail⟩)]
    have hts : t.isStar = false := by cases t <;> simp_all [Tok.isStar]
    have hq : ¬ M (pat.drop k) (c :: tl) := by
      rw [hp, M_cons hts]
      rintro ⟨c', s', h1, h2, _⟩
      cases h1
      simp_all
    rw [← back_step hseg hm hr hq]
    exact ih (by simp) (by simpa using M.nil)
  | case5 pat r k c tl hr hp ih =>
    rw [g1_fail hr (.inl hp)]
    have hq : ¬ M (pat.drop k) (c :: tl) := by
      rw [hp, M_nil_left]; simp
    rw [← back_step hseg hm hr hq]
    exact ih (by simp) (by simpa using M.nil)

theorem g0_iff (pat : List Tok) (s : List Char) : g0 pat s = true ↔ M pat s := by
  induction pat, s using g0.induct with
  | case1 pat => simp [g0, M_nil_right]
  | case2 pat c rest =>
    rw [g0]
    simpa using g1_iff pat (c :: rest) 0 (by simp) (by simpa using M.nil)
  | case3 t pat c rest hne ht ih =>
    have hts : t.isStar = false := by cases t <;> simp_all [Tok.isStar]
    have e : g0 (t :: pat) (c :: rest) = g0 pat rest := by
      cases t <;> first | exact absurd rfl hne | simp [g0, ht]
    rw [M_cons hts, e]
    rw [ih]
    constructor
    · intro h; exact ⟨c, rest, rfl, ht, h⟩
    · rintro ⟨c', s', h1, h2, h3⟩
      cases h1
      exact h3
  | case4 t pat c rest hne ht =>
    have hts : t.isStar = false := by cases t <;> simp_all [Tok.isStar]
    have e : g0 (t :: pat) (c :: rest) = false := by
      cases t <;> first | exact absurd rfl hne | simp [g0, ht]
    rw [M_cons hts, e]
    simp only [Bool.false_eq_true, false_iff]
    rintro ⟨c', s', h1, h2, h3⟩
    cases h1
    exact ht h2
  | case5 c rest =>
    simp only [g0, Bool.false_eq_true, false_iff]
    intro h; cases h

end Glob
