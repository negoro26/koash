import Glob.Nfa

namespace Glob

abbrev Tag := Nat × Nat

def insMin (x : Tag) : List Tag → List Tag
  | [] => [x]
  | y :: ys => if y.1 == x.1 then (if x.2 < y.2 then x else y) :: ys else y :: insMin x ys

def dedupMin (T : List Tag) : List Tag := T.foldl (fun acc x => insMin x acc) []

theorem insMin_sub {x z : Tag} {L : List Tag} (h : z ∈ insMin x L) : z = x ∨ z ∈ L := by
  induction L with
  | nil => simpa [insMin] using h
  | cons y ys ih =>
    unfold insMin at h
    split at h
    · split at h
      · simp at h; rcases h with rfl | h; exact .inl rfl; exact .inr (by simp [h])
      · simp at h; rcases h with rfl | h; exact .inr (by simp); exact .inr (by simp [h])
    · simp at h
      rcases h with rfl | h
      · exact .inr (by simp)
      · rcases ih h with rfl | h
        · exact .inl rfl
        · exact .inr (by simp [h])

theorem insMin_dom_old {x : Tag} {L : List Tag} {y : Tag} (h : y ∈ L) :
    ∃ b ≤ y.2, (y.1, b) ∈ insMin x L := by
  induction L with
  | nil => simp at h
  | cons z zs ih =>
    unfold insMin
    split
    · rename_i hz
      rcases List.mem_cons.1 h with rfl | h
      · split
        · rename_i hlt
          simp at hz
          refine ⟨x.2, by omega, ?_⟩
          have : x = (y.1, x.2) := by ext <;> simp [hz]
          simp [← this]
        · exact ⟨y.2, Nat.le_refl _, by simp⟩
      · exact ⟨y.2, Nat.le_refl _, by simp [h]⟩
    · rcases List.mem_cons.1 h with rfl | h
      · exact ⟨y.2, Nat.le_refl _, by simp⟩
      · obtain ⟨b, hb, hm⟩ := ih h
        exact ⟨b, hb, by simp [hm]⟩

theorem insMin_dom_new (x : Tag) (L : List Tag) : ∃ b ≤ x.2, (x.1, b) ∈ insMin x L := by
  induction L with
  | nil => exact ⟨x.2, Nat.le_refl _, by simp [insMin]⟩
  | cons z zs ih =>
    unfold insMin
    split
    · rename_i hz
      simp at hz
      split
      · exact ⟨x.2, Nat.le_refl _, by simp⟩
      · rename_i hlt
        refine ⟨z.2, by omega, ?_⟩
        have : z = (x.1, z.2) := by ext <;> simp [hz]
        simp [← this]
    · obtain ⟨b, hb, hm⟩ := ih
      exact ⟨b, hb, by simp [hm]⟩

theorem foldl_sub {T acc : List Tag} {z : Tag}
    (h : z ∈ T.foldl (fun acc x => insMin x acc) acc) : z ∈ acc ∨ z ∈ T := by
  induction T generalizing acc with
  | nil => simpa using h
  | cons x T ih =>
    rw [List.foldl_cons] at h
    rcases ih h with h | h
    · rcases insMin_sub h with rfl | h
      · exact .inr (by simp)
      · exact .inl h
    · exact .inr (by simp [h])

theorem foldl_dom {T acc : List Tag} {y : Tag} (h : y ∈ acc ∨ y ∈ T) :
    ∃ b ≤ y.2, (y.1, b) ∈ T.foldl (fun acc x => insMin x acc) acc := by
  induction T generalizing acc y with
  | nil => rcases h with h | h; exact ⟨y.2, Nat.le_refl _, by simpa using h⟩; simp at h
  | cons x T ih =>
    rw [List.foldl_cons]
    rcases h with h | h
    · obtain ⟨b, hb, hm⟩ := insMin_dom_old (x := x) h
      obtain ⟨b', hb', hm'⟩ := ih (acc := insMin x acc) (y := (y.1, b)) (.inl hm)
      exact ⟨b', by simp at hb'; omega, hm'⟩
    · rcases List.mem_cons.1 h with rfl | h
      · obtain ⟨b, hb, hm⟩ := insMin_dom_new y acc
        obtain ⟨b', hb', hm'⟩ := ih (acc := insMin y acc) (y := (y.1, b)) (.inl hm)
        exact ⟨b', by simp at hb'; omega, hm'⟩
      · exact ih (.inr h)

theorem dedupMin_sub {T : List Tag} {z : Tag} (h : z ∈ dedupMin T) : z ∈ T := by
  rcases foldl_sub h with h | h
  · simp at h
  · exact h

theorem dedupMin_dom {T : List Tag} {y : Tag} (h : y ∈ T) :
    ∃ b ≤ y.2, (y.1, b) ∈ dedupMin T := foldl_dom (.inr h)

end Glob
