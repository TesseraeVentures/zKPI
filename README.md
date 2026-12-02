# zKPI (`zkpi.whether.market`)

Confidential derivatives and prediction markets on Solana's own verifiable L1 fundamentals: nine collared scalar perpetuals and companion weekly/monthly binaries, European options, permissionless strategy vaults, a confidential eRFQ Maker Desk, and BN254 Groth16 Privacy Rings — backed by unbounded Lean 4 proofs (`111` theorems, `0` sorry) and deterministic L1 replay.

**Status:** Solana devnet test with test USDC only. Tokens have no value and nothing here is an offer. Positions are routed privately by default through the Privacy Ring on devnet (shield and unshield transfers cross the public boundary on devnet).

Live devnet test: `https://zkpi.whether.market`

---

## 60-Second Judge Walkthrough

1. **Privacy & Mode Controls (`/`):** Open `https://zkpi.whether.market` and toggle **`You see` / `Others see`** (three-state privacy rendering: normal ink for public values, umbra violet + `ONLY YOU` for locally decrypted owner values, and fixed-width redaction bars for observers) and **`Simple` / `Pro`** (switches the 9 Solana KPI markets between cards and a 6-column institutional trading table).
2. **In-Browser Technical Audit (`Verify in browser`):** Click **Verify in browser** on any market card (or **Run 4-step check** in `#methodology`) to watch the browser compute the live WebCrypto `SHA-256` manifest digest, replay all `9 / 9` markets (`216` epoch EMA transitions, `0` diff) in exact 6-decimal `BigInt` math, inspect the Lean 4 / Kani / Z3 scorecard, and verify the Groth16 Privacy Ring disclosure boundary.
3. **End-to-End Product Routes:**
   - `/start/` — 4-step checklist + interactive 5-goal sizer with live 3-scenario outcome tables.
   - `/private/` — Shield / Unshield balance controls (`25%` / `50%` / `Max`), **Chain record** (public shield/unshield amounts, sealed trades), and on-device **Local disclosure report** JSON export.
   - `/makers/` — Confidential eRFQ Maker Desk with redacted taker identities, preserved draft quote prices, net inventory + 1-click private hedge links, and full observer sealing.
   - Top-bar **Wallet** menu — Instant zero-popup non-extractable WebCrypto browser key active by default, with optional Phantom, Solflare, and Wallet Standard connection.
4. **Local Cold-Checkout Verification:**
   ```bash
   python -m zkpi replay --market ALL --epoch 1098   # Deterministic replay of all 9 L1 markets (0 diff)
   formal/verify-lean.sh                             # 13 Lean 4 modules, 111 theorems, 0 sorry, 3,310 golden vectors
   node --test site/test/                            # Zero-dependency frontend & privacy shell test suite
   ```

---

## Nine Collared Solana KPI Markets

Every market reads finalized Solana mainnet L1 state through a key-free, read-only RPC reader (`zkpi/`), hashes raw responses with `SHA-256`, smooths with an exact 6-decimal integer 7-epoch EMA (rounded down), and clamps inside approved floor/cap collars.

| Market | Measure | Collar | Companion Binary | L1 Data Source |
| :--- | :--- | :--- | :--- | :--- |
| **`JITO-TIP`** | Jito MEV Tip Volume (`SOL / epoch`) | `365` to `3,650` | `JITO-TIPS-7E` (weekly) | Jito Tip Payment accounts & Tip Distribution program |
| **`SOL-BURN`** | Solana L1 Fee Burn & App Revenue (`SOL / epoch`) | `130` to `1,300` | `SOL-BURN-7E` (weekly) | Finalized `getSupply` deltas + protocol fee collectors |
| **`VAT-BURN`** | Alpenglow VAT Burn & Active Validators (`SOL / epoch`) | `400` to `1,600` (`VAL-CNT`: `500`–`2,000`) | `VAT-BURN-7E` (weekly) | `getVoteAccounts` + SIMD-0357 `0.8 SOL` VAT schedule |
| **`STK-FLOW`** | Net Staked SOL Activation Flow (`M SOL / epoch`) | `-15` to `+15` | `STK-FLOW-7E` (weekly) | `SysvarStakeHistory` epoch activation/deactivation |
| **`SOL-SOFR`** | Solana USDC Borrow Rate Collar (`bps APR`) | `0` to `4,000` | `SOL-SOFR-7E` (weekly) | TVL-weighted USDC borrow APR (Kamino, Marginfi, Drift) |
| **`PRIV-TX`** | Privacy Rings & Token-2022 Confidential Share (`bps`) | `0` to `2,500` (`PRIV-TVL`: `0`–`2,000`) | `PRIV-TX-30E` (monthly) | Privacy Rings & Token-2022 Confidential instructions |
| **`EQTY-MCAP`** | Whitelisted Solana Tokenized Equities Cap (`M USD`) | `25` to `400` | `EQTY-MCAP-7E` (weekly) | Canonical SPL / Token-2022 mint supply × pool TWAP |
| **`X402-VOL`** | x402 Agentic USDC Settlement Volume (`K USDC / epoch`) | `10` to `50,000` | `X402-VOL-7E` (weekly) | Whitelisted x402 facilitator USDC transfers |
| **`RWA-PUMP`** | Tokenized Equity vs. Memecoin Volume Ratio (`bps`) | `0` to `10,000` | `RWA-PUMP-7E` (weekly) | Tokenized equity DEX volume / launchpad DEX volume |

