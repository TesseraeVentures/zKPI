#!/usr/bin/env bash
# Collects exact Solana mainnet protocol fee sweep transactions into $ZKPI_HOME/data/collected
# on a schedule, run by whether-zkpi-collect.timer as the unprivileged user whether-zkpi.
#
# It holds no key and sends nothing to any chain. Mainnet is read and never written.
# Two runs never overlap: a run that finds the collector lock held exits at once.
#
# Environment (set by the unit): ZKPI_HOME, the state folder; PYTHON, the venv's interpreter.
# Optional: ZKPI_COLLECT_EPOCHS (default 35, how many recent epochs to keep complete).
set -uo pipefail

home="${ZKPI_HOME:?ZKPI_HOME must name the state folder}"
python="${PYTHON:-python3}"
back="${ZKPI_COLLECT_EPOCHS:-35}"

[ -f configs/zkpi/cards.yaml ] || { echo "no cards at configs/zkpi/cards.yaml (working directory $(pwd))" >&2; exit 2; }

exec 9>>"$home/.collect.lock"
if ! flock -n 9; then
  echo "another collect run holds $home/.collect.lock; this run stops here"
  exit 0
fi

from_epoch="$("$python" - "$home/reports/index.json" "$back" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
back = int(sys.argv[2])
if not path.exists():
    print(1090)
    raise SystemExit(0)
doc = json.loads(path.read_bytes())
epochs = [row["epoch"] for idx in doc.get("indices", {}).values() for row in idx.get("rows", [])]
print(max(0, max(epochs) - back) if epochs else 1090)
PY
)"

echo "== collect from epoch $from_epoch"
"$python" -m zkpi --data "$home/data" --reports "$home/reports" collect --from "$from_epoch" --pause 0.5
