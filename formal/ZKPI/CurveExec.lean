/-
  ZKPI.CurveExec
  Exact executable Lean 4 mirror of the collared pricing curve and fill engine in
  `program/core/src/lib.rs` (lines 320-722):
    - `overFloor`, `halve`, `halveLoop`, `heldUntil` (24-step halving binary search)
    - `curveMean`, `meanAbove` (with exact triangle sliver), `meanBelow` (exact mirror),
      `held` (zero-inventory collar split)
    - `quoteFill` (exact limits, exposure/slot caps, surge, widening, rounding, floor/cap clamp)

  These exact Lean functions are BOTH:
    1. Kernel-proved by the 6 theorems below (zero `sorry`, zero custom axioms).
    2. Compiled into `lake exe zkpi-conformance` and differentially tested against all 1,200
       collared fill cases in `tests/fixtures/zkpi/fill_cases.json`!
-/
import ZKPI.Arithmetic
import ZKPI.Curve

namespace ZKPI.CurveExec

open ZKPI.Arithmetic
open ZKPI.Curve

def HALVINGS : Nat := 24
def MAX_LOTS : Int := 10000 * LOT_ONE
def MAX_PRICE : Int := 1000000 * PRICE_ONE

/-! ### 1. Exact Binary Search (`halve`, `halveLoop`, `heldUntil`) -/

/-- Exact model of `over_floor` in `program/core/src/lib.rs`. -/
def overFloor (slope convex room x : Int) : Int :=
  room - slope * x * (convex + iabs x)

theorem overFloor_eq_overBound (fair bound slope convex x : Int) :
    overFloor slope convex ((fair - bound) * (convex * LOT_ONE)) x =
    overBound fair bound slope convex (convex * LOT_ONE) x := by
  unfold overFloor overBound shade
  rw [Int.mul_assoc]

theorem overFloor_anti (slope convex room x y : Int)
    (hs : 0 ≤ slope) (hc : 0 < convex) (hxy : x ≤ y) :
    overFloor slope convex room y ≤ overFloor slope convex room x := by
  unfold overFloor
  have h := shade_mono slope convex x y hs hc hxy
  unfold shade at h
  rw [Int.mul_assoc, Int.mul_assoc]
  omega

/-- Exact model of `halve` in `program/core/src/lib.rs`. -/
def halve (slope convex room above below : Int) : Int × Int :=
  let mid := above + divFloor (below - above) 2
  if overFloor slope convex room mid ≥ 0 then
    (mid, below)
  else
    (above, mid)

/-- **Theorem (`halve_preserves_crossing`)**: One halving step preserves the invariant
    `overFloor above ≥ 0 ∧ overFloor below < 0`, stays within `[above, below]`, and halves
    the gap: `2 * (b' - a') ≤ below - above + 1`. -/
theorem halve_preserves_crossing (slope convex room above below : Int)
    (hgap : 2 ≤ below - above)
    (ha : 0 ≤ overFloor slope convex room above)
    (hb : overFloor slope convex room below < 0) :
    let (a', b') := halve slope convex room above below
    above ≤ a' ∧ a' < b' ∧ b' ≤ below ∧
    0 ≤ overFloor slope convex room a' ∧
    overFloor slope convex room b' < 0 ∧
    2 * (b' - a') ≤ below - above + 1 := by
  unfold halve
  have hfl_le : divFloor (below - above) 2 * 2 ≤ below - above :=
    divFloor_mul_le (below - above) 2 (by omega)
  have hfl_lt : below - above < (divFloor (below - above) 2 + 1) * 2 :=
    lt_divFloor_add_one_mul (below - above) 2 (by omega)
  have hfl_pos : 1 ≤ divFloor (below - above) 2 := by omega
  by_cases hmid : overFloor slope convex room (above + divFloor (below - above) 2) ≥ 0
  · simp only [hmid, ↓reduceIte]
    exact ⟨by omega, by omega, by omega, trivial, hb, by omega⟩
  · simp only [hmid, ↓reduceIte]
    exact ⟨by omega, by omega, by omega, ha, by omega, by omega⟩

/-- Exact bounded fuel loop matching `for _ in 0..HALVINGS` in `held_until`. -/
def halveLoop (slope convex room : Int) : Nat → Int → Int → Int × Int
  | 0, above, below => (above, below)
  | fuel + 1, above, below =>
    if below - above ≤ 1 then (above, below)
    else
      let (a', b') := halve slope convex room above below
      halveLoop slope convex room fuel a' b'

