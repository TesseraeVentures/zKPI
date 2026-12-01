# zKPI (`zkpi.whether.market`)

Derivatives and prediction markets on Solana's own on-chain fundamentals: scalar perpetuals with collared inventory curves, fully backed binary and 3-bucket range contracts, capped and floored options, automated on-chain strategy vaults, and Groth16 Privacy Rings circuits.

**Status:** Solana devnet test with test USDC only. Tokens have no value. Positions opened on the public pages are public on devnet. The Privacy Rings circuits pass on a localnet and are not yet deployed on devnet for zKPI.

Live devnet test: `https://zkpi.whether.market`

## What Is Built

### 1. Direct L1 Index & Protocol Revenue Reader (`zkpi/`, `configs/zkpi/cards.yaml`)
- **Read-only mainnet reader (`zkpi/rpc.py`, `zkpi/read.py`):** Holds no key and enforces a strict allowlist of read-only RPC methods (tested). Every raw response is stored with its slot and SHA-256 hash so any published index value can be replayed deterministically (`python -m zkpi replay`).
- **Three flagship Solana network indices (7-epoch EMA, 6-decimal fixed point, rounded down):**
  - `SOL-REV-PERP`: Solana fee burn per epoch from `getSupply` differences (collar `0` to `2,400` SOL/epoch).
  - `JITO-MEV-PERP`: Jito validator tips per epoch from the Jito tip distribution program `4R3gSG8BpU4t19KYj8CfnbtRpnT8gtk4dvTHxVRwc2r7` (collar `0` to `11,000` SOL/epoch).
  - `SOL-APY-PERP`: Annualized staking return (inflation from `SysvarEpochRewards` + Jito tips divided by `SysvarStakeHistory`, annualized by real epoch length from `SysvarClock`, collar `4.1%` to `7.2%`).
- **Exact L1 protocol collection counter (`zkpi/collect.py`):** Counts exact inflows from every transaction of named collection and buyback accounts across top Solana protocols (Pump.fun, Jupiter, Axiom, Raydium, Collector Crypt, Phantom, ORE, DEX Screener, GMX, Meteora, Orca, BNSOL, Jito, Sanctum, Trojan, Marinade, Beezie, and more). No sampled estimates are used for settlement.
- **Methodology cards (`configs/zkpi/cards.yaml`, `docs/zkpi_cards.md`):** Single source of truth shared by the reader, indexer, frontend, and tests.
- **Zero heavy dependencies:** Python package requires only `pyyaml` and the standard library (`pytest` for tests).

### 2. Solana Programs (`program/`, Pinocchio / Rust)
- **`program/core`**: Pure-Rust integer rules shared by the on-chain programs, off-chain maker, and simulator. Verified with **46 Kani bounded model-checking harnesses** and **19 Z3 SMT lemmas** (`program/verify-core.sh`), covering floor/cap fill-curve monotonicity, collateral and partial liquidation, index collar invariants, binary/range/slope escrow conservation, and vault share rounding and withdrawal gates.
- **`program/collateral`**: Perps program with collateral, partial liquidation, insurance fund, funding with the roll, maker pools, taker fees, and collared inventory curves (floor + cap). Deployed on devnet at `AjPKHJKkDdJhfePrrTQnJ2hGSntFAL3YfYGtdChbtKnw`.
- **`program/kpi`**: On-chain index accounts, multi-attestor observation posting with challenge windows, binary over/under contracts, 3-bucket range contracts, capped/floored slope options (`Kind::Slope`, up to 32-epoch windows, strike-chain PDA seeds), and atomic Ed25519 signed-quote RFQ entries (`Enter`). Deployed on devnet (Stage 1 build) at `EbDR1mZtvp3j3JBgmsqZYzQ1SvkuMbjMdZVdnR9XftGv`.
- **`program/vaults`**: Permissionless strategy vaults trading `program/collateral` via PDA CPI with no manager key. Implements Rule 1 (Validator Yield Lock, 1x short `SOL-APY-PERP`) and Rule 2 (Equal-Weight Basket, 1x long up to 3 perps), epoch settlement at the published index (never the mark), 25% withdrawal gates, deposit caps, and bounded 1% rebalance bands.

