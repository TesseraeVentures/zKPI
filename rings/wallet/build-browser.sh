#!/usr/bin/env bash
# Builds the member's wallet for a browser: rings/wallet compiled to WebAssembly, with the
# script the page loads beside it.
#
#   ./build-browser.sh            the localnet's wallet, into build/browser
#   ./build-browser.sh devnet     the devnet wallet (needs ../deployments/devnet, docs/devnet.md)
#
# The output is three files, served by the ring service under wallet/:
#   ring-wallet.js       the script the page imports (browser/ring-wallet.js)
#   ring_wallet.js       wasm-bindgen's loader
#   ring_wallet_bg.wasm  the module
#
# It needs the wasm32-unknown-unknown target of the workspace's toolchain
# (`rustup target add wasm32-unknown-unknown`). The first run builds the wasm-bindgen tool at
# the version the wallet's lock file names, into target/tools, and nothing outside this folder.
set -euo pipefail
cd "$(dirname "$0")/.."

deployment=${1:-localnet}
case "$deployment" in
  localnet | devnet) ;;
  *) echo "usage: $0 [localnet|devnet]" >&2; exit 2 ;;
esac
out=${OUT:-wallet/build/browser}

version=$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/[^0-9.]/, "", $3); print $3; exit }' Cargo.lock)
[ -n "$version" ] || { echo "Cargo.lock names no wasm-bindgen: build the wallet once first" >&2; exit 1; }
tool=target/tools/bin/wasm-bindgen
if ! [ -x "$tool" ] || [ "$("$tool" --version | awk '{print $2}')" != "$version" ]; then
  cargo install --locked --root target/tools --version "=$version" wasm-bindgen-cli
fi

cargo build --release -p whether-perps-ring-wallet --target wasm32-unknown-unknown \
  --no-default-features --features "$deployment,browser"
rm -rf "$out"
mkdir -p "$out"
"$tool" --target web --no-typescript --out-name ring_wallet --out-dir "$out" \
  target/wasm32-unknown-unknown/release/whether_perps_ring_wallet.wasm
cp wallet/browser/ring-wallet.js "$out/"
ls -l "$out"