Plus the three core flagship network indices (`SOL-REV-PERP`, `JITO-MEV-PERP`, `SOL-APY-PERP`) and the exact L1 protocol revenue collector across top Solana protocols (`/protocols/`).

---

## Verification & Proof Scorecard

| Layer | Suite | Verified Coverage | Command |
| :--- | :--- | :--- | :--- |
| **Unbounded Proofs** | Lean 4.36.0 (`formal/`) | **13 modules**, **111 kernel-audited theorems**, **0 `sorry`**, **0 custom axioms**, **38 / 38 Rust-matched PDA seeds** | `formal/verify-lean.sh` |
| **Bounded Model Checking** | Rust Kani + Z3 (`program/core`) | **46 Kani harnesses** + **19 Z3 SMT lemmas** covering fill curves, margin/liquidation, escrow conservation, vault gates | `program/verify-core.sh` |
| **Cross-Language Parity** | Golden Conformance Vectors | **3,310 / 3,310** vectors verified bit-for-bit across Lean 4, Rust, and Python | `formal/verify-lean.sh` |
| **Zero-Knowledge Privacy** | gnark BN254 Groth16 (`rings/`) | **12 BN254 Groth16 circuits** verified on-chain via `groth16-solana` + selective local auditor proofs | `rings/` |
| **Deterministic L1 Replay** | Python L1 Reader (`zkpi/`) | Exact 6-decimal integer replay from SHA-256 hashed inputs (**0 diff** across all 9 markets) | `python -m zkpi replay --market ALL` |
| **Client-Side Verification** | Zero-Dependency Web App (`site/`) | Byte-for-byte `checkEntry` / `checkMessage` verification before signing + **138+ Node tests** | `node --test site/test/` |

---

## Architecture & What Is Built

### 1. Direct L1 Index & Protocol Revenue Reader (`zkpi/`, `configs/zkpi/`)
- **Read-only mainnet reader (`zkpi/rpc.py`, `zkpi/read.py`, `zkpi/day1.py`):** Holds no key and enforces a strict allowlist of read-only RPC methods. Stores every raw response with its slot and `SHA-256` hash for deterministic replay and publishes `zkpi.json`, `day1_markets.json`, and `market_feed.json`.
- **Exact L1 protocol collection counter (`zkpi/collect.py`):** Counts exact inflows from every transaction across named protocol collection and buyback accounts (Pump.fun, Jupiter, Axiom, Raydium, Collector Crypt, Phantom, ORE, DEX Screener, GMX, Meteora, Orca, BNSOL, Jito, Sanctum, Trojan, Marinade, Beezie, and more).
- **Zero heavy dependencies:** Python package requires only `pyyaml` and the standard library (`pytest` for tests).