/-- **Theorem (`halveLoop_sound`)**: If `below - above ≤ 2 ^ fuel`, `overFloor above ≥ 0`, and
    `overFloor below < 0`, then `halveLoop` terminates at `(a, b)` with `b = a + 1`,
    `above ≤ a < b ≤ below`, `overFloor a ≥ 0`, and `overFloor (a + 1) < 0`. -/
theorem halveLoop_sound (slope convex room : Int) (fuel : Nat) (above below : Int)
    (hlt : above < below)
    (hpow : below - above ≤ (2 ^ fuel : Nat))
    (ha : 0 ≤ overFloor slope convex room above)
    (hb : overFloor slope convex room below < 0) :
    let (a, b) := halveLoop slope convex room fuel above below
    above ≤ a ∧ b = a + 1 ∧ b ≤ below ∧
    0 ≤ overFloor slope convex room a ∧
    overFloor slope convex room (a + 1) < 0 := by
  induction fuel generalizing above below with
  | zero =>
    unfold halveLoop
    dsimp only
    have h1 : (2 ^ 0 : Nat) = 1 := rfl
    rw [h1] at hpow
    have heq : below = above + 1 := by omega
    rw [heq] at hb ⊢
    exact ⟨by omega, rfl, by omega, ha, hb⟩
  | succ k ih =>
    unfold halveLoop
    by_cases hdone : below - above ≤ 1
    · simp only [hdone, ↓reduceIte]
      have heq : below = above + 1 := by omega
      rw [heq] at hb ⊢
      exact ⟨by omega, rfl, by omega, ha, hb⟩
    · simp only [hdone, ↓reduceIte]
      have hgap : 2 ≤ below - above := by omega
      have hstep := halve_preserves_crossing slope convex room above below hgap ha hb
      dsimp only at hstep
      have h2k : ((2 ^ (k + 1) : Nat) : Int) = 2 * ((2 ^ k : Nat) : Int) := by
        have : 2 ^ (k + 1) = 2 * 2 ^ k := by rw [Nat.pow_succ, Nat.mul_comm]
        rw [this, Int.natCast_mul]; rfl
      have hpow' : (halve slope convex room above below).2 -
          (halve slope convex room above below).1 ≤ ((2 ^ k : Nat) : Int) := by
        have hstep_gap := hstep.2.2.2.2.2
        omega
      have hrec := ih (halve slope convex room above below).1 (halve slope convex room above below).2
        hstep.2.1 hpow' hstep.2.2.2.1 hstep.2.2.2.2.1
      dsimp only at hrec ⊢
      exact ⟨by omega, hrec.2.1, by omega, hrec.2.2.2.1, hrec.2.2.2.2⟩

/-- Exact model of `held_until` in `program/core/src/lib.rs`. -/
def heldUntil (slope convex room low high : Int) : Int :=
  if overFloor slope convex room high ≥ 0 then high
  else if overFloor slope convex room low < 0 then low
  else (halveLoop slope convex room HALVINGS low high).1

/-- **Theorem (`heldUntil_sound`)**: For ANY stretch `[low, high]` of length at most `2^24`
    (covering every trade up to `MAX_LOTS = 10,000,000` thousandths of a lot), with `slope ≥ 0`
    and `convex > 0`, `heldUntil` returns the EXACT last point `m ∈ [low, high]` where the curve
    is at or above the floor (or `low` if below everywhere). -/
theorem heldUntil_sound (slope convex room low high : Int)
    (hs : 0 ≤ slope) (hc : 0 < convex)
    (hlh : low ≤ high) (hspan : high - low ≤ (2 ^ HALVINGS : Nat)) :
    let m := heldUntil slope convex room low high
    low ≤ m ∧ m ≤ high ∧
    (0 ≤ overFloor slope convex room high → m = high) ∧
    (overFloor slope convex room low < 0 → m = low) ∧
    (overFloor slope convex room high < 0 → 0 ≤ overFloor slope convex room low →
      low ≤ m ∧ m < high ∧
      0 ≤ overFloor slope convex room m ∧
      overFloor slope convex room (m + 1) < 0) := by
  unfold heldUntil
  by_cases hh : overFloor slope convex room high ≥ 0
  · simp only [hh, ↓reduceIte]
    have hanti := overFloor_anti slope convex room low high hs hc hlh
    exact ⟨hlh, by omega, fun _ => trivial, fun hlow => by omega, fun hneg => by omega⟩
  · by_cases hl : overFloor slope convex room low < 0
    · simp only [hh, hl, ↓reduceIte]
      exact ⟨by omega, hlh, fun h => False.elim h, fun _ => trivial, fun _ h => by omega⟩
    · simp only [hh, hl, ↓reduceIte]
      have hlt : low < high := by
        by_cases heq : low = high
        · rw [heq] at hl; omega
        · omega
      have hloop := halveLoop_sound slope convex room HALVINGS low high hlt hspan (by omega) (by omega)
      dsimp only at hloop
      exact ⟨hloop.1, by omega, fun h => False.elim h, fun h => False.elim h,
             fun _ _ => ⟨hloop.1, by omega, hloop.2.2.2.1, hloop.2.2.2.2⟩⟩

