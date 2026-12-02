# Whether zKPI Markets: Market Maker & API Trader Technical Specification

**Version:** 1.1 (Solana Devnet Implementation)
**Live Base URL:** `https://zkpi.whether.market`
**WebSocket Stream:** `wss://zkpi.whether.market/perps/api/stream`
**OpenAPI 3.1 Spec:** [`docs/api/openapi.yaml`](api/openapi.yaml) (live at `https://zkpi.whether.market/docs/openapi.yaml`)

> **Devnet Notice:** All on-chain execution runs on **Solana devnet** with test tokens that have no value. Index observations are read from **Solana mainnet** and deterministically replayed with integer arithmetic. Nothing here is an offer of any financial product.

---

## 1. Live Solana Devnet Program & Account Registry

| Component | Address / ID | Role |
| --- | --- | --- |
| **Perps Collateral Program (`program/collateral`)** | `AjPKHJKkDdJhfePrrTQnJ2hGSntFAL3YfYGtdChbtKnw` | Collared scalar perpetuals, maker curves, funding, margin, liquidations |
| **KPI Index & Contracts Program (`program/kpi`)** | `EbDR1mZtvp3j3JBgmsqZYzQ1SvkuMbjMdZVdnR9XftGv` | Attested KPI indices, weekly binaries, 3-bucket ranges, European slope options |
| **Strategy Vaults Program (`program/vaults`)** | `38FRBX3uTuXMCd5QiDcVDRnYBj9Fe3hmXoutPLR6fFJB` | Rule-based vaults (`Validator Yield Lock`, `Equal-Weight Basket`) |
| **Privacy Ring Program (`rings/program`)** | `2CNW65Juw3subxBgtZHa888sWEzWaPG4hJHwjxggkFFn` | 12 BN254 Groth16 circuits, shielded CPI to `program/collateral` & `program/kpi` |
| **Helius Shielded Pool Program (SPP)** | `ring1GaLCuJnkUMVkX2JeZLTTX17wKsV4fZmPVzXANW` | Shielded UTXO Merkle tree (`tree`: `777pvSGe5LaBd9nCczvE2FXEauiwtfGJ5XRpjKyniGor`, `usdc_asset_id`: `784`) |
| **Ring Authority PDA** | `7vLCvi8MoZLkvaXYoNT2dDJhgapqHKzZC3jkcEKFbtEP` | Registered on both `program/collateral` (`SetRing`) and `program/kpi` (`SetRing`) |
| **Ring `kpi_config` PDA** | `DAbpPdyuMHiZT3u8EG8DFSB1MzfnHJE4spjEGcxvSgZ2` | Registered on `rings/program` (`SetKpi`) pointing to `program/kpi` |
| **Ring Till Token Account** | `B7NHtsU2Rko7uozpCmAhFXSuTvsepvbTKkW2jc8xRTcE` | Single pooled SPL collateral account settling private perps and contracts |
| **Test USDC Mint (6 decimals)** | `91Y9o1kV5oG8mFLCxKG1XHrJ95NDv5KdXWjp1cP6MdAH` | Shared devnet collateral mint across perps, contracts, vaults, and Privacy Ring |
| **House Maker** | `Eu1U5iJQv3ew4ieUS9h6Yb2fvekjWFWa6CFyUypC37gr` | Reference devnet market maker (separated quoting key `3rPSCR6DWKRzhKu7Y3cGe1YNY8R8B5Q7fL4rwhKonYa8`) |
| **Ring Relayer** | `8umj83dyxGZHXY79Jvh6nJGMZUvxxRLNcqS5qnXBpyEb` | Pays fees & mints shielded faucet notes for Privacy Ring requests |

### Canonical Fixed-Point Units & Rounding
All on-chain arithmetic and integer API fields use exact integer math (never floating point):
- **USDC / Margin / Fee / Notional:** `1_000_000` (`1e6`) = `1.000000 test USDC`
- **Index Value & Price:** `1_000_000` (`1e6`) = `1.000000` index unit (rounded down to 6 decimals)
- **Perp Size (Lots):** `1_000` (`1e3`) = `1.000 lot` (minimum step `0.001 lot` = `1`)
- **7-Epoch EMA Formula:** `ema_t = (obs_t * 2 + ema_{t-1} * 6) // 8` (exact `BigInt` / `u128` integer division, clamped to `[floor, cap]`)
- **Formal Verification:** Core clearing, collar, funding, binary escrow conservation, liquidation safety, option payoff, vault non-dilution, fee-index basket collar & put-hedge dominance, depletion pause, and scenario cross-margin invariants are machine-checked in Lean 4 (`formal/`, 14 modules, 117 audited theorems, `0 sorry`, 3,310 golden vectors).

