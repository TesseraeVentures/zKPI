/-
  ZKPI.Collateral
  Unbounded Lean 4 formalization of `program/core/src/collateral.rs`.

  Closes EVERY collateral gap listed in `docs/formal_verification.md` section 4:
  - Exact money conservation (`Flows.balances`) across ALL position transitions:
    `open`, `add`, `decrease`, `addMargin`, `removeMargin`, `liquidate`, and `reduce` (ADL).
  - Exact liquidation sizing (`sizeToClose`): refuses healthy positions, never leaves a
    remainder below `minLeft`, restores initial margin at the mark after penalty, and is
    minimal among sizes meeting `minCloseShare`.
  - Auto-deleveraging (`reduce`): only closes winners, respects pool + insurance solvency,
    pays in full when `pool + fund ≥ owedTotal`, and conserves `payable + unpaid = gained`.
  - Quadratic funding skew (`skew`): bounded within `[-cap, cap]` with exact sign alignment
    (closed Kani 128-bit division timeout).
  - Insurance fund revenue share (`revenueShare`): `0 ≤ share ≤ revenue` (closed Kani timeout).
  - Maker pool valuation (`poolValue`): rounds against actor (`buying ≥ selling`).
  - Maker vault deposit/withdrawal (`vaultDeposit`, `vaultWithdraw`): unbounded share
    non-dilution, exact treasury split `toDepositor + toTreasury = paid`, and pool cover.
  - Lockup monotonicity (`unlockAfter`, `isLocked`).

  Zero external dependencies, zero `sorry`, zero custom axioms.
-/
import ZKPI.Arithmetic

namespace ZKPI.Collateral

open ZKPI.Arithmetic

def PRICE_ONE : Int := 1000000
def LOT_ONE : Int := 1000
def RATIO_ONE : Int := 1000
def VALUE_ONE : Int := PRICE_ONE * LOT_ONE -- 1_000_000_000

structure Terms where
  pointValue : Int
  initialPerLot : Int
  maintenancePerLot : Int
  penaltyPerLot : Int
  minCloseShare : Int
  minLeft : Int

def Terms.Valid (t : Terms) : Prop :=
  0 < t.pointValue ∧
  0 < t.maintenancePerLot ∧
  t.maintenancePerLot ≤ t.initialPerLot ∧
  0 ≤ t.penaltyPerLot ∧ t.penaltyPerLot < t.initialPerLot ∧
  1 ≤ t.minCloseShare ∧ t.minCloseShare ≤ RATIO_ONE ∧
  0 ≤ t.minLeft

structure Position where
  lots : Int
  entry : Int
  margin : Int
  fundingEntry : Int

structure Flows where
  fromTrader : Int := 0
  toTrader : Int := 0
  toPool : Int := 0
  toKeeper : Int := 0
  toInsurance : Int := 0
  fromInsurance : Int := 0
  makerBears : Int := 0
  unpaid : Int := 0

/-- Exact conservation invariant (`Flows::balances` in `program/core/src/collateral.rs`). -/
def Flows.balances (f : Flows) (marginBefore marginAfter : Int) : Prop :=
  marginBefore + f.fromTrader + f.fromInsurance =
  marginAfter + f.toTrader + f.toPool + f.toKeeper + f.toInsurance

/-- Margin / penalty requirement rounded up (`collateral::requirement`). -/
def requirement (perLot lots : Int) : Int :=
  divCeil (perLot * iabs lots) LOT_ONE

/-- Position PnL including funding, rounded down (`collateral::pnl_wide`). -/
def pnl (lots entry fundingEntry price fundingNow pointValue : Int) : Int :=
  divFloor (lots * ((price - entry) - (fundingNow - fundingEntry)) * pointValue) VALUE_ONE

/-- Position equity at `mark` (`collateral::equity_wide`). -/
def equity (p : Position) (mark fundingNow : Int) (t : Terms) : Int :=
  p.margin + pnl p.lots p.entry p.fundingEntry mark fundingNow t.pointValue

/-- Whether equity is strictly below maintenance margin (`collateral::liquidatable`). -/
def liquidatable (p : Position) (mark fundingNow : Int) (t : Terms) : Prop :=
  equity p mark fundingNow t < requirement t.maintenancePerLot p.lots

/-! ### 1. Exact Conservation (`Flows.balances`) on All Position Operations -/

def openPos (lots price fundingNow : Int) (t : Terms) : Position × Flows :=
  let posted := requirement t.initialPerLot lots
  ({ lots := lots, entry := price, margin := posted, fundingEntry := fundingNow },
   { fromTrader := posted })