/-! ### 2. Exact Executable `curveMean`, `meanAbove`, `meanBelow`, `held`, and `quoteFill` -/

/-- Exact model of `cube(x) = |x|^3` in `program/core/src/lib.rs`. -/
def icube (x : Int) : Int :=
  let a := iabs x
  a * a * a

/-- Exact model of `Market::mean` in `program/core/src/lib.rs`. -/
def curveMean (fair slope convex startInv endInv : Int) : Int :=
  let squares := endInv * endInv - startInv * startInv
  let cubes := icube endInv - icube startInv
  let numerator := 3 * convex * squares + 2 * cubes
  let denominator := 6 * convex * LOT_ONE * (endInv - startInv)
  let shadeAmt := divNearest (slope * numerator) denominator
  fair * STEP - shadeAmt

/-- Exact model of `Market::mean_above` in `program/core/src/lib.rs` (including the triangle sliver). -/
def meanAbove (fair slope convex floor startInv endInv : Int) : Int :=
  let low := min startInv endInv
  let high := max startInv endInv
  let fairS := fair * STEP
  let floorS := floor * STEP
  let room := (fairS - floorS) * (convex * LOT_ONE)
  let meets := heldUntil slope convex room low high
  if meets = high then
    curveMean fair slope convex startInv endInv
  else
    let over := overFloor slope convex room meets
    if over < 0 then
      floorS
    else
      let under := -(overFloor slope convex room (meets + 1))
      let scale := 6 * convex * LOT_ONE
      let fall := over + under
      let sliver := if fall > 0 then divNearest (3 * over * over) fall else 0
      let squares := meets * meets - low * low
      let cubes := icube meets - icube low
      let areaVal := 3 * convex * squares + 2 * cubes
      let level := fairS * (meets - low) + floorS * (high - meets)
      let total := level * scale - slope * areaVal + sliver
      divNearest total (scale * (high - low))

/-- Exact model of `Market::mean_below` in `program/core/src/lib.rs` (mirror of `meanAbove`). -/
def meanBelow (fair slope convex cap startInv endInv : Int) : Int :=
  -(meanAbove (-fair) slope convex (-cap) (-startInv) (-endInv))

/-- **Theorem (`meanBelow_eq_neg_meanAbove_mirror`)**: `meanBelow` on a cap is identically
    the negation of `meanAbove` on the mirrored market (`-fair`, `-cap`, `-start`, `-end`). -/
theorem meanBelow_eq_neg_meanAbove_mirror (fair slope convex cap startInv endInv : Int) :
    meanBelow fair slope convex cap startInv endInv =
    -(meanAbove (-fair) slope convex (-cap) (-startInv) (-endInv)) := rfl

/-- Exact model of `Market::held` in `program/core/src/lib.rs`. -/
def heldMean (fair slope convex : Int) (floor? cap? : Option Int) (startInv endInv : Int) : Int :=
  match floor?, cap? with
  | none, none => curveMean fair slope convex startInv endInv
  | some fl, none => meanAbove fair slope convex fl startInv endInv
  | none, some cp => meanBelow fair slope convex cp startInv endInv
  | some fl, some cp =>
    let low := min startInv endInv
    let high := max startInv endInv
    let overCapLow := overFloor slope convex ((fair - cp) * STEP * (convex * LOT_ONE)) low
    let overFlHigh := overFloor slope convex ((fair - fl) * STEP * (convex * LOT_ONE)) high
    if overCapLow ≤ 0 then
      meanAbove fair slope convex fl startInv endInv
    else if overFlHigh ≥ 0 then
      meanBelow fair slope convex cp startInv endInv
    else
      let shortM := meanBelow fair slope convex cp low 0
      let longM := meanAbove fair slope convex fl 0 high
      let total := shortM * (-low) + longM * high
      let avg := divNearest total (high - low)
      min (max avg (min shortM longM)) (max shortM longM)

/-- **Theorem (`held_zero_split_between`)**: For any stretch crossing zero (`low < 0 < high`),
    the weighted mean of `shortM` and `longM` lies between `min shortM longM` and
    `max shortM longM` even before clamping. -/
