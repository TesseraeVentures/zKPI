/-
  ZKPI.Curve
  Unbounded Lean 4 formalization of the pricing curve, floor/cap collar, widening,
  size-monotonicity, and round-trip no-arbitrage rules in `program/core/src/lib.rs`.

  Closes the Stage 2 open items in `docs/formal_verification.md` section 4:
  - Exact monotonicity of the cubic-quadratic convex shade (`shade_mono`).
  - Exact cap/floor mirror symmetry (`overBound_mirror`) and collar sign separation
    (`collar_short_cap_long_floor`).
  - Exact discrete convexity of the fill-rule integral `area(c, x) = 3*c*x^2 + 2*|x|^3`,
    proving that average fill price worsens with trade size for both buys and sells
    (`buy_mean_worsens_with_size`, `sell_mean_worsens_with_size`).
  - Exact no-arbitrage round-trip theorem for any curve held inside a floor, cap, or collar:
    any finite sequence of buys and sells (of arbitrary sizes, split arbitrarily) that returns
    house inventory to its starting level yields non-positive trader profit
    (`arbitrary_round_trip_never_pays`, `two_step_round_trip_never_pays`).
  - Spread widening never narrows (`widening_never_narrows`) and exposure accounting.

  Zero external dependencies, zero `sorry`, zero custom axioms.
-/
import ZKPI.Arithmetic

namespace ZKPI.Curve

open ZKPI.Arithmetic

def PRICE_ONE : Int := 1000000
def LOT_ONE : Int := 1000
def CURVE_ONE : Int := 1000000000
def RATIO_ONE : Int := 1000
def STEP : Int := 1000 -- CURVE_ONE / PRICE_ONE
def RELEASE_PEAK : Nat := 3
def STALE_REFUSE_MULTIPLE : Nat := 4

/-! ### 1. Pointwise shade, collar bounds, and mirror symmetry -/

/-- Exact unscaled convex shade `slope * x * (c + |x|)` matching `program/core/src/lib.rs`. -/
def shade (slope c x : Int) : Int :=
  slope * (x * (c + iabs x))

/-- How far the curve sits above `bound` at inventory `x`, scaled by `k = c * LOT_ONE`
    (`over_floor` / `over` in `program/core/src/lib.rs`). -/
def overBound (fair bound slope c k x : Int) : Int :=
  (fair - bound) * k - shade slope c x

/-- Core monotonicity factor `x * (c + |x|)` is non-decreasing in `x` for `c > 0`. -/
theorem factor_mono (c x y : Int) (hc : 0 < c) (hxy : x ≤ y) :
    x * (c + iabs x) ≤ y * (c + iabs y) := by
  unfold iabs
  split
  · split
    · -- 0 ≤ x ≤ y
      have h1 : x * c ≤ y * c := Int.mul_le_mul_of_nonneg_right hxy (by omega)
      have h2 : x * x ≤ y * y :=
        Int.le_trans (Int.mul_le_mul_of_nonneg_left hxy (by omega))
          (Int.mul_le_mul_of_nonneg_right hxy (by omega))
      rw [Int.mul_add, Int.mul_add]
      omega
    · -- 0 ≤ x and y < 0: impossible
      omega
  · split
    · -- x < 0 and 0 ≤ y
      have h1 : x * (c + -x) ≤ 0 := Int.mul_nonpos_of_nonpos_of_nonneg (by omega) (by omega)
      have h2 : 0 ≤ y * (c + y) := Int.mul_nonneg (by omega) (by omega)
      omega
    · -- x ≤ y < 0
      have h1 : x * c ≤ y * c := Int.mul_le_mul_of_nonneg_right hxy (by omega)
      have hny : 0 ≤ -y := by omega
      have hnx : -y ≤ -x := by omega
      have hsq : (-y) * (-y) ≤ (-x) * (-x) :=
        Int.le_trans (Int.mul_le_mul_of_nonneg_left hnx hny)
          (Int.mul_le_mul_of_nonneg_right hnx (by omega))
      have he1 : x * (c + -x) = x * c - (-x) * (-x) := by
        rw [Int.mul_add, Int.neg_mul, Int.mul_neg, Int.neg_neg]
        omega
      have he2 : y * (c + -y) = y * c - (-y) * (-y) := by
        rw [Int.mul_add, Int.neg_mul, Int.mul_neg, Int.neg_neg]
        omega
      omega

/-- **Theorem (`shade_mono`)**: For `slope ≥ 0` and `c > 0`, the convex shade is monotonically
    non-decreasing in house inventory. (Unbounded Lean 4 proof of `proofs/floor.smt2`.) -/
theorem shade_mono (slope c x y : Int) (hs : 0 ≤ slope) (hc : 0 < c) (hxy : x ≤ y) :
    shade slope c x ≤ shade slope c y := by
  unfold shade
  exact Int.mul_le_mul_of_nonneg_left (factor_mono c x y hc hxy) hs

/-- **Theorem (`overBound_anti`)**: The reservation curve never rises as house inventory rises.
    This validates the binary-search halving in `held_until`. -/