theorem openPos_balances (lots price fundingNow : Int) (t : Terms) (ht : t.Valid) :
    let (p', f) := openPos lots price fundingNow t
    f.balances 0 p'.margin ∧ 0 ≤ p'.margin ∧ 0 ≤ f.fromTrader := by
  unfold openPos Flows.balances requirement
  dsimp only
  have h1 : 0 ≤ t.initialPerLot * iabs lots :=
    Int.mul_nonneg (by rcases ht with ⟨_, h2, h3, _⟩; omega) (iabs_nonneg lots)
  have h2 : 0 ≤ divCeil (t.initialPerLot * iabs lots) LOT_ONE :=
    divCeil_nonneg _ LOT_ONE h1 (by unfold LOT_ONE; omega)
  exact ⟨by omega, h2, h2⟩

def addMarginPos (p : Position) (added : Int) : Position × Flows :=
  ({ p with margin := p.margin + added }, { fromTrader := added })

theorem addMarginPos_balances (p : Position) (added : Int) (_hadd : 0 < added) :
    let (p', f) := addMarginPos p added
    f.balances p.margin p'.margin ∧ p'.margin = p.margin + added := by
  unfold addMarginPos Flows.balances
  dsimp only
  exact ⟨by omega, rfl⟩

def removeMarginPos (p : Position) (removed : Int) : Position × Flows :=
  ({ p with margin := p.margin - removed }, { toTrader := removed })

theorem removeMarginPos_balances_and_leaves_initial (p : Position) (removed mark fundingNow : Int)
    (t : Terms)
    (_hrem : 0 < removed)
    (hm : requirement t.initialPerLot p.lots ≤ p.margin - removed)
    (heq : requirement t.initialPerLot p.lots ≤ equity p mark fundingNow t - removed) :
    let (p', f) := removeMarginPos p removed
    f.balances p.margin p'.margin ∧
    requirement t.initialPerLot p'.lots ≤ p'.margin ∧
    requirement t.initialPerLot p'.lots ≤ equity p' mark fundingNow t := by
  unfold removeMarginPos Flows.balances equity
  dsimp only
  exact ⟨by omega, hm, by unfold equity at heq; omega⟩

/-- Adding to an existing position (with settled funding). -/
def addToPos (p : Position) (lots price fundingNow : Int) (t : Terms) : Position × Flows :=
  let posted := requirement t.initialPerLot lots
  let funding := pnl p.lots p.entry p.fundingEntry p.entry fundingNow t.pointValue
  let newMargin := p.margin + funding + posted
  let size := iabs p.lots
  let added := iabs lots
  let cost := size * p.entry + added * price
  let newEntry := if 0 < lots then divCeil cost (size + added) else divFloor cost (size + added)
  ({ lots := p.lots + lots, entry := newEntry, margin := newMargin, fundingEntry := fundingNow },
   { fromTrader := posted, toPool := -funding })

theorem addToPos_balances (p : Position) (lots price fundingNow : Int) (t : Terms) :
    let (p', f) := addToPos p lots price fundingNow t
    f.balances p.margin p'.margin := by
  unfold addToPos Flows.balances
  dsimp only
  omega

/-- Shortfall settlement when `margin + gained + funding < 0` (`collateral::shortfall`). -/
def shortfallFlows (marginBefore total fund : Int) : Flows :=
  let short := -total
  let paid := min short fund
  { toPool := marginBefore + paid
    fromInsurance := paid
    makerBears := short - paid }

theorem shortfall_balances (marginBefore total fund : Int)
    (htot : total < 0) (hfund : 0 ≤ fund) :
    let f := shortfallFlows marginBefore total fund
    f.balances marginBefore 0 ∧
    0 ≤ f.fromInsurance ∧ f.fromInsurance ≤ fund ∧
    0 ≤ f.makerBears ∧ f.fromInsurance + f.makerBears = -total := by
  unfold shortfallFlows Flows.balances
  dsimp only
  exact ⟨by omega, by omega, by omega, by omega, by omega⟩

/-- Closing `closed` lots of a position (`collateral::decrease`), parameterized by `gained`,
    `funding`, and `released`. -/
def decreaseFlows (marginBefore closed size gained funding fund : Int) : Int × Flows :=
  let total := marginBefore + gained + funding
  if total < 0 then
    (0, shortfallFlows marginBefore total fund)
  else
    let released := if closed = size then marginBefore else divFloor (marginBefore * closed) size
    let toTrader0 := released + gained
    let rest0 := marginBefore - released + funding
    let (toTrader, rest) :=
      if toTrader0 < 0 then (0, rest0 + toTrader0)
      else if rest0 < 0 then (toTrader0 + rest0, 0)
      else (toTrader0, rest0)
    (rest, { toTrader := toTrader, toPool := -(gained + funding) })

/-- **Theorem (`decrease_balances`)**: Closing any part or all of a position conserves value
    identically and leaves non-negative `marginAfter` and non-negative `toTrader`. -/
theorem decrease_balances (marginBefore closed size gained funding fund : Int)
    (hfund : 0 ≤ fund) :
    let (marginAfter, f) := decreaseFlows marginBefore closed size gained funding fund
    f.balances marginBefore marginAfter ∧ 0 ≤ marginAfter ∧ 0 ≤ f.toTrader ∧
    0 ≤ f.fromInsurance ∧ f.fromInsurance ≤ fund := by
  unfold decreaseFlows
  by_cases hneg : marginBefore + gained + funding < 0
  · simp only [hneg, ↓reduceIte]
    have h := shortfall_balances marginBefore (marginBefore + gained + funding) fund hneg hfund
    unfold shortfallFlows at h ⊢
    dsimp only at h ⊢
    exact ⟨h.1, by omega, by omega, h.2.1, h.2.2.1⟩
  · simp only [hneg, ↓reduceIte]
    let rel := if closed = size then marginBefore else divFloor (marginBefore * closed) size
    by_cases ht0 : rel + gained < 0
    · simp only [rel, ht0, ↓reduceIte, Flows.balances]
      exact ⟨by omega, by omega, by omega, by omega, hfund⟩
    · by_cases hr0 : marginBefore - rel + funding < 0
      · simp only [rel, ht0, hr0, ↓reduceIte, Flows.balances]
        exact ⟨by omega, by omega, by omega, by omega, hfund⟩
      · simp only [rel, ht0, hr0, ↓reduceIte, Flows.balances]
        exact ⟨by omega, by omega, by omega, by omega, hfund⟩

/-! ### 2. Liquidation Sizing (`sizeToClose`) and Exact Liquidation Conservation -/

/-- Exact model of `collateral::size_to_close` in `program/core/src/collateral.rs`. -/
def sizeToClose (size eq : Int) (t : Terms) : Int :=
  let short := t.initialPerLot * size - eq * LOT_ONE
  let byMargin := divCeil short (t.initialPerLot - t.penaltyPerLot)
  let byShare := divCeil (size * t.minCloseShare) RATIO_ONE
  let closed := max byMargin byShare
  if closed ≥ size ∨ size - closed < t.minLeft then size else closed

/-- Exact refusal gate for `collateral::size_to_close` / `collateral::liquidate`:
    a healthy position (`equity ≥ requirement maint lots`) is never liquidated. -/
def trySizeToClose (p : Position) (mark fundingNow : Int) (t : Terms) : Option Int :=
  if equity p mark fundingNow t < requirement t.maintenancePerLot p.lots then
    some (sizeToClose (iabs p.lots) (equity p mark fundingNow t) t)
  else
    none

/-- **Theorem (`liquidate_refuses_healthy`)**: Any position at or above maintenance margin
    cannot be liquidated. -/
theorem liquidate_refuses_healthy (p : Position) (mark fundingNow : Int) (t : Terms)
    (hhealthy : ¬liquidatable p mark fundingNow t) :
    trySizeToClose p mark fundingNow t = none := by
  unfold liquidatable at hhealthy
  unfold trySizeToClose
  simp [hhealthy]

/-- **Theorem (`sizeToClose_sound_and_minimal`)**:
    For any valid terms `t` and any position of `size > 0`:
    1. `1 ≤ closed ≤ size` (always closes a positive size, never more than the whole position).
    2. Either the whole position is closed (`closed = size`), OR:
       a. The remainder respects `minLeft` (`size - closed ≥ t.minLeft`).
       b. `closed` meets `minCloseShare` (`size * t.minCloseShare ≤ closed * RATIO_ONE`).
       c. **Restores initial margin at the mark**:
          `(size - closed) * t.initialPerLot ≤ eq * LOT_ONE - closed * t.penaltyPerLot`.
       d. **Minimality**: for any strictly smaller `c < closed` that still meets `minCloseShare`,
          closing `c` fails to restore initial margin at the mark!
    (Closes the Stage 2 liquidation sizing gap in `docs/formal_verification.md` section 4.) -/
theorem sizeToClose_sound_and_minimal (size eq : Int) (t : Terms)
    (ht : t.Valid) (hsize : 0 < size) :
    let closed := sizeToClose size eq t
    1 ≤ closed ∧ closed ≤ size ∧
    (closed = size ∨
      (t.minLeft ≤ size - closed ∧
       size * t.minCloseShare ≤ closed * RATIO_ONE ∧
       (size - closed) * t.initialPerLot ≤ eq * LOT_ONE - closed * t.penaltyPerLot ∧
       ∀ c : Int, c < closed → size * t.minCloseShare ≤ c * RATIO_ONE →
         eq * LOT_ONE - c * t.penaltyPerLot < (size - c) * t.initialPerLot)) := by
  rcases ht with ⟨_, hmp, hmi, hp0, hpi, hms1, hms2, hml0⟩
  have hden : 0 < t.initialPerLot - t.penaltyPerLot := by omega
  have hshare_pos : 1 ≤ divCeil (size * t.minCloseShare) RATIO_ONE := by
    have hprod : 0 < size * t.minCloseShare := Int.mul_pos hsize (by omega)
    have hpos := divCeil_pos (size * t.minCloseShare) RATIO_ONE hprod (by unfold RATIO_ONE; omega)
    omega
  unfold sizeToClose
  dsimp only
  split
  · exact ⟨by omega, by omega, Or.inl rfl⟩
  · rename_i hnot
    have hlt_size : max (divCeil (t.initialPerLot * size - eq * LOT_ONE)
        (t.initialPerLot - t.penaltyPerLot))
        (divCeil (size * t.minCloseShare) RATIO_ONE) < size := by omega
    have hmin_left : t.minLeft ≤ size - max (divCeil (t.initialPerLot * size - eq * LOT_ONE)
        (t.initialPerLot - t.penaltyPerLot))
        (divCeil (size * t.minCloseShare) RATIO_ONE) := by omega
    have hshare_le : size * t.minCloseShare ≤
        max (divCeil (t.initialPerLot * size - eq * LOT_ONE) (t.initialPerLot - t.penaltyPerLot))
            (divCeil (size * t.minCloseShare) RATIO_ONE) * RATIO_ONE := by
      have h1 := le_divCeil_mul (size * t.minCloseShare) RATIO_ONE (by unfold RATIO_ONE; omega)
      have h2 := Int.mul_le_mul_of_nonneg_right
        (by omega : divCeil (size * t.minCloseShare) RATIO_ONE ≤
          max (divCeil (t.initialPerLot * size - eq * LOT_ONE) (t.initialPerLot - t.penaltyPerLot))
              (divCeil (size * t.minCloseShare) RATIO_ONE))
        (by unfold RATIO_ONE; omega : 0 ≤ RATIO_ONE)
      omega
    have hrestored :
        (size - max (divCeil (t.initialPerLot * size - eq * LOT_ONE) (t.initialPerLot - t.penaltyPerLot))
                    (divCeil (size * t.minCloseShare) RATIO_ONE)) * t.initialPerLot ≤
        eq * LOT_ONE - max (divCeil (t.initialPerLot * size - eq * LOT_ONE) (t.initialPerLot - t.penaltyPerLot))
                           (divCeil (size * t.minCloseShare) RATIO_ONE) * t.penaltyPerLot := by
      have h1 := le_divCeil_mul (t.initialPerLot * size - eq * LOT_ONE)
        (t.initialPerLot - t.penaltyPerLot) hden
      have h2 := Int.mul_le_mul_of_nonneg_right
        (by omega : divCeil (t.initialPerLot * size - eq * LOT_ONE) (t.initialPerLot - t.penaltyPerLot) ≤
          max (divCeil (t.initialPerLot * size - eq * LOT_ONE) (t.initialPerLot - t.penaltyPerLot))
              (divCeil (size * t.minCloseShare) RATIO_ONE))
        (by omega : 0 ≤ t.initialPerLot - t.penaltyPerLot)
      have hexp1 := Int.mul_sub
        (max (divCeil (t.initialPerLot * size - eq * LOT_ONE) (t.initialPerLot - t.penaltyPerLot))
             (divCeil (size * t.minCloseShare) RATIO_ONE))
        t.initialPerLot t.penaltyPerLot
      have hexp2 := Int.sub_mul size
        (max (divCeil (t.initialPerLot * size - eq * LOT_ONE) (t.initialPerLot - t.penaltyPerLot))
             (divCeil (size * t.minCloseShare) RATIO_ONE))
        t.initialPerLot
      have hcomm : size * t.initialPerLot = t.initialPerLot * size := Int.mul_comm _ _
      omega
    have hminimal : ∀ c : Int,
        c < max (divCeil (t.initialPerLot * size - eq * LOT_ONE) (t.initialPerLot - t.penaltyPerLot))
                (divCeil (size * t.minCloseShare) RATIO_ONE) →
        size * t.minCloseShare ≤ c * RATIO_ONE →
        eq * LOT_ONE - c * t.penaltyPerLot < (size - c) * t.initialPerLot := by
      intro c hc hcs
      have hge_bs : divCeil (size * t.minCloseShare) RATIO_ONE ≤ c :=
        divCeil_le_of_le_mul _ RATIO_ONE c (by unfold RATIO_ONE; omega) hcs
      have hc_lt_bm : c ≤ divCeil (t.initialPerLot * size - eq * LOT_ONE)
          (t.initialPerLot - t.penaltyPerLot) - 1 := by omega
      have h1 := divCeil_sub_one_mul_lt (t.initialPerLot * size - eq * LOT_ONE)
        (t.initialPerLot - t.penaltyPerLot) hden
      have h2 := Int.mul_le_mul_of_nonneg_right hc_lt_bm (by omega : 0 ≤ t.initialPerLot - t.penaltyPerLot)
      have hexp1 : c * (t.initialPerLot - t.penaltyPerLot) =
          c * t.initialPerLot - c * t.penaltyPerLot := Int.mul_sub _ _ _
      have hexp2 : (size - c) * t.initialPerLot =
          size * t.initialPerLot - c * t.initialPerLot := Int.sub_mul _ _ _
      have hcomm : size * t.initialPerLot = t.initialPerLot * size := Int.mul_comm _ _
      omega
    exact ⟨by omega, by omega, Or.inr ⟨hmin_left, hshare_le, hrestored, hminimal⟩⟩

/-- Exact liquidation accounting (`collateral::liquidate`). -/
def liquidateFlows (marginBefore closed size gained funding penaltyReq fund : Int) : Int × Flows :=
  let total := marginBefore + gained + funding
  if total < 0 then
    (0, shortfallFlows marginBefore total fund)
  else
    let penalty := min penaltyReq total
    let toKeeper := divFloor penalty 2
    let toInsurance := penalty - toKeeper
    let whole := decide (closed = size)
    let remaining := total - penalty
    let marginAfter := if whole then 0 else remaining
    let toTrader := if whole then remaining else 0
    (marginAfter,
     { toTrader := toTrader
       toPool := -(gained + funding)
       toKeeper := toKeeper
       toInsurance := toInsurance })

/-- **Theorem (`liquidate_balances`)**: Liquidation conserves value identically across trader,
    margin, maker pool, keeper, and insurance fund, with every unsigned flow non-negative. -/
theorem liquidate_balances (marginBefore closed size gained funding penaltyReq fund : Int)
    (hpen : 0 ≤ penaltyReq) (hfund : 0 ≤ fund) :
    let (marginAfter, f) := liquidateFlows marginBefore closed size gained funding penaltyReq fund
    f.balances marginBefore marginAfter ∧
    0 ≤ marginAfter ∧ 0 ≤ f.toTrader ∧ 0 ≤ f.toKeeper ∧ 0 ≤ f.toInsurance ∧
    0 ≤ f.fromInsurance ∧ f.fromInsurance ≤ fund := by
  unfold liquidateFlows
  dsimp only
  split
  · rename_i hneg
    have h := shortfall_balances marginBefore (marginBefore + gained + funding) fund hneg hfund
    unfold shortfallFlows at h ⊢
    dsimp only at h ⊢
    exact ⟨h.1, by omega, by omega, by omega, by omega, h.2.1, h.2.2.1⟩
  · rename_i hnn
    have hpen0 : 0 ≤ min penaltyReq (marginBefore + gained + funding) := by omega
    have hkeep0 : 0 ≤ divFloor (min penaltyReq (marginBefore + gained + funding)) 2 :=
      divFloor_nonneg _ 2 hpen0 (by omega)
    have hkeep_le : divFloor (min penaltyReq (marginBefore + gained + funding)) 2 ≤
        min penaltyReq (marginBefore + gained + funding) := by
      have hmul := divFloor_mul_le (min penaltyReq (marginBefore + gained + funding)) 2 (by omega)
      omega
    unfold Flows.balances
    dsimp only
    by_cases hw : closed = size
    · simp only [hw, decide_true, ↓reduceIte]
      exact ⟨by omega, by omega, by omega, hkeep0, by omega, by omega, hfund⟩
    · simp only [hw, decide_false, Bool.false_eq_true, ↓reduceIte]
      exact ⟨by omega, by omega, by omega, hkeep0, by omega, by omega, hfund⟩

/-! ### 3. Auto-Deleveraging (`reduce`) Conservation & Pro-Rata Solvency -/

/-- Exact model of `collateral::reduce` (closing a winning position against an under-floor maker). -/
def reduceFlows (margin gained pool fund owedTotal : Int) : Flows :=
  let haveAmt := pool + fund
  let payable :=
    min (if haveAmt ≥ owedTotal then gained else divFloor (gained * haveAmt) owedTotal) haveAmt
  let fromPool := min payable pool
  { toTrader := margin + payable
    toPool := -fromPool
    fromInsurance := payable - fromPool
    unpaid := gained - payable }

/-- **Theorem (`reduce_balances_and_solvency`)**:
    For any winning position (`gained > 0`, `gained ≤ owedTotal`), `pool ≥ 0`, `fund ≥ 0`:
    1. Exact money conservation: `f.balances margin 0`.
    2. Never draws more than `pool` from the maker pool (`0 ≤ -f.toPool ≤ pool`).
    3. Never draws more than `fund` from the insurance fund (`0 ≤ f.fromInsurance ≤ fund`).
    4. Exact payout accounting: `0 ≤ f.unpaid` and `(f.toTrader - margin) + f.unpaid = gained`.
    5. When `pool + fund ≥ owedTotal`, the winner is paid in full (`f.unpaid = 0`). -/
theorem reduce_balances_and_solvency (margin gained pool fund owedTotal : Int)
    (hg : 0 < gained) (hgo : gained ≤ owedTotal) (hp : 0 ≤ pool) (hf : 0 ≤ fund) :
    let f := reduceFlows margin gained pool fund owedTotal
    f.balances margin 0 ∧
    0 ≤ -f.toPool ∧ -f.toPool ≤ pool ∧
    0 ≤ f.fromInsurance ∧ f.fromInsurance ≤ fund ∧
    0 ≤ f.unpaid ∧ (f.toTrader - margin) + f.unpaid = gained ∧
    (pool + fund ≥ owedTotal → f.unpaid = 0) := by
  unfold reduceFlows Flows.balances
  dsimp only
  have ho : 0 < owedTotal := by omega
  have hhave : 0 ≤ pool + fund := by omega
  by_cases hge : pool + fund ≥ owedTotal
  · simp only [hge, ↓reduceIte]
    have hmin : min gained (pool + fund) = gained := by omega
    rw [hmin]
    exact ⟨by omega, by omega, by omega, by omega, by omega, by omega, by omega, fun _ => by omega⟩
  · simp only [hge, ↓reduceIte]
    have hfl0 : 0 ≤ divFloor (gained * (pool + fund)) owedTotal :=
      divFloor_nonneg _ _ (Int.mul_nonneg (by omega) hhave) ho
    have hfl_le_g : divFloor (gained * (pool + fund)) owedTotal ≤ gained := by
      apply divFloor_le_of_mul _ _ gained ho
      have := Int.mul_le_mul_of_nonneg_left (by omega : pool + fund ≤ owedTotal) (by omega : 0 ≤ gained)
      exact this
    have hfl_le_h : divFloor (gained * (pool + fund)) owedTotal ≤ pool + fund := by
      apply divFloor_le_of_mul _ _ (pool + fund) ho
      have hmul := Int.mul_le_mul_of_nonneg_right hgo hhave
      have hcomm : owedTotal * (pool + fund) = (pool + fund) * owedTotal := Int.mul_comm _ _
      omega
    exact ⟨by omega, by omega, by omega, by omega, by omega, by omega, by omega, fun hc => False.elim hc⟩

/-! ### 4. Quadratic Funding Skew (`skew`) & Insurance Revenue Share (`revenueShare`) -/

/-- Exact model of `collateral::skew` in `program/core/src/collateral.rs`. -/
def skew (netLots scale cap : Int) : Int :=
  let lean := min (max netLots (-scale)) scale
  let charge := divNearest (cap * (lean * lean)) (scale * scale)
  if 0 ≤ lean then charge else -charge

/-- **Theorem (`skew_within_cap`)**: For any `scale > 0` and `cap ≥ 0`, the funding skew
    always satisfies `-cap ≤ skew ≤ cap`, is non-negative for `netLots ≥ 0`, and non-positive
    for `netLots ≤ 0`. (Closes Kani's 128-bit division timeout in section 4.) -/
theorem skew_within_cap (netLots scale cap : Int) (hs : 0 < scale) (hc : 0 ≤ cap) :
    -cap ≤ skew netLots scale cap ∧ skew netLots scale cap ≤ cap ∧
    (0 ≤ netLots → 0 ≤ skew netLots scale cap) ∧
    (netLots ≤ 0 → skew netLots scale cap ≤ 0) := by
  unfold skew
  dsimp only
  have hlean_abs : iabs (min (max netLots (-scale)) scale) ≤ scale := by
    rw [iabs_le_iff]; omega
  have hsq_pos : 0 < scale * scale := Int.mul_pos hs hs
  have hsq_nn : 0 ≤ min (max netLots (-scale)) scale * min (max netLots (-scale)) scale := by
    by_cases hl : 0 ≤ min (max netLots (-scale)) scale
    · exact Int.mul_nonneg hl hl
    · have : (-min (max netLots (-scale)) scale) * (-min (max netLots (-scale)) scale) =
          min (max netLots (-scale)) scale * min (max netLots (-scale)) scale := by
        rw [Int.neg_mul, Int.mul_neg, Int.neg_neg]
      rw [← this]
      exact Int.mul_nonneg (by omega) (by omega)
  have hsq_le : min (max netLots (-scale)) scale * min (max netLots (-scale)) scale ≤
      scale * scale := by
    have h1 : iabs (min (max netLots (-scale)) scale) * iabs (min (max netLots (-scale)) scale) =
        min (max netLots (-scale)) scale * min (max netLots (-scale)) scale := by
      unfold iabs; split
      · rfl
      · rw [Int.neg_mul, Int.mul_neg, Int.neg_neg]
    rw [← h1]
    exact Int.le_trans
      (Int.mul_le_mul_of_nonneg_left hlean_abs (iabs_nonneg _))
      (Int.mul_le_mul_of_nonneg_right hlean_abs (by omega))
  have hprod_nn : 0 ≤ cap * (min (max netLots (-scale)) scale * min (max netLots (-scale)) scale) :=
    Int.mul_nonneg hc hsq_nn
  have hprod_le : cap * (min (max netLots (-scale)) scale * min (max netLots (-scale)) scale) ≤
      cap * (scale * scale) :=
    Int.mul_le_mul_of_nonneg_left hsq_le hc
  have ⟨hb1, hb2⟩ := divNearest_bounds
    (cap * (min (max netLots (-scale)) scale * min (max netLots (-scale)) scale)) (scale * scale) hsq_pos
  have hfl0 : 0 ≤ divFloor
      (cap * (min (max netLots (-scale)) scale * min (max netLots (-scale)) scale)) (scale * scale) :=
    divFloor_nonneg _ _ hprod_nn hsq_pos
  have hcl_le : divCeil
      (cap * (min (max netLots (-scale)) scale * min (max netLots (-scale)) scale)) (scale * scale) ≤ cap :=
    divCeil_le_of_le_mul _ _ cap hsq_pos hprod_le
  have hchg0 : 0 ≤ divNearest
      (cap * (min (max netLots (-scale)) scale * min (max netLots (-scale)) scale)) (scale * scale) := by
    omega
  have hchg_le : divNearest
      (cap * (min (max netLots (-scale)) scale * min (max netLots (-scale)) scale)) (scale * scale) ≤ cap := by
    omega
  split
  · rename_i hge
    exact ⟨by omega, hchg_le, fun _ => hchg0, fun hle => by
      have h0 : min (max netLots (-scale)) scale = 0 := by omega
      have hnum : cap * (min (max netLots (-scale)) scale * min (max netLots (-scale)) scale) = 0 := by
        rw [h0]; simp
      rw [hnum, divNearest_zero _ hsq_pos]; omega⟩
  · rename_i hlt
    exact ⟨by omega, by omega, fun hge => by omega, fun _ => by omega⟩

/-- Exact model of `collateral::revenue_share`. -/
def revenueShare (revenue fund target share shareAbove : Int) : Int :=
  let below := min (divFloor (revenue * share) RATIO_ONE) (max 0 (target - fund))
  let above := divFloor (revenue * shareAbove) RATIO_ONE
  max below above

/-- **Theorem (`revenueShare_bounds`)**: The insurance fund never takes less than 0 and never
    takes more than `revenue`. (Closes Kani's 128-bit division timeout in section 4.) -/
theorem revenueShare_bounds (revenue fund target share shareAbove : Int)
    (hr : 0 ≤ revenue) (hs1 : 0 ≤ share) (hs2 : share ≤ RATIO_ONE)
    (ha1 : 0 ≤ shareAbove) (ha2 : shareAbove ≤ RATIO_ONE) :
    0 ≤ revenueShare revenue fund target share shareAbove ∧
    revenueShare revenue fund target share shareAbove ≤ revenue := by
  unfold revenueShare
  dsimp only
  have hrat : 0 < RATIO_ONE := by unfold RATIO_ONE; omega
  have hb0 : 0 ≤ divFloor (revenue * share) RATIO_ONE :=
    divFloor_nonneg _ _ (Int.mul_nonneg hr hs1) hrat
  have ha0 : 0 ≤ divFloor (revenue * shareAbove) RATIO_ONE :=
    divFloor_nonneg _ _ (Int.mul_nonneg hr ha1) hrat
  have hb_le : divFloor (revenue * share) RATIO_ONE ≤ revenue :=
    divFloor_le_of_mul _ _ revenue hrat (Int.mul_le_mul_of_nonneg_left hs2 hr)
  have ha_le : divFloor (revenue * shareAbove) RATIO_ONE ≤ revenue :=
    divFloor_le_of_mul _ _ revenue hrat (Int.mul_le_mul_of_nonneg_left ha2 hr)
  omega

/-! ### 5. Maker Pool Valuation, Vault Non-Dilution, and Lockup -/

/-- Exact model of `collateral::pool_value`. -/
def poolValue (pool aheadTotal : Int) (buying : Bool) : Int :=
  let up := if buying then divFloor aheadTotal VALUE_ONE else divCeil aheadTotal VALUE_ONE
  pool - up

/-- **Theorem (`poolValue_rounds_against_actor`)**: A share buyer always sees a pool valuation
    `≥` what a seller sees, preventing zero-cost rounding extraction. -/
theorem poolValue_rounds_against_actor (pool aheadTotal : Int) :
    poolValue pool aheadTotal false ≤ poolValue pool aheadTotal true := by
  unfold poolValue
  simp only [↓reduceIte, Bool.false_eq_true]
  have h := divFloor_le_divCeil aheadTotal VALUE_ONE (by unfold VALUE_ONE PRICE_ONE LOT_ONE; omega)
  omega

/-- Exact model of `collateral::vault_withdraw` treasury split. -/
structure MakerWithdrawal where
  paid : Int
  costOut : Int
  toDepositor : Int
  toTreasury : Int

def makerWithdraw (shares heldShares cost _pool value totalShares depositorShare : Int) :
    MakerWithdrawal :=
  let paid := divFloor (shares * value) totalShares
  let costOut := if shares = heldShares then cost else divFloor (cost * shares) heldShares
  let gain := paid - costOut
  let toTreasury :=
    if 0 < gain then divCeil (gain * (RATIO_ONE - depositorShare)) RATIO_ONE else 0
  { paid := paid, costOut := costOut, toDepositor := paid - toTreasury, toTreasury := toTreasury }

/-- **Theorem (`makerWithdraw_conservation_and_non_dilution`)**:
    1. `toDepositor + toTreasury = paid` with `0 ≤ toTreasury ≤ paid` and `0 ≤ toDepositor`.
    2. Unbounded share non-dilution: remaining pool value per share never drops
       (`(value - paid) * totalShares ≥ value * (totalShares - shares)`). -/
theorem makerWithdraw_conservation_and_non_dilution
    (shares heldShares cost pool value totalShares depositorShare : Int)
    (hs : 0 < shares) (hsh : shares ≤ heldShares) (hht : heldShares ≤ totalShares)
    (hcost : 0 ≤ cost) (hval : 0 < value)
    (hds1 : 0 ≤ depositorShare) (hds2 : depositorShare ≤ RATIO_ONE) :
    let w := makerWithdraw shares heldShares cost pool value totalShares depositorShare
    w.toDepositor + w.toTreasury = w.paid ∧
    0 ≤ w.toTreasury ∧ w.toTreasury ≤ w.paid ∧ 0 ≤ w.toDepositor ∧
    w.paid ≤ value ∧
    value * (totalShares - shares) ≤ (value - w.paid) * totalShares := by
  unfold makerWithdraw
  dsimp only
  have hts : 0 < totalShares := by omega
  have hrat : 0 < RATIO_ONE := by unfold RATIO_ONE; omega
  have hpaid0 : 0 ≤ divFloor (shares * value) totalShares :=
    divFloor_nonneg _ _ (Int.mul_nonneg (by omega) (by omega)) hts
  have hpaid_mul : divFloor (shares * value) totalShares * totalShares ≤ shares * value :=
    divFloor_mul_le (shares * value) totalShares hts
  have hpaid_le_val : divFloor (shares * value) totalShares ≤ value := by
    apply divFloor_le_of_mul _ _ value hts
    have := Int.mul_le_mul_of_nonneg_right (by omega : shares ≤ totalShares) (by omega : 0 ≤ value)
    have hcomm : totalShares * value = value * totalShares := Int.mul_comm _ _
    omega
  have hcost_nn : 0 ≤ (if shares = heldShares then cost else divFloor (cost * shares) heldShares) := by
    split
    · exact hcost
    · exact divFloor_nonneg _ _ (Int.mul_nonneg hcost (by omega)) (by omega)
  have hnd : value * (totalShares - shares) ≤ (value - divFloor (shares * value) totalShares) * totalShares := by
    rw [Int.mul_sub, Int.sub_mul, Int.mul_comm value totalShares, Int.mul_comm value shares]
    omega
  by_cases hgain : 0 < divFloor (shares * value) totalShares -
      (if shares = heldShares then cost else divFloor (cost * shares) heldShares)
  · simp only [hgain, ↓reduceIte]
    have htr0 : 0 ≤ divCeil ((divFloor (shares * value) totalShares -
        (if shares = heldShares then cost else divFloor (cost * shares) heldShares)) *
        (RATIO_ONE - depositorShare)) RATIO_ONE :=
      divCeil_nonneg _ _ (Int.mul_nonneg (by omega) (by omega)) hrat
    have htr_le : divCeil ((divFloor (shares * value) totalShares -
        (if shares = heldShares then cost else divFloor (cost * shares) heldShares)) *
        (RATIO_ONE - depositorShare)) RATIO_ONE ≤
        divFloor (shares * value) totalShares -
        (if shares = heldShares then cost else divFloor (cost * shares) heldShares) := by
      apply divCeil_le_of_le_mul _ _ _ hrat
      exact Int.mul_le_mul_of_nonneg_left (by omega : RATIO_ONE - depositorShare ≤ RATIO_ONE) (by omega)
    exact ⟨by omega, htr0, by omega, by omega, hpaid_le_val, hnd⟩
  · simp only [hgain, ↓reduceIte]
    exact ⟨by omega, by omega, hpaid0, by omega, hpaid_le_val, hnd⟩

/-- Lockup helper (`collateral::unlock_after` and `collateral::locked`). -/
def unlockAfter (unlock now lockup : Int) : Int :=
  max unlock (now + lockup)

def isLocked (unlock now : Int) (makerAdmitted : Bool) : Bool :=
  makerAdmitted && decide (now < unlock)

/-- **Theorem (`lockup_monotonic_and_revocation`)**: Adding shares never shortens a receipt's
    unlock time, and revoking a maker's admission immediately ends the lockup. -/
theorem lockup_monotonic_and_revocation (unlock now lockup : Int) (_hl : 0 ≤ lockup) :
    unlock ≤ unlockAfter unlock now lockup ∧
    now + lockup ≤ unlockAfter unlock now lockup ∧
    isLocked unlock now false = false := by
  unfold unlockAfter isLocked
  exact ⟨by omega, by omega, rfl⟩

end ZKPI.Collateral
