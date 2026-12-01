#!/usr/bin/env bash
# The reader's job for zkpi.whether.market, run every three hours by whether-zkpi-read.timer
# as the unprivileged user whether-zkpi.
#
#   read      one run of the reader: Solana mainnet's public state, by five read methods
#   index     the three indices from the readings and the history kept on disk
#   fair      the price file the perps services and the house maker read
#   onchain   the observations to post and the contracts to list, for the chain services
#   publish   the pages' copy: zkpi.json, markets.json and options.json in public/
#   log       the price file into the maker's inbox (deploy/zkpi/log_prices.py)
#
# It holds no key and sends nothing to any chain. Mainnet is read and never written.
#
# A run in which the reader does not finish is not fatal: the indices are made from what is
# on disk, and the run exits 1 so the failure shows. The price file is then not logged for
# the maker, which pauses every market after 18 hours with no file: a reader that cannot read
# for that long stops the house's quotes. If index or fair fails, the files of the last good
# run stay as they are. Two runs never overlap: a run that finds the lock held exits at once.
#
# Environment (set by the unit): ZKPI_HOME, the state folder; PYTHON, the venv's interpreter.
# The working directory is the release, which holds zkpi/, configs/zkpi and deploy/zkpi.
set -uo pipefail

home="${ZKPI_HOME:?ZKPI_HOME must name the state folder}"
python="${PYTHON:-python3}"

if [ -n "${ZKPI_MAINNET_RPC:-}" ]; then
  echo "ZKPI_MAINNET_RPC is set. This job reads Solana's public mainnet RPC by Ben's decision" \
       "of 28 November 2026; unset it before running." >&2
  exit 2
fi
[ -f configs/zkpi/cards.yaml ] || { echo "no cards at configs/zkpi/cards.yaml (working directory $(pwd))" >&2; exit 2; }
[ -s "$home/reports/calibration.json" ] || {
  echo "no calibration at $home/reports/calibration.json: copy it from the Mac (deploy/zkpi/push-data.sh)" >&2
  exit 2
}

exec 9>>"$home/.job.lock"
if ! flock -n 9; then
  echo "another run or a data copy holds $home/.job.lock; this run stops here"
  exit 0
fi

zkpi() {
  "$python" -m zkpi --data "$home/data" --reports "$home/reports" "$@"
}

status=0
read_done=1
echo "== read"
if ! zkpi read; then
  echo "the reader did not finish: the indices are made from what is on disk"
  status=1
  read_done=0
fi
echo "== index"
zkpi index || { echo "the indices were not made: the last good files stay"; exit 1; }
echo "== fair"
zkpi fair || { echo "the price file was not made: the last good one stays"; exit 1; }
echo "== onchain"
zkpi onchain || { echo "the file for the chain services was not made: the last good one stays"; status=1; }
echo "== publish"
zkpi publish --public "$home/public" || { echo "the page's copy was not written"; status=1; }
echo "== log"
if [ "$read_done" = 1 ]; then
  "$python" deploy/zkpi/log_prices.py --prices "$home/reports/fair_values.json" --log "$home/events" || status=1
else
  echo "not logged for the maker: the reader did not finish this run"
fi
exit "$status"