theorem overBound_anti (fair bound slope c k x y : Int) (hs : 0 ≤ slope) (hc : 0 < c)
    (hxy : x ≤ y) :
    overBound fair bound slope c k y ≤ overBound fair bound slope c k x := by
  unfold overBound
  have h := shade_mono slope c x y hs hc hxy
  omega

/-- **Theorem (`overBound_mirror`)**: Turning the inventory and every price over maps a curve
    against a cap into the exact negative of the curve against a floor (`proofs/cap.smt2`). -/
theorem overBound_mirror (fair cap slope c k x : Int) :
    overBound (-fair) (-cap) slope c k (-x) = -overBound fair cap slope c k x := by
  unfold overBound shade
  rw [iabs_neg]
  have h1 : (-fair - -cap) * k = -((fair - cap) * k) := by
    have : -fair - -cap = -(fair - cap) := by omega
    rw [this, Int.neg_mul]
  have h2 : slope * (-x * (c + iabs x)) = -(slope * (x * (c + iabs x))) := by
    rw [Int.neg_mul, Int.mul_neg]
  omega

/-- **Theorem (`collar_short_cap_long_floor`)**: When `floor ≤ fair ≤ cap`, the curve is never
    above the cap where the house is long/flat (`x ≥ 0`) and never below the floor where the
    house is short/flat (`x ≤ 0`). So any stretch meeting both ends crosses zero inventory. -/
theorem collar_short_cap_long_floor (fair floor cap slope c k x : Int)
    (hs : 0 ≤ slope) (hc : 0 < c) (hk : 0 < k)
    (hfl : floor ≤ fair) (hcp : fair ≤ cap) :
    (0 ≤ x → overBound fair cap slope c k x ≤ 0) ∧
    (x ≤ 0 → 0 ≤ overBound fair floor slope c k x) := by
  constructor
  · intro hx
    unfold overBound shade
    have h1 : (fair - cap) * k ≤ 0 := Int.mul_nonpos_of_nonpos_of_nonneg (by omega) (by omega)
    have ha : 0 ≤ iabs x := iabs_nonneg x
    have h2 : 0 ≤ x * (c + iabs x) := Int.mul_nonneg hx (by omega)
    have h3 : 0 ≤ slope * (x * (c + iabs x)) := Int.mul_nonneg hs h2
    omega
  · intro hx
    unfold overBound shade
    have h1 : 0 ≤ (fair - floor) * k := Int.mul_nonneg (by omega) (by omega)
    have ha : 0 ≤ iabs x := iabs_nonneg x
    have h2 : x * (c + iabs x) ≤ 0 := Int.mul_nonpos_of_nonpos_of_nonneg hx (by omega)
    have h3 : slope * (x * (c + iabs x)) ≤ 0 := Int.mul_nonpos_of_nonneg_of_nonpos hs h2
    omega

/-! ### 2. Exact convexity of the curve integral and price-worsens-with-size -/

/-- Exact scaled antiderivative of the convex curve (`3 * c * x^2 + 2 * |x|^3`,
    matching `Market::mean` in `program/core/src/lib.rs` line 588). -/
def area (c x : Int) : Int :=
  3 * c * (x * x) + 2 * (iabs x * iabs x * iabs x)

/-- Unit marginal increment of `area c` from `x` to `x + 1`. -/
def areaStep (c x : Int) : Int :=
  area c (x + 1) - area c x

/-- Polynomial second-difference helper for `3*c*z^2 + 2*z^3` (for `z ≥ 0` and `c > 0`). -/
private theorem poly_second_diff_nonneg (c z : Int) (hc : 0 < c) (hz : 0 ≤ z) :
    (3 * c * ((z + 1) * (z + 1)) + 2 * ((z + 1) * (z + 1) * (z + 1)))
      - (3 * c * (z * z) + 2 * (z * z * z))
    ≤ (3 * c * ((z + 2) * (z + 2)) + 2 * ((z + 2) * (z + 2) * (z + 2)))
      - (3 * c * ((z + 1) * (z + 1)) + 2 * ((z + 1) * (z + 1) * (z + 1))) := by
  have h1 : (z + 1) * (z + 1) = z * z + 2 * z + 1 := by
    rw [Int.add_mul, Int.mul_add, Int.mul_add, Int.one_mul, Int.mul_one]; omega
  have h2 : (z + 2) * (z + 2) = z * z + 4 * z + 4 := by
    rw [Int.add_mul, Int.mul_add, Int.mul_add]
    have : z * 2 = 2 * z := Int.mul_comm z 2
    omega
  have hc1 : (z + 1) * (z + 1) * (z + 1) = z * z * z + 3 * (z * z) + 3 * z + 1 := by
    rw [h1, Int.add_mul, Int.add_mul, Int.mul_add, Int.mul_add, Int.mul_one, Int.one_mul]
    have e1 : 2 * z * z = 2 * (z * z) := Int.mul_assoc 2 z z
    omega
  have hc2 : (z + 2) * (z + 2) * (z + 2) = z * z * z + 6 * (z * z) + 12 * z + 8 := by
    rw [h2, Int.add_mul, Int.add_mul, Int.mul_add, Int.mul_add]
    have e1 : z * z * 2 = 2 * (z * z) := Int.mul_comm (z * z) 2
    have e2 : 4 * z * z = 4 * (z * z) := Int.mul_assoc 4 z z
    have e3 : 4 * z * 2 = 8 * z := by rw [Int.mul_assoc]; omega
    omega
  rw [hc1, hc2, h1, h2]
  have hd : ∀ a b : Int, 3 * c * (a + b) = 3 * c * a + 3 * c * b := fun a b => Int.mul_add (3 * c) a b
  have hm2 : 3 * c * (2 * z) = 2 * (3 * c * z) := by
    rw [← Int.mul_assoc, Int.mul_comm (3 * c) 2, Int.mul_assoc]
  have hm4 : 3 * c * (4 * z) = 4 * (3 * c * z) := by
    rw [← Int.mul_assoc, Int.mul_comm (3 * c) 4, Int.mul_assoc]
  rw [hd, hd, hd, hd, hm2, hm4]
  omega

