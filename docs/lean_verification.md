# Lean 4 Formal Proofs for zKPI (`formal/`)

Unbounded mathematical proofs in Lean 4 (`leanprover/lean4:v4.36.0`, zero external dependencies) covering **all 4 Solana programs** (`program/collateral`, `program/kpi`, `program/vaults`, `rings/program`), **all 12 Privacy Ring Groth16 circuits**, **Properties P1 through P8** from [formal_verification_plan.md](formal_verification_plan.md), the **zk-TEE attested quoter**, **RFQ Ed25519 quote binding**, **L1 index replay**, and a **unified whole-protocol inductive safety theorem** (`ZKPI.ProtocolSystem.protocol_trace_safety`).

Do not describe the platform as formally verified. What is machine-checked by Lean 4's kernel is narrower and exact: all **111 audited headline theorems** across **13 Lean 4 modules** in Section 3 are proved over unbounded integers (`Int` and `Nat`) for the mathematical model of the protocol and contracts, with zero `sorry`, zero `admit`, and zero custom axioms (only Lean's standard core axioms `propext`, `Classical.choice`, and `Quot.sound`, or zero axioms). In addition, the exact proved Lean functions are compiled natively into `zkpi-conformance` and differentially tested against all **3,310 golden cross-language vectors** shared with Rust and Python.

