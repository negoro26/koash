namespace Fusion.Late

variable {α β κ : Type}

def sortBy (le : κ → κ → Bool) (k : α → κ) (xs : List α) : List α :=
  xs.mergeSort fun a b => le (k a) (k b)

def firstN (n : Nat) (xs : List α) : List α := xs.take n
def lastN (n : Nat) (xs : List α) : List α := xs.drop (xs.length - n)
def skipN (n : Nat) (xs : List α) : List α := xs.drop n

inductive Op (α : Type) where
  | filter (p : α → Bool)
  | sort (cmp : α → α → Bool)
  | first (n : Nat)
  | last (n : Nat)
  | skip (n : Nat)
  | reverse

def Op.run : Op α → List α → List α
  | .filter p, xs => xs.filter p
  | .sort cmp, xs => xs.mergeSort cmp
  | .first n, xs => firstN n xs
  | .last n, xs => lastN n xs
  | .skip n, xs => skipN n xs
  | .reverse, xs => xs.reverse

def runAll (os : List (Op α)) (xs : List α) : List α :=
  os.foldl (fun ys o => o.run ys) xs

inductive Reads (f : β → α) : Op α → Op β → Prop
  | filter (p : α → Bool) (p' : β → Bool) : (∀ b, p (f b) = p' b) → Reads f (.filter p) (.filter p')
  | sort (cmp : α → α → Bool) (cmp' : β → β → Bool) :
      (∀ a b, cmp (f a) (f b) = cmp' a b) → Reads f (.sort cmp) (.sort cmp')
  | first (n : Nat) : Reads f (.first n) (.first n)
  | last (n : Nat) : Reads f (.last n) (.last n)
  | skip (n : Nat) : Reads f (.skip n) (.skip n)
  | reverse : Reads f .reverse .reverse

inductive ReadsAll (f : β → α) : List (Op α) → List (Op β) → Prop
  | nil : ReadsAll f [] []
  | cons {o o' os os'} : Reads f o o' → ReadsAll f os os' → ReadsAll f (o :: os) (o' :: os')

theorem filter_map_late (f : β → α) (p : α → Bool) (p' : β → Bool) (hp : ∀ b, p (f b) = p' b)
    (xs : List β) : (xs.map f).filter p = (xs.filter p').map f := by
  rw [List.filter_map]
  congr 1
  exact List.filter_congr fun b _ => hp b

theorem sort_map_late (f : β → α) (cmp : α → α → Bool) (cmp' : β → β → Bool)
    (hc : ∀ a b, cmp (f a) (f b) = cmp' a b) (xs : List β) :
    (xs.map f).mergeSort cmp = (xs.mergeSort cmp').map f :=
  (List.map_mergeSort fun a _ b _ => (hc a b).symm).symm

theorem sortBy_map (f : β → α) (k : α → κ) (k' : β → κ) (le : κ → κ → Bool)
    (hk : ∀ b, k (f b) = k' b) (xs : List β) :
    sortBy le k (xs.map f) = (sortBy le k' xs).map f :=
  sort_map_late f _ _ (fun a b => by simp [hk]) xs

theorem firstN_map (f : β → α) (n : Nat) (xs : List β) :
    firstN n (xs.map f) = (firstN n xs).map f := by
  simp [firstN, List.map_take]

theorem lastN_map (f : β → α) (n : Nat) (xs : List β) :
    lastN n (xs.map f) = (lastN n xs).map f := by
  simp [lastN, List.map_drop]

theorem skipN_map (f : β → α) (n : Nat) (xs : List β) :
    skipN n (xs.map f) = (skipN n xs).map f := by
  simp [skipN, List.map_drop]

theorem run_map {f : β → α} {o : Op α} {o' : Op β} (h : Reads f o o') (xs : List β) :
    o.run (xs.map f) = (o'.run xs).map f := by
  cases h with
  | filter p p' hp => exact filter_map_late f p p' hp xs
  | sort cmp cmp' hc => exact sort_map_late f cmp cmp' hc xs
  | first n => exact firstN_map f n xs
  | last n => exact lastN_map f n xs
  | skip n => exact skipN_map f n xs
  | reverse => simp [Op.run, List.map_reverse]

theorem runAll_map {f : β → α} {os : List (Op α)} {os' : List (Op β)}
    (h : ReadsAll f os os') (xs : List β) :
    runAll os (xs.map f) = (runAll os' xs).map f := by
  induction h generalizing xs with
  | nil => rfl
  | cons ho _ ih =>
    simp only [runAll, List.foldl_cons] at ih ⊢
    rw [run_map ho xs]
    exact ih _

theorem length_runAll_first_le (os : List (Op α)) (n : Nat) (xs : List α) :
    (runAll (os ++ [.first n]) xs).length ≤ n := by
  simp only [runAll, List.foldl_append, List.foldl_cons, List.foldl_nil, Op.run, firstN,
    List.length_take]
  omega

theorem length_runAll_last_le (os : List (Op α)) (n : Nat) (xs : List α) :
    (runAll (os ++ [.last n]) xs).length ≤ n := by
  simp only [runAll, List.foldl_append, List.foldl_cons, List.foldl_nil, Op.run, lastN,
    List.length_drop]
  omega

section Laws

variable (f : β → α) (p : α → Bool) (p' : β → Bool) (k : α → κ) (k' : β → κ)
  (le : κ → κ → Bool) (hp : ∀ b, p (f b) = p' b) (hk : ∀ b, k (f b) = k' b)
include hp hk

theorem late_first_sort_filter (n : Nat) (xs : List β) :
    firstN n (sortBy le k ((xs.map f).filter p)) =
      (firstN n (sortBy le k' (xs.filter p'))).map f := by
  rw [filter_map_late f p p' hp, sortBy_map f k k' le hk, firstN_map]

theorem late_last_sort_filter (n : Nat) (xs : List β) :
    lastN n (sortBy le k ((xs.map f).filter p)) =
      (lastN n (sortBy le k' (xs.filter p'))).map f := by
  rw [filter_map_late f p p' hp, sortBy_map f k k' le hk, lastN_map]

theorem late_skip_sort_filter (n : Nat) (xs : List β) :
    skipN n (sortBy le k ((xs.map f).filter p)) =
      (skipN n (sortBy le k' (xs.filter p'))).map f := by
  rw [filter_map_late f p p' hp, sortBy_map f k k' le hk, skipN_map]

end Laws

section Unsorted

variable (f : β → α) (p : α → Bool) (p' : β → Bool) (hp : ∀ b, p (f b) = p' b)
include hp

theorem late_first_filter (n : Nat) (xs : List β) :
    firstN n ((xs.map f).filter p) = (firstN n (xs.filter p')).map f := by
  rw [filter_map_late f p p' hp, firstN_map]

theorem late_last_filter (n : Nat) (xs : List β) :
    lastN n ((xs.map f).filter p) = (lastN n (xs.filter p')).map f := by
  rw [filter_map_late f p p' hp, lastN_map]

theorem late_skip_filter (n : Nat) (xs : List β) :
    skipN n ((xs.map f).filter p) = (skipN n (xs.filter p')).map f := by
  rw [filter_map_late f p p' hp, skipN_map]

end Unsorted

end Fusion.Late

#print axioms Fusion.Late.late_first_sort_filter
#print axioms Fusion.Late.late_last_sort_filter
#print axioms Fusion.Late.late_skip_sort_filter
#print axioms Fusion.Late.late_first_filter
#print axioms Fusion.Late.late_last_filter
#print axioms Fusion.Late.late_skip_filter
#print axioms Fusion.Late.runAll_map
#print axioms Fusion.Late.length_runAll_first_le
#print axioms Fusion.Late.length_runAll_last_le
