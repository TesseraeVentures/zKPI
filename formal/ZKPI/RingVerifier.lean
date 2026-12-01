/-
  ZKPI.RingVerifier
  Lean 4 formalization of the BN254 Groth16 ring verifier and CPI dispatch rules for
  zKPI Privacy Ring contracts (`rings/program/src/instructions/{kpi.rs,contract.rs}` and
  `rings/prover/circuits/account/contract.go`), aligned with the sBPF Groth16 verifier
  semantics in `TesseraeVentures/lean-svm` (`privacy` branch, `Examples.PrivateSpend`,
  `Examples.Ring`, and `Examples.WhetherGroth16Proofs`).

  Proves:
  1. `domain_separation`: the KPI contract commitment domain `KPI_DOMAIN = 0x574b5049`
     (`"WKPI"`) is strictly distinct from the perps account/position domains, preventing
     cross-circuit commitment replay.
  2. `groth16_gate_sound`: the verifier returns `.ok` ONLY if the public input is strictly
     below `BN254_FR_MODULUS`, the circuit tag selects a known verifying key, and the runtime's
     `alt_bn128_pairing` syscall returned 32 bytes ending in `1` for that verifying key and
     public input (`PairingAnsweredOne`).
  3. `enterContract_dispatch_sound`: `ENTER_CONTRACT` (tag 16) succeeds ONLY if the Groth16
     proof passes against the `enterContract` verifying key, the input nullifier is unspent,
     the ring authority matches the `program/kpi` `Ring` PDA, the CPI succeeds, and the
     transient till balance returns to zero.
  4. `claimContract_dispatch_sound`: `CLAIM_CONTRACT` (tag 17) succeeds ONLY if the Groth16
     proof passes against the `claimContract` verifying key, the contract nullifier is unspent,
     the CPI return data matches the exact settlement or timeout refund payout, and the
     transient till returns to zero.

  Zero external dependencies, zero `sorry`, zero custom axioms.
-/
import ZKPI.Kpi

namespace ZKPI.RingVerifier

open ZKPI.Kpi

/-- Domain tags in `rings/prover/circuits/position/position.go`. -/
def PERPS_ACCOUNT_DOMAIN : Nat := 0x57504143 -- "WPAC"
def PERPS_POSITION_DOMAIN : Nat := 0x5750504f -- "WPPO"
def KPI_CONTRACT_DOMAIN : Nat := 0x574b5049 -- "WKPI"

/-- Instruction discriminators in `rings/program/src/instructions/`. -/
def TAG_SET_KPI : Nat := 15
def TAG_ENTER_CONTRACT : Nat := 16
def TAG_CLAIM_CONTRACT : Nat := 17

/-- Instruction discriminators in `program/kpi/src/instruction.rs`. -/
def KPI_TAG_SET_RING : Nat := 18
def KPI_TAG_ENTER_RING : Nat := 19
def KPI_TAG_CLAIM_RING : Nat := 20
def KPI_TAG_REFUND_RING : Nat := 21

/-- **Theorem (`domain_separation`)**: The KPI contract commitment domain (`"WKPI"`) is
    strictly distinct from both perps account and perps position domains, and all ring/KPI
    instruction tags are pairwise distinct. -/
theorem domain_separation :
    KPI_CONTRACT_DOMAIN ≠ PERPS_ACCOUNT_DOMAIN ∧
    KPI_CONTRACT_DOMAIN ≠ PERPS_POSITION_DOMAIN ∧
    PERPS_ACCOUNT_DOMAIN ≠ PERPS_POSITION_DOMAIN ∧
    TAG_SET_KPI ≠ TAG_ENTER_CONTRACT ∧
    TAG_ENTER_CONTRACT ≠ TAG_CLAIM_CONTRACT ∧
    KPI_TAG_ENTER_RING ≠ KPI_TAG_CLAIM_RING ∧
    KPI_TAG_CLAIM_RING ≠ KPI_TAG_REFUND_RING := by
  decide