This package shares the pinned Lean 4.36.0 toolchain and Groth16/ring verification style of [TesseraeVentures/lean-svm](https://github.com/TesseraeVentures/lean-svm) (`privacy` branch). It complements Stage 1's bounded Kani harnesses and Z3 lemmas in [formal_verification.md](formal_verification.md) by closing every open unbounded arithmetic item listed in Section 4 of that document, verifying byte-for-byte parity on all 38 on-chain PDA seeds, and formalizing the protocol-wide state machine across all four contracts.

## 1. How to Run It

```bash
formal/verify-lean.sh
```

The script automatically locates `lake` on `PATH`, `$WHETHER_LEAN_SVM_CACHE/elan/bin`, `~/Library/Caches/whether-lean-svm/elan/bin`, or `~/.elan/bin`, then:

1. Scans every Lean source file (outside comments) and fails if any `sorry`, `admit`, or custom `axiom` declaration exists.
2. Runs `lake build` against the pinned `leanprover/lean4:v4.36.0` toolchain with zero external dependencies, compiling all 13 proof modules and the `zkpi-conformance` executable.
3. Runs `lake env lean ZKPI/CheckAxioms.lean` to audit the Lean kernel's axiom dependency list for all **111 audited headline theorems** and fails if `sorryAx` or any error appears.
4. Runs `python3 formal/conformance-check.py` against the compiled `zkpi-conformance` binary across all **3,310 golden cross-language cases**:
   - `tests/fixtures/collateral_cases.json`: 879 cases across all 19 kinds (exact match, including error codes)
   - `tests/fixtures/zkpi/index_cases.json`: 94 cases (44 EMA series / 582 steps, 30 binary contracts, 20 rolling-median levels, exact match)
   - `tests/fixtures/zkpi/slope_cases.json`: 157 cases (51 entries, 82 splits, 24 multi-stake contracts, exact match)
   - `tests/fixtures/zkpi/fill_cases.json`: 1,200 collared perp fills (exact lots/refused/collar edges, price within 1 millionth)
   - `tests/fixtures/fills/fill_cases.json`: 980 uncollared weather fills (exact lots/refused, price within 1 millionth)

`tests/test_lean_proofs.py` runs inside `pytest` and holds all 13 Lean modules, all 38 Rust PDA seeds, this document, `ZKPI/CheckAxioms.lean`, `formal/conformance-check.py`, and `formal/verify-lean.sh` in strict sync.

## 2. Coverage Map (Properties P1 to P8)

| Property (`formal_verification_plan.md`) | Lean 4 Modules | Key Machine-Checked Theorems |
| --- | --- | --- |
| **P1. Conservation** | `Collateral`, `Kpi`, `PrivacyRingFull`, `ProtocolSystem` | `protocol_trace_safety`, `ring_full_trace_safety`, `openPos_balances`, `decrease_balances`, `liquidate_balances`, `reduce_balances_and_solvency`, `enterAs_exact_conservation`, `contract_claim_exact_payout` |
| **P2. Books & Pricing Curve** | `Curve`, `CurveExec`, `MarkAndFunding`, `ProtocolSystem` | `arbitrary_round_trip_never_pays`, `buy_mean_worsens_with_size`, `sell_mean_worsens_with_size`, `quote_respects_collar`, `heldUntil_sound`, `quoteFill_sound`, `book_symmetry_trace`, `widening_never_narrows` |
| **P3. Rounding Against Actor** | `Vault`, `Collateral`, `VaultProgram` | `deposit_non_dilution`, `withdrawal_non_dilution`, `deposit_then_withdraw_no_profit`, `poolValue_rounds_against_actor`, `makerWithdraw_conservation_and_non_dilution`, `seniorClaimOnRedeem_non_dilution` |
| **P4. Liquidation & ADL** | `Collateral` | `liquidate_refuses_healthy`, `sizeToClose_sound_and_minimal`, `liquidate_balances`, `reduce_balances_and_solvency` |
| **P5. Funding, Mark & Roll** | `Collateral`, `MarkAndFunding` | `mark_within_max_move`, `funding_once_per_day_and_bounded`, `skew_within_cap`, `aheadMoved_roll_neutral`, `pnl_zero_sum_long_short` |
| **P6. Authority & PDA Separation** | `AuthorityAndLimits`, `RingVerifier`, `VaultProgram` | `pda_seed_prefixes_disjoint`, `quoter_cannot_move_funds`, `only_platform_withdraws_treasury_or_sets_ring`, `only_ring_authority_calls_ring_entries`, `only_maker_moves_pool`, `vault_no_manager_withdrawal`, `rfq_quote_single_use_and_bound` |
| **P7. Arithmetic & Replay Soundness** | `Arithmetic`, `Kpi`, `IndexReplay` | `divFloor_eq_iff`, `divCeil_eq_iff`, `divNearest_bounds`, `emaFold_preserves_bounds`, `emaFold_monotone`, `outcome_partition_complete`, `slopeSplit_mono_high` |
| **P8. Limits, zk-TEE & Privacy Rings** | `AuthorityAndLimits`, `RingVerifier`, `PrivacyRingFull` | `tagged_trader_only_reduces`, `max_position_guard_sound`, `daily_loss_guard_sound`, `attested_quoter_registration_sound`, `attested_quoter_enforces_expiry_and_bounds`, `all_circuits_distinct`, `groth16_gate_sound`, `ring_nullifier_prevents_double_claim` |

## 3. Complete Audited Theorem Inventory (111 Theorems across 13 Modules)

### 3.1 Exact Integer Rounding (`ZKPI/Arithmetic.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.Arithmetic.divFloor_eq_iff` | Exact characterization of floor division: `q * b <= a < (q + 1) * b` for all `b > 0`. |
| `ZKPI.Arithmetic.divCeil_eq_iff` | Exact characterization of ceiling division: `(q - 1) * b < a <= q * b` for all `b > 0`. |
| `ZKPI.Arithmetic.divNearest_neg` | Exact sign symmetry `divNearest (-a) b = -divNearest a b`, used by cap/floor mirror pricing. |
| `ZKPI.Arithmetic.divNearest_bounds` | Nearest-integer division always lies between `divFloor` and `divCeil`. |
| `ZKPI.Arithmetic.divNearest_mono` | Nearest-integer division is monotonically non-decreasing in its dividend. |
| `ZKPI.Arithmetic.weighted_mean_divNearest_between` | A length-weighted mean rounded to the nearest integer always lies between its two endpoints. |

### 3.2 Pricing Curve, Collar, and Round-Trip No-Arbitrage (`ZKPI/Curve.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.Curve.shade_mono` | The convex shade `slope * x * (c + |x|)` is monotonically non-decreasing in inventory `x`. |
| `ZKPI.Curve.overBound_anti` | The reservation price curve never rises as house inventory rises, validating binary-search halving in `held_until`. |
| `ZKPI.Curve.overBound_mirror` | Exact cap/floor mirror identity: flipping prices and inventory turns a cap curve into the negative of a floor curve. |
| `ZKPI.Curve.collar_short_cap_long_floor` | When `floor <= fair <= cap`, the curve cannot exceed the cap while the house is long/flat and cannot breach the floor while short/flat. |
| `ZKPI.Curve.areaStep_mono` | Exact discrete convexity of the fill-rule integral `3*c*x^2 + 2*|x|^3` across all positive and negative integers. |
| `ZKPI.Curve.sell_mean_worsens_with_size` | Average sell shade rises (average sell fill price worsens) as trade size grows (`0 < s1 <= s2`). |
| `ZKPI.Curve.buy_mean_worsens_with_size` | Average buy shade falls (average buy fill price worsens) as trade size grows (`0 < s1 <= s2`). |
| `ZKPI.Curve.arbitrary_round_trip_never_pays` | For any reservation curve (unbounded, floored, capped, or collared), any finite sequence of buys and sells of arbitrary sizes that returns house inventory to its starting level yields trader profit `<= 0`. |
| `ZKPI.Curve.two_step_round_trip_never_pays` | Any buy/sell pair with non-negative spread and trader-adverse integer rounding inside a collar satisfies `sellPrice <= buyPrice`. |
| `ZKPI.Curve.quote_respects_collar` | Quoted buy and sell prices always stay inside `[floor, cap]`. |
| `ZKPI.Curve.collar_buy_is_sound` | Adding non-negative spread and ceiling rounding on buys satisfies the potential-function soundness condition inside `[floor, cap]`. |
| `ZKPI.Curve.collar_sell_is_sound` | Subtracting non-negative spread and floor rounding on sells satisfies the potential-function soundness condition inside `[floor, cap]`. |
| `ZKPI.Curve.widening_never_narrows` | Spread widening never divides by zero and never narrows the half-spread (`0 < denominator <= numerator`). |

### 3.3 KPI Indices, Contracts, Slopes, and Privacy Ring CPI (`ZKPI/Kpi.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.Kpi.emaStep_between` | The weighted EMA average step always lies between `min avg obs` and `max avg obs`. |
| `ZKPI.Kpi.emaStep_preserves_bounds` | Observations and prior averages in `[0, MAX_VALUE]` stay in `[0, MAX_VALUE]`. |
| `ZKPI.Kpi.hold_in_collar` | Clamping always holds an index inside `[floor, cap]`. |
| `ZKPI.Kpi.windowPassed_iff` | Challenge window elapsed check holds iff `fromSlot <= slot` and `window <= slot - fromSlot` (no wrap-around). |
| `ZKPI.Kpi.index_step_preserves_collar` | Every agreed observation or replacement keeps `IndexState` well-formed and inside `[floor, cap]`. |
| `ZKPI.Kpi.enterAs_exact_conservation` | Taker payment plus maker lock equals `units * PAYOUT` identically. |
| `ZKPI.Kpi.enterAs_both_sides_positive` | For every valid `(units, price)`, both taker and maker lock strictly positive amounts. |
| `ZKPI.Kpi.enterAs_fee_bound` | Fee is non-negative, at most 10% of payout, and on slope options at most `ceil(taker / 10)`. |
| `ZKPI.Kpi.slopeSplit_exact_conservation` | Slope option split satisfies `high + low = units * PAYOUT` with both parts non-negative. |
| `ZKPI.Kpi.slopeSplit_boundaries` | At or below `low`, high gets `0` and low gets all; at or above `high`, high gets all and low gets `0`. |
| `ZKPI.Kpi.slopeSplit_mono_high` | High-side slope payout never falls (and low-side never rises) as the settled value increases (unbounded; Kani timed out). |
| `ZKPI.Kpi.contract_enter_preserves_backing` | Adding an entry to a backed stake preserves `takerPaid + makerLocked = units * PAYOUT`. |
| `ZKPI.Kpi.contract_claim_exact_payout` | Claiming a settled Levels or Slope contract distributes exactly `stake.units * PAYOUT` with non-negative payouts. |
| `ZKPI.Kpi.contract_countObs_preserves_wf` | Counting an observation adds to `sum`, leaves `openUnits` unchanged, and settles iff `counted + 1 = epochs`. |
| `ZKPI.Kpi.ring_enter_invariants` | `EnterRing` requires a valid `enterContract` proof, leaves transient `till` unchanged, conserves system-wide USDC, preserves exact escrow backing, and records the nullifier. |
| `ZKPI.Kpi.ring_claim_invariants` | `ClaimRing` requires a valid `claimContract` proof, leaves transient `till` unchanged, conserves system-wide USDC, preserves exact escrow backing, and records the nullifier. |
| `ZKPI.Kpi.ring_refund_invariants` | `RefundRing` requires a valid `claimContract` proof, leaves transient `till` unchanged, conserves system-wide USDC, preserves exact escrow backing, and records the nullifier. |
| `ZKPI.Kpi.ring_nullifier_prevents_double_claim` | Once a contract note nullifier is recorded, every subsequent claim or refund with that nullifier is rejected. |

### 3.4 Collateral, Liquidation Sizing, ADL, Skew, and Maker Vaults (`ZKPI/Collateral.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.Collateral.openPos_balances` | Opening a position balances `Flows.balances` with non-negative margin. |
| `ZKPI.Collateral.addMarginPos_balances` | Adding margin balances `Flows.balances`. |
| `ZKPI.Collateral.removeMarginPos_balances_and_leaves_initial` | Removing margin balances and keeps both margin and equity at or above initial margin. |
| `ZKPI.Collateral.addToPos_balances` | Adding to a position (with funding settlement) balances `Flows.balances`. |
| `ZKPI.Collateral.decrease_balances` | Partial or full close (solvent or shortfall) balances `Flows.balances` with non-negative margin, trader payout, and bounded insurance draw. |
| `ZKPI.Collateral.liquidate_refuses_healthy` | Any position at or above maintenance margin is refused by liquidation. |
| `ZKPI.Collateral.sizeToClose_sound_and_minimal` | Partial liquidation closes `1 <= closed <= size`, respects `minLeft` and `minCloseShare`, restores initial margin at the mark after penalty, and is minimal among sizes meeting `minCloseShare`. |
| `ZKPI.Collateral.liquidate_balances` | Liquidation (solvent or shortfall) balances `Flows.balances` across trader, margin, pool, keeper, and insurance. |
| `ZKPI.Collateral.reduce_balances_and_solvency` | Auto-deleveraging (`reduce`) balances `Flows.balances`, never exceeds pool or insurance balances, conserves `payable + unpaid = gained`, and pays winners in full whenever `pool + fund >= owedTotal`. |
| `ZKPI.Collateral.skew_within_cap` | Quadratic funding skew always stays within `[-cap, cap]` with exact sign alignment (closed Kani 128-bit division timeout). |
| `ZKPI.Collateral.revenueShare_bounds` | Insurance revenue share always lies in `[0, revenue]` (closed Kani timeout). |
| `ZKPI.Collateral.poolValue_rounds_against_actor` | Maker pool valuation for share buyers is always `>=` valuation for sellers. |
| `ZKPI.Collateral.makerWithdraw_conservation_and_non_dilution` | Maker pool withdrawal satisfies `toDepositor + toTreasury = paid`, `0 <= toTreasury <= paid <= value`, and never dilutes remaining share holders. |
| `ZKPI.Collateral.lockup_monotonic_and_revocation` | Adding shares never shortens a receipt's unlock time, and revoking maker admission ends lockup immediately. |

### 3.5 Strategy Vaults and Tranches Core (`ZKPI/Vault.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.Vault.deposit_non_dilution` | Minting vault shares never lowers value per share for existing depositors. |
| `ZKPI.Vault.withdrawal_non_dilution` | Burning vault shares never pays more than `value` and never lowers value per share for remaining depositors. |
| `ZKPI.Vault.deposit_then_withdraw_no_profit` | Depositing and immediately withdrawing yields `paid <= taken` (no rounding extraction). |
| `ZKPI.Vault.gate_quarter_bound` | Settlement gate pays at most `value / 4` and burns at most `asked`. |
| `ZKPI.Vault.settle_solvency_and_cap` | Whole-vault settlement never pays more than `value`, respects the deposit cap, and leaves `valueAfter >= 0`. |
| `ZKPI.Vault.notional_of_lotsAt1x_le_value` | Lots sized by `lotsAt1x` never exceed 1x vault notional. |
| `ZKPI.Vault.trancheSplit_conservation` | Senior and junior tranches partition `max 0 fund` with zero stranded value when `juniorUnits = 0`. |
| `ZKPI.Vault.seniorClaimOnRedeem_non_dilution` | Partial senior tranche redemption never dilutes the senior claim per remaining unit. |

### 3.6 Privacy Ring Groth16 Verifier and Contract CPI Dispatch (`ZKPI/RingVerifier.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.RingVerifier.domain_separation` | `KPI_CONTRACT_DOMAIN = 0x574b5049` (`"WKPI"`) is distinct from perps account and position domains, and all ring/KPI instruction tags are pairwise distinct. |
| `ZKPI.RingVerifier.groth16_gate_sound` | `verifyGroth16` returns `.ok ()` iff the public input is below `BN254_FR_MODULUS` and the pairing syscall answers 32 bytes ending in `1`. |
| `ZKPI.RingVerifier.enterContract_dispatch_sound` | `ENTER_CONTRACT` (tag 16) succeeds only with a valid `enterContract` pairing check, matching `Ring` PDA authority, unspent nullifier, net-zero till, and exact USDC and escrow conservation. |
| `ZKPI.RingVerifier.claimContract_dispatch_sound` | `CLAIM_CONTRACT` (tag 17) succeeds only with a valid `claimContract` pairing check, matching `Ring` PDA authority, unspent nullifier, exact `sol_get_return_data` payout match, net-zero till, and exact USDC and escrow conservation. |

### 3.7 Mark, Funding, Roll Neutrality, and Book Symmetry (`ZKPI/MarkAndFunding.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.MarkAndFunding.mark_within_max_move` | Clamped mark update never moves by more than `maxMove` from the previous mark in either direction. |
| `ZKPI.MarkAndFunding.mark_exact_when_in_band` | Median mark already within `[prev - maxMove, prev + maxMove]` passes through unchanged. |
| `ZKPI.MarkAndFunding.median_pair_between` | Even-count median floor average lies between its two middle values. |
| `ZKPI.MarkAndFunding.markOverRoll_in_range` | Mark carried over a roll stays inside `[-MAX_PRICE, MAX_PRICE]`. |
| `ZKPI.MarkAndFunding.funding_once_per_day_and_bounded` | Daily funding refuses `day <= lastDay`, strictly advances `lastDay`, and moves the index within `[roll - cap, roll + cap]`. |
| `ZKPI.MarkAndFunding.aheadMoved_roll_neutral` | Shifting mark and funding equally by `roll` yields `aheadMoved = 0` identically (zero synthetic PnL jump). |
| `ZKPI.MarkAndFunding.ahead_additivity_exact` | Mark and funding updates change unrealized PnL by exactly `aheadMoved`. |
| `ZKPI.MarkAndFunding.pnl_zero_sum_long_short` | Equal-and-opposite long and short positions satisfy `pnl(long) + pnl(short) <= 0` (rounding never mints free USDC). |
| `ZKPI.MarkAndFunding.book_symmetry_trace` | Over any finite trace of fills and mark-takes, `openLong - openShort = -inventory` is preserved (Property P2). |

### 3.8 Authority Matrix, PDA Separation, Maker Limits, zk-TEE, and RFQ (`ZKPI/AuthorityAndLimits.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.AuthorityAndLimits.pda_seed_prefixes_disjoint` | All 38 real Rust PDA account kinds across all four programs (`collateral`, `kpi`, `vaults`, `rings`) map injectively to distinct `(ownerProgram, seedPrefix)` pairs (byte-for-byte parity checked in `tests/test_lean_proofs.py`). |
| `ZKPI.AuthorityAndLimits.quoter_cannot_move_funds` | A quoting key can only publish curve updates or pause markets and is refused by every fund-moving and governance instruction. |
| `ZKPI.AuthorityAndLimits.only_platform_withdraws_treasury_or_sets_ring` | Treasury withdrawal, maker admission, ring registration, and attestation settings accept only `platform`. |
| `ZKPI.AuthorityAndLimits.only_ring_authority_calls_ring_entries` | All 7 ring CPI entry points on `program/collateral` and `program/kpi` accept only the registered `ringAuthority`. |
| `ZKPI.AuthorityAndLimits.only_maker_moves_pool` | Only the maker key itself can withdraw from a maker's pool. |
| `ZKPI.AuthorityAndLimits.tagged_trader_only_reduces` | A tagged trader can only strictly reduce `|position|` and can never open from flat. |
| `ZKPI.AuthorityAndLimits.max_position_guard_sound` | Per-trader `maxPosition` refuses increases past `maxPosition` while always allowing position reduction. |
| `ZKPI.AuthorityAndLimits.daily_loss_guard_sound` | Maker daily loss guard refuses exposure-adding trades once loss exceeds limit while always allowing exposure reduction. |
| `ZKPI.AuthorityAndLimits.attested_quoter_registration_sound` | Registering an attested zk-TEE quoter requires a valid Groth16 proof, enforces all platform caps and max epoch duration, and strictly increments `nonce`. |
| `ZKPI.AuthorityAndLimits.attested_quoter_enforces_expiry_and_bounds` | Updates from an attested quoter are accepted only before `expiresSlot` and within registered fair-move, spread, and slope bounds. |
| `ZKPI.AuthorityAndLimits.rfq_quote_single_use_and_bound` | KPI RFQ quotes bind `(program, maker, taker, contract, id)`, refuse expired slots, and reject any second fill of `(maker, quoteId)`. |

### 3.9 Strategy Vault On-Chain Program (`ZKPI/VaultProgram.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.VaultProgram.vault_no_manager_withdrawal` | No instruction in `program/vaults` allows a manager or platform key to withdraw depositor USDC. |
| `ZKPI.VaultProgram.vault_rebalance_step_sound` | Every accepted rebalance moves strictly closer to `target`, never crosses zero to the wrong side, and posts margin iff adding size. |
| `ZKPI.VaultProgram.vault_rebalance_band_sound` | Every rebalance trade limit stays within `1%` of the published index. |
| `ZKPI.VaultProgram.vault_within_means_sound` | Standing targets never add past `affordable` and always allow reducing over-target positions. |
| `ZKPI.VaultProgram.vault_margin_move_sound` | Rebalance margin adjustment never pulls more than `free` cash and never over-collateralizes past 1x notional. |
| `ZKPI.VaultProgram.vault_multi_depositor_payout_solvency` | Across any finite list of depositors claiming via `Pay`, total paid never exceeds the settlement reserve (`<= value / 4`) and reserve stays `>= 0`. |
| `ZKPI.VaultProgram.vault_collect_deposit_conservation` | Every `Collect` call satisfies `taken + back = waiting` and returns the full deposit untouched whenever `minted = 0`. |

### 3.10 All 12 Privacy Ring Circuits and Inductive Trace Safety (`ZKPI/PrivacyRingFull.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.PrivacyRingFull.all_circuits_distinct` | All 11 Groth16 circuits map injectively to distinct verifying key slots (no cross-circuit proof substitution). |
| `ZKPI.PrivacyRingFull.execFullRingTx_preserves_invariant` | Every Privacy Ring operation (all perps and KPI contract circuits) requires a valid Groth16 proof and unspent nullifier, keeps `till = 0`, preserves exact KPI escrow and pool solvency, and conserves total USDC identically. |
| `ZKPI.PrivacyRingFull.ring_full_trace_safety` | By induction over any finite trace of interleaved Privacy Ring transactions, `till = 0`, global USDC is conserved, and no spent nullifier can ever be replayed. |

### 3.11 L1 Index Replay and Payoff Partitioning (`ZKPI/IndexReplay.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.IndexReplay.emaFold_preserves_bounds` | Folding the EMA over any arbitrary-length L1 epoch observation list in `[0, MAX_VALUE]` stays in `[0, MAX_VALUE]` and inside `[floor, cap]`. |
| `ZKPI.IndexReplay.emaFold_monotone` | Pointwise higher L1 observation streams produce higher or equal EMA indices. |
| `ZKPI.IndexReplay.collectSum_nonneg` | Summing non-negative L1 protocol collection inflows is always non-negative. |
| `ZKPI.IndexReplay.collectSum_append` | Splitting L1 collection batches across slots yields the exact same total inflow. |
| `ZKPI.IndexReplay.collectSum_monotone` | Pointwise larger L1 inflows produce a larger or equal collected total. |
| `ZKPI.IndexReplay.outcome_partition_complete` | Binary (1-level) and 3-bucket range (2-level) outcomes exhaustively and uniquely partition all settled values into valid sides. |
| `ZKPI.IndexReplay.slope_combo_payoff_bounded` | Any 2-leg capped slope option combo has total payoff bounded in `[0, (u1 + u2) * PAYOUT]`. |

### 3.12 Unified Whole-Protocol Inductive Safety (`ZKPI/ProtocolSystem.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.ProtocolSystem.protocol_step_safety` | Every valid transaction across all 4 Solana programs (`program/collateral`, `program/kpi`, `program/vaults`, `rings/program`) preserves the global invariant (`ringTill = 0`, `kpiEscrow = openUnits * PAYOUT`, collared index, balanced open-interest books, non-negative vaults/pools/insurance) and changes `globalUsdc` by exactly `externalDelta` (`0` for every internal instruction). |
| `ZKPI.ProtocolSystem.protocol_trace_safety` | By induction over any arbitrarily long interleaved trace across the entire protocol, global USDC conservation (`s'.globalUsdc = s0.globalUsdc + netExternalFlow txs`), global solvency, collar and book invariants, and nullifier non-replay hold unconditionally. |

### 3.13 Executable Collared Pricing Curve, Binary Search, and Fill Engine (`ZKPI/CurveExec.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.CurveExec.overFloor_eq_overBound` | The executable `overFloor` predicate matches the abstract `Curve.overBound` curve algebraically. |
| `ZKPI.CurveExec.overFloor_anti` | Executable `overFloor` is monotonically non-increasing in inventory for `slope >= 0` and `convex > 0`. |
| `ZKPI.CurveExec.halve_preserves_crossing` | One halving step preserves the sign-crossing bracket (`overFloor a >= 0 > overFloor b`) and strictly halves the interval width. |
| `ZKPI.CurveExec.halveLoop_sound` | For any bracket of length `<= 2^fuel`, `halveLoop` terminates at adjacent integers `(a, a + 1)` straddling the exact crossing point. |
| `ZKPI.CurveExec.heldUntil_sound` | The 24-step binary search `heldUntil` finds the exact last thousandth of a lot at or above the floor for every stretch up to `2^24` (covering `MAX_LOTS`). |
| `ZKPI.CurveExec.meanBelow_eq_neg_meanAbove_mirror` | Executable `meanBelow` on a cap is identically the negation of `meanAbove` on the mirrored market. |
| `ZKPI.CurveExec.held_zero_split_between` | When a trade crosses zero inventory between cap and floor, the length-weighted mean of the short and long halves always lies between its two endpoints. |
| `ZKPI.CurveExec.finishQuote_sound` | Clamping to the collar and checking the trader's optional limit price conserves `lots + refused = orderLots` and enforces floor, cap, and limit bounds. |
| `ZKPI.CurveExec.quoteFill_sound` | Every accepted fill from the executable `quoteFill` (tested directly on all 2,180 collared and uncollared fill vectors) conserves order size and respects floor, cap, and limit price. |

### 3.14 Fee Index Basket, Multi-Maker Funding, Depletion Guard, and Cross-Margin Offsets (`ZKPI/FeeIndexAndRisk.lean`)

| Theorem | What Lean 4 Proves |
| --- | --- |
| `ZKPI.FeeIndexAndRisk.basket_within_collar` | Whenever every `FUND-IDX` component lies inside its collar `[f_i, c_i]`, the equal-weight basket `(x1 + x2 + x3) / 3` stays strictly inside `[basket3 f1 f2 f3, basket3 c1 c2 c3]`. |
| `ZKPI.FeeIndexAndRisk.component_puts_dominate_index_put` | Weighted component European puts at strikes `(k1, k2, k3)` always pay at least as much as the index put struck at `k1 + k2 + k3` (hedge over-coverage). |
| `ZKPI.FeeIndexAndRisk.component_calls_dominate_index_call` | Weighted component European calls at strikes `(k1, k2, k3)` always pay at least as much as the index call struck at `k1 + k2 + k3`. |
| `ZKPI.FeeIndexAndRisk.hourly_funding_bounded` | Clamped hourly funding is strictly within `[-75, +75]` bps/hr and falls back to `0` whenever fewer than 3 admitted makers have fresh indicative quotes. |
| `ZKPI.FeeIndexAndRisk.depletion_pause_sound` | The insurance reserve depletion pause activates iff `hwm > 0` and `2 * currentFund < hwm`, and clears once rebuilt to at least half of high-water mark. |
| `ZKPI.FeeIndexAndRisk.cross_margin_offset_covers_all_scenarios` | Scenario cross-margin requirement never exceeds standalone margin and covers every evaluated collar scenario loss when `worstLoss <= standalone`. |

## 4. What Remains Outside These Proofs

- **Automated Rust-to-Lean extraction equivalence.** These 14 Lean 4 modules formalize the exact integer rules, authority checks, 38 PDA seed domains, and state machines of all four programs by hand rather than via automated Aeneas extraction. Numeric parity between the Lean 4 model, Rust (`program/core`), and Python (`zkpi/`) is differentially verified on all 3,310 golden cross-language vectors by `formal/conformance-check.py`, alongside `pytest`, `cargo test`, LiteSVM integration tests, and `program/verify-core.sh`.
- **Solana runtime, Pinocchio deserialization, and sBPF bytecode.** Raw byte-slice decoding in Pinocchio, SPL Token CPI execution, and the Rust/LLVM sBPF compiler are trusted components outside the Lean kernel.
- **Cryptographic hardness assumptions.** BN254 pairing soundness, Groth16 knowledge soundness, Ed25519 unforgeability, and Poseidon collision resistance are modeled via abstract oracle predicates (`PairingAnsweredOne`), matching `TesseraeVentures/lean-svm`.
- **Off-chain services and operations.** Index readers, attestors, RFQ signers, relayers, keys, and devnet deployments are tested and operational rather than proved in Lean.
