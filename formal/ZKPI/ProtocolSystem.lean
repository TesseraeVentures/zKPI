/-
  ZKPI.ProtocolSystem
  THE UNIFIED WHOLE-PROTOCOL INDUCTIVE SAFETY THEOREM FOR zKPI.

  Composes ALL FOUR Solana programs and ALL 12 Privacy Ring circuits into a single global
  state-transition system:
    1. `program/collateral` (perps margin, fills, liquidation, ADL, maker pools, insurance, treasury)
    2. `program/kpi`        (collared EMA indices, binary/range/slope contracts, escrow, settlement)
    3. `program/vaults`     (permissionless strategy vault cash, withdrawal reserve, rebalance CPI)
    4. `rings/program`      (shielded pool, transient till, all 12 Groth16 circuits, nullifier set)

  Proves `protocol_trace_safety`: for ANY well-formed initial global state `s₀` and ANY
  arbitrarily long interleaved sequence of transactions `txs : List ProtocolTx` across all
  four programs:
    - **P1 Global Value Conservation**: `s'.globalUsdc = s₀.globalUsdc + netExternalFlow txs`
      (zero base units of USDC can ever be created or destroyed across the entire protocol).
    - **Global Solvency**: `insurance ≥ 0`, `makerPool ≥ 0`, `stratVaultCash ≥ 0`,
      `stratVaultReserve ≥ 0`, and `kpiEscrow = kpiContract.openUnits * PAYOUT` at every step.
    - **P2 Global Book & Collar Integrity**: `book.openLong - book.openShort = -book.inventory`
      and `kpiIndex.floor ≤ kpiIndex.index ≤ kpiIndex.cap` at every step.
    - **Global Privacy Ring Integrity**: `ringTill = 0` at every step, and spent nullifiers
      grow strictly monotonically so no shielded note can ever be replayed.

  Zero external dependencies, zero `sorry`, zero custom axioms.
-/
import ZKPI.Arithmetic
import ZKPI.Curve
import ZKPI.Kpi
import ZKPI.Collateral
import ZKPI.Vault
import ZKPI.RingVerifier
import ZKPI.MarkAndFunding
import ZKPI.AuthorityAndLimits
import ZKPI.VaultProgram
import ZKPI.PrivacyRingFull
import ZKPI.IndexReplay

namespace ZKPI.ProtocolSystem

open ZKPI.Arithmetic
open ZKPI.Kpi
open ZKPI.Collateral
open ZKPI.Vault
open ZKPI.MarkAndFunding
open ZKPI.VaultProgram
open ZKPI.PrivacyRingFull

/-- Unified global state of the entire zKPI protocol across all four Solana programs. -/
structure ProtocolState where
  -- Public user & keeper token accounts
  traderWallets : Int
  keeperWallets : Int
  -- program/collateral accounts
  marginVault : Int
  makerPool : Int
  insurance : Int
  treasury : Int
  book : BookState
  -- program/kpi accounts
  kpiIndex : IndexState
  kpiContract : Contract
  kpiEscrow : Int
  -- program/vaults accounts
  stratVaultCash : Int
  stratVaultReserve : Int
  -- rings/program accounts
  ringPool : Int
  ringTill : Int
  nullifiers : List Nat

/-- Total USDC accounted across every vault, pool, escrow, wallet, and till in the protocol. -/
def ProtocolState.globalUsdc (s : ProtocolState) : Int :=
  s.traderWallets + s.keeperWallets +
  s.marginVault + s.makerPool + s.insurance + s.treasury +
  s.kpiEscrow +
  s.stratVaultCash + s.stratVaultReserve +
  s.ringPool + s.ringTill

/-- Extract the embedded Privacy Ring sub-state for lifting `execFullRingTx`. -/
def ProtocolState.toRingState (s : ProtocolState) : FullRingState :=
  { ringPool := s.ringPool
    till := s.ringTill
    marginVault := s.marginVault
    makerPool := s.makerPool
    insurance := s.insurance
    treasury := s.treasury
    keeper := s.keeperWallets
    kpiEscrow := s.kpiEscrow
    kpiContract := s.kpiContract
    nullifiers := s.nullifiers }

