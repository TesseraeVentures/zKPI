#!/usr/bin/env bash
# Builds the perps ring program for Solana (target/deploy/whether_perps_ring.so) with
# platform-tools v1.54, the version Helius's pool builds with, and without linking a toolchain into
# rustup (cargo-build-sbf's default would). The first run downloads platform-tools into
# ~/.cache/solana (about 1.3 GB unpacked).
#
# CARGO_BUILD_SBF names cargo-build-sbf when it is not on PATH
# (`cargo install solana-cargo-build-sbf --version 4.0.0 --locked`).
#
#   ./build-sbf.sh           for the localnet test in test/: target/deploy
#   ./build-sbf.sh devnet    for Solana devnet: target/deploy-devnet. It needs
#                            deployments/devnet/deployment.rs and the ten verifying keys there,
#                            which come from Ben's keys and his setup run (README.md).
#
# Nothing here deploys anything.
set -euo pipefail
cd "$(dirname "$0")"

TOOLS=v1.54
BUILD_SBF=${CARGO_BUILD_SBF:-cargo-build-sbf}
PT="$HOME/.cache/solana/$TOOLS/platform-tools"

case "${1:-localnet}" in
  localnet) out=target/deploy; features=(--features bpf-entrypoint) ;;
  devnet) out=target/deploy-devnet; features=(--no-default-features --features devnet,bpf-entrypoint) ;;
  *) echo "usage: $0 [localnet|devnet]" >&2; exit 2 ;;
esac

if [ ! -x "$PT/rust/bin/rustc" ]; then
  "$BUILD_SBF" --install-only --no-rustup-override --tools-version "$TOOLS"
fi
PATH="$PT/rust/bin:$PT/llvm/bin:$PATH" "$BUILD_SBF" --no-rustup-override --skip-tools-install \
  --tools-version "$TOOLS" --manifest-path program/Cargo.toml --sbf-out-dir "$out" -- "${features[@]}"
# The build tool writes a new random key beside the program and `solana program deploy` would
# deploy to that key's address if it were given no other. The ring program's address is compiled
# into it, so that key is never the one to use: it is removed.
rm -f "$out/whether_perps_ring-keypair.json"
ls -l "$out/whether_perps_ring.so"
