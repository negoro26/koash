namespace Glob

inductive Tok where
  | star
  | any
  | lit (c : Char)
  | cls (neg : Bool) (f : Char → Bool)

def Tok.test : Tok → Char → Bool
  | .star, _ => false
  | .any, _ => true
  | .lit a, c => a == c
  | .cls neg f, c => f c != neg

def Tok.isStar : Tok → Bool
  | .star => true
  | _ => false

def allStar (ts : List Tok) : Bool := ts.all Tok.isStar

inductive M : List Tok → List Char → Prop
  | nil : M [] []
  | skip : M ts s → M (.star :: ts) s
  | eat : M (.star :: ts) s → M (.star :: ts) (c :: s)
  | one : t.test c = true → M ts s → M (t :: ts) (c :: s)

theorem Tok.test_star (c : Char) : Tok.test .star c = false := rfl

theorem M_nil_left {s : List Char} : M [] s ↔ s = [] := by
  constructor
  · intro h; cases h; rfl
  · rintro rfl; exact .nil

theorem M_star_iff {ts : List Tok} {s : List Char} :
    M (.star :: ts) s ↔ M ts s ∨ ∃ c s', s = c :: s' ∧ M (.star :: ts) s' := by
  constructor
  · intro h
    cases h with
    | skip h => exact .inl h
    | eat h => exact .inr ⟨_, _, rfl, h⟩
    | one h => simp [Tok.test] at h
  · rintro (h | ⟨c, s', rfl, h⟩)
    · exact .skip h
    · exact .eat h

theorem M_cons {t : Tok} (ht : t.isStar = false) {ts : List Tok} {s : List Char} :
    M (t :: ts) s ↔ ∃ c s', s = c :: s' ∧ t.test c = true ∧ M ts s' := by
  constructor
  · intro h
    cases h with
    | skip => simp [Tok.isStar] at ht
    | eat => simp [Tok.isStar] at ht
    | one h1 h2 => exact ⟨_, _, rfl, h1, h2⟩
  · rintro ⟨c, s', rfl, h1, h2⟩
    exact .one h1 h2

theorem M_star_split {ts : List Tok} {s : List Char} :
    M (.star :: ts) s ↔ ∃ u v, s = u ++ v ∧ M ts v := by
  constructor
  · intro h
    induction s with
    | nil =>
      rcases M_star_iff.1 h with h | ⟨c, s', hs, _⟩
      · exact ⟨[], [], rfl, h⟩
      · cases hs
    | cons c s ih =>
      rcases M_star_iff.1 h with h | ⟨c', s', hs, h'⟩
      · exact ⟨[], _, rfl, h⟩
      · cases hs
        obtain ⟨u, v, rfl, hv⟩ := ih h'
        exact ⟨c :: u, v, rfl, hv⟩
  · rintro ⟨u, v, rfl, h⟩
    induction u with
    | nil => exact .skip h
    | cons c u ih => exact .eat ih

theorem M_star_append {ts : List Tok} {u v : List Char} (h : M ts v) : M (.star :: ts) (u ++ v) :=
  M_star_split.2 ⟨u, v, rfl, h⟩

theorem allStar_cons (t : Tok) (ts : List Tok) :
    allStar (t :: ts) = (t.isStar && allStar ts) := by simp [allStar]

theorem M_nil_right {ts : List Tok} : M ts [] ↔ allStar ts = true := by
  induction ts with
  | nil => simp [allStar, M_nil_left]
  | cons t ts ih =>
    cases t with
    | star =>
      rw [M_star_iff, allStar_cons, ih]
      simp [Tok.isStar]
    | _ =>
      rw [M_cons (by simp [Tok.isStar])]
      simp [allStar_cons, Tok.isStar]

theorem M_len_ge {seg q : List Tok} {w : List Char} (hs : seg.all (fun t => !t.isStar) = true)
    (h : M (seg ++ q) w) : seg.length ≤ w.length := by
  induction seg generalizing w with
  | nil => simp
  | cons t seg ih =>
    simp at hs
    obtain ⟨ht, hs⟩ := hs
    rw [List.cons_append, M_cons (by simpa using ht)] at h
    obtain ⟨c, s', rfl, _, h⟩ := h
    simpa using ih (by simpa using hs) h

theorem M_split {seg q : List Tok} {u v : List Char}
    (hs : seg.all (fun t => !t.isStar) = true) (hu : M seg u) :
    M (seg ++ q) (u ++ v) ↔ M q v := by
  induction seg generalizing u with
  | nil => rw [M_nil_left] at hu; subst hu; simp
  | cons t seg ih =>
    simp at hs
    obtain ⟨ht, hs⟩ := hs
    have ht' : t.isStar = false := by simpa using ht
    rw [M_cons ht'] at hu
    obtain ⟨c, u', rfl, h1, h2⟩ := hu
    rw [List.cons_append, M_cons ht', List.cons_append]
    constructor
    · rintro ⟨c', s', hc, h3, h4⟩
      cases hc
      exact (ih (by simpa using hs) h2).1 h4
    · intro h
      exact ⟨c, _, rfl, h1, (ih (by simpa using hs) h2).2 h⟩

theorem M_seg_len {seg : List Tok} {u : List Char}
    (hs : seg.all (fun t => !t.isStar) = true) (hu : M seg u) : u.length = seg.length := by
  induction seg generalizing u with
  | nil => rw [M_nil_left] at hu; simp [hu]
  | cons t seg ih =>
    simp at hs
    obtain ⟨ht, hs⟩ := hs
    rw [M_cons (by simpa using ht)] at hu
    obtain ⟨c, u', rfl, _, h2⟩ := hu
    simpa using ih (by simpa using hs) h2

theorem M_snoc {seg : List Tok} {u : List Char} {t : Tok} {c : Char}
    (hu : M seg u) (hs : seg.all (fun t => !t.isStar) = true) (ht : t.test c = true) :
    M (seg ++ [t]) (u ++ [c]) := by
  have : M [t] [c] := .one ht .nil
  exact (M_split hs hu).2 this

end Glob