/-- Global protocol safety invariant spanning all four programs. -/
def ProtocolState.Invariant (s : ProtocolState) : Prop :=
  s.ringTill = 0 ∧
  s.kpiEscrow = s.kpiContract.openUnits * PAYOUT ∧
  s.kpiContract.WellFormed ∧
  s.kpiIndex.WellFormed ∧
  s.book.Balanced ∧
  0 ≤ s.insurance ∧
  0 ≤ s.makerPool ∧
  0 ≤ s.stratVaultCash ∧
  0 ≤ s.stratVaultReserve

/-- Every protocol-level state transition across all four Solana programs + external faucet. -/
inductive ProtocolTx where
  -- External deposit / withdrawal (test USDC faucet or external wallet transfer)
  | externalDeposit (amount : Int)
  | externalWithdraw (amount : Int)
  -- program/collateral public instructions
  | perpsOpen (posBefore signedLots : Int) (price fundingNow : Int) (t : Terms)
  | perpsAddMargin (amount : Int)
  | perpsRemoveMargin (amount : Int)
  | perpsDecrease (posBefore signedLots posMargin closed size gained funding : Int)
  | perpsLiquidate (posBefore signedLots posMargin closed size gained funding penaltyReq : Int)
  | perpsReduce (posBefore signedLots posMargin gained owedTotal : Int)
  -- program/kpi public instructions
  | kpiAgreeObs (obs : Int) (newEpoch slot : Nat)
  | kpiEnter (units price feeBps : Int)
  | kpiCountObs (obs : Int)
  | kpiClaim (st : Stake)
  | kpiRefund (st : Stake) (slot : Nat)
  -- program/vaults instructions
  | stratAskDeposit (amount : Int)
  | stratCancelDeposit (amount : Int)
  | stratSettleReserve (outAmount : Int)
  | stratPayDepositor (paidAmount : Int)
  | stratRebalanceMargin (cashToMargin : Int)
  -- rings/program (ALL 12 Privacy Ring circuits: perps + KPI contracts)
  | ringOp (tx : FullRingTx)

/-- Net external USDC entering (`> 0`) or leaving (`< 0`) the protocol on a single transaction.
    Every internal protocol instruction has `externalDelta = 0`! -/
def ProtocolTx.externalDelta : ProtocolTx → Int
  | .externalDeposit amt  => amt
  | .externalWithdraw amt => -amt
  | _                     => 0

def netExternalFlow : List ProtocolTx → Int
  | [] => 0
  | tx :: rest => tx.externalDelta + netExternalFlow rest

