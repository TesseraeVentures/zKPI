#!/usr/bin/env bash
# The perps program's services, end to end on a local validator: the publisher, the maker's
# link and a keeper, through two price files a day apart, a trade, funding at the roll, a
# liquidation and a close, then each program run once, and then the relayer's own program
# with a visitor who trades through it over HTTP (services/tests/localnet.rs). Everything
# runs on this machine: the validator is started offline, and the services refuse any RPC
# that is a public cluster.
#
# It needs surfpool, a local validator. The perps ring's tests fetch and check a copy
# (rings/run-tests.sh). Name another with SURFPOOL=/path/to/surfpool.
set -euo pipefail
cd "$(dirname "$0")"

SURFPOOL=${SURFPOOL:-$HOME/.local/share/whether-zolana/cli-v0.10.0/zolana-config/cache/cli-v0.10.0/surfpool/surfpool}
if [ ! -x "$SURFPOOL" ]; then
  echo "no surfpool at $SURFPOOL: set SURFPOOL, or run rings/run-tests.sh once to fetch it" >&2
  exit 1
fi
export SURFPOOL

./build-sbf.sh
# one validator at a time: each test starts its own
cargo test -p whether-perps-services --test localnet -- --ignored --nocapture --test-threads=1
# and the programs beside the index and contract program: kpi-setup, kpi-attest and kpi-rfq,
# through a week's contract from its listing to its payment (services/tests/kpi_localnet.rs)
cargo test -p whether-perps-services --test kpi_localnet -- --ignored --nocapture --test-threads=1
