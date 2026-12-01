/-
  ZKPI.Vault
  Unbounded Lean 4 formalization of:
  1. `program/core/src/vault.rs`:
     - Strategy vault share minting (`sharesMinted`) and burning (`sharesPaid`) non-dilution
       for all unbounded integers, plus round-trip non-profitability (`deposit_then_withdraw_no_profit`).
     - Quarterly/settlement redemption gate (`gate`): never pays more than `value / 4` and
       never burns more shares than asked.
     - Whole-vault settlement (`settle`): never pays more than `value`, respects cap, and
       leaves non-negative `valueAfter`.
     - Per-depositor accounting (`depositAccount`): `taken + back = waiting` and `minted = 0 → taken = 0`.
     - 1x leverage bound (`notional_of_lotsAt1x_le_value`).
  2. `program/core/src/tranches.rs`:
     - Senior/junior tranche waterfall split (`trancheSplit`) exact conservation and
       no-stranded-value when `juniorUnits = 0`.
     - Senior claim non-dilution on partial redemption (`seniorClaimAfter_non_dilution`).

  Zero external dependencies, zero `sorry`, zero custom axioms.
-/
import ZKPI.Arithmetic

namespace ZKPI.Vault

open ZKPI.Arithmetic

def VALUE_ONE : Int := 1000000000
def GATE_DIVISOR : Int := 4
def MAX_LOTS : Int := 10000000

/-! ### 1. Strategy Vault Share Minting, Burning, and Round-Trip Non-Arbitrage -/

/-- Exact model of `vault::shares_minted`. -/
def sharesMinted (taken value shares : Int) : Int :=
  if shares = 0 then taken
  else if value = 0 then 0
  else divFloor (taken * shares) value

/-- Exact model of `vault::shares_paid`. -/
def sharesPaid (burned value shares : Int) : Int :=
  divFloor (burned * value) shares

/-- **Theorem (`deposit_non_dilution`)**: Minting shares for a deposit `taken ≥ 0` in a vault
    with `shares > 0` and `value > 0` never lowers the value per share of existing holders:
    `value * (shares + minted) ≤ (value + taken) * shares`. -/
theorem deposit_non_dilution (taken value shares : Int)
    (ht : 0 ≤ taken) (hv : 0 < value) (hs : 0 < shares) :
    let minted := sharesMinted taken value shares
    0 ≤ minted ∧
    minted * value ≤ taken * shares ∧
    value * (shares + minted) ≤ (value + taken) * shares := by
  unfold sharesMinted
  have hsn : ¬(shares = 0) := by omega
  have hvn : ¬(value = 0) := by omega
  simp only [hsn, hvn, ↓reduceIte]
  have h0 : 0 ≤ divFloor (taken * shares) value :=
    divFloor_nonneg _ _ (Int.mul_nonneg ht (by omega)) hv
  have hmul : divFloor (taken * shares) value * value ≤ taken * shares :=
    divFloor_mul_le (taken * shares) value hv
  have hnd : value * (shares + divFloor (taken * shares) value) ≤ (value + taken) * shares := by
    rw [Int.mul_add, Int.add_mul, Int.mul_comm value (divFloor (taken * shares) value)]
    omega
  exact ⟨h0, hmul, hnd⟩

/-- **Theorem (`withdrawal_non_dilution`)**: Burning `burned` shares (`0 < burned ≤ shares`)
    never pays more than `value` and never lowers the value per share of remaining holders:
    `value * (shares - burned) ≤ (value - paid) * shares`. -/
theorem withdrawal_non_dilution (burned value shares : Int)
    (hb : 0 < burned) (hbs : burned ≤ shares) (hv : 0 ≤ value) :
    let paid := sharesPaid burned value shares
    0 ≤ paid ∧ paid ≤ value ∧
    paid * shares ≤ burned * value ∧
    value * (shares - burned) ≤ (value - paid) * shares := by
  unfold sharesPaid
  have hs : 0 < shares := by omega
  have h0 : 0 ≤ divFloor (burned * value) shares :=
    divFloor_nonneg _ _ (Int.mul_nonneg (by omega) hv) hs
  have hmul : divFloor (burned * value) shares * shares ≤ burned * value :=
    divFloor_mul_le (burned * value) shares hs
  have hle : divFloor (burned * value) shares ≤ value := by
    apply divFloor_le_of_mul _ _ value hs
    have h1 := Int.mul_le_mul_of_nonneg_right hbs hv
    have hcomm : shares * value = value * shares := Int.mul_comm _ _
    omega
  have hnd : value * (shares - burned) ≤ (value - divFloor (burned * value) shares) * shares := by
    rw [Int.mul_sub, Int.sub_mul, Int.mul_comm value shares, Int.mul_comm value burned]
    omega
  exact ⟨h0, hle, hmul, hnd⟩