### 2. Solana Programs (`program/`, Pinocchio / Rust)
- **`program/core`**: Pure-Rust integer rules shared by the on-chain programs, off-chain maker, and simulator.
- **`program/collateral`**: Collared scalar perps with collateral, partial liquidation, insurance reserve, funding with the roll, maker pools, taker fees, and floor/cap inventory curves. Devnet program ID: `AjPKHJKkDdJhfePrrTQnJ2hGSntFAL3YfYGtdChbtKnw`.
- **`program/kpi`**: On-chain index accounts, multi-attestor observation posting with challenge windows, binary over/under contracts, 3-bucket range contracts, capped/floored slope options (`Kind::Slope`), and atomic Ed25519 signed-quote RFQ entries (`Enter`). Devnet program ID: `EbDR1mZtvp3j3JBgmsqZYzQ1SvkuMbjMdZVdnR9XftGv`.
- **`program/vaults`**: Permissionless strategy vaults trading `program/collateral` via PDA CPI with no manager key (Validator Yield Lock `GHbGfoCMrxir7RPFXtGGU9GYo8kuM2UQ4SJ3yFtCdgpv`, Equal-Weight Basket `5BZNCarCuLuQC1H5bCxigEMrUysTpfFByQNj6mwCTQmj`, epoch settlement at published index, 25% withdrawal gates, bounded rebalance bands). Devnet program ID: `38FRBX3uTuXMCd5QiDcVDRnYBj9Fe3hmXoutPLR6fFJB`.

### 3. House Market Maker & Off-Chain Services (`maker/`, `program/services/`)
- **`maker/`**: Deterministic event-sourced house market maker in Rust quoting convex collared inventory curves with surge protection.
- **`program/services/`**: Twelve Rust binaries (`perps-publisher`, `perps-link`, `perps-keeper`, `perps-relayer`, `perps-setup`, `kpi-attest`, `kpi-rfq`, `kpi-setup`, `vaults-keeper`, `vaults-api`, `vaults-setup`, plus ring venue tooling), each enforcing Solana devnet/localnet cluster checks by genesis hash.

### 4. Privacy Rings (`rings/`)
- **12 BN254 Groth16 circuits** in gnark verified on-chain via `groth16-solana`, a Privacy Ring program integrated with `program/collateral` and `program/kpi`, ring venue/keeper service, selective off-chain auditor proof verifier, and browser WASM wallet bundle. Devnet program ID: `2CNW65Juw3subxBgtZHa888sWEzWaPG4hJHwjxggkFFn` (registered with Helius Shielded Pool Program on devnet, till `B7NHtsU2Rko7uozpCmAhFXSuTvsepvbTKkW2jc8xRTcE`).

### 5. Zero-Dependency Frontend (`site/`)
Plain HTML, CSS, and ES modules with zero bundler or npm dependencies:
- `/` — Nine Solana KPI markets (`Simple` cards ↔ `Pro` trading table), on-screen Shield/Unshield controls, core indices, Earnings Friday contracts, and interactive 4-step **Verify in browser** audit.
- `/start/` — Guided 4-step checklist + interactive 5-goal sizer with 3-scenario outcome tables.
- `/private/` — Privacy Ring hub: Shield/Unshield controls, 9 private perps & contracts, **Chain record**, **Local disclosure report**, and 12 Groth16 circuit specs.
- `/makers/` — Confidential eRFQ Maker Desk with redacted taker identities, preserved draft quotes, inventory hedging, and live devnet stream auto-detection.
- `/perps/`, `/options/`, `/strategies/`, `/portfolio/`, `/protocols/` — Scalar perp terminal (private-by-default via Privacy Ring), option chains & combos, permissionless vaults, unified portfolio (including live shielded positions), and top-30 Solana protocol revenue explorer.
- `/docs/` — Live Market Maker & API Trader reference (`https://zkpi.whether.market/docs/` and `/docs/openapi.yaml`).

### 6. Market Maker & API Trader SDKs (`docs/`, `sdk/`, `examples/`)
- **Technical Specification & OpenAPI 3.1:** [`docs/MARKET_MAKER_AND_API_SPEC.md`](docs/MARKET_MAKER_AND_API_SPEC.md) & [`docs/api/openapi.yaml`](docs/api/openapi.yaml)
- **Live WebSocket Stream:** `wss://zkpi.whether.market/perps/api/stream` (`subscribe`, `auth` with `wk_...` desk keys, real-time `mark` & `fill` frames)
- **Zero-Dependency SDKs & Reference Maker Bot:**
  ```bash
  python3 sdk/python/zkpi_client.py      # Live Ring quote + 0-diff 9-market EMA replay
  node sdk/ts/quickstart.mjs --ws        # Live REST + WebSocket stream quickstart
  python3 examples/maker_bot.py --once   # Reference external Market Maker quoting bot
  ```

---

## Repository Layout

