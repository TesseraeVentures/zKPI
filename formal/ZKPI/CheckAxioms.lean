/-
  ZKPI.CheckAxioms
  Audits the axiom dependencies of every headline theorem across all 13 modules in `ZKPI`.
  Every theorem must depend only on Lean's standard core axioms
  (`propext`, `Classical.choice`, `Quot.sound`) or zero axioms, and NEVER on `sorryAx`.
-/
import ZKPI

-- 1. Arithmetic (6)
#print axioms ZKPI.Arithmetic.divFloor_eq_iff
#print axioms ZKPI.Arithmetic.divCeil_eq_iff
#print axioms ZKPI.Arithmetic.divNearest_neg
#print axioms ZKPI.Arithmetic.divNearest_bounds
#print axioms ZKPI.Arithmetic.divNearest_mono
#print axioms ZKPI.Arithmetic.weighted_mean_divNearest_between

-- 2. Curve & Collar No-Arbitrage (13)
#print axioms ZKPI.Curve.shade_mono
#print axioms ZKPI.Curve.overBound_anti
#print axioms ZKPI.Curve.overBound_mirror
#print axioms ZKPI.Curve.collar_short_cap_long_floor
#print axioms ZKPI.Curve.areaStep_mono
#print axioms ZKPI.Curve.sell_mean_worsens_with_size
#print axioms ZKPI.Curve.buy_mean_worsens_with_size
#print axioms ZKPI.Curve.arbitrary_round_trip_never_pays
#print axioms ZKPI.Curve.two_step_round_trip_never_pays
#print axioms ZKPI.Curve.quote_respects_collar
#print axioms ZKPI.Curve.collar_buy_is_sound
#print axioms ZKPI.Curve.collar_sell_is_sound
#print axioms ZKPI.Curve.widening_never_narrows

-- 3. KPI Index, Contracts, Slopes, and Privacy Ring CPI (18)
#print axioms ZKPI.Kpi.emaStep_between
#print axioms ZKPI.Kpi.emaStep_preserves_bounds
#print axioms ZKPI.Kpi.hold_in_collar
#print axioms ZKPI.Kpi.windowPassed_iff
#print axioms ZKPI.Kpi.index_step_preserves_collar
#print axioms ZKPI.Kpi.enterAs_exact_conservation
#print axioms ZKPI.Kpi.enterAs_both_sides_positive
#print axioms ZKPI.Kpi.enterAs_fee_bound
#print axioms ZKPI.Kpi.slopeSplit_exact_conservation
#print axioms ZKPI.Kpi.slopeSplit_boundaries
#print axioms ZKPI.Kpi.slopeSplit_mono_high
#print axioms ZKPI.Kpi.contract_enter_preserves_backing
#print axioms ZKPI.Kpi.contract_claim_exact_payout
#print axioms ZKPI.Kpi.contract_countObs_preserves_wf
#print axioms ZKPI.Kpi.ring_enter_invariants
#print axioms ZKPI.Kpi.ring_claim_invariants
#print axioms ZKPI.Kpi.ring_refund_invariants
#print axioms ZKPI.Kpi.ring_nullifier_prevents_double_claim

-- 4. Collateral, Liquidation, ADL, Skew, Insurance, Maker Pool (14)
#print axioms ZKPI.Collateral.openPos_balances
#print axioms ZKPI.Collateral.addMarginPos_balances
#print axioms ZKPI.Collateral.removeMarginPos_balances_and_leaves_initial
#print axioms ZKPI.Collateral.addToPos_balances
#print axioms ZKPI.Collateral.decrease_balances
#print axioms ZKPI.Collateral.liquidate_refuses_healthy
#print axioms ZKPI.Collateral.sizeToClose_sound_and_minimal
#print axioms ZKPI.Collateral.liquidate_balances
#print axioms ZKPI.Collateral.reduce_balances_and_solvency
#print axioms ZKPI.Collateral.skew_within_cap
#print axioms ZKPI.Collateral.revenueShare_bounds
#print axioms ZKPI.Collateral.poolValue_rounds_against_actor
#print axioms ZKPI.Collateral.makerWithdraw_conservation_and_non_dilution
#print axioms ZKPI.Collateral.lockup_monotonic_and_revocation

-- 5. Strategy Vaults & Tranches Core (8)
#print axioms ZKPI.Vault.deposit_non_dilution
#print axioms ZKPI.Vault.withdrawal_non_dilution
#print axioms ZKPI.Vault.deposit_then_withdraw_no_profit
#print axioms ZKPI.Vault.gate_quarter_bound
#print axioms ZKPI.Vault.settle_solvency_and_cap
#print axioms ZKPI.Vault.notional_of_lotsAt1x_le_value
#print axioms ZKPI.Vault.trancheSplit_conservation
#print axioms ZKPI.Vault.seniorClaimOnRedeem_non_dilution

-- 6. Privacy Ring Groth16 Verifier & Contract CPI Dispatch (4)
#print axioms ZKPI.RingVerifier.domain_separation
#print axioms ZKPI.RingVerifier.groth16_gate_sound
#print axioms ZKPI.RingVerifier.enterContract_dispatch_sound
#print axioms ZKPI.RingVerifier.claimContract_dispatch_sound

