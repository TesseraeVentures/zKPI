#!/usr/bin/env bash
# Copy what the zKPI reader has kept on this Mac to the host, for the reader's job there: the
# readings of Solana mainnet, the history of past epochs, and the calibration the price file
# is made with. Ben runs it from the repository root after deploy/zkpi/deploy-zkpi.sh has
# made the folders:
#
#   HOST=37.27.223.56 deploy/zkpi/push-data.sh
#
# A reading of the supply can be taken only at the time, so the readings on this Mac are the
# only copy of theirs, and the host's own are the only copy of those. The readings are one
# list that each reader adds to, so the Mac's are copied only to a host whose reader has not
# run yet: after that the host's list is its own and this leaves it alone. The reader's job
# does not read until the calibration is there, so a first copy always finds no list. The
# history is a file an epoch and is added to at any time. The calibration always replaces the
# host's, since the host never calibrates. The copy holds the job's lock, so it never lands
# in the middle of a run.
#
# DATA and REPORTS name the two folders, if they are not data/zkpi and reports/zkpi here.
set -euo pipefail

HOST="${HOST:?set HOST, for example HOST=37.27.223.56}"
SSH_USER="${SSH_USER:-root}"
DATA="${DATA:-data/zkpi}"
REPORTS="${REPORTS:-reports/zkpi}"
STATE=/var/lib/whether-zkpi

[ -d "$DATA/readings" ] || { echo "no $DATA/readings here: run this from the repository root, or set DATA"; exit 1; }
[ -s "$REPORTS/calibration.json" ] || { echo "no $REPORTS/calibration.json here: python -m zkpi calibrate makes it, or set REPORTS"; exit 1; }
ssh "$SSH_USER@$HOST" "id whether-zkpi >/dev/null && test -d $STATE/data && test -d $STATE/reports" \
  || { echo "the host has no whether-zkpi user or $STATE/data: run deploy/zkpi/deploy-zkpi.sh first"; exit 1; }

if ssh "$SSH_USER@$HOST" "test -s $STATE/data/readings/readings.jsonl"; then
  echo "== the host's reader has readings of its own: they are left as they are"
else
  echo "== copying $(du -sh "$DATA/readings" | cut -f1) of readings to $HOST:$STATE/data/readings"
  rsync -rlt --delay-updates --partial-dir=.rsync-partial \
    --exclude '*.part' --exclude '.rsync-partial' \
    --rsync-path="flock $STATE/.job.lock rsync" \
    "$DATA/readings/" "$SSH_USER@$HOST:$STATE/data/readings/"
fi
if [ -d "$DATA/history" ]; then
  echo "== the history: the epochs the host does not have"
  rsync -rlt --delay-updates --partial-dir=.rsync-partial --ignore-existing \
    --exclude '*.part' --exclude '.rsync-partial' \
    --rsync-path="flock $STATE/.job.lock rsync" \
    "$DATA/history/" "$SSH_USER@$HOST:$STATE/data/history/"
fi
echo "== the calibration"
rsync -t --rsync-path="flock $STATE/.job.lock rsync" \
  "$REPORTS/calibration.json" "$SSH_USER@$HOST:$STATE/reports/calibration.json"
ssh "$SSH_USER@$HOST" "chown -R whether-zkpi:whether-zkpi $STATE/data \
  && find $STATE/data -type d -exec chmod 0750 {} + \
  && find $STATE/data -type f -exec chmod 0640 {} + \
  && chown whether-zkpi:whether-zkpi-chain $STATE/reports/calibration.json \
  && chmod 0640 $STATE/reports/calibration.json"
echo "== done: $(ssh "$SSH_USER@$HOST" "find $STATE/data -type f | wc -l") files on the host"
echo "the reader's job runs on its timer. To run it now, on the host:"
echo "  systemctl start whether-zkpi-read.service"