---

## 2. Architecture & Privacy Boundary

| State Element | Privacy Ring (Default on Devnet) | Public Relayer (`/perps/api/`, `/api/`) |
| --- | --- | --- |
| Trader identity & primary wallet | Hidden behind shielded pool UTXO + ring authority PDA | Public Solana pubkey |
| Free collateral balance & open slot list | Encrypted inside member's account note (`<= 16` slots) | Public SPL token balance & PDAs |
| Cross-position linkability | Broken via per-position fresh close-key commitment | Linkable by trader pubkey |
| Shield / unshield amounts | Public at pool entry/exit boundary (standard UTXO pool) | N/A |
| Trade execution & proof | Verified on-chain via BN254 Groth16 (`<= 160,000 CU`, `<= 5 CPI` depth) | Standard Ed25519 signed tx |
| Venue proving visibility | Honest disclosure: the venue prover sees witness inputs during proving, never your seed or spend key | Relayer sees unsigned tx; never holds client key |
| Selective compliance disclosure | Exportable per-position (`showPosition`) or whole-account (`showAccount`) proofs verified offline via `whether-ring-audit` | All state public on-chain |

---

## 3. Market Maker Integration Guide

External market-making desks can quote **continuous collared perps** on `program/collateral` and **binaries / ranges / slope options** on `program/kpi` while managing inventory programmatically.

### 3.1 Desk Onboarding (`POST /perps/api/makers/apply`)
1. Generate a dedicated **maker keypair** (controls your pool) and a separate **quoting keypair** (signs quotes/curves; cannot withdraw your pool).
2. Sign the canonical 5-line UTF-8 message with your **maker** Ed25519 key (valid for `600` seconds):
   ```text
   whether.market devnet maker application
   maker: <MAKER_PUBKEY_BASE58>
   name: <DESK_DISPLAY_NAME>
   quoter: <QUOTER_PUBKEY_BASE58_OR_none>
   at: <UNIX_SECONDS>
   ```
3. POST the signed JSON body to `https://zkpi.whether.market/perps/api/makers/apply`:
   ```json
   {
     "maker": "<MAKER_PUBKEY>",
     "name": "Example Quant Desk",
     "quoter": "<QUOTER_PUBKEY>",
     "at": 1796220000,
     "signature": "<BASE58_OR_BASE64_ED25519_SIG>"
   }
   ```
4. Once admitted by the platform (`perps-setup admit` / `kpi-setup admit`), deposit collateral into your maker pool (`perps-setup fund-pool` / `kpi-setup fund-pool`) and bind your quoting key (`set-quoter`).

### 3.2 Real-Time Market Data & Exposure Stream (WebSocket)
Connect to `wss://zkpi.whether.market/perps/api/stream`:
- **Subscribe to all or selected markets:**
  ```json
  {"op": "subscribe", "markets": "all"}
  ```
  or:
  ```json
  {"op": "subscribe", "markets": [{"market": "SOL-REV-PERP", "tenor": "7E"}, {"market": "JITO-MEV-PERP"}]}
  ```
- **Authenticate with a desk/partner API key (`wk_...`)** to receive real-time `position`, `fill`, `margin`, `liquidation`, `reduction`, and `order` frames (never pass keys in URLs):
  ```json
  {"op": "auth", "key": "wk_..."}
  ```
- **Keepalive:** Send `{"op": "ping"}` every `< 30s`; the server responds `{"type": "pong"}`.
- **Mark frame format (`type: "mark"`):** carries `market`, `tenor`, `mark`, `buy`, `sell`, `sequence`, `paused`, `net_open`, and `skew_per_day`.

