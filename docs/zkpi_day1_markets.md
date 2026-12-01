# zKPI Solana KPI Market Specifications

Written from `configs/zkpi/day1_markets.yaml` by `python -m zkpi day1`. Do not edit by
hand: change the config and regenerate. A test fails when the two disagree.

Every market here is for a test on Solana devnet with test tokens worth nothing.
Inputs are read from Solana mainnet by a read-only reader that holds no key and sends
nothing. All core arithmetic, collar bounds, liquidation sizing, and Privacy Ring
dispatch properties are kernel-checked in Lean 4 (111
theorems across 13 modules, 3,310 conformance vectors).

## Summary Matrix (9 Collared L1 Markets)

| Ticker | Category | Instrument | Collar | Status |
| --- | --- | --- | --- | --- |
| `JITO-TIP` | Network & Validator | 7-Epoch Collared Perp + Weekly Binary | `[365, 3650]` SOL / epoch | Featured |
| `SOL-BURN` | Network & Validator | 7-Epoch Collared Perp + Weekly Binary | `[130, 1300]` SOL / epoch | Core |
| `VAT-BURN` | Network & Validator | 7-Epoch Collared Perp + Epoch Binary | `[400, 1600]` SOL / epoch | Core |
| `STK-FLOW` | Network & Validator | Epoch-Bounded Collared Perp + Binary | `[-15, 15]` M SOL / epoch | Core |
| `SOL-SOFR` | Network & Validator | 7-Epoch Collared Rate Perp | `[0, 4000]` bps APR | Featured |
| `PRIV-TX` | Ecosystem & RWA | 7-Epoch Collared Perp + Monthly Binary | `[0, 2500]` bps tx share | Featured |
| `EQTY-MCAP` | Ecosystem & RWA | 7-Epoch Collared Perp | `[25, 400]` M USD | Standard |
| `X402-VOL` | Ecosystem & RWA | 7-Epoch Collared Perp + Weekly Binary | `[100, 2500]` K USDC / epoch | Standard |
| `RWA-PUMP` | Ecosystem & RWA | Collared Ratio Perp | `[10, 10000]` bps ratio | Standard |

## JITO-TIP: Jito MEV Tip Volume

Category: Network & Validator. On-chain index ID: `2`. Card hash: `4ad0223f5a2413cae5c74f529bee426709005d27ace3e3c0d8b054687ebaa30c`.

MEV tips are one of the largest and most volatile components of Solana validator and LST revenue. When trading or arbitrage activity cools, Jito tips can drop 50% to 80% within weeks, compressing validator margins and public SOL treasury earnings.

- **Instrument.** 7-Epoch Collared Perp + Weekly Binary.
- **Unit.** SOL / epoch.
- **Formula.** Sum lamport inflows across the eight canonical Jito Tip Payment accounts and Jito Tip Distribution program max_total_claim per epoch, converted to SOL to six decimals rounded down. Smooth with the 7-epoch EMA (alpha = 2/8) and clamp inside [floor, cap].
- **Deterministic L1 Source.** Direct aggregation of finalized L1 lamport inflows into the eight immutable Jito Tip Payment accounts and Jito Tip Distribution claims across finalized epoch slots.
- **Collar.** `365` to `3650` SOL / epoch (25% to 250% of trailing 30-epoch median (approved hard envelope 0 to 11,000 SOL)).
- **Primary Participants.** Validator operators, Public SOL treasuries, Liquid staking protocols.
- **Replay Verification.** `python -m zkpi replay --market JITO-TIP --epoch <TARGET_EPOCH>`

## SOL-BURN: Solana L1 Fee Burn & App Revenue

Category: Network & Validator. On-chain index ID: `1`. Card hash: `67c81f61bdd5ccb23640df15c7636646afe18cb0db44eab8fa80ab72225e06bf`.

Solana protocol and application fee flows exhibit steep cyclical swings. Protocol CFOs and ecosystem treasuries need a clean macro hedge against network-wide fee compression without shorting spot SOL directly.

- **Instrument.** 7-Epoch Collared Perp + Weekly Binary.
- **Unit.** SOL / epoch.
- **Formula.** Measure total SOL destroyed per epoch from finalized getSupply deltas (scaled to 432,000 slots) plus exact SPL/SOL inflows into whitelisted top Solana protocol fee-collector accounts, rounded down to six decimals, smoothed by 7-epoch EMA and clamped to [floor, cap].
- **Deterministic L1 Source.** Native Solana L1 bank fee-burn accounting from finalized getSupply pairs plus exact balance deltas on whitelisted protocol fee-collector PDAs.
- **Collar.** `130` to `1300` SOL / epoch (0.3x to 3.0x trailing baseline (approved hard envelope 0 to 2,400 SOL)).
- **Primary Participants.** Protocol CFOs, Ecosystem treasuries, Macro crypto desks.
- **Replay Verification.** `python -m zkpi replay --market SOL-BURN --epoch <TARGET_EPOCH>`

## VAT-BURN: Alpenglow VAT Burn & Active Validator Count

