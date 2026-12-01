/-
  ZKPI.IndexReplay
  Unbounded Lean 4 formalization of deterministic L1 index replay, protocol revenue
  collection accounting, and exhaustive binary/range/slope payoff partitioning
  (matching `zkpi/{index.py,collect.py,binary.py,slope.py}` and `program/core/src/kpi.rs`).

  Proves:
  1. `emaFold_preserves_bounds`: folding `emaStep` over any arbitrary-length sequence of
     L1 epoch observations in `[0, MAX_VALUE]` stays in `[0, MAX_VALUE]` and inside `[floor, cap]`.
  2. `emaFold_monotone`: pointwise higher L1 observations produce a higher or equal EMA index.
  3. `collectSum_nonneg` & `collectSum_append`: exact additivity and non-negativity of L1
     protocol revenue inflows across arbitrary transaction/epoch batches.
  4. `outcome_partition_complete`: binary (1-level) and 3-bucket range (2-level) outcomes
     always map every settled value to a unique valid side `< levelCount + 1`.
  5. `slope_combo_payoff_bounded`: any 2-leg capped option combo (call spread, put spread,
     collar) has total payoff bounded by `[0, (u1 + u2) * PAYOUT]`.

  Zero external dependencies, zero `sorry`, zero custom axioms.
-/
import ZKPI.Arithmetic
import ZKPI.Kpi

namespace ZKPI.IndexReplay

open ZKPI.Arithmetic
open ZKPI.Kpi

/-! ### 1. Multi-Epoch EMA Fold & Pointwise Monotonicity -/

/-- Exact fold of `emaStep` over a chronological list of L1 epoch observations. -/
def emaFold (steps : Int) : Option Int → List Int → Option Int
  | avg?, [] => avg?
  | avg?, obs :: rest => emaFold steps (some (emaStep avg? obs steps)) rest

theorem emaFold_some_is_some (steps : Int) (a : Int) (obsList : List Int) :
    ∃ r, emaFold steps (some a) obsList = some r := by
  induction obsList generalizing a with
  | nil => exact ⟨a, rfl⟩
  | cons o rest ih => exact ih (emaStep (some a) o steps)

/-- **Theorem (`emaFold_preserves_bounds`)**: Starting from any bounded prior average (or
    `none`), folding any finite list of observations in `[0, MAX_VALUE]` produces an average
    in `[0, MAX_VALUE]`, and clamping it stays inside `[floor, cap]`. -/
theorem emaFold_preserves_bounds (steps floor cap : Int) (hs : 1 ≤ steps) (hfc : floor ≤ cap)
    (avg? : Option Int) (obsList : List Int)
    (havg : match avg? with | none => True | some a => 0 ≤ a ∧ a ≤ MAX_VALUE)
    (hobs : ∀ x ∈ obsList, 0 ≤ x ∧ x ≤ MAX_VALUE) :
    match emaFold steps avg? obsList with
    | none => obsList = []
    | some finalAvg =>
      0 ≤ finalAvg ∧ finalAvg ≤ MAX_VALUE ∧
      floor ≤ hold floor cap finalAvg ∧ hold floor cap finalAvg ≤ cap := by
  induction obsList generalizing avg? with
  | nil =>
    unfold emaFold
    cases avg? with
    | none => rfl
    | some a =>
      have ⟨hc1, hc2⟩ := hold_in_collar floor cap a hfc
      exact ⟨havg.1, havg.2, hc1, hc2⟩
  | cons o rest ih =>
    unfold emaFold
    have ho : 0 ≤ o ∧ o ≤ MAX_VALUE := hobs o (List.Mem.head _)
    have hrest : ∀ x ∈ rest, 0 ≤ x ∧ x ≤ MAX_VALUE := fun x hx => hobs x (List.Mem.tail _ hx)
    have hnext := emaStep_preserves_bounds avg? o steps hs ho havg
    have hrec := ih (some (emaStep avg? o steps)) hnext hrest
    obtain ⟨r, hr⟩ := emaFold_some_is_some steps (emaStep avg? o steps) rest
    rw [hr] at hrec ⊢
    exact hrec