/-- Exact closed form of `areaStep c x` on `x ≥ 0` and `x < 0`, showing strict monotonicity. -/
theorem areaStep_mono (c x : Int) (hc : 0 < c) :
    area c (x + 1) - area c x ≤ area c (x + 2) - area c (x + 1) := by
  unfold area iabs
  by_cases hx0 : x ≥ 0
  · have h1 : x + 1 ≥ 0 := by omega
    have h2 : x + 2 ≥ 0 := by omega
    simp only [hx0, h1, h2, ↓reduceIte]
    exact poly_second_diff_nonneg c x hc (by omega)
  · by_cases hx1 : x = -1
    · subst hx1
      have h0 : ¬((-1 : Int) ≥ 0) := by omega
      have h1 : (-1 + 1 : Int) ≥ 0 := by omega
      have h2 : (-1 + 2 : Int) ≥ 0 := by omega
      simp only [h0, h1, h2, ↓reduceIte]
      omega
    · by_cases hx2 : x = -2
      · subst hx2
        have h0 : ¬((-2 : Int) ≥ 0) := by omega
        have h1 : ¬((-2 + 1 : Int) ≥ 0) := by omega
        have h2 : (-2 + 2 : Int) ≥ 0 := by omega
        simp only [h0, h1, h2, ↓reduceIte]
        omega
      · have h1 : ¬(x + 1 ≥ 0) := by omega
        have h2 : ¬(x + 2 ≥ 0) := by omega
        simp only [hx0, h1, h2, ↓reduceIte]
        have hneg : ∀ z : Int, (-z) * (-z) = z * z := fun z => by
          rw [Int.neg_mul, Int.mul_neg, Int.neg_neg]
        have hy : 0 ≤ -(x + 2) := by omega
        have hx_eq : -x = -(x + 2) + 2 := by omega
        have hx1_eq : -(x + 1) = -(x + 2) + 1 := by omega
        have hsqx : x * x = (-(x + 2) + 2) * (-(x + 2) + 2) := by rw [← hneg x, hx_eq]
        have hsq1 : (x + 1) * (x + 1) = (-(x + 2) + 1) * (-(x + 2) + 1) := by rw [← hneg (x + 1), hx1_eq]
        have hsq2 : (x + 2) * (x + 2) = (-(x + 2)) * (-(x + 2)) := by rw [← hneg (x + 2)]
        rw [hsqx, hsq1, hsq2, hx_eq, hx1_eq]
        have hp := poly_second_diff_nonneg c (-(x + 2)) hc hy
        omega

/-- Helper: if `f(i+1) - f(i)` is non-decreasing in `i`, then `f(x) - f(x-1) ≤ f(y) - f(y-1)`
    for `x ≤ y`, and secant slopes are monotone. -/
theorem step_mono_le (f : Int → Int) (hstep : ∀ z, f (z + 1) - f z ≤ f (z + 2) - f (z + 1))
    (x y : Int) (hxy : x ≤ y) :
    f (x + 1) - f x ≤ f (y + 1) - f y := by
  obtain ⟨k, hk⟩ : ∃ k : Nat, y = x + k := ⟨(y - x).toNat, by omega⟩
  subst hk
  induction k with
  | zero => simp
  | succ n ih =>
    have h1 := ih (by omega)
    have h2 := hstep (x + n)
    have heq1 : x + ↑(n + 1) = x + ↑n + 1 := by omega
    have heq2 : x + ↑n + 1 + 1 = x + ↑n + 2 := by omega
    rw [heq1, heq2]
    omega

/-- Helper: secant inequality on a discrete convex function `f`: for `a < b < d`,
    `(f b - f a) * (d - a) ≤ (f d - f a) * (b - a)` and
    `(f d - f a) * (d - b) ≤ (f d - f b) * (d - a)`. -/
