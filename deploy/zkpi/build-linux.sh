#!/usr/bin/env bash
# Builds what the host runs for the zKPI test on Solana devnet: the house maker, the four
# perps services, the attestor, the quote service, the vaults' crank and the vaults' service,
# and the three set-up programs, as static Linux x86_64 binaries, cross-compiled on this Mac
# as deploy/perps/build-linux.sh builds the weather instance's.
#
#   deploy/zkpi/build-linux.sh OUT_DIR
#
# It writes maker, perps-publisher, perps-link, perps-keeper, perps-relayer, perps-setup,
# kpi-attest, kpi-rfq, kpi-setup, vaults-keeper, vaults-api and vaults-setup to OUT_DIR. It builds the working folder as it stands:
# deploy/zkpi/deploy-zkpi.sh is what insists on a clean, pushed checkout. It needs the Rust
# toolchain the maker pins, with its Linux target (once: rustup target add
# x86_64-unknown-linux-musl --toolchain <the maker's>), and clang.
set -euo pipefail

out="${1:?usage: deploy/zkpi/build-linux.sh OUT_DIR}"
cd "$(git rev-parse --show-toplevel)"
command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
for tool in cargo rustup clang file; do
  command -v "$tool" >/dev/null 2>&1 || { echo "$tool is not on the path: the build needs it" >&2; exit 1; }
done

BINARIES="perps-publisher perps-link perps-keeper perps-relayer perps-setup kpi-attest kpi-rfq kpi-setup vaults-keeper vaults-api vaults-setup"
target=x86_64-unknown-linux-musl
# One toolchain for all twelve: the maker's, which already has the Linux target on the Mac that
# deploys. The services build on it too.
toolchain="$(sed -n 's/^channel *= *"\(.*\)"$/\1/p' maker/rust-toolchain.toml)"
[ -n "$toolchain" ] || { echo "maker/rust-toolchain.toml names no channel" >&2; exit 1; }
if ! rustup target list --installed --toolchain "$toolchain" 2>/dev/null | grep -qx "$target"; then
  echo "the Linux target is missing. Once: rustup target add $target --toolchain $toolchain" >&2
  exit 1
fi

export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
# The services reach the RPC over TLS, and the TLS library (ring) has C in it. A Mac has no C
# library for Linux to compile that against, and ring needs none when it is told so: these
# are the flags its own build uses for a target without one. The binary is still linked
# against the C library Rust ships for the target.
export CC_x86_64_unknown_linux_musl=clang
export CFLAGS_x86_64_unknown_linux_musl="-ffreestanding -nostdlibinc -DRING_CORE_NOSTDLIBINC=1"

# where cargo puts what it builds: its own folder, or the one CARGO_TARGET_DIR names
built() {
  if [ -n "${CARGO_TARGET_DIR:-}" ]; then echo "$CARGO_TARGET_DIR/$1"; else echo "$PWD/$2/target"; fi
}

echo "== the maker, for the host"
maker_out="$(built maker maker)"
(cd maker && CARGO_TARGET_DIR="$maker_out" cargo "+$toolchain" build --release --locked \
  --target "$target" -p maker-cli)
echo "== the services, for the host"
services_out="$(built program program)"
names=""
for binary in $BINARIES; do names="$names --bin $binary"; done
# shellcheck disable=SC2086  # the names are words
(cd program && CARGO_TARGET_DIR="$services_out" cargo "+$toolchain" build --release --locked \
  --target "$target" -p whether-perps-services $names)

mkdir -p "$out"
install -m 0755 "$maker_out/$target/release/maker" "$out/maker"
for binary in $BINARIES; do
  install -m 0755 "$services_out/$target/release/$binary" "$out/$binary"
done
for binary in maker $BINARIES; do
  file "$out/$binary" | grep -q "ELF 64-bit.*x86-64.*static" \
    || { echo "$out/$binary is not a static x86-64 Linux binary" >&2; exit 1; }
done
echo "built: $(cd "$out" && ls | tr '\n' ' ')"