-- 7. Mark, Funding, Roll Neutrality, and Open-Interest Book Symmetry (9)
#print axioms ZKPI.MarkAndFunding.mark_within_max_move
#print axioms ZKPI.MarkAndFunding.mark_exact_when_in_band
#print axioms ZKPI.MarkAndFunding.median_pair_between
#print axioms ZKPI.MarkAndFunding.markOverRoll_in_range
#print axioms ZKPI.MarkAndFunding.funding_once_per_day_and_bounded
#print axioms ZKPI.MarkAndFunding.aheadMoved_roll_neutral
#print axioms ZKPI.MarkAndFunding.ahead_additivity_exact
#print axioms ZKPI.MarkAndFunding.pnl_zero_sum_long_short
#print axioms ZKPI.MarkAndFunding.book_symmetry_trace

-- 8. Authority Matrix, PDA Separation, Maker Risk Limits, zk-TEE, and RFQ Anti-Replay (11)
#print axioms ZKPI.AuthorityAndLimits.pda_seed_prefixes_disjoint
#print axioms ZKPI.AuthorityAndLimits.quoter_cannot_move_funds
#print axioms ZKPI.AuthorityAndLimits.only_platform_withdraws_treasury_or_sets_ring
#print axioms ZKPI.AuthorityAndLimits.only_ring_authority_calls_ring_entries
#print axioms ZKPI.AuthorityAndLimits.only_maker_moves_pool
#print axioms ZKPI.AuthorityAndLimits.tagged_trader_only_reduces
#print axioms ZKPI.AuthorityAndLimits.max_position_guard_sound
#print axioms ZKPI.AuthorityAndLimits.daily_loss_guard_sound
#print axioms ZKPI.AuthorityAndLimits.attested_quoter_registration_sound
#print axioms ZKPI.AuthorityAndLimits.attested_quoter_enforces_expiry_and_bounds
#print axioms ZKPI.AuthorityAndLimits.rfq_quote_single_use_and_bound

-- 9. Strategy Vault On-Chain Program & Multi-Depositor Solvency (7)
#print axioms ZKPI.VaultProgram.vault_no_manager_withdrawal
#print axioms ZKPI.VaultProgram.vault_rebalance_step_sound
#print axioms ZKPI.VaultProgram.vault_rebalance_band_sound
#print axioms ZKPI.VaultProgram.vault_within_means_sound
#print axioms ZKPI.VaultProgram.vault_margin_move_sound
#print axioms ZKPI.VaultProgram.vault_multi_depositor_payout_solvency
#print axioms ZKPI.VaultProgram.vault_collect_deposit_conservation

-- 10. All 12 Privacy Ring Circuits & Inductive Trace Safety (3)
#print axioms ZKPI.PrivacyRingFull.all_circuits_distinct
#print axioms ZKPI.PrivacyRingFull.execFullRingTx_preserves_invariant
#print axioms ZKPI.PrivacyRingFull.ring_full_trace_safety

-- 11. L1 Index Replay, Protocol Collection Accounting, & Payoff Partitioning (7)
#print axioms ZKPI.IndexReplay.emaFold_preserves_bounds
#print axioms ZKPI.IndexReplay.emaFold_monotone
#print axioms ZKPI.IndexReplay.collectSum_nonneg
#print axioms ZKPI.IndexReplay.collectSum_append
#print axioms ZKPI.IndexReplay.collectSum_monotone
#print axioms ZKPI.IndexReplay.outcome_partition_complete
#print axioms ZKPI.IndexReplay.slope_combo_payoff_bounded

-- 12. Unified Whole-Protocol Inductive Safety Across All 4 Programs (2)
#print axioms ZKPI.ProtocolSystem.protocol_step_safety
#print axioms ZKPI.ProtocolSystem.protocol_trace_safety

-- 13. Executable Collared Pricing Curve, Binary Search, & Fill Engine (9)
#print axioms ZKPI.CurveExec.overFloor_eq_overBound
#print axioms ZKPI.CurveExec.overFloor_anti
#print axioms ZKPI.CurveExec.halve_preserves_crossing
#print axioms ZKPI.CurveExec.halveLoop_sound
#print axioms ZKPI.CurveExec.heldUntil_sound
#print axioms ZKPI.CurveExec.meanBelow_eq_neg_meanAbove_mirror
#print axioms ZKPI.CurveExec.held_zero_split_between
#print axioms ZKPI.CurveExec.finishQuote_sound
#print axioms ZKPI.CurveExec.quoteFill_sound

-- 14. Fee Index Basket, Multi-Maker Funding, Depletion Guard & Cross-Margin Offsets (6)
#print axioms ZKPI.FeeIndexAndRisk.basket_within_collar
#print axioms ZKPI.FeeIndexAndRisk.component_puts_dominate_index_put
#print axioms ZKPI.FeeIndexAndRisk.component_calls_dominate_index_call
#print axioms ZKPI.FeeIndexAndRisk.hourly_funding_bounded
#print axioms ZKPI.FeeIndexAndRisk.depletion_pause_sound
#print axioms ZKPI.FeeIndexAndRisk.cross_margin_offset_covers_all_scenarios