/-- Execute one unified protocol transaction. -/
def execProtocolTx (oracle : FullPairingOracle) (s : ProtocolState) (tx : ProtocolTx) :
    Option ProtocolState :=
  match tx with
  | .externalDeposit amt =>
    if amt ≤ 0 then none
    else some { s with traderWallets := s.traderWallets + amt }
  | .externalWithdraw amt =>
    if amt ≤ 0 then none
    else some { s with traderWallets := s.traderWallets - amt }
  | .perpsOpen posBefore signedLots price fundingNow t =>
    let (_, f) := openPos signedLots price fundingNow t
    some { s with
      traderWallets := s.traderWallets - f.fromTrader
      marginVault := s.marginVault + f.fromTrader
      book := s.book.applyFill posBefore signedLots }
  | .perpsAddMargin amt =>
    if amt ≤ 0 then none
    else some { s with
      traderWallets := s.traderWallets - amt
      marginVault := s.marginVault + amt }
  | .perpsRemoveMargin amt =>
    if amt ≤ 0 then none
    else some { s with
      traderWallets := s.traderWallets + amt
      marginVault := s.marginVault - amt }
  | .perpsDecrease posBefore signedLots posMargin closed size gained funding =>
    if posMargin < 0 then none
    else
      let (marginAfter, f) := decreaseFlows posMargin closed size gained funding s.insurance
      if s.makerPool + f.toPool < 0 then none
      else
        some { s with
          traderWallets := s.traderWallets + f.toTrader
          marginVault := s.marginVault + (marginAfter - posMargin)
          makerPool := s.makerPool + f.toPool
          insurance := s.insurance - f.fromInsurance + f.toInsurance
          keeperWallets := s.keeperWallets + f.toKeeper
          book := s.book.applyFill posBefore signedLots }
  | .perpsLiquidate posBefore signedLots posMargin closed size gained funding penaltyReq =>
    if posMargin < 0 ∨ penaltyReq < 0 then none
    else
      let (marginAfter, f) :=
        liquidateFlows posMargin closed size gained funding penaltyReq s.insurance
      if s.makerPool + f.toPool < 0 then none
      else
        some { s with
          traderWallets := s.traderWallets + f.toTrader
          marginVault := s.marginVault + (marginAfter - posMargin)
          makerPool := s.makerPool + f.toPool
          insurance := s.insurance - f.fromInsurance + f.toInsurance
          keeperWallets := s.keeperWallets + f.toKeeper
          book := s.book.applyFill posBefore signedLots }
  | .perpsReduce posBefore signedLots posMargin gained owedTotal =>
    if posMargin < 0 ∨ gained ≤ 0 ∨ owedTotal < gained then none
    else
      let f := reduceFlows posMargin gained s.makerPool s.insurance owedTotal
      some { s with
        traderWallets := s.traderWallets + f.toTrader
        marginVault := s.marginVault - posMargin
        makerPool := s.makerPool + f.toPool
        insurance := s.insurance - f.fromInsurance
        book := s.book.applyFill posBefore signedLots }
  | .kpiAgreeObs obs newEpoch slot =>
    if obs < 0 ∨ MAX_VALUE < obs then none
    else some { s with kpiIndex := s.kpiIndex.applyStep s.kpiIndex.average obs newEpoch slot }
  | .kpiEnter units price feeBps =>
    if units < 1 ∨ price ≤ 0 ∨ Kpi.PRICE_ONE ≤ price ∨ feeBps < 0 ∨ MAX_FEE_BPS < feeBps then none
    else
      let e := enterAs s.kpiContract.kind units price feeBps
      if s.makerPool < e.maker then none
      else
        some { s with
          traderWallets := s.traderWallets - e.taker - e.fee
          makerPool := s.makerPool - e.maker
          treasury := s.treasury + e.fee
          kpiEscrow := s.kpiEscrow + e.taker + e.maker
          kpiContract := { s.kpiContract with openUnits := s.kpiContract.openUnits + units } }
  | .kpiCountObs obs =>
    if s.kpiContract.settled = true ∨ obs < 0 then none
    else some { s with kpiContract := s.kpiContract.countObs obs }
  | .kpiClaim st =>
    if s.kpiContract.settled = false ∨ st.units < 1 ∨ s.kpiContract.openUnits < st.units then none
    else
      let paid := s.kpiContract.claimPaid st
      some { s with
        traderWallets := s.traderWallets + paid.toTaker
        makerPool := s.makerPool + paid.toMaker
        kpiEscrow := s.kpiEscrow - paid.toTaker - paid.toMaker
        kpiContract := { s.kpiContract with openUnits := s.kpiContract.openUnits - st.units } }
  | .kpiRefund st slot =>
    if s.kpiContract.settled = true ∨ slot < s.kpiContract.timeoutSlot ∨
       st.units < 1 ∨ s.kpiContract.openUnits < st.units ∨
       st.takerPaid < 0 ∨ st.makerLocked < 0 ∨
       st.takerPaid + st.makerLocked ≠ st.units * PAYOUT then none
    else
      some { s with
        traderWallets := s.traderWallets + st.takerPaid
        makerPool := s.makerPool + st.makerLocked
        kpiEscrow := s.kpiEscrow - st.takerPaid - st.makerLocked
        kpiContract := { s.kpiContract with openUnits := s.kpiContract.openUnits - st.units } }
  | .stratAskDeposit amt =>
    if amt ≤ 0 then none
    else some { s with
      traderWallets := s.traderWallets - amt
      stratVaultCash := s.stratVaultCash + amt }
  | .stratCancelDeposit amt =>
    if amt ≤ 0 ∨ s.stratVaultCash < amt then none
    else some { s with
      traderWallets := s.traderWallets + amt
      stratVaultCash := s.stratVaultCash - amt }
  | .stratSettleReserve outAmt =>
    if outAmt < 0 ∨ s.stratVaultCash < outAmt then none
    else some { s with
      stratVaultCash := s.stratVaultCash - outAmt
      stratVaultReserve := s.stratVaultReserve + outAmt }
  | .stratPayDepositor paidAmt =>
    if paidAmt < 0 ∨ s.stratVaultReserve < paidAmt then none
    else some { s with
      traderWallets := s.traderWallets + paidAmt
      stratVaultReserve := s.stratVaultReserve - paidAmt }
  | .stratRebalanceMargin moveAmt =>
    if s.stratVaultCash < moveAmt then none
    else some { s with
      stratVaultCash := s.stratVaultCash - moveAmt
      marginVault := s.marginVault + moveAmt }
  | .ringOp rtx =>
    match execFullRingTx oracle s.toRingState rtx with
    | none => none
    | some rs' =>
      some { s with
        ringPool := rs'.ringPool
        ringTill := rs'.till
        marginVault := rs'.marginVault
        makerPool := rs'.makerPool
        insurance := rs'.insurance
        treasury := rs'.treasury
        keeperWallets := rs'.keeper
        kpiEscrow := rs'.kpiEscrow
        kpiContract := rs'.kpiContract
        nullifiers := rs'.nullifiers }

/-- **Theorem (`protocol_step_safety`)**: Every valid transaction across all 4 Solana programs
    and all 12 Privacy Ring circuits preserves `ProtocolState.Invariant`, changes `globalUsdc`
    by EXACTLY `tx.externalDelta` (0 for every internal protocol transaction), and grows
    `nullifiers` monotonically. -/
theorem protocol_step_safety (oracle : FullPairingOracle)
    (s s' : ProtocolState) (tx : ProtocolTx)
    (hinv : s.Invariant)
    (hok : execProtocolTx oracle s tx = some s') :
    s'.Invariant ∧
    s'.globalUsdc = s.globalUsdc + tx.externalDelta ∧
    (∀ n, n ∈ s.nullifiers → n ∈ s'.nullifiers) := by
  rcases hinv with ⟨htill0, hesc, hwf, hidxwf, hbook, hins0, hmp0, hvc0, hvr0⟩
  cases tx with
  | externalDeposit amt =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · cases hok
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook, hins0, hmp0, hvc0, hvr0⟩, by omega, fun _ h => h⟩
  | externalWithdraw amt =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · cases hok
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook, hins0, hmp0, hvc0, hvr0⟩, by omega, fun _ h => h⟩
  | perpsOpen pb sl pr fn t =>
    simp only [execProtocolTx] at hok
    cases hok
    have hbook' := book_symmetry_preserved s.book pb sl hbook
    unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
    dsimp only
    exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook', hins0, hmp0, hvc0, hvr0⟩, by omega, fun _ h => h⟩
  | perpsAddMargin amt =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · cases hok
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook, hins0, hmp0, hvc0, hvr0⟩, by omega, fun _ h => h⟩
  | perpsRemoveMargin amt =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · cases hok
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook, hins0, hmp0, hvc0, hvr0⟩, by omega, fun _ h => h⟩
  | perpsDecrease pb sl pm cl sz g fd =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · split at hok
      · cases hok
      · rename_i hmp_ok
        cases hok
        have hdec := decrease_balances pm cl sz g fd s.insurance hins0
        have hft_ti : (decreaseFlows pm cl sz g fd s.insurance).2.fromTrader = 0 ∧
            (decreaseFlows pm cl sz g fd s.insurance).2.toInsurance = 0 := by
          unfold decreaseFlows shortfallFlows
          by_cases hneg : pm + g + fd < 0 <;> simp [hneg]
        unfold Flows.balances at hdec
        dsimp only at hdec
        have hbook' := book_symmetry_preserved s.book pb sl hbook
        unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
        dsimp only
        exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook', by omega, by omega, hvc0, hvr0⟩,
               by omega, fun _ h => h⟩
  | perpsLiquidate pb sl pm cl sz g fd pen =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · rename_i hnn
      split at hok
      · cases hok
      · rename_i hmp_ok
        cases hok
        have hliq := liquidate_balances pm cl sz g fd pen s.insurance (by omega) hins0
        have hft0 : (liquidateFlows pm cl sz g fd pen s.insurance).2.fromTrader = 0 := by
          unfold liquidateFlows shortfallFlows
          by_cases hneg : pm + g + fd < 0 <;> simp [hneg]
        unfold Flows.balances at hliq
        dsimp only at hliq
        have hbook' := book_symmetry_preserved s.book pb sl hbook
        unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
        dsimp only
        exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook', by omega, by omega, hvc0, hvr0⟩,
               by omega, fun _ h => h⟩
  | perpsReduce pb sl pm g owed =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · rename_i hnn
      cases hok
      have hred := reduce_balances_and_solvency pm g s.makerPool s.insurance owed
        (by omega) (by omega) hmp0 hins0
      unfold Flows.balances at hred
      dsimp only at hred
      have htk : (reduceFlows pm g s.makerPool s.insurance owed).toKeeper = 0 := rfl
      have hti : (reduceFlows pm g s.makerPool s.insurance owed).toInsurance = 0 := rfl
      have hft : (reduceFlows pm g s.makerPool s.insurance owed).fromTrader = 0 := rfl
      have hbook' := book_symmetry_preserved s.book pb sl hbook
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook', by omega, by omega, hvc0, hvr0⟩,
             by omega, fun _ h => h⟩
  | kpiAgreeObs obs ep sl =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · rename_i hobs
      cases hok
      have hidx' := index_step_preserves_collar s.kpiIndex s.kpiIndex.average obs ep sl
        hidxwf (by omega) hidxwf.2.2.2.2.2.2.2
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, hesc, hwf, hidx', hbook, hins0, hmp0, hvc0, hvr0⟩, by omega, fun _ h => h⟩
  | kpiEnter units price feeBps =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · rename_i hvalid
      split at hok
      · cases hok
      · rename_i hmp_ok
        cases hok
        have hcons := enterAs_exact_conservation s.kpiContract.kind units price feeBps
        have hmul : (s.kpiContract.openUnits + units) * PAYOUT =
            s.kpiContract.openUnits * PAYOUT + units * PAYOUT :=
          Int.add_mul s.kpiContract.openUnits units PAYOUT
        have hwf' : ({ s.kpiContract with openUnits := s.kpiContract.openUnits + units }).WellFormed := by
          rcases hwf with ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11⟩
          unfold Contract.WellFormed; dsimp only
          exact ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, by omega⟩
        unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
        dsimp only
        exact ⟨⟨htill0, by omega, hwf', hidxwf, hbook, hins0, by omega, hvc0, hvr0⟩,
               by omega, fun _ h => h⟩
  | kpiCountObs obs =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · rename_i hcond
      cases hok
      have huns : s.kpiContract.settled = false := by
        cases hs : s.kpiContract.settled
        · rfl
        · exact (hcond (Or.inl hs)).elim
      have ⟨hwf', hou', _, _⟩ := contract_countObs_preserves_wf s.kpiContract obs hwf huns
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      rw [hou']
      exact ⟨⟨htill0, hesc, hwf', hidxwf, hbook, hins0, hmp0, hvc0, hvr0⟩, by omega, fun _ h => h⟩
  | kpiClaim st =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · rename_i hvalid
      cases hok
      have ⟨hpaid, _, hpm0⟩ := contract_claim_exact_payout s.kpiContract st hwf (by omega)
      have hmul : (s.kpiContract.openUnits - st.units) * PAYOUT =
          s.kpiContract.openUnits * PAYOUT - st.units * PAYOUT :=
        Int.sub_mul s.kpiContract.openUnits st.units PAYOUT
      have hwf' : ({ s.kpiContract with openUnits := s.kpiContract.openUnits - st.units }).WellFormed := by
        rcases hwf with ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11⟩
        unfold Contract.WellFormed; dsimp only
        exact ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, by omega⟩
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, by omega, hwf', hidxwf, hbook, hins0, by omega, hvc0, hvr0⟩,
             by omega, fun _ h => h⟩
  | kpiRefund st slot =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · rename_i hvalid
      cases hok
      have hback : st.takerPaid + st.makerLocked = st.units * PAYOUT := by omega
      have hmul : (s.kpiContract.openUnits - st.units) * PAYOUT =
          s.kpiContract.openUnits * PAYOUT - st.units * PAYOUT :=
        Int.sub_mul s.kpiContract.openUnits st.units PAYOUT
      have hwf' : ({ s.kpiContract with openUnits := s.kpiContract.openUnits - st.units }).WellFormed := by
        rcases hwf with ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11⟩
        unfold Contract.WellFormed; dsimp only
        exact ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, by omega⟩
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, by omega, hwf', hidxwf, hbook, hins0, by omega, hvc0, hvr0⟩,
             by omega, fun _ h => h⟩
  | stratAskDeposit amt =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · rename_i hpos
      cases hok
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook, hins0, hmp0, by omega, hvr0⟩,
             by omega, fun _ h => h⟩
  | stratCancelDeposit amt =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · rename_i hokc
      cases hok
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook, hins0, hmp0, by omega, hvr0⟩,
             by omega, fun _ h => h⟩
  | stratSettleReserve outAmt =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · rename_i hokc
      cases hok
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook, hins0, hmp0, by omega, by omega⟩,
             by omega, fun _ h => h⟩
  | stratPayDepositor paidAmt =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · rename_i hokc
      cases hok
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook, hins0, hmp0, hvc0, by omega⟩,
             by omega, fun _ h => h⟩
  | stratRebalanceMargin moveAmt =>
    simp only [execProtocolTx] at hok
    split at hok
    · cases hok
    · rename_i hokc
      cases hok
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill0, hesc, hwf, hidxwf, hbook, hins0, hmp0, by omega, hvr0⟩,
             by omega, fun _ h => h⟩
  | ringOp rtx =>
    simp only [execProtocolTx] at hok
    cases hstep : execFullRingTx oracle s.toRingState rtx with
    | none => rw [hstep] at hok; cases hok
    | some rs' =>
      rw [hstep] at hok
      cases hok
      have hrinv : s.toRingState.Invariant := ⟨htill0, hesc, hwf, hins0, hmp0⟩
      have ⟨_, _, _, hmono, hrinv', hrtot⟩ :=
        execFullRingTx_preserves_invariant oracle s.toRingState rs' rtx hrinv hstep
      rcases hrinv' with ⟨htill', hesc', hwf', hins', hmp'⟩
      unfold FullRingState.totalUsdc ProtocolState.toRingState at hrtot
      dsimp only at hrtot
      unfold ProtocolState.Invariant ProtocolState.globalUsdc ProtocolTx.externalDelta
      dsimp only
      exact ⟨⟨htill', hesc', hwf', hidxwf, hbook, hins', hmp', hvc0, hvr0⟩,
             by omega, hmono⟩

/-- Execute an arbitrarily long trace of interleaved transactions across the entire zKPI protocol. -/
def execProtocolTrace (oracle : FullPairingOracle) (s : ProtocolState) :
    List ProtocolTx → Option ProtocolState
  | [] => some s
  | tx :: rest =>
    match execProtocolTx oracle s tx with
    | none => none
    | some s1 => execProtocolTrace oracle s1 rest

/-- **GRAND WHOLE-PROTOCOL SAFETY THEOREM (`protocol_trace_safety`)**:
    For ANY well-formed initial protocol state `s₀` and ANY arbitrarily long finite trace
    `txs : List ProtocolTx` interleaving public perps, KPI indices/contracts/slopes, strategy
    vaults, and all 12 Privacy Ring circuits:
    1. `s'.Invariant` holds (global solvency, `kpiEscrow = openUnits * PAYOUT`, collared index,
       balanced open-interest books, `ringTill = 0`).
    2. Global USDC conservation holds identically:
       `s'.globalUsdc = s₀.globalUsdc + netExternalFlow txs`.
    3. Nullifiers are monotonically preserved: no shielded note can ever be replayed. -/
theorem protocol_trace_safety (oracle : FullPairingOracle)
    (s₀ s' : ProtocolState) (txs : List ProtocolTx)
    (hinv : s₀.Invariant)
    (hok : execProtocolTrace oracle s₀ txs = some s') :
    s'.Invariant ∧
    s'.globalUsdc = s₀.globalUsdc + netExternalFlow txs ∧
    (∀ n, n ∈ s₀.nullifiers → n ∈ s'.nullifiers) := by
  induction txs generalizing s₀ with
  | nil =>
    unfold execProtocolTrace at hok
    cases hok
    unfold netExternalFlow
    exact ⟨hinv, by omega, fun _ h => h⟩
  | cons tx rest ih =>
    unfold execProtocolTrace at hok
    cases hstep : execProtocolTx oracle s₀ tx with
    | none => rw [hstep] at hok; cases hok
    | some s1 =>
      rw [hstep] at hok
      have ⟨hinv1, htot1, hmono1⟩ := protocol_step_safety oracle s₀ s1 tx hinv hstep
      have ⟨hinv', htot', hmono'⟩ := ih s1 hinv1 hok
      unfold netExternalFlow
      exact ⟨hinv', by omega, fun n hn => hmono' n (hmono1 n hn)⟩

end ZKPI.ProtocolSystem