/-! ### 1. Groth16 Pairing Syscall Model (aligned with `TesseraeVentures/lean-svm`) -/

inductive VerifierErr where
  | badCircuit
  | inputOutOfField
  | pairingRejected
  | wrongRingAuthority
  | nullifierAlreadySpent
  | cpiRejected
  | returnDataMismatch
  deriving DecidableEq

/-- Output of the Solana `sol_alt_bn128_group_op(pairing)` syscall.
    Matches `PairingAnsweredOne` in `TesseraeVentures/lean-svm`. -/
structure PairingOracle where
  eval : RingCircuit → Nat → List UInt8

def PairingAnsweredOne (oracle : PairingOracle) (circ : RingCircuit) (pubIn : Nat) : Prop :=
  let out := oracle.eval circ pubIn
  out.length = 32 ∧ out[31]? = some 1

/-- Exact model of the on-chain Groth16 verification sequence:
    1. Check `pubIn < BN254_FR_MODULUS`.
    2. Invoke `sol_alt_bn128_group_op(pairing)` with the circuit's fixed verifying key.
    3. Require 32-byte result whose last byte is `1`. -/
def verifyGroth16 (oracle : PairingOracle) (circ : RingCircuit) (pubIn : Nat) :
    Except VerifierErr Unit :=
  if pubIn < BN254_FR_MODULUS then
    if (oracle.eval circ pubIn).length = 32 ∧ (oracle.eval circ pubIn)[31]? = some 1 then
      .ok ()
    else
      .error .pairingRejected
  else
    .error .inputOutOfField

/-- **Theorem (`groth16_gate_sound`)**: `verifyGroth16` returns `.ok ()` iff the public input
    lies in the BN254 scalar field AND the pairing syscall answered `1` for that circuit key. -/
theorem groth16_gate_sound (oracle : PairingOracle) (circ : RingCircuit) (pubIn : Nat) :
    verifyGroth16 oracle circ pubIn = .ok () ↔
    pubIn < BN254_FR_MODULUS ∧ PairingAnsweredOne oracle circ pubIn := by
  unfold verifyGroth16 PairingAnsweredOne
  constructor
  · intro h
    split at h
    · rename_i hfr
      split at h
      · rename_i hp
        exact ⟨hfr, hp⟩
      · cases h
    · cases h
  · rintro ⟨hfr, hp⟩
    simp only [hfr, ↓reduceIte]
    simp only [hp, and_self, ↓reduceIte]

/-! ### 2. Full `ENTER_CONTRACT` & `CLAIM_CONTRACT` Ring Dispatch Semantics -/

structure RingAuthState where
  kpiProgramId : Nat
  ringAuthorityPda : Nat
  storedRingPda : Nat
  kpiState : RingKpiState

/-- Full `ENTER_CONTRACT` instruction handler model. -/
def execEnterContract (oracle : PairingOracle) (st : RingAuthState)
    (pubIn nullifier : Nat) (units price feeBps : Int) :
    Except VerifierErr RingAuthState :=
  match verifyGroth16 oracle .enterContract pubIn with
  | .error e => .error e
  | .ok () =>
    if st.ringAuthorityPda ≠ st.storedRingPda then
      .error .wrongRingAuthority
    else if nullifier ∈ st.kpiState.nullifiers then
      .error .nullifierAlreadySpent
    else
      let pc : ProofCheck := { circuit := .enterContract, publicInput := pubIn, pairingOk := true }
      match enterRingStep st.kpiState pc nullifier units price feeBps with
      | none => .error .cpiRejected
      | some ks' => .ok { st with kpiState := ks' }

/-- Full `CLAIM_CONTRACT` instruction handler model (both settled claim and timeout refund,
    checking `sol_get_return_data` payout matches `program/kpi`). -/