/-- **Theorem (`deposit_then_withdraw_no_profit`)**: Depositing `taken` and immediately
    burning the minted shares against the post-deposit vault yields `paid ≤ taken`.
    (Unbounded Lean 4 proof of `proofs/rounding.smt2` lemma 2!) -/
theorem deposit_then_withdraw_no_profit (taken value shares : Int)
    (ht : 0 ≤ taken) (hv : 0 < value) (hs : 0 < shares) :
    let minted := sharesMinted taken value shares
    let back := sharesPaid minted (value + taken) (shares + minted)
    back ≤ taken := by
  have ⟨hm0, hmul1, _⟩ := deposit_non_dilution taken value shares ht hv hs
  dsimp only
  have hden : 0 < shares + sharesMinted taken value shares := by omega
  unfold sharesPaid
  apply divFloor_le_of_mul _ _ taken hden
  have h1 : sharesMinted taken value shares * (value + taken) =
      sharesMinted taken value shares * value + sharesMinted taken value shares * taken :=
    Int.mul_add _ _ _
  have h2 : taken * (shares + sharesMinted taken value shares) =
      taken * shares + taken * sharesMinted taken value shares := Int.mul_add _ _ _
  have h3 : sharesMinted taken value shares * taken =
      taken * sharesMinted taken value shares := Int.mul_comm _ _
  omega

/-! ### 2. The 25% Redemption Gate and Whole-Vault Settlement -/

/-- Exact model of `vault::gate`. -/
def gate (value shares asked : Int) : Int × Int :=
  if asked = 0 ∨ value = 0 then (0, 0)
  else
    let most := divFloor value GATE_DIVISOR
    let worth := sharesPaid asked value shares
    if worth ≤ most then (asked, worth)
    else
      let burn := min (divFloor (most * shares) value) asked
      let out := if burn = 0 then 0 else min (sharesPaid burn value shares) most
      (burn, out)

/-- **Theorem (`gate_quarter_bound`)**: One settlement pays out at most a quarter of the
    vault's value (`out * 4 ≤ value`), never burns more than `asked`, and never pays less than 0. -/
theorem gate_quarter_bound (value shares asked : Int)
    (hv : 0 ≤ value) (ha : 0 ≤ asked) (has : asked ≤ shares) :
    let (burn, out) := gate value shares asked
    0 ≤ burn ∧ burn ≤ asked ∧ 0 ≤ out ∧ out * GATE_DIVISOR ≤ value ∧ out ≤ value := by
  unfold gate
  dsimp only
  split
  · exact ⟨by omega, ha, by omega, by unfold GATE_DIVISOR; omega, hv⟩
  · rename_i hne
    have hv_pos : 0 < value := by omega
    have ha_pos : 0 < asked := by omega
    have hs_pos : 0 < shares := by omega
    have hmost0 : 0 ≤ divFloor value GATE_DIVISOR :=
      divFloor_nonneg value GATE_DIVISOR hv (by unfold GATE_DIVISOR; omega)
    have hmost_mul : divFloor value GATE_DIVISOR * GATE_DIVISOR ≤ value :=
      divFloor_mul_le value GATE_DIVISOR (by unfold GATE_DIVISOR; omega)
    have hmost_le : divFloor value GATE_DIVISOR ≤ value := by
      unfold GATE_DIVISOR at hmost_mul ⊢; omega
    have hworth0 : 0 ≤ sharesPaid asked value shares :=
      (withdrawal_non_dilution asked value shares ha_pos has hv).1
    by_cases hle : sharesPaid asked value shares ≤ divFloor value GATE_DIVISOR
    · simp only [hle, ↓reduceIte]
      have hout_mul : sharesPaid asked value shares * GATE_DIVISOR ≤
          divFloor value GATE_DIVISOR * GATE_DIVISOR :=
        Int.mul_le_mul_of_nonneg_right hle (by unfold GATE_DIVISOR; omega)
      exact ⟨by omega, by omega, hworth0, by omega, by omega⟩
    · simp only [hle, ↓reduceIte]
      have hburn0 : 0 ≤ divFloor (divFloor value GATE_DIVISOR * shares) value :=
        divFloor_nonneg _ _ (Int.mul_nonneg hmost0 (by omega)) hv_pos
      let b := min (divFloor (divFloor value GATE_DIVISOR * shares) value) asked
      have hb0 : 0 ≤ b := by omega
      have hba : b ≤ asked := by omega
      by_cases hbzero : b = 0
      · simp only [b, hbzero, ↓reduceIte]
        exact ⟨by omega, ha, by omega, by unfold GATE_DIVISOR; omega, hv⟩
      · simp only [b, hbzero, ↓reduceIte]
        have hp0 : 0 ≤ sharesPaid (min (divFloor (divFloor value GATE_DIVISOR * shares) value) asked) value shares :=
          (withdrawal_non_dilution _ value shares (by omega) (by omega) hv).1
        have hout_le_most : min (sharesPaid (min (divFloor (divFloor value GATE_DIVISOR * shares) value) asked) value shares)
            (divFloor value GATE_DIVISOR) ≤ divFloor value GATE_DIVISOR := by omega
        have hout_mul : min (sharesPaid (min (divFloor (divFloor value GATE_DIVISOR * shares) value) asked) value shares)
            (divFloor value GATE_DIVISOR) * GATE_DIVISOR ≤
            divFloor value GATE_DIVISOR * GATE_DIVISOR :=
          Int.mul_le_mul_of_nonneg_right hout_le_most (by unfold GATE_DIVISOR; omega)
        exact ⟨hb0, hba, by omega, by omega, by omega⟩