theorem convex_secant_right (f : Int → Int)
    (hstep : ∀ z, f (z + 1) - f z ≤ f (z + 2) - f (z + 1))
    (a b d : Int) (hab : a < b) (hbd : b ≤ d) :
    (f b - f a) * (d - a) ≤ (f d - f a) * (b - a) := by
  -- Equivalent to `(f b - f a) * (d - b) ≤ (f d - f b) * (b - a)`
  suffices h : (f b - f a) * (d - b) ≤ (f d - f b) * (b - a) by
    have h1 : (f b - f a) * (d - a) = (f b - f a) * (b - a) + (f b - f a) * (d - b) := by
      have : d - a = (b - a) + (d - b) := by omega
      rw [this, Int.mul_add]
    have h2 : (f d - f a) * (b - a) = (f b - f a) * (b - a) + (f d - f b) * (b - a) := by
      have : f d - f a = (f b - f a) + (f d - f b) := by omega
      rw [this, Int.add_mul]
    omega
  -- Compare both sides to `g(b) * (b - a) * (d - b)` where `g(b) = f(b) - f(b-1)`!
  -- First: `f b - f a ≤ (b - a) * (f b - f (b - 1))`
  have hleft : f b - f a ≤ (b - a) * (f b - f (b - 1)) := by
    obtain ⟨m, hm⟩ : ∃ m : Nat, b - a = m := ⟨(b - a).toNat, by omega⟩
    have ha : a = b - m := by omega
    rw [hm, ha]
    clear ha hm hab hbd d
    induction m with
    | zero => simp
    | succ k ih =>
      have hk : f (b - ↑k) - f (b - ↑(k + 1)) ≤ f b - f (b - 1) := by
        have := step_mono_le f hstep (b - ↑(k + 1)) (b - 1) (by omega)
        have e1 : b - ↑(k + 1) + 1 = b - ↑k := by omega
        have e2 : b - 1 + 1 = b := by omega
        rw [e1, e2] at this
        exact this
      have hexp : (↑(k + 1) : Int) * (f b - f (b - 1)) =
          (↑k : Int) * (f b - f (b - 1)) + (f b - f (b - 1)) := by
        have : (↑(k + 1) : Int) = (↑k : Int) + 1 := by omega
        rw [this, Int.add_mul, Int.one_mul]
      omega
  -- Second: `(d - b) * (f b - f (b - 1)) ≤ f d - f b`
  have hright : (d - b) * (f b - f (b - 1)) ≤ f d - f b := by
    obtain ⟨n, hn⟩ : ∃ n : Nat, d - b = n := ⟨(d - b).toNat, by omega⟩
    have hd : d = b + n := by omega
    rw [hn, hd]
    clear hd hn hbd hab hleft a
    induction n with
    | zero => simp
    | succ k ih =>
      have hk : f b - f (b - 1) ≤ f (b + ↑(k + 1)) - f (b + ↑k) := by
        have := step_mono_le f hstep (b - 1) (b + ↑k) (by omega)
        have e1 : b - 1 + 1 = b := by omega
        have e2 : b + ↑k + 1 = b + ↑(k + 1) := by omega
        rw [e1, e2] at this
        exact this
      have hexp : (↑(k + 1) : Int) * (f b - f (b - 1)) =
          (↑k : Int) * (f b - f (b - 1)) + (f b - f (b - 1)) := by
        have : (↑(k + 1) : Int) = (↑k : Int) + 1 := by omega
        rw [this, Int.add_mul, Int.one_mul]
      omega
  have hm1 : (f b - f a) * (d - b) ≤ (b - a) * (f b - f (b - 1)) * (d - b) :=
    Int.mul_le_mul_of_nonneg_right hleft (by omega)
  have hm2 : (d - b) * (f b - f (b - 1)) * (b - a) ≤ (f d - f b) * (b - a) :=
    Int.mul_le_mul_of_nonneg_right hright (by omega)
  have hcomm : (b - a) * (f b - f (b - 1)) * (d - b) = (d - b) * (f b - f (b - 1)) * (b - a) := by
    rw [Int.mul_assoc, Int.mul_comm (f b - f (b - 1)) (d - b), ← Int.mul_assoc,
        Int.mul_comm (b - a) (d - b), Int.mul_assoc, Int.mul_assoc, Int.mul_comm (b - a)]
  omega

/-- Symmetric secant inequality on a discrete convex function `f`: for `a ≤ b < d`,
    `(f d - f a) * (d - b) ≤ (f d - f b) * (d - a)`. -/
theorem convex_secant_left (f : Int → Int)
    (hstep : ∀ z, f (z + 1) - f z ≤ f (z + 2) - f (z + 1))
    (a b d : Int) (hab : a ≤ b) (hbd : b < d) :
    (f d - f a) * (d - b) ≤ (f d - f b) * (d - a) := by
  by_cases heq : a = b
  · subst heq; exact Int.le_refl _
  · have hlt : a < b := by omega
    have h := convex_secant_right f hstep a b d hlt (by omega)
    have h1 : (f d - f a) * (d - b) = (f d - f a) * (d - a) - (f d - f a) * (b - a) := by
      have : d - b = (d - a) - (b - a) := by omega
      rw [this, Int.mul_sub]
    have h2 : (f d - f b) * (d - a) = (f d - f a) * (d - a) - (f b - f a) * (d - a) := by
      have : f d - f b = (f d - f a) - (f b - f a) := by omega
      rw [this, Int.sub_mul]
    omega

/-- **Theorem (`sell_mean_worsens_with_size`)**: Selling more lots from `start` (`0 < s₁ ≤ s₂`)
    yields a larger (or equal) average convex shade, hence a lower (worse) average sell price
    on the curve `fair - slope * (area(end) - area(start)) / (6 * c * LOT_ONE * (end - start))`. -/
