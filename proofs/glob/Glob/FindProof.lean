import Glob.Find

namespace Glob

def W (s : List Char) (b e : Nat) : List Char := (s.drop b).take (e - b)

def Sb (ts : List Tok) (s : List Char) (b k : Nat) : List Nat := runS ts (clo ts 0) (W s b k)

def V (ts : List Tok) (s : List Char) (lo lim : Nat) (r : Tag) : Prop :=
  lo ≤ r.1 ∧ r.1 ≤ r.2 ∧ r.2 < lim ∧ M ts (W s r.1 r.2)

def Opt (ts : List Tok) (s : List Char) (lo lim : Nat) : Option Tag → Prop
  | none => ∀ r, ¬ V ts s lo lim r
  | some r => V ts s lo lim r ∧ ∀ r', V ts s lo lim r' → r.1 ≤ r'.1 ∧ (r.1 = r'.1 → r'.2 ≤ r.2)

theorem Opt_unique {ts s lo lim} {r r' : Option Tag} (h : Opt ts s lo lim r) (h' : Opt ts s lo lim r') :
    r = r' := by
  cases r with
  | none =>
    cases r' with
    | none => rfl
    | some r' => exact absurd h'.1 (h r')
  | some r =>
    cases r' with
    | none => exact absurd h.1 (h' r)
    | some r' =>
      have a := h.2 r' h'.1
      have b := h'.2 r h.1
      congr 1
      ext <;> omega

theorem runS_append (ts : List Tok) (u v : List Char) : ∀ S, runS ts S (u ++ v) = runS ts (runS ts S u) v := by
  induction u with
  | nil => intro S; rfl
  | cons c u ih => intro S; simp [runS, ih]

theorem W_self (s : List Char) (b : Nat) : W s b b = [] := by simp [W]

theorem W_succ {s : List Char} {b k : Nat} {c : Char} {cs : List Char} (hb : b ≤ k)
    (h : s.drop k = c :: cs) : W s b (k + 1) = W s b k ++ [c] := by
  unfold W
  have hd : (s.drop b).drop (k - b) = c :: cs := by
    rw [List.drop_drop, Nat.add_sub_cancel' hb]; exact h
  rw [show k + 1 - b = (k - b) + 1 by omega, take_succ_of_cons hd]

theorem W_split {s : List Char} {b k e : Nat} (hb : b ≤ k) (he : k ≤ e) :
    W s b e = W s b k ++ (s.drop k).take (e - k) := by
  unfold W
  rw [show e - b = (k - b) + (e - k) by omega, List.take_add, List.drop_drop, Nat.add_sub_cancel' hb]

theorem Sb_succ {ts : List Tok} {s : List Char} {b k : Nat} {c : Char} {cs : List Char}
    (hb : b ≤ k) (h : s.drop k = c :: cs) : Sb ts s b (k + 1) = stepS ts c (Sb ts s b k) := by
  unfold Sb
  rw [W_succ hb h, runS_append]
  rfl

theorem Sb_split {ts : List Tok} {s : List Char} {b k e : Nat} (hb : b ≤ k) (he : k ≤ e) :
    Sb ts s b e = runS ts (Sb ts s b k) ((s.drop k).take (e - k)) := by
  unfold Sb
  rw [W_split hb he, runS_append]

theorem Sb_self (ts : List Tok) (s : List Char) (b : Nat) : Sb ts s b b = clo ts 0 := by
  simp [Sb, W_self, runS]

theorem Sb_acc (ts : List Tok) (s : List Char) (b k : Nat) :
    ts.length ∈ Sb ts s b k ↔ M ts (W s b k) := by
  rw [← nfa_iff]
  unfold Sb acc
  simp

theorem lastSat_some {p : Nat → Bool} {n j : Nat} (h : lastSat p n = some j) :
    p j = true ∧ j ≤ n ∧ ∀ j', j < j' → j' ≤ n → p j' = false := by
  induction n with
  | zero =>
    simp [lastSat] at h
    obtain ⟨h1, rfl⟩ := h
    exact ⟨h1, Nat.le_refl _, fun j' hj hj' => by omega⟩
  | succ n ih =>
    simp only [lastSat] at h
    by_cases hp : p (n + 1) = true
    · simp [hp] at h
      subst h
      exact ⟨hp, Nat.le_refl _, fun j' hj hj' => by omega⟩
    · simp [hp] at h
      obtain ⟨a, b, c⟩ := ih h
      refine ⟨a, by omega, fun j' hj hj' => ?_⟩
      by_cases he : j' = n + 1
      · subst he; simpa using hp
      · exact c j' hj (by omega)

theorem lastSat_none {p : Nat → Bool} {n : Nat} (h : lastSat p n = none) :
    ∀ j, j ≤ n → p j = false := by
  induction n with
  | zero =>
    intro j hj
    simp [lastSat] at h
    have : j = 0 := by omega
    subst this; exact h
  | succ n ih =>
    intro j hj
    simp only [lastSat] at h
    by_cases hp : p (n + 1) = true
    · simp [hp] at h
    · simp [hp] at h
      by_cases he : j = n + 1
      · subst he; simpa using hp
      · exact ih h j (by omega)

theorem specFindAux_opt (ts : List Tok) (s : List Char) :
    ∀ cnt b, b + cnt = s.length + 1 → Opt ts s b (s.length + 1) (specFindAux ts s b cnt) := by
  intro cnt
  induction cnt with
  | zero =>
    intro b hb
    simp only [specFindAux, Opt]
    intro r hr
    unfold V at hr
    omega
  | succ cnt ih =>
    intro b hb
    simp only [specFindAux, specPrefix, ite_true]
    rw [List.length_drop]
    rcases hl : lastSat (fun k => g0 ts ((s.drop b).take k)) (s.length - b) with _ | e
    · have hn := lastSat_none hl
      have := ih (b + 1) (by omega)
      cases hr : specFindAux ts s (b + 1) cnt with
      | none =>
        rw [hr] at this
        simp only [Opt] at this ⊢
        intro r hr'
        obtain ⟨h1, h2, h3, h4⟩ := hr'
        by_cases hb' : r.1 = b
        · have := hn (r.2 - b) (by omega)
          rw [Bool.eq_false_iff] at this
          apply this
          rw [g0_iff]
          subst hb'
          exact h4
        · exact this r ⟨by omega, h2, h3, h4⟩
      | some r0 =>
        rw [hr] at this
        simp only [Opt] at this ⊢
        refine ⟨⟨by have := this.1.1; omega, this.1.2.1, this.1.2.2.1, this.1.2.2.2⟩, ?_⟩
        intro r' hr'
        obtain ⟨h1, h2, h3, h4⟩ := hr'
        by_cases hb' : r'.1 = b
        · have := hn (r'.2 - b) (by omega)
          rw [Bool.eq_false_iff] at this
          exfalso
          apply this
          rw [g0_iff]
          rw [hb'] at h4
          exact h4
        · exact this.2 r' ⟨by omega, h2, h3, h4⟩
    · obtain ⟨a, b', c⟩ := lastSat_some hl
      simp only [Opt, V]
      refine ⟨⟨Nat.le_refl _, by simp, by omega, ?_⟩, ?_⟩
      · simp only [W, Nat.add_sub_cancel_left]
        exact (g0_iff _ _).1 a
      · rintro r' ⟨h1, h2, h3, h4⟩
        refine ⟨h1, fun he => ?_⟩
        refine Classical.byContradiction fun hgt => ?_
        have := c (r'.2 - b) (by omega) (by omega)
        rw [Bool.eq_false_iff] at this
        apply this
        rw [g0_iff]
        rw [← he] at h4
        exact h4

theorem candTag_cons_match {m i b : Nat} {T : List Tag} :
    candTag m ((i, b) :: T) =
      if i == m then (match candTag m T with | none => some b | some t => some (min b t))
      else candTag m T := rfl

theorem candTag_mem {m : Nat} {T : List Tag} {t : Nat} (h : candTag m T = some t) :
    (m, t) ∈ T := by
  induction T generalizing t with
  | nil => simp [candTag] at h
  | cons p T ih =>
    obtain ⟨i, b⟩ := p
    rw [candTag_cons_match] at h
    by_cases hi : i = m
    · subst hi
      simp only [beq_self_eq_true, ite_true] at h
      rcases hr : candTag i T with _ | t'
      · rw [hr] at h; simp at h; subst h; simp
      · rw [hr] at h
        simp at h
        subst h
        by_cases hl : b ≤ t'
        · rw [Nat.min_eq_left hl]; simp
        · rw [Nat.min_eq_right (by omega)]
          exact List.mem_cons_of_mem _ (ih hr)
    · have : (i == m) = false := by simpa using hi
      simp only [this] at h
      exact List.mem_cons_of_mem _ (ih h)

theorem candTag_none {m : Nat} {T : List Tag} (h : candTag m T = none) :
    ∀ b, (m, b) ∉ T := by
  induction T with
  | nil => simp
  | cons p T ih =>
    obtain ⟨i, b0⟩ := p
    rw [candTag_cons_match] at h
    intro b hb
    by_cases hi : i = m
    · subst hi
      simp only [beq_self_eq_true, ite_true] at h
      rcases hr : candTag i T with _ | t'
      · rw [hr] at h; simp at h
      · rw [hr] at h; simp at h
    · have : (i == m) = false := by simpa using hi
      simp only [this] at h
      rcases List.mem_cons.1 hb with hb | hb
      · simp at hb; exact hi hb.1.symm
      · exact ih h b hb

theorem candTag_min {m : Nat} {T : List Tag} {t : Nat} (h : candTag m T = some t) :
    ∀ b, (m, b) ∈ T → t ≤ b := by
  induction T generalizing t with
  | nil => simp [candTag] at h
  | cons p T ih =>
    obtain ⟨i, b0⟩ := p
    rw [candTag_cons_match] at h
    intro b hb
    by_cases hi : i = m
    · subst hi
      simp only [beq_self_eq_true, ite_true] at h
      rcases hr : candTag i T with _ | t'
      · rw [hr] at h
        simp at h
        subst h
        rcases List.mem_cons.1 hb with hb | hb
        · simp at hb; omega
        · exact absurd hb (candTag_none hr b)
      · rw [hr] at h
        simp at h
        subst h
        rcases List.mem_cons.1 hb with hb | hb
        · simp at hb; omega
        · have := ih hr b hb; omega
    · have : (i == m) = false := by simpa using hi
      simp only [this] at h
      rcases List.mem_cons.1 hb with hb | hb
      · simp at hb; exact absurd hb.1.symm hi
      · exact ih h b hb

def Bound (best : Option Tag) (b : Nat) : Prop :=
  match best with
  | none => True
  | some (t, _) => b ≤ t

def Sound (ts : List Tok) (s : List Char) (lo k : Nat) (T : List Tag) : Prop :=
  ∀ p ∈ T, lo ≤ p.2 ∧ p.2 ≤ k ∧ p.1 ∈ Sb ts s p.2 k

def Compl (ts : List Tok) (s : List Char) (lo lim k : Nat) (best : Option Tag) (T : List Tag) : Prop :=
  ∀ b, lo ≤ b → b < lim → Bound best b → ∀ i ∈ Sb ts s b k, ∃ b' ≤ b, (i, b') ∈ T

theorem V_lift {ts s lo k r} (h : V ts s lo k r) : V ts s lo (k + 1) r :=
  ⟨h.1, h.2.1, by have := h.2.2.1; omega, h.2.2.2⟩

theorem V_split {ts s lo k r} (h : V ts s lo (k + 1) r) :
    V ts s lo k r ∨ (r.2 = k ∧ lo ≤ r.1 ∧ r.1 ≤ k ∧ M ts (W s r.1 k)) := by
  obtain ⟨h1, h2, h3, h4⟩ := h
  by_cases he : r.2 = k
  · right; rw [he] at h4 h2; exact ⟨he, h1, h2, h4⟩
  · left; exact ⟨h1, h2, by omega, h4⟩

theorem Opt_upd {ts s lo k best T1} (hS : Sound ts s lo k T1)
    (hC : Compl ts s lo (k + 1) k best T1) (hO : Opt ts s lo k best) :
    Opt ts s lo (k + 1) (upd best (candTag ts.length T1) k) := by
  have newS : ∀ t, (ts.length, t) ∈ T1 → lo ≤ t ∧ t ≤ k ∧ M ts (W s t k) := by
    intro t ht
    obtain ⟨h1, h2, h3⟩ := hS _ ht
    exact ⟨h1, h2, (Sb_acc ts s t k).1 h3⟩
  have newC : ∀ b, lo ≤ b → b ≤ k → Bound best b → M ts (W s b k) →
      ∃ b' ≤ b, (ts.length, b') ∈ T1 := by
    intro b h1 h2 h3 h4
    exact hC b h1 (by omega) h3 ts.length ((Sb_acc ts s b k).2 h4)
  unfold upd
  rcases hc : candTag ts.length T1 with _ | t
  · simp only
    cases best with
    | none =>
      simp only [Opt] at hO ⊢
      intro r hr
      rcases V_split hr with hr | ⟨he, h1, h2, h3⟩
      · exact hO r hr
      · obtain ⟨b', hb', hm⟩ := newC r.1 h1 h2 trivial h3
        exact candTag_none hc b' hm
    | some r0 =>
      obtain ⟨t0, e0⟩ := r0
      simp only [Opt] at hO ⊢
      refine ⟨V_lift hO.1, ?_⟩
      intro r' hr'
      rcases V_split hr' with hr' | ⟨he, h1, h2, h3⟩
      · exact hO.2 r' hr'
      · have hb : ¬ r'.1 ≤ t0 := by
          intro hb
          obtain ⟨b', hb', hm⟩ := newC r'.1 h1 h2 hb h3
          exact candTag_none hc b' hm
        refine ⟨by omega, fun h => by omega⟩
  · have hmem := candTag_mem hc
    have hmin := candTag_min hc
    obtain ⟨n1, n2, n3⟩ := newS t hmem
    have hVn : V ts s lo (k + 1) (t, k) := ⟨n1, n2, by omega, n3⟩
    cases best with
    | none =>
      simp only [Opt] at hO ⊢
      refine ⟨hVn, ?_⟩
      intro r hr
      rcases V_split hr with hr | ⟨he, h1, h2, h3⟩
      · exact absurd hr (hO r)
      · obtain ⟨b', hb', hm⟩ := newC r.1 h1 h2 trivial h3
        have := hmin b' hm
        refine ⟨by first | omega | (simp; omega), fun _ => by first | omega | (simp; omega)⟩
    | some r0 =>
      obtain ⟨t0, e0⟩ := r0
      simp only [Opt] at hO
      by_cases hle : t ≤ t0
      · simp only [hle, ite_true, Opt]
        refine ⟨hVn, ?_⟩
        intro r hr
        rcases V_split hr with hr | ⟨he, h1, h2, h3⟩
        · have := hO.2 r hr
          refine ⟨by first | omega | (simp; omega), fun h => ?_⟩
          have : r.2 < k := hr.2.2.1
          first | omega | (simp; omega)
        · by_cases hb : r.1 ≤ t0
          · obtain ⟨b', hb', hm⟩ := newC r.1 h1 h2 hb h3
            have := hmin b' hm
            refine ⟨by first | omega | (simp; omega), fun _ => by first | omega | (simp; omega)⟩
          · refine ⟨by first | omega | (simp; omega), fun _ => by first | omega | (simp; omega)⟩
      · simp only [hle, ite_false, Opt]
        refine ⟨V_lift hO.1, ?_⟩
        intro r hr
        rcases V_split hr with hr | ⟨he, h1, h2, h3⟩
        · exact hO.2 r hr
        · have hb : ¬ r.1 ≤ t0 := by
            intro hb
            obtain ⟨b', hb', hm⟩ := newC r.1 h1 h2 hb h3
            have := hmin b' hm
            omega
          refine ⟨by omega, fun h => by omega⟩

theorem mem_prune {best : Option Tag} {T : List Tag} {x : Tag} :
    x ∈ prune best T ↔ x ∈ T ∧ Bound best x.2 := by
  cases best with
  | none => simp [prune, Bound]
  | some r => obtain ⟨t, e⟩ := r; simp [prune, Bound]

theorem Bound_upd {best : Option Tag} {c k b} (h : Bound (upd best c k) b) : Bound best b := by
  unfold upd at h
  cases c with
  | none => exact h
  | some t =>
    cases best with
    | none => trivial
    | some r =>
      obtain ⟨t0, e0⟩ := r
      simp only [Bound] at h ⊢
      by_cases hle : t ≤ t0
      · simp only [hle, ite_true] at h; omega
      · simp only [hle, ite_false] at h; exact h

theorem inject_none {ts s lo k T} (hlo : lo ≤ k) (hS : Sound ts s lo k T)
    (hC : Compl ts s lo k k none T) :
    Sound ts s lo k (dedupMin (T ++ (clo ts 0).map (fun i => (i, k)))) ∧
    Compl ts s lo (k + 1) k none (dedupMin (T ++ (clo ts 0).map (fun i => (i, k)))) := by
  constructor
  · intro p hp
    rcases List.mem_append.1 (dedupMin_sub hp) with h | h
    · exact hS p h
    · obtain ⟨i, hi, rfl⟩ := List.mem_map.1 h
      exact ⟨hlo, Nat.le_refl _, by rw [Sb_self]; exact hi⟩
  · intro b h1 h2 _ i hi
    by_cases hb : b < k
    · obtain ⟨b', hb', hm⟩ := hC b h1 hb trivial i hi
      obtain ⟨b'', hb'', hm''⟩ := dedupMin_dom (T := T ++ (clo ts 0).map (fun i => (i, k))) (y := (i, b'))
        (List.mem_append_left _ hm)
      exact ⟨b'', by simp at hb''; omega, hm''⟩
    · have hbk : b = k := by omega
      subst hbk
      rw [Sb_self] at hi
      obtain ⟨b'', hb'', hm''⟩ := dedupMin_dom (T := T ++ (clo ts 0).map (fun i => (i, b))) (y := (i, b))
        (List.mem_append_right _ (List.mem_map.2 ⟨i, hi, rfl⟩))
      exact ⟨b'', by simpa using hb'', hm''⟩

theorem inject_some {ts s lo k T r} (hO : Opt ts s lo k (some r))
    (hC : Compl ts s lo k k (some r) T) : Compl ts s lo (k + 1) k (some r) T := by
  intro b h1 h2 h3 i hi
  obtain ⟨t, e⟩ := r
  have : t < k := by have := hO.1.2.2.1; have := hO.1.2.1; simp at *; omega
  exact hC b h1 (by simp [Bound] at h3; omega) h3 i hi

theorem step_inv {ts s lo k best0 best1 T1 c cs} (hk : s.drop k = c :: cs)
    (hS : Sound ts s lo k T1) (hC : Compl ts s lo (k + 1) k best0 T1)
    (hb : ∀ b, Bound best1 b → Bound best0 b) :
    Sound ts s lo (k + 1) (stepT ts c (prune best1 T1)) ∧
    Compl ts s lo (k + 1) (k + 1) best1 (stepT ts c (prune best1 T1)) := by
  constructor
  · intro p hp
    have hp := dedupMin_sub hp
    obtain ⟨q, hq, hp⟩ := List.mem_flatMap.1 hp
    obtain ⟨j, hj, rfl⟩ := List.mem_map.1 hp
    have hq' := (mem_prune.1 hq).1
    obtain ⟨h1, h2, h3⟩ := hS q hq'
    refine ⟨h1, by simp; omega, ?_⟩
    simp only
    rw [Sb_succ h2 hk]
    unfold stepS
    rw [List.mem_eraseDups, List.mem_flatMap]
    exact ⟨q.1, h3, hj⟩
  · intro b h1 h2 h3 i hi
    have h2' : b ≤ k := by omega
    rw [Sb_succ h2' hk] at hi
    unfold stepS at hi
    rw [List.mem_eraseDups, List.mem_flatMap] at hi
    obtain ⟨i0, hi0, hi⟩ := hi
    obtain ⟨b', hb', hm⟩ := hC b h1 h2 (hb b h3) i0 hi0
    have hbd : Bound best1 b' := by
      cases best1 with
      | none => trivial
      | some r => obtain ⟨t, e⟩ := r; simp only [Bound] at h3 ⊢; omega
    have hm2 : (i0, b') ∈ prune best1 T1 := mem_prune.2 ⟨hm, hbd⟩
    obtain ⟨b'', hb'', hm''⟩ := dedupMin_dom
      (T := (prune best1 T1).flatMap (fun p => (stepI ts c p.1).map (fun j => (j, p.2)))) (y := (i, b'))
      (List.mem_flatMap.2 ⟨(i0, b'), hm2, List.mem_map.2 ⟨i, hi, rfl⟩⟩)
    exact ⟨b'', by simp at hb''; omega, hm''⟩

theorem upd_none {best : Option Tag} {c k} (h : upd best c k = none) : best = none := by
  unfold upd at h
  cases c with
  | none => exact h
  | some t =>
    cases best with
    | none => rfl
    | some r =>
      obtain ⟨t0, e0⟩ := r
      simp only at h
      split at h <;> simp at h

theorem early_exit {ts s lo k best0 best1 T1} (hkn : k ≤ s.length)
    (hC : Compl ts s lo (k + 1) k best0 T1)
    (hb : ∀ b, Bound best1 b → Bound best0 b) (hO : Opt ts s lo (k + 1) best1)
    (hE : prune best1 T1 = []) (hne : best1 = none → T1 ≠ []) :
    Opt ts s lo (s.length + 1) best1 := by
  cases hb1 : best1 with
  | none => exact absurd (by rw [hb1] at hE; simpa [prune] using hE) (hne hb1)
  | some r =>
    obtain ⟨t, e0⟩ := r
    rw [hb1] at hO hb hE
    refine ⟨⟨hO.1.1, hO.1.2.1, by have := hO.1.2.2.1; simp at *; omega, hO.1.2.2.2⟩, ?_⟩
    intro r hr
    obtain ⟨h1, h2, h3, h4⟩ := hr
    by_cases hrk : r.2 < k + 1
    · exact hO.2 r ⟨h1, h2, hrk, h4⟩
    · have htk : t ≤ k := by have := hO.1.2.2.1; have := hO.1.2.1; simp at *; omega
      by_cases hrt : r.1 ≤ t
      · exfalso
        have hm := (Sb_acc ts s r.1 r.2).2 h4
        rw [Sb_split (b := r.1) (k := k) (e := r.2) (by omega) (by omega)] at hm
        rcases hSk : Sb ts s r.1 k with _ | ⟨i, S⟩
        · rw [hSk, runS_nil] at hm; simp at hm
        · have hiS : i ∈ Sb ts s r.1 k := by rw [hSk]; simp
          obtain ⟨b', hb', hmem⟩ := hC r.1 h1 (by omega) (hb _ (by simpa [Bound] using hrt)) i hiS
          have : (i, b') ∈ prune (some (t, e0)) T1 :=
            mem_prune.2 ⟨hmem, by simp only [Bound]; omega⟩
          rw [hE] at this; simp at this
      · exact ⟨by omega, fun h => by omega⟩

theorem T1_nonempty {ts : List Tok} {T : List Tag} {k : Nat} :
    dedupMin (T ++ (clo ts 0).map (fun i => (i, k))) ≠ [] := by
  intro h
  obtain ⟨b, _, hm⟩ := dedupMin_dom (T := T ++ (clo ts 0).map (fun i => (i, k))) (y := (0, k))
    (List.mem_append_right _ (List.mem_map.2 ⟨0, clo_self ts 0, rfl⟩))
  rw [h] at hm; simp at hm

theorem findLoop_ok (ts : List Tok) (s : List Char) (lo : Nat) :
    ∀ (rest : List Char) (T : List Tag) (k : Nat) (best : Option Tag), rest = s.drop k →
      k ≤ s.length → lo ≤ k → Sound ts s lo k T → Compl ts s lo k k best T →
      Opt ts s lo k best → Opt ts s lo (s.length + 1) (findLoop ts rest T k best) := by
  intro rest
  induction rest with
  | nil =>
    intro T k best hr hkn hlo hS hC hO
    have hk : k = s.length := by
      have := congrArg List.length hr
      simp at this; omega
    have hT : (Sound ts s lo k (if best.isNone then dedupMin (T ++ (clo ts 0).map (fun i => (i, k))) else T)) ∧
        Compl ts s lo (k + 1) k best (if best.isNone then dedupMin (T ++ (clo ts 0).map (fun i => (i, k))) else T) := by
      cases best with
      | none => simpa using inject_none hlo hS hC
      | some r => simpa using ⟨hS, inject_some hO hC⟩
    simp only [findLoop]
    rw [← hk]
    exact Opt_upd hT.1 hT.2 hO
  | cons c cs ih =>
    intro T k best hr hkn hlo hS hC hO
    have hT : (Sound ts s lo k (if best.isNone then dedupMin (T ++ (clo ts 0).map (fun i => (i, k))) else T)) ∧
        Compl ts s lo (k + 1) k best (if best.isNone then dedupMin (T ++ (clo ts 0).map (fun i => (i, k))) else T) := by
      cases best with
      | none => simpa using inject_none hlo hS hC
      | some r => simpa using ⟨hS, inject_some hO hC⟩
    generalize hT1 : (if best.isNone then dedupMin (T ++ (clo ts 0).map (fun i => (i, k))) else T) = T1 at hT
    have hO1 := Opt_upd hT.1 hT.2 hO
    generalize hb1 : upd best (candTag ts.length T1) k = best1 at hO1
    have hbm : ∀ b, Bound best1 b → Bound best b := fun b h => Bound_upd (hb1 ▸ h)
    have hcs : s.drop (k + 1) = cs := drop_succ_of_cons hr.symm
    have hkn' : k + 1 ≤ s.length := by
      have := congrArg List.length hr; simp at this; omega
    simp only [findLoop]
    rw [hT1, hb1]
    by_cases hE : (prune best1 T1).isEmpty = true
    · simp only [hE, ite_true]
      refine early_exit (by omega) hT.2 hbm hO1 (List.isEmpty_iff.1 hE) ?_
      intro hnone
      have hbn : best = none := upd_none (hb1.trans hnone)
      subst hbn
      simp at hT1
      rw [← hT1]
      exact T1_nonempty
    · simp only [hE, Bool.false_eq_true, ite_false]
      obtain ⟨h1, h2⟩ := step_inv hr.symm hT.1 hT.2 hbm
      exact ih _ (k + 1) best1 hcs.symm hkn' (by omega) h1 h2 hO1

theorem find_ok (ts : List Tok) (s : List Char) (lo : Nat) :
    fastFind ts s lo = specFind ts s lo := by
  unfold fastFind specFind
  by_cases hlo : lo ≤ s.length
  · simp only [hlo, ↓reduceIte]
    have h1 := findLoop_ok ts s lo (s.drop lo) [] lo none rfl hlo (Nat.le_refl _)
      (by simp [Sound]) (by intro b h1 h2; omega)
      (by intro r hr; have := hr.1; have := hr.2.1; have := hr.2.2.1; omega)
    have h2 := specFindAux_opt ts s (s.length + 1 - lo) lo (by omega)
    exact Opt_unique h1 h2
  · simp only [hlo, ↓reduceIte]
    have : s.length + 1 - lo = 0 := by omega
    rw [this]
    rfl

end Glob