Category: Network & Validator. On-chain index ID: `6`. Card hash: `9944c8c761e847e8c9de827a7451d3b150646b9bc480fc26b84318a12ea311eb`.

Under the Alpenglow consensus upgrade (SIMD-0357), every admitted voting validator pays a deterministic 0.8 SOL Validator Admission Ticket per epoch deducted from its vote account and burned, with a hard protocol cap of 2,000 admitted validators.

- **Instrument.** 7-Epoch Collared Perp + Epoch Binary.
- **Unit.** SOL / epoch.
- **Formula.** Count eligible VAT-admitted voting validators at epoch boundary (VAL-CNT, collared [500, 2000]) and multiply by 0.8 SOL (800,000 millionths) to obtain VAT-BURN per epoch, smoothed over 7 epochs and collared at [400, 1600] SOL per epoch.
- **Deterministic L1 Source.** Native Solana epoch-boundary bank state: Vote Account v4 BLS pubkey registrations and 0.8 SOL SIMD-0357 VAT deductions executed before transaction processing each epoch.
- **Collar.** `400` to `1600` SOL / epoch (Protocol-bounded [500, 2,000] admitted validators x 0.8 SOL/epoch = [400, 1,600] SOL).
- **Primary Participants.** Validator Operators, Infrastructure Providers, Staking Pools.
- **Replay Verification.** `python -m zkpi replay --market VAT-BURN --epoch <TARGET_EPOCH>`
- **Companion Index.** `VAL-CNT` (active validators), collar `[500, 2000]`.

## STK-FLOW: Net Staked SOL Activation Flow

Category: Network & Validator. On-chain index ID: `8`. Card hash: `36d400ffa90f001f1817ea49ab86f9e35757898f2fdda43d0380eb48db3d2be0`.

Large institutional stake activations and deactivations drive validator commission revenue, LST peg pressure, and secondary SOL supply shifts. Shielded execution inside Privacy Rings avoids telegraphing large stake hedges days in advance.

- **Instrument.** Epoch-Bounded Collared Perp + Binary.
- **Unit.** M SOL / epoch.
- **Formula.** Read SysvarStakeHistory at epoch boundary and compute signed net flow: (activating_lamports - deactivating_lamports) / 10^15 in millions of SOL to six decimals rounded down. Smooth with 7-epoch signed EMA and clamp to symmetric [-15, +15] M SOL.
- **Deterministic L1 Source.** Native Solana Stake Program epoch-boundary activation and deactivation transitions read directly from SysvarStakeHistory at the start of every epoch.
- **Collar.** `-15` to `15` M SOL / epoch (Symmetric zero-centered collar [-15M SOL, +15M SOL] per epoch).
- **Primary Participants.** Institutional validator operators, LST issuers managing redemption buffers, Institutional staking desks.
- **Replay Verification.** `python -m zkpi replay --market STK-FLOW --epoch <TARGET_EPOCH>`

## SOL-SOFR: Solana USDC Borrow Rate Collar

Category: Network & Validator. On-chain index ID: `9`. Card hash: `586ef1acab97987d149e703c3f32fdf3fdc080e363a590479391e5333c51f7fe`.

On-chain USDC borrow rates on Solana money markets spike sharply during volatility surges and compress in quiet regimes. SOL-SOFR brings deterministic on-chain interest rate swaps and rate collars directly to Solana lending markets.

- **Instrument.** 7-Epoch Collared Rate Perp.
- **Unit.** bps APR.
- **Formula.** Compute TVL-weighted average annualized USDC borrow APR in basis points across canonical Solana lending reserves (Kamino Lend, Marginfi, Drift): floor(sum(tvl_i * apr_bps_i) / sum(tvl_i)) to six decimals, smoothed by 7-epoch EMA and clamped to [0, 4000] bps.
- **Deterministic L1 Source.** On-chain USDC reserve utilization and borrow-rate curve state read directly from whitelisted Kamino Lend, Marginfi, and Drift lending accounts at fixed epoch slots.
- **Collar.** `0` to `4000` bps APR (Hard rate collar [0.00% APR, 40.00% APR] quoted in annualized bps (0 to 4,000 bps)).
- **Primary Participants.** DeFi credit curators, Basis and carry desks, Stablecoin treasuries.
- **Replay Verification.** `python -m zkpi replay --market SOL-SOFR --epoch <TARGET_EPOCH>`

## PRIV-TX: Privacy Rings & Token-2022 Confidential Adoption

Category: Ecosystem & RWA. On-chain index ID: `10`. Card hash: `aaefcee2111e5e806c6eab300c6e3fea17f431fd03ebf68315eb1adf8ee8d465`.

Following Token-2022 Confidential Transfers and Solana Privacy Rings mainnet activation, confidential execution is a structural adoption driver on Solana. PRIV-TX and PRIV-TVL provide a direct benchmark for verifiable confidential instruction share and vault TVL.