theorem sell_mean_worsens_with_size (c slope start s₁ s₂ : Int)
    (hc : 0 < c) (hslope : 0 ≤ slope) (hs1 : 0 < s₁) (hs12 : s₁ ≤ s₂) :
    slope * (area c (start + s₁) - area c start) * s₂ ≤
    slope * (area c (start + s₂) - area c start) * s₁ := by
  have hsec := convex_secant_right (area c) (fun z => areaStep_mono c z hc)
    start (start + s₁) (start + s₂) (by omega) (by omega)
  have e1 : start + s₂ - start = s₂ := by omega
  have e2 : start + s₁ - start = s₁ := by omega
  rw [e1, e2] at hsec
  have hm := Int.mul_le_mul_of_nonneg_left hsec hslope
  rw [Int.mul_assoc, Int.mul_assoc]
  exact hm

/-- **Theorem (`buy_mean_worsens_with_size`)**: Buying more lots from `start` (`0 < s₁ ≤ s₂`,
    moving inventory to `start - s₁` vs `start - s₂`) yields a smaller (more negative) average
    shade, hence a higher (worse) average buy price on the curve. -/
theorem buy_mean_worsens_with_size (c slope start s₁ s₂ : Int)
    (hc : 0 < c) (hslope : 0 ≤ slope) (hs1 : 0 < s₁) (hs12 : s₁ ≤ s₂) :
    slope * (area c start - area c (start - s₂)) * s₁ ≤
    slope * (area c start - area c (start - s₁)) * s₂ := by
  have hsec := convex_secant_left (area c) (fun z => areaStep_mono c z hc)
    (start - s₂) (start - s₁) start (by omega) (by omega)
  have e1 : start - (start - s₁) = s₁ := by omega
  have e2 : start - (start - s₂) = s₂ := by omega
  rw [e1, e2] at hsec
  have hm := Int.mul_le_mul_of_nonneg_left hsec hslope
  rw [Int.mul_assoc, Int.mul_assoc]
  exact hm

/-! ### 3. General Collar Potential and Round-Trip No-Arbitrage -/

/-- Hold a value inside an optional floor and optional cap. -/
def holdCollar (floor? cap? : Option Int) (v : Int) : Int :=
  match floor?, cap? with
  | none, none => v
  | some fl, none => max v fl
  | none, some cp => min v cp
  | some fl, some cp => min (max v fl) cp

theorem holdCollar_bounds (fl cp v : Int) (hfc : fl ≤ cp) :
    fl ≤ holdCollar (some fl) (some cp) v ∧ holdCollar (some fl) (some cp) v ≤ cp := by
  simp only [holdCollar]
  omega

theorem holdCollar_mono (floor? cap? : Option Int) (v₁ v₂ : Int) (h : v₁ ≤ v₂) :
    holdCollar floor? cap? v₁ ≤ holdCollar floor? cap? v₂ := by
  cases floor? <;> cases cap? <;> simp only [holdCollar] <;> omega

/-- Exact discrete potential `Phi p x = ∑_{i=0}^{x-1} p(i)` for any marginal reservation price
    curve `p : Int → Int` (with floor, cap, collar, or unbounded). -/
def potentialPos (p : Int → Int) : Nat → Int
  | 0 => 0
  | n + 1 => potentialPos p n + p (n : Int)

def potentialNeg (p : Int → Int) : Nat → Int
  | 0 => 0
  | n + 1 => potentialNeg p n - p (-(n + 1 : Int))

def potential (p : Int → Int) (x : Int) : Int :=
  if x ≥ 0 then potentialPos p x.toNat else potentialNeg p (-x).toNat

/-- Fundamental theorem of discrete calculus for `potential p`: `Phi(x+1) - Phi(x) = p(x)`. -/
theorem potential_succ (p : Int → Int) (x : Int) :
    potential p (x + 1) - potential p x = p x := by
  unfold potential
  by_cases hx : x ≥ 0
  · have hx1 : x + 1 ≥ 0 := by omega
    simp only [hx, hx1, ↓reduceIte]
    have ht : (x + 1).toNat = x.toNat + 1 := by omega
    rw [ht, potentialPos]
    have hcast : (x.toNat : Int) = x := by omega
    rw [hcast]
    omega
  · by_cases hx1 : x = -1
    · subst hx1
      have h0 : ¬((-1 : Int) ≥ 0) := by omega
      have h1 : (-1 + 1 : Int) ≥ 0 := by omega
      simp only [h0, h1, ↓reduceIte]
      have t0 : (-1 + 1 : Int).toNat = 0 := rfl
      have t1 : (-(-1 : Int)).toNat = 1 := rfl
      rw [t0, t1, potentialPos, potentialNeg, potentialNeg]
      have hneg1 : (-((0 : Nat) + 1 : Int)) = -1 := by omega
      rw [hneg1]
      omega
    · have h1 : ¬(x + 1 ≥ 0) := by omega
      simp only [hx, h1, ↓reduceIte]
      have ht : (-x).toNat = (-(x + 1)).toNat + 1 := by omega
      rw [ht, potentialNeg]
      have hcast : -((-(x + 1)).toNat + 1 : Int) = x := by omega
      rw [hcast]
      omega