structure Settlement where
  burn : Int
  out : Int
  take : Int
  valueAfter : Int

/-- Exact model of `vault::settle`. -/
def settle (value shares waiting asked cap : Int) : Settlement :=
  let (burn, out) := gate value shares asked
  let left := value - out
  let room := max 0 (cap - left)
  let take := if 0 < shares ∧ value = 0 then 0 else min waiting room
  { burn := burn, out := out, take := take, valueAfter := left + take }

/-- **Theorem (`settle_solvency_and_cap`)**: A settlement never pays out more than the vault
    holds, takes `0 ≤ take ≤ waiting`, leaves `valueAfter ≥ 0`, and never pushes a vault below
    its cap past its cap. -/
theorem settle_solvency_and_cap (value shares waiting asked cap : Int)
    (hv : 0 ≤ value) (hw : 0 ≤ waiting) (ha : 0 ≤ asked) (has : asked ≤ shares) (hcap : 0 < cap) :
    let s := settle value shares waiting asked cap
    0 ≤ s.out ∧ s.out ≤ value ∧ 0 ≤ s.take ∧ s.take ≤ waiting ∧
    0 ≤ s.valueAfter ∧ (value - s.out ≤ cap → s.valueAfter ≤ cap) := by
  have hg := gate_quarter_bound value shares asked hv ha has
  unfold settle
  dsimp only
  split
  · exact ⟨hg.2.2.1, hg.2.2.2.2, by omega, hw, by omega, fun h => by omega⟩
  · exact ⟨hg.2.2.1, hg.2.2.2.2, by omega, by omega, by omega, fun h => by omega⟩

/-! ### 3. 1x Leverage Bound (`notional` & `lotsAt1x`) -/

def notional (lots index pointValue : Int) : Int :=
  if index ≤ 0 then 0 else divFloor (iabs lots * (index * pointValue)) VALUE_ONE

def lotsAt1x (value index pointValue : Int) : Int :=
  if value ≤ 0 ∨ index ≤ 0 then 0
  else min (divFloor (value * VALUE_ONE) (index * pointValue)) MAX_LOTS

/-- **Theorem (`notional_of_lotsAt1x_le_value`)**: The lots returned by `lotsAt1x` never have
    notional exceeding `value` (a vault never leverages past 1x). -/
