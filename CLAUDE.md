# Working on zKPI (`zkpi.whether.market`)

Standalone repository for zKPI: Solana-native KPI perps, binary and range prediction contracts, capped and floored slope options, on-chain strategy vaults, and Privacy Rings circuits.

## Current State

- **Live on devnet (Stage 1):** `https://zkpi.whether.market` runs `program/collateral` (`AjPKHJKkDdJhfePrrTQnJ2hGSntFAL3YfYGtdChbtKnw`) and `program/kpi` (`EbDR1mZtvp3j3JBgmsqZYzQ1SvkuMbjMdZVdnR9XftGv`) with the three flagship perps (`SOL-REV-PERP`, `JITO-MEV-PERP`, `SOL-APY-PERP`) and the weekly burn binary (`SOL-BURN-7E`).
- **Built in this repo, ready for Stage 2 deploy:**
  - Additional prediction contracts (`JITO-TIPS-7E`, `SOL-APY-7E`, `SOL-BURN-RANGE-7E`), gated by `binary.listed` in `configs/zkpi/cards.yaml`.
  - Options as fully backed slopes in `program/kpi` (`Kind::Slope`, 32-epoch windows, strike-chain PDA seeds) with proposed chains `JITO-TIPS-OPT-7E` and `SOL-APY-OPT-7E`, plus `site/zkpi/options/`.
  - On-chain strategy vaults in `program/vaults` (Validator Yield Lock and Equal-Weight Basket), `vaults-setup`, `vaults-keeper`, `vaults-api`, plus `site/zkpi/strategies/` and `site/zkpi/portfolio/`.
  - Exact L1 protocol collection reader (`zkpi/collect.py`) covering 25 collection measures across top Solana protocols.
  - Privacy Rings (`rings/`) with 10 gnark Groth16 circuits updated to read capped terms, tested on localnet and not yet deployed on devnet for zKPI.

## Rules

- **Solana devnet only, test tokens only.** Never send transactions to mainnet or any other cluster. Never commit, log, or print secrets, keys, or mnemonics. Ben creates every key and runs every deploy (`deploy/zkpi/deploy-zkpi.sh`, `deploy/zkpi/push-data.sh`).
- **Mainnet is read-only.** `zkpi/rpc.py` holds no key and enforces a strict allowlist of read-only RPC methods (held by `tests/test_zkpi_rpc.py`). Never add a method that sends, signs, or simulates.
- **Exact settlement only.** No sampled estimates are used to settle contracts. Every number shown to a user comes from measured data or the chain, never placeholder or sample figures.
- **No fabricated claims.** Never claim the platform is "formally verified", live on mainnet, or handling real money. State clearly that positions on public pages are public on devnet and tokens have no value.
- **Production code only:** no TODO, FIXME, or placeholders. Every change has a test.
- **Commit as Ben:** `git -c user.name="Ben Hoban" -c user.email="ben@hobansearch.com" commit`. Commit or push only when asked.
- **Writing style in docs and copy:** plain sentences, no em dashes. State each risk once, plainly.

## Checks Before a Commit

- `python -m pytest -q`
- `node --test site/test/` (Node 20+, zero packages)
- `cd maker && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked`
- `cd program && cargo test -p whether-program-core`
- After `cd program && ./build-sbf.sh`:
  - `cargo test -p whether-perps-collateral-tests`
  - `cargo test -p whether-kpi-tests`
  - `cargo test -p whether-vaults-tests`
  - `cargo test -p whether-perps-services`
- After changes to `program/core`: `program/verify-core.sh` (Kani and Z3)
- `cd rings && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings`
