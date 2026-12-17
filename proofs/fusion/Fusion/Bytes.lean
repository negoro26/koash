import Fusion.Basic

namespace Fusion

abbrev Byte := UInt8

def nl : Byte := 10
def cr : Byte := 13

def splitNL : List Byte → List (List Byte)
  | [] => [[]]
  | b :: bs =>
    match splitNL bs with
    | [] => [[b]]
    | l :: ls => if b = nl then [] :: l :: ls else (b :: l) :: ls

def body (bs : List Byte) : List Byte := if bs.getLast? = some nl then bs.dropLast else bs

def rawLines (bs : List Byte) : List (List Byte) := if bs = [] then [] else splitNL (body bs)

def stripCR (l : List Byte) : List Byte := if l.getLast? = some cr then l.dropLast else l

def lines (bs : List Byte) : List (List Byte) := (rawLines bs).map stripCR

def NlTerminated (pre : List Byte) : Prop := pre = [] ∨ ∃ p, pre = p ++ [nl]

theorem splitNL_ne_nil (bs : List Byte) : splitNL bs ≠ [] := by
  cases bs with
  | nil => simp [splitNL]
  | cons b bs =>
    simp only [splitNL]
    split <;> simp_all <;> split <;> simp

theorem splitNL_cons_ne (b : Byte) (bs : List Byte) (hb : b ≠ nl) :
    ∃ l ls, splitNL bs = l :: ls ∧ splitNL (b :: bs) = (b :: l) :: ls := by
  have hne := splitNL_ne_nil bs
  cases hs : splitNL bs with
  | nil => exact absurd hs hne
  | cons l ls => exact ⟨l, ls, rfl, by simp [splitNL, hs, hb]⟩

theorem splitNL_append (p q : List Byte) : splitNL (p ++ nl :: q) = splitNL p ++ splitNL q := by
  induction p with
  | nil =>
    have hne := splitNL_ne_nil q
    cases hs : splitNL q with
    | nil => exact absurd hs hne
    | cons l ls => simp [splitNL, hs]
  | cons b p ih =>
    by_cases hb : b = nl
    · subst hb
      simp only [List.cons_append, splitNL, ih]
      have hne := splitNL_ne_nil p
      cases hp : splitNL p with
      | nil => exact absurd hp hne
      | cons l ls => simp
    · obtain ⟨l, ls, h1, h2⟩ := splitNL_cons_ne b p hb
      obtain ⟨l1, ls1, h3, h4⟩ := splitNL_cons_ne b (p ++ nl :: q) hb
      rw [ih, h1] at h3
      simp only [List.cons_append, List.cons.injEq] at h3
      obtain ⟨rfl, rfl⟩ := h3
      rw [List.cons_append, h4, h2]
      simp

theorem length_splitNL (bs : List Byte) : (splitNL bs).length = bs.count nl + 1 := by
  induction bs with
  | nil => simp [splitNL]
  | cons b bs ih =>
    have hne := splitNL_ne_nil bs
    cases hs : splitNL bs with
    | nil => exact absurd hs hne
    | cons l ls =>
      rw [hs] at ih
      by_cases hb : b = nl
      · subst hb; simp [splitNL, hs, ih]
      · simp only [splitNL, hs, hb, ite_false, List.count_cons, List.length_cons]
        simp at ih
        simp [hb]
        omega

theorem body_append (pre suf : List Byte) (h : suf ≠ []) : body (pre ++ suf) = pre ++ body suf := by
  unfold body
  have : (pre ++ suf).getLast? = suf.getLast? := by
    simp [List.getLast?_append]
    cases hs : suf.getLast? with
    | none => simp_all
    | some a => simp
  rw [this]
  split
  · simp [List.dropLast_append_of_ne_nil, h]
  · rfl

theorem body_terminated (p : List Byte) : body (p ++ [nl]) = p := by
  simp [body]

theorem rawLines_terminated (p : List Byte) : rawLines (p ++ [nl]) = splitNL p := by
  simp [rawLines, body_terminated]

theorem rawLines_append (pre suf : List Byte) (h : NlTerminated pre) :
    rawLines (pre ++ suf) = rawLines pre ++ rawLines suf := by
  rcases h with rfl | ⟨p, rfl⟩
  · simp [rawLines]
  · by_cases hs : suf = []
    · subst hs; simp [rawLines]
    · have e : p ++ [nl] ++ suf = p ++ nl :: suf := by simp
      have hne : p ++ nl :: suf ≠ [] := by simp
      rw [e, rawLines_terminated]
      simp only [rawLines, hne, hs, ite_false]
      rw [show p ++ nl :: suf = p ++ [nl] ++ suf by simp, body_append _ _ hs]
      simp only [List.append_assoc, List.singleton_append]
      rw [splitNL_append]

theorem length_rawLines_terminated (p : List Byte) :
    (rawLines (p ++ [nl])).length = (p ++ [nl]).count nl := by
  simp [rawLines_terminated, length_splitNL]

theorem lines_append (pre suf : List Byte) (h : NlTerminated pre) :
    lines (pre ++ suf) = lines pre ++ lines suf := by
  simp [lines, rawLines_append pre suf h]

theorem length_lines_terminated (pre : List Byte) (h : NlTerminated pre) :
    (lines pre).length = pre.count nl := by
  rcases h with rfl | ⟨p, rfl⟩
  · simp [lines, rawLines]
  · simp [lines, length_rawLines_terminated]

end Fusion