/-- Monotonicity of a single `emaStep` in both `avg` and `obs`. -/
theorem emaStep_mono (a₁ a₂ o₁ o₂ steps : Int) (hs : 1 ≤ steps)
    (ha : a₁ ≤ a₂) (ho : o₁ ≤ o₂) :
    emaStep (some a₁) o₁ steps ≤ emaStep (some a₂) o₂ steps := by
  unfold emaStep
  apply divFloor_mono _ _ (steps + 1) (by omega)
  have h1 : (steps - 1) * a₁ ≤ (steps - 1) * a₂ :=
    Int.mul_le_mul_of_nonneg_left ha (by omega)
  omega

/-- Pointwise `≤` relation on equal-length observation lists. -/
def PointwiseLe : List Int → List Int → Prop
  | [], [] => True
  | x :: xs, y :: ys => x ≤ y ∧ PointwiseLe xs ys
  | _, _ => False

/-- **Theorem (`emaFold_monotone`)**: If two equal-length observation streams satisfy
    `obs₁[i] ≤ obs₂[i]` at every epoch (and `avg₁ ≤ avg₂`), the final EMA index of stream 1
    is `≤` that of stream 2. -/
theorem emaFold_monotone (steps : Int) (hs : 1 ≤ steps) (a₁ a₂ : Int) (ha : a₁ ≤ a₂)
    (xs ys : List Int) (hpw : PointwiseLe xs ys) :
    match emaFold steps (some a₁) xs, emaFold steps (some a₂) ys with
    | some r₁, some r₂ => r₁ ≤ r₂
    | _, _ => False := by
  induction xs generalizing ys a₁ a₂ with
  | nil =>
    cases ys with
    | nil =>
      unfold emaFold
      exact ha
    | cons _ _ =>
      unfold PointwiseLe at hpw
      exact hpw.elim
  | cons x xt ih =>
    cases ys with
    | nil =>
      unfold PointwiseLe at hpw
      exact hpw.elim
    | cons y yt =>
      unfold PointwiseLe at hpw
      rcases hpw with ⟨hxy, htail⟩
      unfold emaFold
      exact ih (emaStep (some a₁) x steps) (emaStep (some a₂) y steps)
        (emaStep_mono a₁ a₂ x y steps hs ha hxy) yt htail

/-! ### 2. Exact L1 Protocol Collection Accounting (`zkpi/collect.py`) -/

def collectSum : List Int → Int
  | [] => 0
  | x :: xs => x + collectSum xs

/-- **Theorem (`collectSum_nonneg`)**: A collection over non-negative L1 inflows is always `≥ 0`. -/
theorem collectSum_nonneg (xs : List Int) (h : ∀ x ∈ xs, 0 ≤ x) :
    0 ≤ collectSum xs := by
  induction xs with
  | nil => unfold collectSum; omega
  | cons x xt ih =>
    unfold collectSum
    have hx := h x (List.Mem.head _)
    have hrest := ih (fun y hy => h y (List.Mem.tail _ hy))
    omega

/-- **Theorem (`collectSum_append`)**: Splitting L1 transaction collections across slots or
    batches yields the exact same total inflow (`collectSum (a ++ b) = collectSum a + collectSum b`). -/
theorem collectSum_append (a b : List Int) :
    collectSum (a ++ b) = collectSum a + collectSum b := by
  induction a with
  | nil => unfold collectSum; simp
  | cons x xt ih =>
    simp only [List.cons_append, collectSum]
    rw [ih]
    omega