```text
.github/workflows/ CI workflow (Python, Node, Rust, Lean 4)
configs/zkpi/      Methodology cards and 9-market specifications (cards.yaml, day1_markets.yaml)
deploy/zkpi/       Systemd units, nginx configs, cross-compile & deploy scripts
docs/              Architecture specs, calibration, backtests, formal verification, devnet runbook
formal/            Lean 4 unbounded proofs (13 modules, 111 theorems) & conformance runner
maker/             Rust house market maker workspace
program/           Solana programs (core, collateral, kpi, vaults) and off-chain services
rings/             Privacy Rings gnark circuits (12 Groth16 circuits), ring program, venue, browser wallet
site/              Zero-dependency frontend pages (9 routes), shared shell, and Node tests
tests/             Python test suite and cross-language conformance fixtures
zkpi/              Read-only Solana L1 reader, protocol collector, indexer, pricing, publisher
```

## Quickstart & Verification

### Python (Reader, Indexer, Calibration, Pricing, Deploy Checks)
```bash
python3 -m venv .venv
.venv/bin/pip install -e ".[dev]"
.venv/bin/pytest -q
```

Useful CLI commands:
```bash
python -m zkpi cards --check                     # Verify docs/zkpi_cards.md matches configs/zkpi/cards.yaml
python -m zkpi day1 --check                      # Verify all 9 Solana KPI markets, docs, and unified REST feed
python -m zkpi replay                            # Recompute published index values from kept L1 readings
python -m zkpi replay --market ALL --epoch 1098  # Replay all 9 Solana KPI markets from SHA-256-hashed L1 inputs
python -m zkpi binary --regime 1064              # Backtest binary and range pricing on measured history
python -m zkpi option --regime 1064              # Backtest capped option chain pricing on measured history
python -m zkpi cases --check                     # Verify 1,200 collared fill conformance cases
```

### Frontend (Node 20+, zero packages)
```bash
node --test site/test/
```

### Rust (Maker, Core Rules, Solana Programs, Services)
```bash
# House maker workspace
cd maker && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked

# Core integer rules & conformance tests
cd program && cargo test -p whether-program-core

# Build Solana SBF programs and run local SVM tests
cd program && ./build-sbf.sh
cargo test -p whether-perps-collateral-tests
cargo test -p whether-kpi-tests
cargo test -p whether-vaults-tests
cargo test -p whether-perps-services
```

### Formal Verification (Lean 4 + Kani + Z3)
```bash
formal/verify-lean.sh      # 13 Lean 4 modules, 111 theorems, 0 sorry, 38 PDA seeds, 3,310 golden vectors
program/verify-core.sh     # 46 Kani harnesses + 19 Z3 lemmas
```

### Full Localnet Demo (Browser on `http://127.0.0.1:3198/`)
```bash
cd program && ./run-zkpi-demo.sh
```

## Key Documentation
- [docs/zkpi_plan.md](docs/zkpi_plan.md) - Stage 1 architecture and design decisions
- [docs/zkpi_stage2.md](docs/zkpi_stage2.md) - Stage 2: protocol revenue collectors, options, vaults, and top-30 Solana protocols
- [docs/zkpi_program.md](docs/zkpi_program.md) - Curve cap and `program/kpi` (indices, binaries, ranges, slope options)
- [docs/zkpi_vaults.md](docs/zkpi_vaults.md) - `program/vaults` design, accounting, and invariants
- [docs/zkpi_services.md](docs/zkpi_services.md) - Services, RFQ quotes, pricing backtests, and UI architecture
- [docs/zkpi_cards.md](docs/zkpi_cards.md) - Generated methodology cards
- [docs/zkpi_day1_markets.md](docs/zkpi_day1_markets.md) - Full 9-market specifications and L1 formulas
- [docs/zkpi_calibration.md](docs/zkpi_calibration.md) - Measured collars, volatility moves, and margin calibration
- [docs/formal_verification.md](docs/formal_verification.md) - Kani harnesses and Z3 proofs
- [docs/lean_verification.md](docs/lean_verification.md) - Unbounded Lean 4 formal proofs (`formal/`)
- [docs/zkpi_devnet.md](docs/zkpi_devnet.md) - Devnet deployment runbook

## Credits & Licensing
- Historical epoch backfill data where used: Fueled By Trillium | Solana (CC BY 4.0).
- Fonts: Archivo and JetBrains Mono (SIL Open Font License, bundled in `site/assets/fonts/`).
