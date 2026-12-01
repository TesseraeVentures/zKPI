#!/usr/bin/env bash
# Runs the zk-TEE's zktee command (cmd/zktee, docs/zk_tee.md) from anywhere. It builds it with the
# gnark FFI bridge put into the circuits' module in a modfile of its own, as the prover's build
# does, so the repository's go.mod is left as it is, then runs it where it was called from.
#
#   rings/prover/circuits/zktee.sh keygen --out ~/whether-perps-devnet/attester.key
#
# Needs Go, and the rings' prover built once so that ~/.cargo/git holds the bridge.
set -euo pipefail

circuits="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
bridge="$(ls -d "$HOME"/.cargo/git/checkouts/zolana-*/ca4cf4f/sdk-libs/gnark-ffi-prover/build-helper/go 2>/dev/null | head -1)"
[ -n "$bridge" ] || { echo "no gnark FFI bridge in ~/.cargo/git: build the rings' prover once" >&2; exit 1; }
work="$(mktemp -d -t zktee.XXXXXX)"
trap 'rm -rf "$work"' EXIT
cp "$circuits/go.mod" "$work/circuits.mod"
cp "$circuits/go.sum" "$work/circuits.sum"
(
  cd "$circuits"
  go mod edit -modfile="$work/circuits.mod" -replace="zolana/gnarkffiprover=$bridge"
  go build -modfile="$work/circuits.mod" -o "$work/zktee" ./cmd/zktee
)
"$work/zktee" "$@"
