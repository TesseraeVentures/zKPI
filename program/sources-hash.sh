#!/usr/bin/env bash
# One SHA-256 over every file the Solana programs are built from, as they are in the
# working tree, new files not yet committed included: the crates, the workspace's manifest and lock,
# and the toolchain's pin.
# build-sbf.sh writes it beside the programs (target/deploy/sources.sha256), and the perps
# deploy compares it with the commit it deploys, so its tests never run a stale build.
set -euo pipefail
cd "$(dirname "$0")"
git ls-files --cached --others --exclude-standard -- core collateral kpi vaults Cargo.toml Cargo.lock rust-toolchain.toml \
  | LC_ALL=C sort | while IFS= read -r file; do
      printf '%s  %s\n' "$(shasum -a 256 "$file" | cut -d' ' -f1)" "$file"
    done | shasum -a 256 | cut -d' ' -f1