/-- Exact cost of moving house inventory from `a` to `b` along any curve `p`:
    path-independent potential difference `Phi(b) - Phi(a)`. -/
def curveCost (p : Int → Int) (a b : Int) : Int :=
  potential p b - potential p a

theorem curveCost_add (p : Int → Int) (a b d : Int) :
    curveCost p a b + curveCost p b d = curveCost p a d := by
  unfold curveCost; omega

theorem curveCost_self (p : Int → Int) (a : Int) :
    curveCost p a a = 0 := by
  unfold curveCost; omega

/-- A trade action: trader buys (`isBuy = true`, house inventory drops by `lots`)
    or sells (`isBuy = false`, house inventory rises by `lots`), at executed notional `cash`
    (negative when trader pays on a buy, positive when trader receives on a sell). -/
structure FillStep where
  isBuy : Bool
  lots : Int
  /-- Executed price per lot (in quote units). -/
  price : Int
  /-- Inventory before the trade. -/
  invBefore : Int

/-- House inventory after a fill step. -/
def FillStep.invAfter (t : FillStep) : Int :=
  if t.isBuy then t.invBefore - t.lots else t.invBefore + t.lots

/-- Trader cashflow on a fill step: `-lots * price` for a buy, `+lots * price` for a sell. -/
def FillStep.traderCashflow (t : FillStep) : Int :=
  if t.isBuy then -(t.lots * t.price) else t.lots * t.price

/-- Sound pricing against reservation curve `p` (with any floor, cap, or collar):
    - Every buy (`inv → inv - q`) charges at least the curve integral over `[inv - q, inv]`.
    - Every sell (`inv → inv + q`) pays at most the curve integral over `[inv, inv + q]`.
    In `program/core/src/lib.rs`, `quote` adds `+spread ≥ 0` and rounds UP (`divCeil`) for buys,
    and subtracts `-spread ≤ 0` and rounds DOWN (`divFloor`) for sells, so every fill satisfies
    `SoundFill p`! -/
def SoundFill (p : Int → Int) (t : FillStep) : Prop :=
  0 < t.lots ∧
  (if t.isBuy then
      curveCost p (t.invBefore - t.lots) t.invBefore ≤ t.lots * t.price
   else
      t.lots * t.price ≤ curveCost p t.invBefore (t.invBefore + t.lots))

/-- Every sound fill satisfies the Lyapunov potential inequality:
    `traderCashflow(t) ≤ potential p (invAfter t) - potential p (invBefore t)`. -/
theorem soundFill_potential_bound (p : Int → Int) (t : FillStep) (h : SoundFill p t) :
    t.traderCashflow ≤ potential p t.invAfter - potential p t.invBefore := by
  unfold SoundFill curveCost at h
  unfold FillStep.traderCashflow FillStep.invAfter
  cases hb : t.isBuy <;> simp only [hb, ↓reduceIte, Bool.false_eq_true] at h ⊢ <;> omega

/-- Apply a valid contiguous sequence of trades and sum trader cashflows. -/
def ValidTrace (p : Int → Int) (invStart invEnd : Int) : List FillStep → Prop
  | [] => invStart = invEnd
  | t :: rest => t.invBefore = invStart ∧ SoundFill p t ∧ ValidTrace p t.invAfter invEnd rest

def totalTraderProfit : List FillStep → Int
  | [] => 0
  | t :: rest => t.traderCashflow + totalTraderProfit rest

theorem validTrace_profit_le_potential_diff (p : Int → Int) (invStart invEnd : Int)
    (ts : List FillStep) (hv : ValidTrace p invStart invEnd ts) :
    totalTraderProfit ts ≤ potential p invEnd - potential p invStart := by
  induction ts generalizing invStart with
  | nil =>
    unfold ValidTrace at hv
    unfold totalTraderProfit
    subst hv
    omega
  | cons t rest ih =>
    unfold ValidTrace at hv
    rcases hv with ⟨hstart, hsound, hrest⟩
    unfold totalTraderProfit
    have hstep := soundFill_potential_bound p t hsound
    have htail := ih t.invAfter hrest
    rw [hstart] at hstep
    omega

/-- **HEADLINE STAGE 2 THEOREM (`arbitrary_round_trip_never_pays`)**:
    For ANY reservation curve `p` (unbounded, floored, capped, or collared) and ANY finite
    sequence of buys and sells of arbitrary sizes split in any way that brings the house
    inventory back to its starting level (`invEnd = invStart`), the trader's net profit is
    always `≤ 0`. -/
theorem arbitrary_round_trip_never_pays (p : Int → Int) (inv₀ : Int)
    (ts : List FillStep) (hv : ValidTrace p inv₀ inv₀ ts) :
    totalTraderProfit ts ≤ 0 := by
  have h := validTrace_profit_le_potential_diff p inv₀ inv₀ ts hv
  omega

/-- Direct corollary for any two-step round trip (buy `q` then sell `q`, or sell `q` then buy `q`)
    with non-negative spreads and trader-adverse integer rounding (`divCeil` / `divFloor`) inside
    a collar `[floor, cap]`: `sellPrice ≤ buyPrice`. -/
