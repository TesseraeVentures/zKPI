#!/usr/bin/env bash
# The listings of the zKPI test's index and contract program, run on the host as root, where
# the reader's file and the platform's key both are:
#
#   /opt/whether-zkpi/current/deploy/zkpi/host-setup-zkpi.sh from-epoch
#       prints the epoch to list the indices from: the one before the window of the first
#       contract the reader's file says may be listed. It reads a file and sends nothing.
#   /opt/whether-zkpi/current/deploy/zkpi/host-setup-zkpi.sh list-indices EPOCH
#       lists the three indices as of EPOCH, signed by the platform. Once.
#   /opt/whether-zkpi/current/deploy/zkpi/host-setup-zkpi.sh list-contracts
#       lists each contract the file says may be listed now, signed by the platform. The
#       timer whether-zkpi-list.timer does the same every three hours.
#   /opt/whether-zkpi/current/deploy/zkpi/host-setup-zkpi.sh show
#       what the program holds. It needs no key.
#
# It reads the settings as systemd does and prints no key and no RPC address. The program
# checks the cluster's genesis hash before it sends anything and stops on any but devnet.
set -euo pipefail

BASE=/opt/whether-zkpi
STATE=/var/lib/whether-zkpi
SECRETS=/etc/whether-zkpi
FILE="$STATE/reports/onchain.json"

[ "$(id -u)" -eq 0 ] || { echo "run as root"; exit 1; }
step="${1:?usage: host-setup-zkpi.sh from-epoch | list-indices EPOCH | list-contracts | show}"
[ -s "$FILE" ] || { echo "$FILE is not there yet: the reader's job writes it (systemctl start whether-zkpi-read.service)"; exit 1; }

if [ "$step" = from-epoch ]; then
  exec "$BASE/venv/bin/python" - "$FILE" <<'PY'
import json, sys
file = json.load(open(sys.argv[1]))
listable = [contract for contract in file["binaries"] if contract["listable"]]
if not listable:
    sys.exit("the file says no contract may be listed now: the indices may be listed as of its "
             f"last epoch, {file['epoch']}, and the first contract follows when its time comes")
first = min(contract["first_epoch"] for contract in listable)
print(f"the first contract's window begins at epoch {first}: list the indices from epoch {first - 1}")
PY
fi

[ -s "$SECRETS/zkpi.env" ] || { echo "$SECRETS/zkpi.env is missing"; exit 1; }
# A setting as systemd reads it: the text after the first `=`, without quotes around it. The
# file is not run as a script, since an RPC's address may hold characters a shell acts on.
setting() {
  sed -n "s/^$1=//p" "$SECRETS/zkpi.env" | tail -n 1 | sed -e 's/^"\(.*\)"$/\1/' -e "s/^'\(.*\)'\$/\1/"
}
program="$(setting WHETHER_ZKPI_KPI_PROGRAM)"
[ -n "$program" ] || { echo "$SECRETS/zkpi.env does not set WHETHER_ZKPI_KPI_PROGRAM"; exit 1; }
# the RPC's address goes on in the environment, never on a command line, and is not printed
WHETHER_RPC_URL="$(setting WHETHER_RPC_URL)"
WHETHER_RPC_URLS="$(setting WHETHER_RPC_URLS)"
export WHETHER_RPC_URL WHETHER_RPC_URLS
setup=("$BASE/current/bin/kpi-setup")
chain=(--network devnet --program "$program")

case "$step" in
  show)
    exec "${setup[@]}" show "${chain[@]}" ;;
  list-indices)
    epoch="${2:?name the epoch to list from: host-setup-zkpi.sh from-epoch prints it}"
    case "$epoch" in *[!0-9]*) echo "the epoch is a whole number"; exit 1 ;; esac
    exec "${setup[@]}" list-indices "${chain[@]}" --keypair "$SECRETS/platform.json" \
      --file "$FILE" --from-epoch "$epoch" ;;
  list-contracts)
    slot_ms="$(setting WHETHER_ZKPI_SLOT_MS)"
    [ -n "$slot_ms" ] || { echo "$SECRETS/zkpi.env does not set WHETHER_ZKPI_SLOT_MS"; exit 1; }
    exec "${setup[@]}" list-contracts "${chain[@]}" --keypair "$SECRETS/platform.json" \
      --file "$FILE" --slot-ms "$slot_ms" ;;
  *)
    echo "usage: host-setup-zkpi.sh from-epoch | list-indices EPOCH | list-contracts | show"; exit 1 ;;
esac
