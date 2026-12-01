#!/usr/bin/env bash
# The perps ring's tests: the host tests, the circuits on their own, then the localnet end to end
# against Helius's cli-v0.10.0 release, as Helius's zolana-examples run theirs
# (test-utils/run-release-tests.sh): the release CLI, checked against the release's SHA256SUMS,
# then what the CLI pins and checks itself (`zolana dev artifacts`): the prover, Photon, surfpool
# and the shielded-pool v1.0.0 program deployed on mainnet and devnet. The perps program with
# collateral and the ring program are built first (README.md). Everything runs on this machine:
# nothing is sent to any cluster.
#
# ZOLANA_TEST_ARTIFACTS_DIR names the release's files and the localnet's working directory
# (default ~/.local/share/whether-zolana/cli-v0.10.0).
set -euo pipefail
cd "$(dirname "$0")"

# The release, and the digest of its SHA256SUMS, as zolana-examples pins them
# (test-utils/zolana-release.sh). The crates in Cargo.toml and the Go module in
# prover/circuits/go.mod are at the release's SDK commit, ca4cf4f.
RELEASE=cli-v0.10.0
SHA256SUMS_SHA256=c60bebdff467f413e79a915bffd68bef15d6ca804afcd844f466a3a39727675e
RELEASES=https://github.com/helius-labs/zolana/releases/download

export GOTOOLCHAIN=${GOTOOLCHAIN:-go1.27.3}
export ZOLANA_TEST_ARTIFACTS_DIR=${ZOLANA_TEST_ARTIFACTS_DIR:-$HOME/.local/share/whether-zolana/$RELEASE}
A=$ZOLANA_TEST_ARTIFACTS_DIR
# The CLI caches what it downloads under $ZOLANA_CONFIG_DIR/cache.
export ZOLANA_CONFIG_DIR=$A/zolana-config
mkdir -p "$A/$RELEASE" "$A/bin"

sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }
# fetch <url> <path> <sha256>: keep a file that already matches; otherwise download it, check it and
# move it into place.
fetch() {
  [ -f "$2" ] && [ "$(sha256 "$2")" = "$3" ] && return 0
  curl -sSfL --retry 5 -o "$2.download" "$1"
  if [ "$(sha256 "$2.download")" != "$3" ]; then
    rm -f "$2.download"
    echo "$1 does not match sha256 $3" >&2
    exit 1
  fi
  mv -f "$2.download" "$2"
}

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) PLATFORM=darwin-arm64 ;;
  Linux-x86_64) PLATFORM=linux-x64 ;;
  *) echo "no Zolana $RELEASE release for $(uname -s)-$(uname -m)" >&2; exit 1 ;;
esac
CLI_ASSET=zolana-$PLATFORM-$RELEASE
fetch "$RELEASES/$RELEASE/SHA256SUMS" "$A/$RELEASE/SHA256SUMS" "$SHA256SUMS_SHA256"
CLI_SHA256=$(awk -v asset="$CLI_ASSET" '$2 == asset { print $1 }' "$A/$RELEASE/SHA256SUMS")
[ -n "$CLI_SHA256" ] || { echo "$A/$RELEASE/SHA256SUMS lists no $CLI_ASSET" >&2; exit 1; }
fetch "$RELEASES/$RELEASE/$CLI_ASSET" "$A/$RELEASE/$CLI_ASSET" "$CLI_SHA256"
install -m 755 "$A/$RELEASE/$CLI_ASSET" "$A/bin/zolana"

# The binaries and the pool program the CLI pins, each checked against its lockfile.
while IFS='=' read -r name value; do
  case $name in
    ZOLANA_CLI_BIN | SHIELDED_POOL_PROGRAM_PATH | PROVER_BIN | ZOLANA_PHOTON_BIN | SURFPOOL_BIN) export "$name=$value" ;;
    *) echo "unexpected zolana dev artifacts line: $name=$value" >&2; exit 1 ;;
  esac
done < <("$A/bin/zolana" dev artifacts)
for name in ZOLANA_CLI_BIN SHIELDED_POOL_PROGRAM_PATH PROVER_BIN ZOLANA_PHOTON_BIN SURFPOOL_BIN; do
  [ -f "${!name:-}" ] || { echo "zolana dev artifacts did not provide $name" >&2; exit 1; }
