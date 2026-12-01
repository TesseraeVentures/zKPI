#!/usr/bin/env bash
# The ring's screen on this machine, with nothing on any network: a localnet with Helius's pool,
# the perps program with collateral and the ring program on it, one test market, the ring
# service with its keeper, and the page in front of it as a host's nginx would put it. Open
# http://127.0.0.1:3190/devnet/ once it says the ring service is up.
#
#   ./run-demo.sh [SECONDS]     how long it stays up (default an hour)
#
# It is the ring service's localnet test (test/tests/account_venue.rs), left running at its
# end. Every key is the test's own and holds nothing, and the market and its prices are the
# test's own, not the house model's. The test says which file to write a number into to move
# the price and the mark, so that its keeper liquidates a position while the screen is open.
#
# RING_FRONT_PORT and RING_DEMO_PORT name the two ports, if 3190 and 3192 are taken.
set -euo pipefail
cd "$(dirname "$0")"

SECONDS_UP=${1:-3600}
FRONT_PORT=${RING_FRONT_PORT:-3190}
export RING_DEMO_PORT=${RING_DEMO_PORT:-3192}

./wallet/build-browser.sh > /dev/null
python3 demo-front.py --site ../site --nginx ../deploy/nginx \
  --venue "127.0.0.1:$RING_DEMO_PORT" --listen "127.0.0.1:$FRONT_PORT" &
front=$!
# Stopped part way, the test leaves its ring service running: it goes with the front.
stop() {
  kill "$front" 2>/dev/null || true
  pkill -f "whether-ring-venue .*--listen 127.0.0.1:$RING_DEMO_PORT" 2>/dev/null || true
}
trap stop EXIT

RING_DEMO_SECS=$SECONDS_UP TESTS=service ./run-tests.sh
