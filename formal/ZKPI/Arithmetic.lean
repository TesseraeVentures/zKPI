/-
  ZKPI.Arithmetic
  Exact unbounded integer rounding primitives matching `program/core`:
  - `divFloor`   (`i128::div_euclid` in Rust)
  - `divCeil`    (`-((-a).div_euclid(b))` and `u64::div_ceil` in Rust)
  - `divNearest` (ties away from zero, `div_nearest` in `program/core/src/lib.rs`)

  Zero external dependencies, zero `sorry`, zero custom axioms.
-/

namespace ZKPI.Arithmetic

/-- Floor division `⌊a / b⌋` (exact model of Rust's `i128::div_euclid` for `b > 0`). -/
def divFloor (a b : Int) : Int :=
  a.ediv b

/-- Ceiling division `⌈a / b⌉` (exact model of Rust's `ceil(a, b) = -((-a).div_euclid(b))` for `b > 0`). -/
def divCeil (a b : Int) : Int :=
  -((-a).ediv b)

/-- Nearest-integer division with ties away from zero (`div_nearest` in `program/core/src/lib.rs`). -/
def divNearest (a b : Int) : Int :=
  let size := a.natAbs
  let byVal := b.natAbs
  let q : Int := ((size + byVal / 2) / byVal : Nat)
  if (a < 0) == (b < 0) then q else -q

/-- Exact integer absolute value. -/
def iabs (x : Int) : Int :=
  if x ≥ 0 then x else -x

theorem iabs_nonneg (x : Int) : 0 ≤ iabs x := by
  unfold iabs; split <;> omega

theorem iabs_neg (x : Int) : iabs (-x) = iabs x := by
  unfold iabs; split <;> split <;> omega

theorem iabs_eq_natAbs (x : Int) : iabs x = (x.natAbs : Int) := by
  unfold iabs; split <;> omega

theorem iabs_le_iff (x b : Int) : iabs x ≤ b ↔ -b ≤ x ∧ x ≤ b := by
  unfold iabs; split <;> omega

/-- Cancellation for positive right multiplier: `x * b ≤ y * b → x ≤ y`. -/
theorem le_of_mul_le_mul_right {x y b : Int} (hb : 0 < b) (h : x * b ≤ y * b) : x ≤ y := by
  by_cases hle : x ≤ y
  · exact hle
  · have h1 : y + 1 ≤ x := by omega
    have h2 : (y + 1) * b ≤ x * b := Int.mul_le_mul_of_nonneg_right h1 (by omega)
    have h3 : (y + 1) * b = y * b + b := by rw [Int.add_mul, Int.one_mul]
    omega

/-- Strict cancellation for positive right multiplier: `x * b < y * b → x < y`. -/
theorem lt_of_mul_lt_mul_right {x y b : Int} (hb : 0 < b) (h : x * b < y * b) : x < y := by
  by_cases hlt : x < y
  · exact hlt
  · have hge : y ≤ x := by omega
    have h1 : y * b ≤ x * b := Int.mul_le_mul_of_nonneg_right hge (by omega)
    omega

/-! ### Floor division (`divFloor`) -/

theorem divFloor_mul_le (a b : Int) (hb : 0 < b) :
    divFloor a b * b ≤ a := by
  unfold divFloor
  have h1 : b * a.ediv b + a.emod b = a := Int.mul_ediv_add_emod a b
  have h2 : 0 ≤ a.emod b := Int.emod_nonneg a (by omega : b ≠ 0)
  have h3 : b * a.ediv b = a.ediv b * b := Int.mul_comm b (a.ediv b)
  omega

theorem lt_divFloor_add_one_mul (a b : Int) (hb : 0 < b) :
    a < (divFloor a b + 1) * b := by
  unfold divFloor
  have h1 : b * a.ediv b + a.emod b = a := Int.mul_ediv_add_emod a b
  have h2 : a.emod b < b := Int.emod_lt_of_pos a hb
  have h3 : b * a.ediv b = a.ediv b * b := Int.mul_comm b (a.ediv b)
  have h4 : (a.ediv b + 1) * b = a.ediv b * b + b := by
    rw [Int.add_mul, Int.one_mul]
  omega

theorem divFloor_le_of_lt_mul (a b q : Int) (hb : 0 < b) (h : a < (q + 1) * b) :
    divFloor a b ≤ q := by
  have h1 := divFloor_mul_le a b hb
  have hlt : divFloor a b * b < (q + 1) * b := by omega
  have := lt_of_mul_lt_mul_right hb hlt
  omega

theorem le_divFloor_of_mul_le (a b q : Int) (hb : 0 < b) (h : q * b ≤ a) :
    q ≤ divFloor a b := by
  have h2 := lt_divFloor_add_one_mul a b hb
  have hlt : q * b < (divFloor a b + 1) * b := by omega
  have := lt_of_mul_lt_mul_right hb hlt
  omega

theorem divFloor_eq_iff (a b q : Int) (hb : 0 < b) :
    divFloor a b = q ↔ q * b ≤ a ∧ a < (q + 1) * b := by
  constructor
  · intro h
    subst h
    exact ⟨divFloor_mul_le a b hb, lt_divFloor_add_one_mul a b hb⟩
  · rintro ⟨hle, hlt⟩
    have h1 := divFloor_le_of_lt_mul a b q hb hlt
    have h2 := le_divFloor_of_mul_le a b q hb hle
    omega

theorem divFloor_mono (a₁ a₂ b : Int) (hb : 0 < b) (h : a₁ ≤ a₂) :
    divFloor a₁ b ≤ divFloor a₂ b := by
  apply le_divFloor_of_mul_le a₂ b (divFloor a₁ b) hb
  exact Int.le_trans (divFloor_mul_le a₁ b hb) h

theorem divFloor_nonneg (a b : Int) (ha : 0 ≤ a) (hb : 0 < b) :
    0 ≤ divFloor a b := by
  apply le_divFloor_of_mul_le a b 0 hb
  simp [ha]

theorem divFloor_le_of_mul (a b k : Int) (hb : 0 < b) (h : a ≤ k * b) :
    divFloor a b ≤ k := by
  apply divFloor_le_of_lt_mul a b k hb
  have : (k + 1) * b = k * b + b := by rw [Int.add_mul, Int.one_mul]
  omega

theorem divFloor_zero (b : Int) (hb : 0 < b) : divFloor 0 b = 0 := by
  rw [divFloor_eq_iff 0 b 0 hb]
  simp [hb]

theorem divFloor_self_mul (k b : Int) (hb : 0 < b) : divFloor (k * b) b = k := by
  rw [divFloor_eq_iff (k * b) b k hb]
  have : (k + 1) * b = k * b + b := by rw [Int.add_mul, Int.one_mul]
  omega

/-! ### Ceiling division (`divCeil`) -/

theorem le_divCeil_mul (a b : Int) (hb : 0 < b) :
    a ≤ divCeil a b * b := by
  unfold divCeil
  have h := divFloor_mul_le (-a) b hb
  unfold divFloor at h
  rw [Int.neg_mul]
  omega

theorem divCeil_sub_one_mul_lt (a b : Int) (hb : 0 < b) :
    (divCeil a b - 1) * b < a := by
  unfold divCeil
  have h := lt_divFloor_add_one_mul (-a) b hb
  unfold divFloor at h
  have h1 : (-(-a).ediv b - 1) * b = -(((-a).ediv b + 1) * b) := by
    rw [Int.sub_mul, Int.neg_mul, Int.one_mul, Int.add_mul, Int.one_mul]
    omega
  omega

theorem divCeil_le_of_le_mul (a b q : Int) (hb : 0 < b) (h : a ≤ q * b) :
    divCeil a b ≤ q := by
  have hlt := divCeil_sub_one_mul_lt a b hb
  have := lt_of_mul_lt_mul_right hb (by omega : (divCeil a b - 1) * b < q * b)
  omega

theorem le_divCeil_of_mul_lt (a b q : Int) (hb : 0 < b) (h : (q - 1) * b < a) :
    q ≤ divCeil a b := by
  have hle := le_divCeil_mul a b hb
  have := lt_of_mul_lt_mul_right hb (by omega : (q - 1) * b < divCeil a b * b)
  omega

theorem divCeil_eq_iff (a b q : Int) (hb : 0 < b) :
    divCeil a b = q ↔ (q - 1) * b < a ∧ a ≤ q * b := by
  constructor
  · intro h
    subst h
    exact ⟨divCeil_sub_one_mul_lt a b hb, le_divCeil_mul a b hb⟩
  · rintro ⟨hlt, hle⟩
    have h1 := divCeil_le_of_le_mul a b q hb hle
    have h2 := le_divCeil_of_mul_lt a b q hb hlt
    omega

theorem divCeil_mono (a₁ a₂ b : Int) (hb : 0 < b) (h : a₁ ≤ a₂) :
    divCeil a₁ b ≤ divCeil a₂ b := by
  apply divCeil_le_of_le_mul a₁ b (divCeil a₂ b) hb
  exact Int.le_trans h (le_divCeil_mul a₂ b hb)

theorem divCeil_nonneg (a b : Int) (ha : 0 ≤ a) (hb : 0 < b) :
    0 ≤ divCeil a b := by
  apply le_divCeil_of_mul_lt a b 0 hb
  have : (0 - 1 : Int) * b = -b := by omega
  omega

theorem divCeil_pos (a b : Int) (ha : 0 < a) (hb : 0 < b) :
    0 < divCeil a b := by
  have := le_divCeil_of_mul_lt a b 1 hb (by simpa using ha)
  omega

theorem divFloor_le_divCeil (a b : Int) (hb : 0 < b) :
    divFloor a b ≤ divCeil a b := by
  have h1 := divFloor_mul_le a b hb
  have h2 := le_divCeil_mul a b hb
  exact le_of_mul_le_mul_right hb (by omega)

theorem divCeil_neg (a b : Int) : divCeil (-a) b = -divFloor a b := by
  unfold divCeil divFloor
  simp

theorem divFloor_neg (a b : Int) : divFloor (-a) b = -divCeil a b := by
  unfold divCeil divFloor
  omega

theorem divCeil_self_mul (k b : Int) (hb : 0 < b) : divCeil (k * b) b = k := by
  rw [divCeil_eq_iff (k * b) b k hb]
  have : (k - 1) * b = k * b - b := by rw [Int.sub_mul, Int.one_mul]
  omega

/-! ### Nearest-integer division (`divNearest`) -/

theorem divNearest_zero (b : Int) (hb : 0 < b) : divNearest 0 b = 0 := by
  unfold divNearest
  have hhalf : b.natAbs / 2 < b.natAbs := Nat.div_lt_self (by omega) (by omega)
  have hq : (0 + b.natAbs / 2) / b.natAbs = 0 := Nat.div_eq_of_lt (by omega)
  have hcond : (decide ((0 : Int) < 0) == decide (b < 0)) = true := by
    have h1 : ¬((0 : Int) < 0) := by omega
    have h2 : ¬(b < 0) := by omega
    simp [h1, h2]
  simp only [Int.natAbs_zero, hq, hcond, ↓reduceIte]
  rfl

theorem divNearest_neg (a b : Int) (hb : 0 < b) :
    divNearest (-a) b = -divNearest a b := by
  by_cases ha : a = 0
  · subst ha
    simp [divNearest_zero b hb]
  · unfold divNearest
    have hnat : (-a).natAbs = a.natAbs := Int.natAbs_neg a
    rw [hnat]
    have hbn : ¬(b < 0) := by omega
    by_cases hlt : a < 0
    · have hle : a ≤ 0 := by omega
      have c1 : (decide (-a < 0) == decide (b < 0)) = true := by simp [hbn]; omega
      have c2 : (decide (a < 0) == decide (b < 0)) = false := by simp [hlt, hbn]
      simp only [c1, c2, ↓reduceIte, Bool.false_eq_true, Int.neg_neg]
    · have c1 : (decide (-a < 0) == decide (b < 0)) = false := by simp [hbn]; omega
      have c2 : (decide (a < 0) == decide (b < 0)) = true := by simp [hlt, hbn]
      simp only [c1, c2, ↓reduceIte, Bool.false_eq_true]

theorem divNearest_nonneg_eq (a b : Int) (ha : 0 ≤ a) (hb : 0 < b) :
    divNearest a b = divFloor (a + divFloor b 2) b := by
  unfold divNearest divFloor
  have h1 : ¬(a < 0) := by omega
  have h2 : ¬(b < 0) := by omega
  have hc : (decide (a < 0) == decide (b < 0)) = true := by simp [h1, h2]
  simp only [hc, ↓reduceIte]
  have han : (a.natAbs : Int) = a := by omega
  have hbn : (b.natAbs : Int) = b := by omega
  have hdiv2 : ((b.natAbs / 2 : Nat) : Int) = b.ediv 2 := by
    have hmul1 : (b.natAbs / 2) * 2 ≤ b.natAbs := Nat.div_mul_le_self b.natAbs 2
    have hmul2 : b.natAbs < (b.natAbs / 2 + 1) * 2 := by omega
    exact (divFloor_eq_iff b 2 (b.natAbs / 2 : Nat) (by omega)).mpr (by omega) |>.symm
  have hq_nat : ((a.natAbs + b.natAbs / 2) / b.natAbs) * b.natAbs ≤ a.natAbs + b.natAbs / 2 :=
    Nat.div_mul_le_self (a.natAbs + b.natAbs / 2) b.natAbs
  have hq_lt : a.natAbs + b.natAbs / 2 < ((a.natAbs + b.natAbs / 2) / b.natAbs + 1) * b.natAbs := by
    have hmod := Nat.mod_lt (a.natAbs + b.natAbs / 2) (by omega : 0 < b.natAbs)
    have hdiv := Nat.div_add_mod (a.natAbs + b.natAbs / 2) b.natAbs
    have hcomm : b.natAbs * ((a.natAbs + b.natAbs / 2) / b.natAbs) =
        ((a.natAbs + b.natAbs / 2) / b.natAbs) * b.natAbs := Nat.mul_comm _ _
    have hexp : ((a.natAbs + b.natAbs / 2) / b.natAbs + 1) * b.natAbs =
        ((a.natAbs + b.natAbs / 2) / b.natAbs) * b.natAbs + b.natAbs := by
      rw [Nat.add_mul, Nat.one_mul]
    omega
  have hle_int : (((a.natAbs + b.natAbs / 2) / b.natAbs : Nat) : Int) * b ≤ a + b.ediv 2 := by
    have hcast : ((((a.natAbs + b.natAbs / 2) / b.natAbs) * b.natAbs : Nat) : Int) ≤
        ((a.natAbs + b.natAbs / 2 : Nat) : Int) := Int.ofNat_le.mpr hq_nat
    rw [Int.natCast_mul, Int.natCast_add, hbn, han, hdiv2] at hcast
    exact hcast
  have hlt_int : a + b.ediv 2 < ((((a.natAbs + b.natAbs / 2) / b.natAbs : Nat) : Int) + 1) * b := by
    have hcast : ((a.natAbs + b.natAbs / 2 : Nat) : Int) <
        ((((a.natAbs + b.natAbs / 2) / b.natAbs + 1) * b.natAbs : Nat) : Int) := Int.ofNat_lt.mpr hq_lt
    rw [Int.natCast_mul, Int.natCast_add, Int.natCast_add, hbn, han, hdiv2] at hcast
    exact hcast
  exact (divFloor_eq_iff (a + b.ediv 2) b (((a.natAbs + b.natAbs / 2) / b.natAbs : Nat) : Int) hb).mpr
    ⟨hle_int, hlt_int⟩ |>.symm

theorem divNearest_bounds (a b : Int) (hb : 0 < b) :
    divFloor a b ≤ divNearest a b ∧ divNearest a b ≤ divCeil a b := by
  by_cases ha : 0 ≤ a
  · rw [divNearest_nonneg_eq a b ha hb]
    have hhalf0 : 0 ≤ divFloor b 2 := divFloor_nonneg b 2 (by omega) (by omega)
    have hhalf_lt : divFloor b 2 < b := by
      have hmul := divFloor_mul_le b 2 (by omega)
      omega
    constructor
    · exact divFloor_mono a (a + divFloor b 2) b hb (by omega)
    · apply divFloor_le_of_lt_mul (a + divFloor b 2) b (divCeil a b) hb
      have hceil := le_divCeil_mul a b hb
      have hexp : (divCeil a b + 1) * b = divCeil a b * b + b := by rw [Int.add_mul, Int.one_mul]
      omega
  · have hpos : 0 ≤ -a := by omega
    have hneg_eq : divNearest (-a) b = -divNearest a b := divNearest_neg a b hb
    have hpos_bounds : divFloor (-a) b ≤ divNearest (-a) b ∧ divNearest (-a) b ≤ divCeil (-a) b := by
      rw [divNearest_nonneg_eq (-a) b hpos hb]
      have hhalf0 : 0 ≤ divFloor b 2 := divFloor_nonneg b 2 (by omega) (by omega)
      have hhalf_lt : divFloor b 2 < b := by
        have hmul := divFloor_mul_le b 2 (by omega)
        omega
      constructor
      · exact divFloor_mono (-a) (-a + divFloor b 2) b hb (by omega)
      · apply divFloor_le_of_lt_mul (-a + divFloor b 2) b (divCeil (-a) b) hb
        have hceil := le_divCeil_mul (-a) b hb
        have hexp : (divCeil (-a) b + 1) * b = divCeil (-a) b * b + b := by rw [Int.add_mul, Int.one_mul]
        omega
    rw [divFloor_neg, divCeil_neg, hneg_eq] at hpos_bounds
    omega

theorem divNearest_mono (a₁ a₂ b : Int) (hb : 0 < b) (h : a₁ ≤ a₂) :
    divNearest a₁ b ≤ divNearest a₂ b := by
  by_cases h1 : 0 ≤ a₁
  · rw [divNearest_nonneg_eq a₁ b h1 hb, divNearest_nonneg_eq a₂ b (by omega) hb]
    exact divFloor_mono _ _ b hb (by omega)
  · by_cases h2 : 0 ≤ a₂
    · have hb1 := (divNearest_bounds a₁ b hb).2
      have hfl1 : divCeil a₁ b ≤ 0 := divCeil_le_of_le_mul a₁ b 0 hb (by omega)
      have hb2 := (divNearest_bounds a₂ b hb).1
      have hfl2 : 0 ≤ divFloor a₂ b := divFloor_nonneg a₂ b h2 hb
      omega
    · have hna : -a₂ ≤ -a₁ := by omega
      have hneg1 := divNearest_neg a₁ b hb
      have hneg2 := divNearest_neg a₂ b hb
      have hmono : divNearest (-a₂) b ≤ divNearest (-a₁) b := by
        rw [divNearest_nonneg_eq (-a₂) b (by omega) hb, divNearest_nonneg_eq (-a₁) b (by omega) hb]
        exact divFloor_mono _ _ b hb (by omega)
      omega

/-! ### Weighted mean lies between its two endpoints -/

theorem weighted_mean_between (a b m n : Int) (hab : a ≤ b) (hm : 0 < m) (hn : 0 < n) :
    a * (m + n) ≤ a * m + b * n ∧ a * m + b * n ≤ b * (m + n) := by
  have h1 : a * n ≤ b * n := Int.mul_le_mul_of_nonneg_right hab (by omega)
  have h2 : a * m ≤ b * m := Int.mul_le_mul_of_nonneg_right hab (by omega)
  have he1 : a * (m + n) = a * m + a * n := Int.mul_add a m n
  have he2 : b * (m + n) = b * m + b * n := Int.mul_add b m n
  omega

theorem weighted_mean_divNearest_between (a b m n : Int) (hab : a ≤ b) (hm : 0 < m) (hn : 0 < n) :
    a ≤ divNearest (a * m + b * n) (m + n) ∧ divNearest (a * m + b * n) (m + n) ≤ b := by
  have hmn : 0 < m + n := by omega
  have ⟨hlo, hhi⟩ := weighted_mean_between a b m n hab hm hn
  have ⟨hb1, hb2⟩ := divNearest_bounds (a * m + b * n) (m + n) hmn
  have hfl : a ≤ divFloor (a * m + b * n) (m + n) := le_divFloor_of_mul_le _ _ a hmn hlo
  have hcl : divCeil (a * m + b * n) (m + n) ≤ b := divCeil_le_of_le_mul _ _ b hmn hhi
  omega

end ZKPI.Arithmetic