### 3.3 Continuous Perp Curve Quoting (`program/collateral` & `maker-cli`)
Perps do not use a shared central limit order book (avoiding Solana's 12M CU single-account write-lock bottleneck). Each admitted maker posts a compact **piecewise pricing curve** per `(market, tenor)` on-chain:
- **Collar Enforcement:** Quotes are strictly bounded to `[floor, cap]` (e.g. `SOL-REV-PERP` `[0, 2400]`, `JITO-MEV-PERP` `[0, 11000]`, `SOL-APY-PERP` `[4.1, 7.2]`).
- **Inventory & Loss Controls:** Each maker configures max lots per quote, net position cap, daily loss stop (`error 592` automatically switches your book to reduce-only until 00:00 UTC), and staleness window (`error 526` halts fills if your curve is stale).
- **Reference Implementation:** Run the open-source Rust maker engine in [`maker/`](../maker/) (`maker run --network solana-devnet`) or the standalone Python reference bot in [`examples/maker_bot.py`](../examples/maker_bot.py).

### 3.3b Signed Indicative Quotes, Multi-Maker Median Mark & Public Telemetry
Admitted market makers (or their on-chain registered `quoter` keys) stream signed two-sided indicative quotes to `POST /perps/api/maker/quotes` (readable via `GET /perps/api/maker/quotes`):
- **Canonical 8-line Ed25519 signing message (TTL `1..=60s`, recommended `30s`):**
  ```text
  whether.market devnet indicative quote
  maker: <MAKER_PUBKEY_BASE58>
  market: <MARKET_ID>
  tenor: <TENOR>
  bid: <BID_MICROS>
  ask: <ASK_MICROS>
  max_lots: <MAX_LOTS_THOUSANDTHS>
  expiry: <UNIX_SECONDS>
  ```
- **Multi-Maker Median Mark Rule (Spec Sec. 10.2):**
  - Fewer than `3` fresh admitted makers -> `source: "index_fallback"`, `mark = index`, `funding_active: false`.
  - `3+` fresh admitted makers -> `source: "median_quotes"`, exact integer median of fresh midpoints clamped to `±5%` (`500 bps`) of the public index and inside `[floor, cap]`, `funding_active: true`.
- **Public Solvency Telemetry (`GET /perps/api/telemetry`, Spec Sec. 11.3):**
  - Exposes aggregate open interest (`gross_open`, `net_open`, `open_positions`), reserve balance (`insurance_fund`), combined admitted-maker pool collateral (`total_maker_pool`), and per-market mark source with zero individual trader addresses or position sizes.
- **Privacy Ring KPI Contract CPI Discovery (`GET /ring/api/kpi/info`, `GET /ring/api/kpi/accounts`, `GET /ring/api/kpi/quote`, `GET /ring/api/escape-hatch`):**
  - Verifies the live bidirectional `rings/program` <-> `program/kpi` link (`SetKpi` + `SetRing`), resolves the full `KpiAccounts` PDA bundle and exact shielded escrow/fee debit for `EnterContract` (tag `16`) and `ClaimContract` / `RefundContract` (tag `17`), and exposes direct-to-Solana self-close / withdrawal escape-hatch parameters when the venue operator is offline (Spec Sec. 11.1).
- **Dynamic Risk Caps, 5-Scenario Stress Tests & Scenario Cross-Margin Offsets (`GET /perps/api/risk`, `POST /perps/api/margin-offset`):**
  - Publishes per-market OI cap multiples (`20x` network-wide / `FUND-IDX-PERP`, `10x` single-protocol, `10%` account, `20%` vault, `2%` single-RFQ), tracks the 50% insurance reserve high-water-mark depletion guard, runs all 5 live solvency stress tests (`index_to_floor`, `index_to_cap`, `outage_24h`, `largest_account_default`, `single_maker_remaining`), and computes exact worst-case collar scenario cross-margin offsets across perp, binary, call, and put legs (Spec Sec. 4.2, 4.6, 10.8, 11.3).
- **Multi-Maker KPI RFQ Book & Index Governance (`GET/POST /api/maker/quotes`, `GET /api/governance`):**
  - Admitted KPI makers stream signed 30s-TTL quotes over the canonical 7-line `whether.market devnet kpi quote` message (with taker identities never exposed to makers, Spec Sec. 10.6) to publish implied binary probabilities; `GET /api/governance` reports live attestors, quorum, challenge window, `500 USDC` challenge bond, and `48-hour` registry timelock state (Spec Sec. 10.5 & 11.4).

### 3.4 Binary, Range & European Option RFQ Quoting (`program/kpi`)
- **Fully Collateralized Escrow:** Every matched binary or range unit locks `1.000000 test USDC` (`taker_price + maker_contribution = 1_000_000`). European slope options lock the exact worst-case payout across `[low, high]`.
- **Firm Quotes & TTL:** Quotes are Ed25519-signed by the maker's `quoter` key, name one `taker`, carry a unique `quote_id` (replay-protected by on-chain `Used` PDA), and expire after `quote_slots` (`~30–36s` on devnet) with **no last look** once signed.
- **Fees & Maker Rebates:** Protocol fees are `15 bps` on binaries/options and `8 bps` on perps; makers qualify for the `2 bps` maker fee rebate model tracked in the fee ledger (`program/services/src/ledger/`).
- **Adverse Selection Controls (Spec Sec. 11.2):**
  - 7-epoch EMA smoothing + `[floor, cap]` collars bound single-epoch manipulation.
  - Per-quote max size (`most_units = 500` on devnet binaries; `max_order_lots = 25.000` on devnet ring perps).
  - Makers may widen or decline any RFQ request; single-protocol indices should carry wider spreads than network-wide indices.
  - Markets enter close-only mode if an upstream protocol migrates its fee vault (48-hour registry timelock).

---

## 4. API Trader Integration Guide

### 4.1 Private Perp Execution via Privacy Ring (Recommended Default)
1. **Inspect Ring Instance:** `GET /ring/api/ring/info` returns program IDs, Helius SPP tree (`tree`, `usdc_asset_id`), listed markets, and limits.
2. **Open / Fund Shielded Account Note:**
   - Use `RingWallet.open({ base: "https://zkpi.whether.market/ring" })` (WASM) or the Rust wallet crate (`rings/wallet`).
   - Call `POST /ring/api/ring/faucet` with `{ "address": "<shielded_pool_address>" }` -> poll `POST /ring/api/ring/leaves` until the leaf appears -> sign & submit `OpenAccount` (`deposit`) to `POST /ring/api/ring/request`.
3. **Request a Firm Ring Quote:**
   ```bash
   curl "https://zkpi.whether.market/ring/api/quote?market=SOL-REV-PERP&tenor=7E&side=buy&lots=1.000"
   ```
   Pass `&close=1` on the opposite side to quote a full position close.
4. **Execute Private Trade / Close / Margin Change:**
   - Sign the request locally with your wallet spend key (seed never leaves your device) and submit to `POST /ring/api/ring/request`.
   - The venue generates the BN254 Groth16 proof (`whether-zkpi-ring-prover`) and settles atomically on Solana devnet.
   - Poll `GET /ring/api/ring/request?id=<request_id>` if a network timeout occurs; `POST /ring/api/ring/leaves` confirms tree inclusion.
5. **Selective Compliance / Auditor Proof:**
   - Per-position proof (offline): `wallet.showPosition(positionId, challengeHex32)` -> reveals one commitment without exposing other positions or free balance.
   - Whole-account proof: `POST /ring/api/ring/audit` -> verifiable offline with `whether-ring-audit`.

### 4.2 Public Perp Relay & Partner Bulk Execution (`/perps/api/*`)
1. `GET /perps/api/info` & `GET /perps/api/markets` -> discover program ID, mint, live touch prices, and margin terms.
2. `GET /perps/api/quote?trader=<PUBKEY>&market=SOL-REV-PERP&tenor=7E&side=buy&lots=1000` -> preview price, fee, margin, and liquidation price.
3. `POST /perps/api/prepare` with `{ "kind": "trade", "trader": "...", "market": "SOL-REV-PERP", "tenor": "7E", "side": "buy", "lots": 1000, "limit": 435000000 }` -> returns `{ id, message }` (base64 Solana message).
4. **Verify-before-sign:** Always decode the returned Solana message bytes locally and assert the program ID, instruction tag, market, size, and limit match what you requested before signing with your Ed25519 key (implemented in [`site/perps/wallet.js`](../site/perps/wallet.js) and [`sdk/ts/zkpi-client.ts`](../sdk/ts/zkpi-client.ts)).
5. `POST /perps/api/submit` with `{ "id": "...", "signature": "<base58_or_base64>" }` -> poll `GET /perps/api/landed?signature=<tx_sig>`.
6. **Partner / Desk Bulk API:** Send `Authorization: Bearer wk_...` to `/perps/api/partner/me`, `/accounts`, `/statement`, `/bulk/prepare` (up to 20 sub-account orders), `/bulk/submit`, and `/bulk?batch=<id>`.

### 4.3 Weekly Binaries, 3-Bucket Ranges, Options & 2-Leg Combos (`/api/*`)
1. `GET /api/contracts` and `GET /api/options` -> list active contracts, levels/strikes, live asks, and `quote_secs`.
2. `POST /api/quote` -> single contract (`{ taker, contract, side, units }`) or 2-leg combo (`{ taker, legs: [{ contract, side, units }, ...] }`).
3. Verify the maker's Ed25519 quote instruction + taker entry instruction locally, sign with your taker key, and `POST /api/enter`.

### 4.4 Independent Deterministic Index Replay
Any trader or maker can verify every published index value offline with zero trust in the operator:
- Fetch `https://zkpi.whether.market/data/day1_markets.json` (contains raw epoch observations and SHA-256 manifest) or run `python -m zkpi replay --market ALL --epoch 1098`.
- Confirm SHA-256 of the methodology manifest and replay the integer 7-epoch EMA (`0 diff` across all 9 markets / 216 steps).

---

## 5. On-Chain Error Codes & Rate Limits

### Perps Collateral Program Error Codes
| Code | Meaning | Action |
| --- | --- | --- |
| `1` (SPL Token) | Insufficient test USDC balance | Top up via faucet or shield/deposit collateral |
| `512` | Market terms not published yet | Wait for `perps-publisher` |
| `514` | Maker pool cannot cover size | Reduce order size or pick another maker |
| `516` | No open position | Refresh `/account` or `/ring/api/ring/positions` |
| `523` | Invalid lot size | Check minimum step (`1` = `0.001 lot`) and `max_lots` |
| `524` | Maker has not quoted this market | Query `/perps/api/markets` for active makers |
| `526` | Market paused, stale curve, or maker cap hit | Retry after fresh quote or reduce size |
| `527` | Fill price crossed `limit` | Re-quote and widen limit tolerance |
| `541` | Invalid margin amount | Must be `> 0` micro-USDC |
| `543` | Below required margin threshold | Keep margin `>= initial` to withdraw, `>= maintenance` to stay open |
| `590` | Maker is in reduce-only mode | Only orders reducing exposure are accepted |
| `591` | Exceeds per-trader open-interest limit | Reduce order size |
| `592` | Maker daily loss limit reached | Reduce-only until `00:00 UTC` |

### Default Devnet Rate Limits
- **Public HTTP APIs:** `5 req/s` per IP (burst `20`) at Nginx; `120` relays/min on `perps-relayer`, `120` quotes/min on `kpi-rfq`, `120` requests/min on `vaults-api`.
- **Partner / Desk API Keys (`wk_...`):** `300` requests/min, `60` relayed transactions/min, up to `20` orders per bulk batch.
- **WebSocket Stream (`/perps/api/stream`):** up to `64` concurrent connections, `30` client frames per 10 seconds, max `4 KB` frame size, `30s` idle ping timeout.

---

## 6. SDKs & Quickstart Examples

- **TypeScript SDK (zero dependencies, Node 20+):** [`sdk/ts/zkpi-client.ts`](../sdk/ts/zkpi-client.ts) + [`sdk/ts/quickstart.mjs`](../sdk/ts/quickstart.mjs)
- **Python SDK (stdlib only, Python 3.10+):** [`sdk/python/zkpi_client.py`](../sdk/python/zkpi_client.py)
- **Reference External Market Maker Bot:** [`examples/maker_bot.py`](../examples/maker_bot.py)

---

## 7. Spec v1.1 Alignment & Next Milestones

| Spec Capability | Current Devnet State | Next Milestone |
| --- | --- | --- |
| Privacy Ring BN254 Groth16 perps (12 circuits, Helius SPP) | **Live on devnet** (`/ring/api/*`, `/perps/`, `/private/`) | Mainnet 5-party Phase 2 trusted setup ceremony with public transcripts |
| Bidirectional `program/kpi` ↔ `rings/program` CPI link | **Linked on devnet** (`SetRing` + `SetKpi`) | Expose `/ring/api/kpi/*` off-chain routes in `rings/venue` & `rings/wallet` |
| WebSocket market-data & fill stream | **Live on devnet** (`wss://zkpi.whether.market/perps/api/stream`) | Multi-maker encrypted RFQ quote mesh (`POST /api/maker/quotes`) & >= 3 maker median mark |
| Slate 1 markets & `FUND-IDX-PERP` | 3 flagship markets live on devnet; 9 Day-1 markets observed & replayed | List remaining 6 Day-1 markets & composite `FUND-IDX-PERP` on devnet |
| Independent attestors (2-of-3) | 1 live devnet attestor (`program/kpi` already supports 2-of-3) | Stand up 2 external attestors before mainnet |