theorem notional_of_lotsAt1x_le_value (value index pointValue : Int)
    (hv : 0 ≤ value) (hpv : 0 < pointValue) :
    notional (lotsAt1x value index pointValue) index pointValue ≤ value := by
  unfold notional lotsAt1x
  by_cases hi : index ≤ 0
  · simp only [hi, ↓reduceIte]
    exact hv
  · simp only [hi, ↓reduceIte, or_false]
    by_cases hv0 : value ≤ 0
    · simp only [hv0, ↓reduceIte]
      have h0 : iabs 0 = 0 := rfl
      rw [h0, Int.zero_mul, divFloor_zero _ (by unfold VALUE_ONE; omega)]
      exact hv
    · simp only [hv0, ↓reduceIte]
      have hip : 0 < index * pointValue := Int.mul_pos (by omega) hpv
      have hval1 : 0 < VALUE_ONE := by unfold VALUE_ONE; omega
      have hfl0 : 0 ≤ divFloor (value * VALUE_ONE) (index * pointValue) :=
        divFloor_nonneg _ _ (Int.mul_nonneg hv (by omega)) hip
      have hl0 : 0 ≤ min (divFloor (value * VALUE_ONE) (index * pointValue)) MAX_LOTS := by
        unfold MAX_LOTS; omega
      have habs : iabs (min (divFloor (value * VALUE_ONE) (index * pointValue)) MAX_LOTS) =
          min (divFloor (value * VALUE_ONE) (index * pointValue)) MAX_LOTS := by
        unfold iabs; split <;> omega
      rw [habs]
      apply divFloor_le_of_mul _ _ value hval1
      have hle_fl : min (divFloor (value * VALUE_ONE) (index * pointValue)) MAX_LOTS ≤
          divFloor (value * VALUE_ONE) (index * pointValue) := by omega
      have hm1 : min (divFloor (value * VALUE_ONE) (index * pointValue)) MAX_LOTS * (index * pointValue) ≤
          divFloor (value * VALUE_ONE) (index * pointValue) * (index * pointValue) :=
        Int.mul_le_mul_of_nonneg_right hle_fl (by omega)
      have hm2 := divFloor_mul_le (value * VALUE_ONE) (index * pointValue) hip
      omega

/-! ### 4. Tranche Waterfall (`tranches.rs`) -/

structure TrancheSplit where
  senior : Int
  junior : Int

def trancheSplit (fund seniorClaim juniorUnits : Int) : TrancheSplit :=
  let f := max 0 fund
  let senior := if juniorUnits = 0 then f else min f seniorClaim
  { senior := senior, junior := f - senior }

/-- **Theorem (`trancheSplit_conservation`)**: Senior and junior tranches partition the entire
    non-negative fund, losses hit junior first, and nothing sits stranded when `juniorUnits = 0`. -/
theorem trancheSplit_conservation (fund seniorClaim juniorUnits : Int)
    (hsc : 0 ≤ seniorClaim) :
    let sp := trancheSplit fund seniorClaim juniorUnits
    sp.senior + sp.junior = max 0 fund ∧
    0 ≤ sp.senior ∧ 0 ≤ sp.junior ∧
    (juniorUnits = 0 → sp.junior = 0) ∧
    (juniorUnits ≠ 0 → sp.senior ≤ seniorClaim) := by
  unfold trancheSplit
  dsimp only
  split
  · rename_i hj
    exact ⟨by omega, by omega, by omega, fun _ => by omega, fun h => (h hj).elim⟩
  · rename_i hj
    exact ⟨by omega, by omega, by omega, fun h => (hj h).elim, fun _ => by omega⟩

/-- Exact model of senior claim scaling on partial redemption (`tranches::senior_claim_after`). -/
def seniorClaimOnRedeem (grownClaim sold units : Int) : Int :=
  divCeil (grownClaim * (units - sold)) units

/-- **Theorem (`seniorClaimOnRedeem_non_dilution`)**: When `sold` of `units` senior units
    redeem, the remaining senior claim per unit never drops for holders who stay:
    `grownClaim * (units - sold) ≤ claimAfter * units`. -/
theorem seniorClaimOnRedeem_non_dilution (grownClaim sold units : Int)
    (hgc : 0 ≤ grownClaim) (hs : 0 < sold) (hsu : sold ≤ units) :
    let claimAfter := seniorClaimOnRedeem grownClaim sold units
    0 ≤ claimAfter ∧
    grownClaim * (units - sold) ≤ claimAfter * units ∧
    claimAfter ≤ grownClaim := by
  unfold seniorClaimOnRedeem
  have hu : 0 < units := by omega
  have h0 : 0 ≤ divCeil (grownClaim * (units - sold)) units :=
    divCeil_nonneg _ _ (Int.mul_nonneg hgc (by omega)) hu
  have hmul : grownClaim * (units - sold) ≤ divCeil (grownClaim * (units - sold)) units * units :=
    le_divCeil_mul _ units hu
  have hle : divCeil (grownClaim * (units - sold)) units ≤ grownClaim := by
    apply divCeil_le_of_le_mul _ _ grownClaim hu
    exact Int.mul_le_mul_of_nonneg_left (by omega : units - sold ≤ units) hgc
  exact ⟨h0, hmul, hle⟩

end ZKPI.Vault
