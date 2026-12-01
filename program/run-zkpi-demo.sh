#!/usr/bin/env bash
# The zKPI site on this machine, with nothing on any network: a local validator with the
# perps program with collateral, the index and contract program and the vault program on it,
# the three perps listed from the price file of epoch 1098 and quoted by the house, the
# week's contract listed, the two vaults made, the attestor, the perps relayer, the quote
# service, the vaults' crank and the vaults' service, and the pages in front of them as a
# host's nginx would put them. Open http://127.0.0.1:3198/ once it says the services are up.
#
#   ./run-zkpi-demo.sh [SECONDS]     how long it stays up (default an hour)
#
# It is the services' own localnet test (services/tests/kpi_localnet.rs), left running at its
# end. The validator is started offline and every key is made by the test and holds nothing.
# The indices, the collars and the contract's level are the ones measured for epoch 1098
# (tests/fixtures/zkpi). The house's spreads on the perps are the test's own.
#
# ZKPI_FRONT_PORT, ZKPI_DEMO_RELAYER_PORT, ZKPI_DEMO_RFQ_PORT and ZKPI_DEMO_VAULTS_PORT name
# the four ports, if 3198, 3196, 3197 and 3199 are taken. PYTHON names the Python that has
# this repository's packages.
#
# The demo's vaults trade as soon as they have settled, where a host's wait for a moment
# chosen at random within two hours. The test's own visitor has put 500 into the first and
# 300 into the second, so each holds a position when the pages open.
#
# ZKPI_DEMO_OPTIONS=1 lists and quotes the chains of options too, at /options/, as they would
# be once their two cards are approved. They are not approved: without it the options page
# shows each chain as proposed, with no price, which is what a host shows. This Friday's
# chain of the fixture takes entries until 2 December 2026.
set -euo pipefail
cd "$(dirname "$0")"

command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
SURFPOOL=${SURFPOOL:-$HOME/.local/share/whether-zolana/cli-v0.10.0/zolana-config/cache/cli-v0.10.0/surfpool/surfpool}
if [ ! -x "$SURFPOOL" ]; then
  echo "no surfpool at $SURFPOOL: set SURFPOOL, or run rings/run-tests.sh once to fetch it" >&2
  exit 1
fi
export SURFPOOL
[ -f target/deploy/whether_kpi.so ] && [ -f target/deploy/whether_perps_collateral.so ] \
  && [ -f target/deploy/whether_vaults.so ] || ./build-sbf.sh

SECONDS_UP=${1:-3600}
FRONT_PORT=${ZKPI_FRONT_PORT:-3198}
export ZKPI_DEMO_RELAYER_PORT=${ZKPI_DEMO_RELAYER_PORT:-3196}
export ZKPI_DEMO_RFQ_PORT=${ZKPI_DEMO_RFQ_PORT:-3197}
export ZKPI_DEMO_VAULTS_PORT=${ZKPI_DEMO_VAULTS_PORT:-3199}
PYTHON=${PYTHON:-python3}

work="$(mktemp -d -t whether-zkpi-demo.XXXXXX)"
front=""
stop() {
  [ -z "$front" ] || kill "$front" 2>/dev/null || true
  # stopped part way, the test leaves its services running: they go with the front
  pkill -f "kpi-rfq .*--listen 127.0.0.1:$ZKPI_DEMO_RFQ_PORT" 2>/dev/null || true
  pkill -f "perps-relayer .*--listen 127.0.0.1:$ZKPI_DEMO_RELAYER_PORT" 2>/dev/null || true
  pkill -f "vaults-api .*--listen 127.0.0.1:$ZKPI_DEMO_VAULTS_PORT" 2>/dev/null || true
  pkill -f "vaults-keeper .*--window-secs 0" 2>/dev/null || true
  rm -rf "$work"
}
trap stop EXIT

# the pages as a host is given them, and the page's data from the indices of epoch 1098
../deploy/zkpi/site.sh "$work/site" >/dev/null
mkdir "$work/reports"
cp ../tests/fixtures/zkpi/index.json ../tests/fixtures/zkpi/fair_values.json \
  ../tests/fixtures/zkpi/onchain.json "$work/reports/"
cards="$PWD/../configs/zkpi/cards.yaml"
if [ -n "${ZKPI_DEMO_OPTIONS:-}" ]; then
  # a copy of the cards with the cards of options named as listed, for this demo alone
  cards="$work/cards.yaml"
  (cd .. && "$PYTHON" - "$cards" <<'PY'
import sys

import yaml

from zkpi import cards

with open(cards.DEFAULT, encoding="utf-8") as handle:
    document = yaml.safe_load(handle)
document["binary"]["listed"] += [card["id"] for card in document["cards"]
                                 if card["kind"] == "options"]
with open(sys.argv[1], "w", encoding="utf-8") as handle:
    yaml.safe_dump(document, handle, sort_keys=False)
PY
  )
fi
(cd .. && "$PYTHON" -m zkpi --cards "$cards" --reports "$work/reports" publish --public "$work/data" >/dev/null)

python3 demo-front-zkpi.py --site "$work/site" --data "$work/data" \
  --headers ../deploy/zkpi/nginx/whether-zkpi-headers.conf \
  --rfq "127.0.0.1:$ZKPI_DEMO_RFQ_PORT" --relayer "127.0.0.1:$ZKPI_DEMO_RELAYER_PORT" \
  --vaults "127.0.0.1:$ZKPI_DEMO_VAULTS_PORT" \
  --listen "127.0.0.1:$FRONT_PORT" &
front=$!

ZKPI_DEMO_SECS=$SECONDS_UP cargo test -p whether-perps-services --test kpi_localnet \
  the_zkpi_instance_on_a_local_validator -- --ignored --nocapture