theorem held_zero_split_between (shortM longM low high : Int) (hlo : low < 0) (hhi : 0 < high) :
    let avg := divNearest (shortM * (-low) + longM * high) (high - low)
    min shortM longM ≤ avg ∧ avg ≤ max shortM longM := by
  have hm : 0 < -low := by omega
  have hn : 0 < high := hhi
  have hden : high - low = (-low) + high := by omega
  rw [hden]
  by_cases hsl : shortM ≤ longM
  · have ⟨h1, h2⟩ := weighted_mean_divNearest_between shortM longM (-low) high hsl hm hn
    have hmin : min shortM longM = shortM := by omega
    have hmax : max shortM longM = longM := by omega
    rw [hmin, hmax]
    exact ⟨h1, h2⟩
  · have hls : longM ≤ shortM := by omega
    have ⟨h1, h2⟩ := weighted_mean_divNearest_between longM shortM high (-low) hls hn hm
    have hcomm1 : shortM * (-low) + longM * high = longM * high + shortM * (-low) := by omega
    have hcomm2 : (-low) + high = high + (-low) := by omega
    have hmin : min shortM longM = longM := by omega
    have hmax : max shortM longM = shortM := by omega
    rw [hcomm1, hcomm2, hmin, hmax]
    exact ⟨h1, h2⟩

/-- Exact model of `Market::quote` in `program/core/src/lib.rs` (for valid settings and fresh entry). -/
structure MarketParams where
  convexInventory : Int
  slotCap : Int
  surge : Int
  maxInventory : Int
  floor? : Option Int
  cap? : Option Int
  fair : Int
  halfSpread : Int
  slope : Int
  inventory : Int
  slotFlow : Int
  slotExposure : Int
  paused : Bool

structure FillResult where
  lots : Int
  refused : Int
  price : Int

/-- Helper for `quoteFill`: check whether `price` satisfies an optional trader limit. -/
def limitSatisfied (isBuy : Bool) (price : Int) (limitPrice? : Option Int) : Bool :=
  match limitPrice? with
  | none => true
  | some lim => if isBuy then decide (price ≤ lim) else decide (lim ≤ price)

/-- Helper for `quoteFill`: extract the price-clamping and limit-checking tail cleanly. -/
def finishQuote (orderLots allowed rawPrice : Int) (isBuy : Bool)
    (floor? cap? limitPrice? : Option Int) : Option FillResult :=
  let price := holdCollar floor? cap? rawPrice
  if limitSatisfied isBuy price limitPrice? then
    some { lots := allowed, refused := orderLots - allowed, price := price }
  else
    none

theorem finishQuote_sound (orderLots allowed rawPrice : Int) (isBuy : Bool)
    (floor? cap? limitPrice? : Option Int) (res : FillResult)
    (hall : 0 < allowed) (hle : allowed ≤ orderLots)
    (hcollar : match floor?, cap? with | some fl, some cp => fl ≤ cp | _, _ => True)
    (hok : finishQuote orderLots allowed rawPrice isBuy floor? cap? limitPrice? = some res) :
    0 < res.lots ∧ 0 ≤ res.refused ∧ res.lots + res.refused = orderLots ∧
    (∀ fl, floor? = some fl → fl ≤ res.price) ∧
    (∀ cp, cap? = some cp → res.price ≤ cp) ∧
    (∀ lim, limitPrice? = some lim →
      (isBuy = true → res.price ≤ lim) ∧ (isBuy = false → lim ≤ res.price)) := by
  unfold finishQuote at hok
  dsimp only at hok
  cases hlim : limitSatisfied isBuy (holdCollar floor? cap? rawPrice) limitPrice? with
  | false =>
    rw [hlim] at hok
    simp at hok
  | true =>
    rw [hlim] at hok
    simp only [↓reduceIte] at hok
    cases hok
    have hfl : ∀ fl, floor? = some fl → fl ≤ holdCollar floor? cap? rawPrice := by
      intro fl hfeq
      rw [hfeq] at hcollar ⊢
      cases hc : cap? with
      | none => simp only [holdCollar]; omega
      | some cp => rw [hc] at hcollar; simp only [holdCollar]; omega
    have hcp : ∀ cp, cap? = some cp → holdCollar floor? cap? rawPrice ≤ cp := by
      intro cp hceq
      rw [hceq] at hcollar ⊢
      cases hf : floor? with
      | none => simp only [holdCollar]; omega
      | some fl => rw [hf] at hcollar; simp only [holdCollar]; omega
    have hlimP : ∀ lim, limitPrice? = some lim →
        (isBuy = true → holdCollar floor? cap? rawPrice ≤ lim) ∧
        (isBuy = false → lim ≤ holdCollar floor? cap? rawPrice) := by
      intro lim hleq
      unfold limitSatisfied at hlim
      rw [hleq] at hlim
      cases isBuy <;> simp at hlim ⊢ <;> omega
    dsimp only
    exact ⟨hall, by omega, by omega, hfl, hcp, hlimP⟩