/-- **Theorem (`collectSum_monotone`)**: Pointwise larger inflows yield a larger or equal total. -/
theorem collectSum_monotone (xs ys : List Int) (hpw : PointwiseLe xs ys) :
    collectSum xs ≤ collectSum ys := by
  induction xs generalizing ys with
  | nil =>
    cases ys with
    | nil => unfold collectSum; omega
    | cons _ _ => unfold PointwiseLe at hpw; exact hpw.elim
  | cons x xt ih =>
    cases ys with
    | nil => unfold PointwiseLe at hpw; exact hpw.elim
    | cons y yt =>
      unfold PointwiseLe at hpw
      unfold collectSum
      have hrest := ih yt hpw.2
      omega

/-! ### 3. Exhaustive Outcome Partition & 2-Leg Option Combo Bounds -/

/-- Exact binary / 3-bucket outcome function matching `kpi::outcome`. -/
def contractOutcome (val l0 l1 : Int) (levelCount : Nat) : Nat :=
  (if l0 ≤ val then 1 else 0) + (if levelCount = 2 ∧ l1 ≤ val then 1 else 0)

/-- **Theorem (`outcome_partition_complete`)**:
    1. Binary (`levelCount = 1`): outcome is `0` iff `val < l0`, and `1` iff `l0 ≤ val`.
    2. 3-Bucket Range (`levelCount = 2`, `l0 < l1`): outcome is `0` iff `val < l0`,
       `1` iff `l0 ≤ val < l1`, and `2` iff `l1 ≤ val`.
    In every case `outcome < levelCount + 1` (exhaustive and mutually exclusive). -/
theorem outcome_partition_complete (val l0 l1 : Int) (hl01 : l0 < l1) :
    (contractOutcome val l0 l1 1 < 2 ∧
     (contractOutcome val l0 l1 1 = 0 ↔ val < l0) ∧
     (contractOutcome val l0 l1 1 = 1 ↔ l0 ≤ val)) ∧
    (contractOutcome val l0 l1 2 < 3 ∧
     (contractOutcome val l0 l1 2 = 0 ↔ val < l0) ∧
     (contractOutcome val l0 l1 2 = 1 ↔ l0 ≤ val ∧ val < l1) ∧
     (contractOutcome val l0 l1 2 = 2 ↔ l1 ≤ val)) := by
  unfold contractOutcome
  refine ⟨⟨?_, ?_, ?_⟩, ⟨?_, ?_, ?_, ?_⟩⟩
  · split <;> split <;> omega
  · split <;> split <;> omega
  · split <;> split <;> omega
  · split <;> split <;> omega
  · split <;> split <;> omega
  · split <;> split <;> omega
  · split <;> split <;> omega

/-- **Theorem (`slope_combo_payoff_bounded`)**: Any 2-leg option combo built from capped
    slope contracts (`u1 ≥ 1`, `u2 ≥ 1`, `lo1 < hi1`, `lo2 < hi2`, each leg on side `0` or `1`)
    has total taker payout in `[0, (u1 + u2) * PAYOUT]`. -/
theorem slope_combo_payoff_bounded (u1 u2 val lo1 hi1 lo2 hi2 : Int) (side1 side2 : Bool)
    (hu1 : 1 ≤ u1) (hu2 : 1 ≤ u2) (h1 : lo1 < hi1) (h2 : lo2 < hi2) :
    let sp1 := slopeSplit u1 val lo1 hi1
    let sp2 := slopeSplit u2 val lo2 hi2
    let p1 := if side1 then sp1.high else sp1.low
    let p2 := if side2 then sp2.high else sp2.low
    0 ≤ p1 + p2 ∧ p1 + p2 ≤ (u1 + u2) * PAYOUT := by
  have ⟨hs1, hh1, hl1⟩ := slopeSplit_exact_conservation u1 val lo1 hi1 hu1 h1
  have ⟨hs2, hh2, hl2⟩ := slopeSplit_exact_conservation u2 val lo2 hi2 hu2 h2
  have hmul : (u1 + u2) * PAYOUT = u1 * PAYOUT + u2 * PAYOUT := Int.add_mul u1 u2 PAYOUT
  dsimp only
  cases side1 <;> cases side2 <;> simp only [↓reduceIte, Bool.false_eq_true] <;> omega

end ZKPI.IndexReplay