### 3. House Market Maker & Off-Chain Services (`maker/`, `program/services/`)
- **`maker/`**: Deterministic event-sourced house market maker in Rust (`maker-cli`, `whether-fill`, `maker-state`, `maker-pricing`, `maker-reconcile`, `maker-run`, `maker-sim`) quoting convex inventory curves with surge protection and collar bounds.
- **`program/services/`**: Eleven Rust binaries running beside the programs (`perps-publisher`, `perps-link`, `perps-keeper`, `perps-relayer`, `perps-setup`, `kpi-attest`, `kpi-rfq`, `kpi-setup`, `vaults-keeper`, `vaults-api`, `vaults-setup`). All refuse any cluster other than Solana devnet or a local validator by genesis hash check.

### 4. Privacy Rings (`rings/`)
- Ten Groth16 circuits in gnark (BN254, verified on chain via `groth16-solana`), a Privacy Ring program integrated with `program/collateral` (including capped market terms), a ring venue/keeper service, an auditor proof verifier, and a browser wallet build. Tested on a localnet beside Helius's pool, indexer, and prover; not yet deployed on devnet for zKPI.

### 5. Frontend (`site/`)
Plain HTML, CSS, and ES modules with zero bundler or npm dependencies, tested under Node (`node --test site/test/`):
- `/` (`site/zkpi/`): Indices board, Earnings Friday binaries and ranges, methodology cards, replay instructions.
- `/perps/` (`site/zkpi/perps/` + `site/perps/`): Scalar perp terminal with Simple/Full views, test USDC faucet, and browser-held non-extractable signing key.
- `/options/` (`site/zkpi/options/`): Option chains, 2-leg combo ticket, and SVG settlement payoff chart.
- `/strategies/` (`site/zkpi/strategies/`): Strategy vault cards, deposit/withdraw flow, and settlement rules.
- `/portfolio/` (`site/zkpi/portfolio/`): Unified read-only view across perps, contracts/options, and vaults.

Every browser transaction is verified client-side before signing (`checkEntry` / `checkMessage`).

## Repository Layout

```text
configs/zkpi/      Methodology cards and market gates (cards.yaml)
deploy/zkpi/       Systemd units, nginx configs, cross-compile & deploy scripts
docs/              Architecture specs, calibration, backtests, formal verification, devnet runbook
formal/            Lean 4 unbounded proofs (13 modules, 111 theorems) & conformance runner
maker/             Rust house market maker workspace
program/           Solana programs (core, collateral, kpi, vaults) and off-chain services
rings/             Privacy Rings gnark circuits, ring program, venue, and browser wallet
site/              Zero-dependency frontend pages, shared assets, and Node tests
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
python -m zkpi cards --check          # Verify docs/zkpi_cards.md matches configs/zkpi/cards.yaml
python -m zkpi replay                 # Recompute published index values from kept L1 readings
python -m zkpi binary --regime 1064   # Backtest binary and range pricing on measured history
python -m zkpi option --regime 1064   # Backtest capped option chain pricing on measured history
python -m zkpi cases --check          # Verify 1,200 collared fill conformance cases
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
# Unbounded Lean 4 proofs across all 4 programs and 12 Privacy Ring circuits
# (13 modules, 111 audited theorems, 38 Rust-verified PDA seeds, 3,310 golden conformance vectors)
formal/verify-lean.sh

# Bounded Rust model checking (46 Kani harnesses + 19 Z3 lemmas)
program/verify-core.sh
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
- [docs/zkpi_calibration.md](docs/zkpi_calibration.md) - Measured collars, volatility moves, and margin calibration
- [docs/formal_verification.md](docs/formal_verification.md) - Kani harnesses and Z3 proofs
- [docs/lean_verification.md](docs/lean_verification.md) - Unbounded Lean 4 formal proofs (`formal/`)
- [docs/zkpi_devnet.md](docs/zkpi_devnet.md) - Devnet deployment runbook

## Credits & Licensing
- Historical epoch backfill data where used: Fueled By Trillium | Solana (CC BY 4.0).
- Fonts: Archivo and JetBrains Mono (SIL Open Font License, bundled in `site/assets/fonts/`).
