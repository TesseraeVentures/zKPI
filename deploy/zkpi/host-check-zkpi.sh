#!/usr/bin/env bash
# The checks on the zKPI test, run on the host as root. Read-only: it asks systemd, the chain
# and the site, reads the services' journals and the files the reader's job wrote. It sends
# no transaction and prints no key and no RPC address.
#
#   /opt/whether-zkpi/current/deploy/zkpi/host-check-zkpi.sh
set -uo pipefail

BASE=/opt/whether-zkpi
STATE=/var/lib/whether-zkpi
SECRETS=/etc/whether-zkpi
CHAIN_USER=whether-zkpi-chain
SITE=zkpi.whether.market
UNITS="whether-zkpi-maker whether-zkpi-publisher whether-zkpi-link whether-zkpi-keeper whether-zkpi-relayer whether-zkpi-attest whether-zkpi-rfq"
# the vaults' crank and the vaults' service, which run once the settings name the vault program
VAULT_UNITS="whether-zkpi-vaults-keeper whether-zkpi-vaults-api"
# the Privacy Ring prover and venue, which run once the ring binary and settings exist
RING_UNITS="whether-zkpi-ring-prover whether-zkpi-ring-venue"
KEYS="platform.json house.json keeper.json relayer.json attestor.json quoter.json rfq.json"
fail=0

[ "$(id -u)" -eq 0 ] || { echo "run as root"; exit 1; }

echo "== the release"
echo "current -> $(readlink "$BASE/current" 2>/dev/null || echo none)"

echo "== the services"
for unit in $UNITS; do
  state="$(systemctl is-active "$unit.service" || true)"
  echo "$state  $unit"
  [ "$state" = active ] || fail=1
done
for timer in whether-zkpi-read.timer whether-zkpi-collect.timer whether-zkpi-list.timer; do
  state="$(systemctl is-active "$timer" || true)"
  echo "$state  $timer"
  [ "$state" = active ] || fail=1
done
# the reader's last run: a run that could not read exits 1 and is shown as failed
result="$(systemctl show -p Result --value whether-zkpi-read.service)"
echo "the reader's last run: $result"
[ "$result" = success ] || fail=1

echo "== Ben's files, each root's alone"
for file in zkpi.env numbers.json $KEYS; do
  if [ ! -s "$SECRETS/$file" ]; then
    echo "missing  $SECRETS/$file"; fail=1
  elif [ "$(stat -c '%U %a' "$SECRETS/$file")" != "root 600" ]; then
    echo "not root's alone ($(stat -c '%U %a' "$SECRETS/$file"))  $SECRETS/$file"; fail=1
  else
    echo "ok  $SECRETS/$file"
  fi
done

echo "== what the reader's job wrote"
for file in reports/index.json reports/fair_values.json reports/onchain.json public/zkpi.json public/markets.json \
  public/options.json; do
  if [ -s "$STATE/$file" ]; then
    echo "$(date -u -r "$STATE/$file" '+%F %H:%M UTC')  $STATE/$file"
  else
    echo "missing  $STATE/$file"; fail=1
  fi
done
if [ -s "$STATE/reports/fair_values.json" ] && [ -s "$STATE/reports/onchain.json" ]; then
  "$BASE/venv/bin/python" - "$STATE/reports/fair_values.json" "$STATE/reports/onchain.json" <<'PY' || fail=1
import json, sys, time
prices, onchain = (json.load(open(name)) for name in sys.argv[1:3])
print(f"the price file is of epoch {prices['epoch']}, with {len(prices['rows'])} perps")
for row in prices["rows"]:
    print(f"  {row['market']}: {row['fair']} {row['unit']}, collar {row['floor']} to {row['cap']} ({row['collar_status']})")
age = int(time.time()) - int(onchain["written_at"])
print(f"the file for the chain services is of epoch {onchain['epoch']}, written {age // 60} minutes ago")
for binary in onchain["binaries"]:
    print(f"  the contract of epochs {binary['first_epoch']} to {binary['last_epoch']}: "
          f"level {binary['level']}, may be listed: {binary['listable']}")
# the house stops quoting on a file older than two epochs
sys.exit(1 if age > 2 * 93_000 else 0)
PY
fi
# the files the chain services read are theirs to read and not to write
for file in reports/fair_values.json reports/onchain.json; do
  [ ! -e "$STATE/$file" ] || setpriv --reuid "$CHAIN_USER" --regid "$CHAIN_USER" --clear-groups -- \
    test -r "$STATE/$file" || { echo "the chain services cannot read $STATE/$file"; fail=1; }
done

# A setting as systemd reads it: the text after the first `=`, without quotes around it.
# The file is not run as a script, since an RPC's address may hold characters a shell acts on.
setting() {
  [ -s "$SECRETS/zkpi.env" ] || return 0
  sed -n "s/^$1=//p" "$SECRETS/zkpi.env" | tail -n 1 | sed -e 's/^"\(.*\)"$/\1/' -e "s/^'\(.*\)'\$/\1/"
}
# the RPC's address goes on in the environment, never on a command line, and is not printed
shown() {
  WHETHER_RPC_URL="$(setting WHETHER_RPC_URL)" WHETHER_RPC_URLS="$(setting WHETHER_RPC_URLS)" \
    setpriv --reuid "$CHAIN_USER" --regid "$CHAIN_USER" --clear-groups -- \
    "$BASE/current/bin/$1" show --network devnet --program "$(setting "$2")"
}