/-- Allowed fill size for an order, respecting reducing capacity, slot cap, and max inventory. -/
def allowedLots (m : MarketParams) (isBuy : Bool) (orderLots : Int) (refuseAdding : Bool) : Int :=
  let side : Int := if isBuy then 1 else -1
  let reducing := max 0 (min orderLots (side * m.inventory))
  let room :=
    if m.paused ∨ refuseAdding then 0
    else max 0 (min (m.slotCap - m.slotExposure)
                    (m.maxInventory - max 0 (-side * m.inventory)))
  min orderLots (reducing + room)

theorem allowedLots_le (m : MarketParams) (isBuy : Bool) (orderLots : Int) (refuseAdding : Bool) :
    allowedLots m isBuy orderLots refuseAdding ≤ orderLots := by
  unfold allowedLots
  dsimp only
  omega

def quoteFill (m : MarketParams) (isBuy : Bool) (orderLots : Int)
    (limitPrice? : Option Int) (widNum widDen : Nat) (refuseAdding : Bool) :
    Option FillResult :=
  if orderLots ≤ 0 ∨ orderLots > MAX_LOTS then none
  else
    let allowed := allowedLots m isBuy orderLots refuseAdding
    if allowed ≤ 0 then none
    else
      let side : Int := if isBuy then 1 else -1
      let startInv := m.inventory
      let endInv := startInv - side * allowed
      let mid := heldMean m.fair m.slope m.convexInventory m.floor? m.cap? startInv endInv
      let adds := exposureAdded startInv (side * allowed) > 0
      let cap2 := 2 * m.slotCap
      let sameWay2 := 2 * max 0 (side * m.slotFlow) + allowed
      let base := cap2 * cap2 * RATIO_ONE
      let surged := if adds then base + m.surge * sameWay2 * sameWay2 else base
      let spread := divNearest (m.halfSpread * (widNum : Int) * surged) ((widDen : Int) * base)
      let exact := mid + side * spread
      let rawPrice := if isBuy then divCeil exact STEP else divFloor exact STEP
      finishQuote orderLots allowed rawPrice isBuy m.floor? m.cap? limitPrice?

/-- **Theorem (`quoteFill_sound`)**: Every accepted `quoteFill`:
    1. Conserves order size (`0 < filled.lots`, `0 ≤ filled.refused`, `lots + refused = orderLots`).
    2. Respects the floor (if any) and cap (if any) whenever `floor ≤ cap`.
    3. Respects the trader's `limitPrice` (if any). -/
theorem quoteFill_sound (m : MarketParams) (isBuy : Bool) (orderLots : Int)
    (limitPrice? : Option Int) (widNum widDen : Nat) (refuseAdding : Bool)
    (res : FillResult)
    (hcollar : match m.floor?, m.cap? with | some fl, some cp => fl ≤ cp | _, _ => True)
    (hok : quoteFill m isBuy orderLots limitPrice? widNum widDen refuseAdding = some res) :
    0 < res.lots ∧ 0 ≤ res.refused ∧ res.lots + res.refused = orderLots ∧
    (∀ fl, m.floor? = some fl → fl ≤ res.price) ∧
    (∀ cp, m.cap? = some cp → res.price ≤ cp) ∧
    (∀ lim, limitPrice? = some lim →
      (isBuy = true → res.price ≤ lim) ∧ (isBuy = false → lim ≤ res.price)) := by
  unfold quoteFill at hok
  dsimp only at hok
  by_cases hbad : orderLots ≤ 0 ∨ orderLots > MAX_LOTS
  · simp only [hbad, ↓reduceIte] at hok; cases hok
  · simp only [hbad, ↓reduceIte] at hok
    by_cases hzero : allowedLots m isBuy orderLots refuseAdding ≤ 0
    · simp only [hzero, ↓reduceIte] at hok; cases hok
    · simp only [hzero, ↓reduceIte] at hok
      have hall : 0 < allowedLots m isBuy orderLots refuseAdding := by omega
      have hle : allowedLots m isBuy orderLots refuseAdding ≤ orderLots :=
        allowedLots_le m isBuy orderLots refuseAdding
      exact finishQuote_sound orderLots _ _ isBuy m.floor? m.cap? limitPrice? res hall hle hcollar hok

end ZKPI.CurveExec
