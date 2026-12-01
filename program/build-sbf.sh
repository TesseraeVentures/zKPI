#!/usr/bin/env bash
# Builds the zKPI Solana programs (target/deploy/whether_perps_collateral.so,
# whether_kpi.so and whether_vaults.so) with platform-tools' own compiler, without linking
# a toolchain into rustup. The first run downloads platform-tools into ~/.cache/solana
# (about 1.3 GB unpacked).
#
# CARGO_BUILD_SBF names cargo-build-sbf when it is not on PATH
# (`cargo install solana-cargo-build-sbf --version 4.0.0 --locked`).
#
# The build is for the tests, which run it on a local SVM. Nothing here deploys it.
set -euo pipefail
cd "$(dirname "$0")"

TOOLS=v1.53
BUILD_SBF=${CARGO_BUILD_SBF:-cargo-build-sbf}
PT="$HOME/.cache/solana/$TOOLS/platform-tools"

if [ ! -x "$PT/rust/bin/rustc" ]; then
  "$BUILD_SBF" --install-only --no-rustup-override --tools-version "$TOOLS"
fi
sbf() {
  PATH="$PT/rust/bin:$PT/llvm/bin:$PATH" "$BUILD_SBF" --no-rustup-override --skip-tools-install \
    --tools-version "$TOOLS" "$@"
}
# The program with collateral as it is deployed. Once the zk-TEE's devnet key
# (collateral/src/verifying_keys/attest_devnet.rs) is written, it is built with that key;
# until then with none, and it accepts no epoch proof.
if [ -f collateral/src/verifying_keys/attest_devnet.rs ]; then
  sbf --manifest-path collateral/Cargo.toml --features devnet-attest
else
  sbf --manifest-path collateral/Cargo.toml
fi
# The program with collateral again, with the zk-TEE's insecure test key, for the attestation's
# tests on a local SVM alone. Anyone can forge a proof that key accepts, so it is built apart,
# into target/deploy/test, and is never the program that is deployed.
sbf --manifest-path collateral/Cargo.toml --features insecure-test-setup --sbf-out-dir target/deploy/test
# an index on chain and the contracts that settle on it (docs/zkpi_program.md, part B & C)
sbf --manifest-path kpi/Cargo.toml
# strategy vaults on the program with collateral (docs/zkpi_vaults.md)
sbf --manifest-path vaults/Cargo.toml
rm -f target/deploy/test/*-keypair.json
# The build tool writes a new random key beside each program, and `solana program deploy` would
# deploy to that key's address if it were given no other. A deployment is at the address of a
# key the operator holds (docs/zkpi_devnet.md), so the tool's keys are removed.
rm -f target/deploy/whether_perps_collateral-keypair.json \
  target/deploy/whether_kpi-keypair.json target/deploy/whether_vaults-keypair.json
# what the programs were built from, for the deploy to check against its commit
./sources-hash.sh > target/deploy/sources.sha256
ls -l target/deploy/whether_perps_collateral.so \
  target/deploy/test/whether_perps_collateral.so target/deploy/whether_kpi.so \
  target/deploy/whether_vaults.so