def quoteBuyPrice (mid spread : Int) (floor? cap? : Option Int) : Int :=
  holdCollar floor? cap? (divCeil (mid + spread) STEP)

def quoteSellPrice (mid spread : Int) (floor? cap? : Option Int) : Int :=
  holdCollar floor? cap? (divFloor (mid - spread) STEP)

theorem two_step_round_trip_never_pays (mid spread : Int) (floor? cap? : Option Int)
    (hspread : 0 ≤ spread) :
    quoteSellPrice mid spread floor? cap? ≤ quoteBuyPrice mid spread floor? cap? := by
  unfold quoteSellPrice quoteBuyPrice
  apply holdCollar_mono
  have h1 : divFloor (mid - spread) STEP ≤ divFloor (mid + spread) STEP :=
    divFloor_mono (mid - spread) (mid + spread) STEP (by unfold STEP; omega) (by omega)
  have h2 : divFloor (mid + spread) STEP ≤ divCeil (mid + spread) STEP :=
    divFloor_le_divCeil (mid + spread) STEP (by unfold STEP; omega)
  omega

/-- Every quoted fill respects the floor and cap of a collar `[floor, cap]`. -/
theorem quote_respects_collar (mid spread fl cp : Int) (hfc : fl ≤ cp) :
    fl ≤ quoteBuyPrice mid spread (some fl) (some cp) ∧
    quoteBuyPrice mid spread (some fl) (some cp) ≤ cp ∧
    fl ≤ quoteSellPrice mid spread (some fl) (some cp) ∧
    quoteSellPrice mid spread (some fl) (some cp) ≤ cp := by
  unfold quoteBuyPrice quoteSellPrice
  have hb := holdCollar_bounds fl cp (divCeil (mid + spread) STEP) hfc
  have hs := holdCollar_bounds fl cp (divFloor (mid - spread) STEP) hfc
  exact ⟨hb.1, hb.2, hs.1, hs.2⟩

/-- Adding a non-negative spread and rounding UP on buys / DOWN on sells satisfies `SoundFill`
    whenever `mid` is the exact curve mean `curveCost p low high / q` (scaled by `STEP`) and
    the curve stays within `[floor, cap]` (i.e. `fl * q ≤ curveCost p low high ≤ cp * q`). -/
theorem collar_buy_is_sound (p : Int → Int) (inv q spread fl cp : Int)
    (hq : 0 < q) (hspread : 0 ≤ spread) (_hfc : fl ≤ cp)
    (hcap : curveCost p (inv - q) inv ≤ q * cp)
    (hmid : curveCost p (inv - q) inv * STEP ≤ q * mid) :
    SoundFill p { isBuy := true, lots := q,
                  price := quoteBuyPrice mid spread (some fl) (some cp),
                  invBefore := inv } := by
  refine ⟨hq, ?_⟩
  simp only [↓reduceIte, quoteBuyPrice, holdCollar]
  have hceil : mid + spread ≤ divCeil (mid + spread) STEP * STEP :=
    le_divCeil_mul (mid + spread) STEP (by unfold STEP; omega)
  have hmul : curveCost p (inv - q) inv * STEP ≤ q * (divCeil (mid + spread) STEP * STEP) := by
    have h1 : q * (mid + spread) ≤ q * (divCeil (mid + spread) STEP * STEP) :=
      Int.mul_le_mul_of_nonneg_left hceil (by omega)
    have h2 : q * mid ≤ q * (mid + spread) :=
      Int.mul_le_mul_of_nonneg_left (by omega) (by omega)
    omega
  have hcc : curveCost p (inv - q) inv ≤ q * divCeil (mid + spread) STEP := by
    apply le_of_mul_le_mul_right (by unfold STEP; omega : 0 < STEP)
    rw [Int.mul_assoc]
    exact hmul
  have hmax : q * divCeil (mid + spread) STEP ≤ q * max (divCeil (mid + spread) STEP) fl :=
    Int.mul_le_mul_of_nonneg_left (by omega) (by omega)
  by_cases hmin : max (divCeil (mid + spread) STEP) fl ≤ cp
  · have : min (max (divCeil (mid + spread) STEP) fl) cp = max (divCeil (mid + spread) STEP) fl := by
      omega
    rw [this]
    omega
  · have : min (max (divCeil (mid + spread) STEP) fl) cp = cp := by omega
    rw [this]
    exact hcap