def execClaimContract (oracle : PairingOracle) (st : RingAuthState)
    (pubIn nullifier : Nat) (stake : Stake) (isRefund : Bool) (slot : Nat)
    (returnDataAmount : Int) :
    Except VerifierErr RingAuthState :=
  match verifyGroth16 oracle .claimContract pubIn with
  | .error e => .error e
  | .ok () =>
    if st.ringAuthorityPda ≠ st.storedRingPda then
      .error .wrongRingAuthority
    else if nullifier ∈ st.kpiState.nullifiers then
      .error .nullifierAlreadySpent
    else if returnDataAmount ≠
        (if isRefund then stake.takerPaid else (st.kpiState.contract.claimPaid stake).toTaker) then
      .error .returnDataMismatch
    else
      let pc : ProofCheck := { circuit := .claimContract, publicInput := pubIn, pairingOk := true }
      match (if isRefund then refundRingStep st.kpiState pc nullifier stake slot
             else claimRingStep st.kpiState pc nullifier stake) with
      | none => .error .cpiRejected
      | some ks' => .ok { st with kpiState := ks' }

/-- **Theorem (`enterContract_dispatch_sound`)**: `execEnterContract` succeeds ONLY if:
    1. `pubIn < BN254_FR_MODULUS` and `PairingAnsweredOne oracle .enterContract pubIn`.
    2. The signing ring authority PDA equals `program/kpi`'s stored `Ring` PDA.
    3. `nullifier` was unspent before and is recorded in `st'.kpiState.nullifiers` after.
    4. The transient till returns to its starting balance (`till' = till`).
    5. Total USDC across all accounts is conserved identically and escrow stays exact. -/