- **Instrument.** 7-Epoch Collared Perp + Monthly Binary.
- **Unit.** bps tx share.
- **Formula.** PRIV-TX: floor(10,000 * privacy_ring_and_t22_conf_txs / non_vote_txs) in basis points (6-decimal fixed point), smoothed over 7 epochs and collared [0, 2500] bps. Companion PRIV-TVL measures shielded vault capital over total Solana DeFi TVL, collared [0, 2000] bps.
- **Deterministic L1 Source.** On-chain program invocation counts for whitelisted Privacy Rings program IDs and Token-2022 Confidential Transfer instruction discriminators over finalized non-vote blocks.
- **Collar.** `0` to `2500` bps tx share (0.00% to 25.00% non-vote transaction share (0 to 2,500 bps); PRIV-TVL [0, 2,000] bps).
- **Primary Participants.** Privacy Infrastructure Builders, Institutional Allocators, Thematic Desks.
- **Replay Verification.** `python -m zkpi replay --market PRIV-TX --epoch <TARGET_EPOCH>`
- **Companion Index.** `PRIV-TVL` (bps TVL share), collar `[0, 2000]`.

## EQTY-MCAP: Whitelisted Solana Tokenized Equities Cap

Category: Ecosystem & RWA. On-chain index ID: `12`. Card hash: `efd9b9c0e2a521fadd2cd332da2d062f9767f6b289babc82f8985c5e976d2bf7`.

Tokenized equities are expanding as on-chain collateral across Solana venues. EQTY-MCAP provides a single deterministic benchmark for total circulating market capitalization of whitelisted Solana tokenized equity mints.

- **Instrument.** 7-Epoch Collared Perp.
- **Unit.** M USD.
- **Formula.** Sum(circulating_mint_supply_i * canonical_pool_twap_usd_i) across the governance-locked registry of whitelisted Solana tokenized equity SPL/Token-2022 mints, expressed in USD millions to six decimals rounded down, 7-epoch EMA, collared [0.25x, 4.0x] baseline.
- **Deterministic L1 Source.** Native SPL and Token-2022 mint supply accounts paired with deterministic on-chain canonical pool TWAP snapshots at target epoch boundary slots.
- **Collar.** `25` to `400` M USD (0.25x to 4.0x opening-epoch circulating value (25M to 400M USD)).
- **Primary Participants.** RWA issuers, Tokenized equity venues, Digital asset trading desks.
- **Replay Verification.** `python -m zkpi replay --market EQTY-MCAP --epoch <TARGET_EPOCH>`

## X402-VOL: Autonomous AI Agent x402 Payment Volume

Category: Ecosystem & RWA. On-chain index ID: `13`. Card hash: `9358b4cfaf7a9bf54067137f802510a7374f842a94dd61beea14b2a765f77603`.

The HTTP 402 (x402) autonomous agent payment rail handles high-frequency machine-to-machine USDC settlements on Solana. X402-VOL tracks verifiable on-chain agent payment volume directly rather than volatile token proxies.

- **Instrument.** 7-Epoch Collared Perp + Weekly Binary.
- **Unit.** K USDC / epoch.
- **Formula.** Aggregate finalized USDC (EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v) transfer amounts routed through canonical Solana x402 facilitator programs per epoch, in thousands of USDC to six decimals rounded down, smoothed over 7 epochs and collared [0.2x, 5.0x] baseline.
- **Deterministic L1 Source.** Direct aggregation of finalized USDC SPL transfers settling through canonical Solana x402 facilitator program addresses across finalized slots in each epoch.
- **Collar.** `100` to `2500` K USDC / epoch (0.2x to 5.0x trailing 30-day baseline (100K to 2,500K USDC per epoch)).
- **Primary Participants.** AI Agent Protocol Teams, RPC and Compute Providers, Narrative Trading Desks.
- **Replay Verification.** `python -m zkpi replay --market X402-VOL --epoch <TARGET_EPOCH>`

## RWA-PUMP: Solana RWA vs. Memecoin Volume Ratio

Category: Ecosystem & RWA. On-chain index ID: `14`. Card hash: `b976761886e70fdcb43da0a6956039240c98f3b3bf9d4b83c0113bf081521e3b`.

RWA / PUMP distills Solana's structural transition from retail memecoin trading toward institutional capital markets into a single bounded ratio perpetual, immune to divide-by-zero blowups via its explicit collar.

- **Instrument.** Collared Ratio Perp.
- **Unit.** bps ratio.
- **Formula.** Compute floor(10,000 * rwa_settlement_volume / pump_launchpad_volume) in basis points (6-decimal fixed point, clamping to 10,000 bps if denominator is zero), smoothed over 7 epochs and collared inside [10, 10000] bps (0.10% to 100.00% parity).
- **Deterministic L1 Source.** On-chain settlement and mint/burn volume across whitelisted institutional RWA mints divided by finalized volume through canonical memecoin bonding-curve programs.
- **Collar.** `10` to `10000` bps ratio (Hard ratio collar [10 bps, 10,000 bps] (0.10% to 100.00% parity, zero divide-by-zero tail)).
- **Primary Participants.** Regime-rotation desks, Derivatives terminal traders, Ecosystem analysts.
- **Replay Verification.** `python -m zkpi replay --market RWA-PUMP --epoch <TARGET_EPOCH>`