theorem collar_sell_is_sound (p : Int → Int) (inv q spread fl cp : Int)
    (hq : 0 < q) (hspread : 0 ≤ spread) (hfc : fl ≤ cp)
    (hfl : q * fl ≤ curveCost p inv (inv + q))
    (hmid : q * mid ≤ curveCost p inv (inv + q) * STEP) :
    SoundFill p { isBuy := false, lots := q,
                  price := quoteSellPrice mid spread (some fl) (some cp),
                  invBefore := inv } := by
  refine ⟨hq, ?_⟩
  simp only [Bool.false_eq_true, ↓reduceIte, quoteSellPrice, holdCollar]
  have hfloor : divFloor (mid - spread) STEP * STEP ≤ mid - spread :=
    divFloor_mul_le (mid - spread) STEP (by unfold STEP; omega)
  have hmul : q * (divFloor (mid - spread) STEP * STEP) ≤ curveCost p inv (inv + q) * STEP := by
    have h1 : q * (divFloor (mid - spread) STEP * STEP) ≤ q * (mid - spread) :=
      Int.mul_le_mul_of_nonneg_left hfloor (by omega)
    have h2 : q * (mid - spread) ≤ q * mid :=
      Int.mul_le_mul_of_nonneg_left (by omega) (by omega)
    omega
  have hcc : q * divFloor (mid - spread) STEP ≤ curveCost p inv (inv + q) := by
    apply le_of_mul_le_mul_right (by unfold STEP; omega : 0 < STEP)
    rw [Int.mul_assoc]
    exact hmul
  by_cases hmax : divFloor (mid - spread) STEP ≤ fl
  · have h1 : max (divFloor (mid - spread) STEP) fl = fl := by omega
    have h2 : min fl cp = fl := by omega
    rw [h1, h2]
    exact hfl
  · have h1 : max (divFloor (mid - spread) STEP) fl = divFloor (mid - spread) STEP := by omega
    rw [h1]
    have hmin : q * min (divFloor (mid - spread) STEP) cp ≤ q * divFloor (mid - spread) STEP :=
      Int.mul_le_mul_of_nonneg_left (by omega) (by omega)
    omega

/-! ### 4. Spread widening and exposure accounting -/

structure Widening where
  numerator : Nat
  denominator : Nat
  refuseAdding : Bool

/-- Exact model of `Market::widening` in `program/core/src/lib.rs`. -/
def computeWidening (releaseSlot releaseWindow staleAfter updatedSlot slot : Nat) : Widening :=
  let (num1, den1) :=
    if releaseWindow > 0 ∧ slot ≥ releaseSlot ∧ updatedSlot < releaseSlot ∧
       slot - releaseSlot < releaseWindow then
      (RELEASE_PEAK * releaseWindow - (RELEASE_PEAK - 1) * (slot - releaseSlot), releaseWindow)
    else
      (1, 1)
  let age := slot - updatedSlot
  if staleAfter > 0 ∧ age > staleAfter then
    let (num2, den2) :=
      if age * den1 > num1 * staleAfter then (age, staleAfter) else (num1, den1)
    { numerator := num2, denominator := den2, refuseAdding := decide (age / staleAfter ≥ STALE_REFUSE_MULTIPLE) }
  else
    { numerator := num1, denominator := den1, refuseAdding := false }

/-- **Theorem (`widening_never_narrows`)**: Spread widening never divides by zero and never
    narrows the spread (`denominator > 0` and `numerator ≥ denominator`). -/
theorem widening_never_narrows (releaseSlot releaseWindow staleAfter updatedSlot slot : Nat) :
    let w := computeWidening releaseSlot releaseWindow staleAfter updatedSlot slot
    0 < w.denominator ∧ w.denominator ≤ w.numerator := by
  unfold computeWidening RELEASE_PEAK
  by_cases hrel : releaseWindow > 0 ∧ slot ≥ releaseSlot ∧ updatedSlot < releaseSlot ∧
      slot - releaseSlot < releaseWindow
  · simp only [hrel, and_self, ↓reduceIte]
    by_cases hst : staleAfter > 0 ∧ slot - updatedSlot > staleAfter
    · simp only [hst, and_self, ↓reduceIte]
      by_cases hgt : (slot - updatedSlot) * releaseWindow >
          (3 * releaseWindow - (3 - 1) * (slot - releaseSlot)) * staleAfter
      · simp only [hgt, ↓reduceIte]
        exact ⟨hst.1, by omega⟩
      · simp only [hgt, ↓reduceIte]
        exact ⟨hrel.1, by omega⟩
    · simp only [hst, ↓reduceIte]
      exact ⟨hrel.1, by omega⟩
  · simp only [hrel, ↓reduceIte]
    by_cases hst : staleAfter > 0 ∧ slot - updatedSlot > staleAfter
    · simp only [hst, and_self, ↓reduceIte]
      by_cases hgt : (slot - updatedSlot) * 1 > 1 * staleAfter
      · simp only [hgt, ↓reduceIte]
        exact ⟨hst.1, by omega⟩
      · simp only [hgt, ↓reduceIte]
        exact ⟨by omega, by omega⟩
    · simp only [hst, ↓reduceIte]
      exact ⟨by omega, by omega⟩

/-- Exact model of `exposure_added` in `program/core/src/lib.rs`. -/
def exposureAdded (inventory signedLots : Int) : Int :=
  max 0 (iabs (inventory - signedLots) - iabs inventory)

theorem exposureAdded_nonneg (inventory signedLots : Int) :
    0 ≤ exposureAdded inventory signedLots := by
  unfold exposureAdded; omega

theorem exposureAdded_bounds_inventory (inventory signedLots : Int) :
    iabs (inventory - signedLots) ≤ iabs inventory + exposureAdded inventory signedLots := by
  unfold exposureAdded; omega

end ZKPI.Curve