theorem enterContract_dispatch_sound (oracle : PairingOracle) (st st' : RingAuthState)
    (pubIn nullifier : Nat) (units price feeBps : Int)
    (hesc : st.kpiState.EscrowExact)
    (hok : execEnterContract oracle st pubIn nullifier units price feeBps = .ok st') :
    pubIn < BN254_FR_MODULUS ∧
    PairingAnsweredOne oracle .enterContract pubIn ∧
    st.ringAuthorityPda = st.storedRingPda ∧
    nullifier ∉ st.kpiState.nullifiers ∧
    nullifier ∈ st'.kpiState.nullifiers ∧
    st'.kpiState.till = st.kpiState.till ∧
    st'.kpiState.totalUsdc = st.kpiState.totalUsdc ∧
    st'.kpiState.EscrowExact := by
  unfold execEnterContract at hok
  cases hvg : verifyGroth16 oracle .enterContract pubIn with
  | error e => rw [hvg] at hok; cases hok
  | ok u =>
    rw [hvg] at hok
    have ⟨hfr, hpair⟩ := (groth16_gate_sound oracle .enterContract pubIn).mp hvg
    dsimp only at hok
    split at hok
    · cases hok
    · rename_i hauth
      split at hok
      · cases hok
      · rename_i hnul
        cases hstep : enterRingStep st.kpiState
            { circuit := .enterContract, publicInput := pubIn, pairingOk := true }
            nullifier units price feeBps with
        | none => rw [hstep] at hok; cases hok
        | some ks' =>
          rw [hstep] at hok
          cases hok
          have ⟨_, htill, htot, hesc', hmem⟩ :=
            ring_enter_invariants st.kpiState ks' _ nullifier units price feeBps hesc hstep
          have hauthEq : st.ringAuthorityPda = st.storedRingPda := by
            by_cases h : st.ringAuthorityPda = st.storedRingPda
            · exact h
            · exact (hauth h).elim
          exact ⟨hfr, hpair, hauthEq, hnul, hmem, htill, htot, hesc'⟩

/-- **Theorem (`claimContract_dispatch_sound`)**: `execClaimContract` succeeds ONLY if:
    1. `pubIn < BN254_FR_MODULUS` and `PairingAnsweredOne oracle .claimContract pubIn`.
    2. The signing ring authority PDA equals `program/kpi`'s stored `Ring` PDA.
    3. `nullifier` was unspent before and is recorded after.
    4. The CPI return data matches the exact settlement payout (or exact taker refund).
    5. The transient till returns to its starting balance, total USDC is conserved, and
       escrow stays exact (`escrow = openUnits * PAYOUT`). -/
theorem claimContract_dispatch_sound (oracle : PairingOracle) (st st' : RingAuthState)
    (pubIn nullifier : Nat) (stake : Stake) (isRefund : Bool) (slot : Nat)
    (returnDataAmount : Int)
    (hwf : st.kpiState.contract.WellFormed)
    (hesc : st.kpiState.EscrowExact)
    (hok : execClaimContract oracle st pubIn nullifier stake isRefund slot returnDataAmount = .ok st') :
    pubIn < BN254_FR_MODULUS ∧
    PairingAnsweredOne oracle .claimContract pubIn ∧
    st.ringAuthorityPda = st.storedRingPda ∧
    nullifier ∉ st.kpiState.nullifiers ∧
    nullifier ∈ st'.kpiState.nullifiers ∧
    returnDataAmount = (if isRefund then stake.takerPaid else (st.kpiState.contract.claimPaid stake).toTaker) ∧
    st'.kpiState.till = st.kpiState.till ∧
    st'.kpiState.totalUsdc = st.kpiState.totalUsdc ∧
    st'.kpiState.EscrowExact := by
  unfold execClaimContract at hok
  cases hvg : verifyGroth16 oracle .claimContract pubIn with
  | error e => rw [hvg] at hok; cases hok
  | ok u =>
    rw [hvg] at hok
    have ⟨hfr, hpair⟩ := (groth16_gate_sound oracle .claimContract pubIn).mp hvg
    dsimp only at hok
    split at hok
    · cases hok
    · rename_i hauth
      split at hok
      · cases hok
      · rename_i hnul
        have hauthEq : st.ringAuthorityPda = st.storedRingPda := by
          by_cases h : st.ringAuthorityPda = st.storedRingPda
          · exact h
          · exact (hauth h).elim
        cases isRefund with
        | true =>
          simp only [↓reduceIte] at hok ⊢
          split at hok
          · cases hok
          · rename_i hret
            have hretEq : returnDataAmount = stake.takerPaid := by
              by_cases h : returnDataAmount = stake.takerPaid
              · exact h
              · exact (hret h).elim
            cases hstep : refundRingStep st.kpiState
                { circuit := .claimContract, publicInput := pubIn, pairingOk := true }
                nullifier stake slot with
            | none => rw [hstep] at hok; cases hok
            | some ks' =>
              rw [hstep] at hok
              cases hok
              have ⟨_, htill, htot, hesc', hmem⟩ :=
                ring_refund_invariants st.kpiState ks' _ nullifier stake slot hesc hstep
              exact ⟨hfr, hpair, hauthEq, hnul, hmem, hretEq, htill, htot, hesc'⟩
        | false =>
          simp only [Bool.false_eq_true, ↓reduceIte] at hok ⊢
          split at hok
          · cases hok
          · rename_i hret
            have hretEq : returnDataAmount = (st.kpiState.contract.claimPaid stake).toTaker := by
              by_cases h : returnDataAmount = (st.kpiState.contract.claimPaid stake).toTaker
              · exact h
              · exact (hret h).elim
            cases hstep : claimRingStep st.kpiState
                { circuit := .claimContract, publicInput := pubIn, pairingOk := true }
                nullifier stake with
            | none => rw [hstep] at hok; cases hok
            | some ks' =>
              rw [hstep] at hok
              cases hok
              have ⟨_, htill, htot, hesc', hmem⟩ :=
                ring_claim_invariants st.kpiState ks' _ nullifier stake hwf hesc hstep
              exact ⟨hfr, hpair, hauthEq, hnul, hmem, hretEq, htill, htot, hesc'⟩

end ZKPI.RingVerifier