done

for so in target/deploy/whether_perps_ring.so ../program/target/deploy/whether_perps_collateral.so; do
  [ -e "$so" ] || { echo "missing $so: run ./build-sbf.sh and ../program/build-sbf.sh" >&2; exit 1; }
done
for circuit in open fund withdraw open_position close_position margin liquidate end claim audit enter_contract claim_contract; do
  [ -e "build/gnark/$circuit/pk.bin" ] || { echo "missing build/gnark/$circuit/pk.bin: make the keys (README.md)" >&2; exit 1; }
done

# Its own ports and processes, so it runs beside any other localnet of Helius's on this machine.
PORT_OFFSET=700
PROVER_PORT=13311
export ZOLANA_PROVER_AUTO_DOWNLOAD=true ZOLANA_PROVER_URL=http://127.0.0.1:$PROVER_PORT ZOLANA_PORT_OFFSET=$PORT_OFFSET
export ZOLANA_PROCESS_SCOPE_DIR=$A/processes-perps-ring
mkdir -p "$ZOLANA_PROCESS_SCOPE_DIR" "$A/proving-keys"
"$SURFPOOL_BIN" --version

cleanup() {
  # each localnet test has its own ports: test 3 is a member's account note, test 4 a position
  # opened from it, test 5 the ring service on account notes (1 and 2 were the first ring's)
  for test in 3 4 5; do
    "$ZOLANA_CLI_BIN" test-env --stop --rpc-port $((8899 + PORT_OFFSET + 1000 * test)) \
      --photon-port $((8784 + PORT_OFFSET + 1000 * test)) --prover-port $PROVER_PORT >/dev/null 2>&1 || true
  done
}
trap cleanup EXIT

# TESTS names the parts to run, all six by default: host (no chain), circuits, browser (the
# wallet built for a browser, under Node with a stand-in venue), account (a member's account note
# on a localnet), position (a position opened from it against the perps program with collateral,
# on a localnet) and service (the ring's set-up, the ring service with a member's wallet, and the
# two programs, on a localnet).
TESTS=${TESTS:-host circuits browser account position service}
want() { case " $TESTS " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }

if want host; then
  cargo test --release -p whether-perps-ring -p whether-perps-ring-sdk -p whether-perps-ring-wallet -p whether-perps-ring-venue
fi
if want circuits; then
  cargo test --release -p whether-perps-ring-test --test account_circuits -- --test-threads=1
  cargo test --release -p whether-perps-ring-test --test contract_circuits -- --test-threads=1
  cargo test --release -p whether-perps-ring-test --test wallet_circuits -- --test-threads=1
  # The circuits' sizes, compiled as the prover's build compiled them (its module file names the
  # bridge the build used).
  MODFILE=$PWD/$(ls -t target/release/build/whether-perps-ring-prover-*/out/circuits.mod | head -1)
  (cd prover/circuits && go run -modfile "$MODFILE" ./cmd/constraints) | tail -1 > build/constraints.json
  cat build/constraints.json
fi
if want browser; then
  # The wallet for a browser: built to WebAssembly, then held under Node to the fixture the
  # native build wrote (wallet/tests/browser_fixture.rs, which the host part runs).
  ./wallet/build-browser.sh > /dev/null
  node --test wallet/browser/test/
fi
if want account; then
  cargo test --release -p whether-perps-ring-test --test account -- --nocapture --test-threads=1
fi
if want position; then
  cargo test --release -p whether-perps-ring-test --test position -- --nocapture --test-threads=1
fi
if want service; then
  # The ring service: the ring's set-up, a member's wallet through the service, and the set-up
  # tool, the program that serves the ring and the auditor's program each run as its own
  # process, against the perps program with collateral, with throwaway keys.
  cargo build --release -p whether-perps-ring-venue --bin whether-ring-venue --bin whether-ring-setup \
    --bin whether-ring-audit
  cargo test --release -p whether-perps-ring-test --test account_venue -- --nocapture --test-threads=1
fi