echo "== what the two programs hold on devnet"
if [ -s "$SECRETS/zkpi.env" ]; then
  echo "-- the perps program"
  shown perps-setup WHETHER_ZKPI_PERPS_PROGRAM || fail=1
  echo "-- the index and contract program"
  shown kpi-setup WHETHER_ZKPI_KPI_PROGRAM || fail=1
else
  echo "no settings yet"
fi

echo "== the vaults"
if [ -z "$(setting WHETHER_ZKPI_VAULTS_PROGRAM)" ]; then
  # the vault program is deployed after the release that carries it: until its address is
  # written, the two services are passed over, and that is not a failure of this check
  echo "not set up: $SECRETS/zkpi.env names no vault program (docs/zkpi_devnet.md, section 19)"
  for unit in $VAULT_UNITS; do
    echo "$(systemctl is-active "$unit.service" || true)  $unit, which waits for it"
  done
else
  for unit in $VAULT_UNITS; do
    state="$(systemctl is-active "$unit.service" || true)"
    echo "$state  $unit"
    [ "$state" = active ] || fail=1
  done
  echo "-- the vault program"
  shown vaults-setup WHETHER_ZKPI_VAULTS_PROGRAM || fail=1
  curl -s --max-time 5 http://127.0.0.1:3199/vaults/api/health || fail=1
  echo
  for where in http://127.0.0.1:3199 "https://$SITE"; do
    code="$(curl -s -o /dev/null -w '%{http_code}' --max-time 15 "$where/vaults/api/vaults")"
    echo "$code the vaults, from $where"
    [ "$code" = 200 ] || fail=1
  done
fi

echo "== the privacy ring"
if [ ! -x "$BASE/ring/bin/whether-ring-venue" ] || [ ! -s "$SECRETS/ring.env" ]; then
  echo "not set up: $BASE/ring/bin/whether-ring-venue or $SECRETS/ring.env missing"
  for unit in $RING_UNITS; do
    echo "$(systemctl is-active "$unit.service" || true)  $unit, which waits for it"
  done
else
  for unit in $RING_UNITS; do
    state="$(systemctl is-active "$unit.service" || true)"
    echo "$state  $unit"
    [ "$state" = active ] || fail=1
  done
  curl -s --max-time 5 http://127.0.0.1:3198/ring/api/health || fail=1
  echo
  for path in /ring/api/health /ring/api/ring/info /ring/api/kpi/info /ring/api/escape-hatch /ring/wallet/ring-wallet.js; do
    code="$(curl -s -o /dev/null -w '%{http_code}' --max-time 15 "https://$SITE$path")"
    echo "$code $path"
    [ "$code" = 200 ] || fail=1
  done
fi

echo "== the two services a browser talks to"
curl -s --max-time 5 http://127.0.0.1:3196/perps/api/health || fail=1
echo
code="$(curl -s -o /dev/null -w '%{http_code}' --max-time 15 http://127.0.0.1:3197/api/contracts)"
echo "$code the quote service's contracts"
[ "$code" = 200 ] || fail=1

echo "== the site"
for path in / /app.js /model.js /zkpi.css /assets/style.css /start/ /start/app.js /start/model.js /start/start.css \
  /protocols/ /protocols/app.js /protocols/model.js /protocols/protocols.css \
  /private/ /private/app.js /private/model.js /private/private.css \
  /docs/ /docs/openapi.yaml /docs/spec.md \
  /perps/ /perps/app.js /perps/wallet.js \
  /options/ /options/app.js /options/model.js /options/options.css \
  /strategies/ /strategies/app.js /strategies/model.js /strategies/strategies.css \
  /portfolio/ /portfolio/app.js /portfolio/model.js \
  /data/zkpi.json /data/markets.json /data/options.json /data/protocols.json /api/contracts /api/options /api/governance /api/maker/quotes \
  /perps/api/health /perps/api/markets /perps/api/maker/quotes /perps/api/telemetry /perps/api/risk; do
  code="$(curl -s -o /dev/null -w '%{http_code}' --max-time 15 "https://$SITE$path")"
  echo "$code $path"
  [ "$code" = 200 ] || fail=1
done
# the page's data holds no price of the binary, and the site serves no price file
code="$(curl -s -o /dev/null -w '%{http_code}' --max-time 15 "https://$SITE/data/fair_values.json")"
echo "$code /data/fair_values.json, which is not served"
[ "$code" = 404 ] || fail=1

echo "== waiting in the maker's outbox"
waiting="$(find "$STATE/outbox" -maxdepth 1 -type f | wc -l)"
echo "$waiting file(s)"
[ "$waiting" -le 3 ] || { echo "the link is behind: journalctl -u whether-zkpi-link"; fail=1; }

echo "== the last lines of each journal"
for unit in whether-zkpi-read whether-zkpi-collect whether-zkpi-list $UNITS $VAULT_UNITS $RING_UNITS; do
  echo "-- $unit"
  journalctl -u "$unit" --no-pager -o cat -n 6
done

echo "== no key in what the services write"
# a keypair file is a list of 64 numbers: nothing the job or the services write looks like one
if grep -rIlE '^\[([0-9]{1,3}, ?){63}[0-9]{1,3}\]' "$STATE" 2>/dev/null; then
  echo "something above looks like a key"; fail=1
else
  echo "none"
fi

[ "$fail" = 0 ] && echo "== every check passed" || echo "== some checks failed: see above"
exit "$fail"
