#!/usr/bin/env bash
# Installs or updates the zKPI test on Solana devnet on the shared host. Run as root on the
# host by deploy/zkpi/deploy-zkpi.sh, from the release it unpacked:
#
#   /opt/whether-zkpi/releases/<commit>/deploy/zkpi/host-install-zkpi.sh
#
# Safe to run again. It touches only what is this instance's own: the users whether-zkpi and
# whether-zkpi-chain, /opt/whether-zkpi, /var/lib/whether-zkpi, /etc/whether-zkpi,
# /var/www/whether-zkpi-acme, the whether-zkpi-* units and the zkpi.whether.market nginx
# files. No other site and no other product on the host is read or changed. If nginx rejects
# the new configuration it puts the old files back and stops.
#
# It makes no key and reads none. The keys, the numbers and the settings are Ben's to put in
# /etc/whether-zkpi (docs/zkpi_devnet.md). A service whose files are missing is not started,
# and this says which. The two services of the vaults are passed over until the settings
# name the vault program, which is deployed after this release is (section 19 there).
set -euo pipefail

# The release this file is in, by its real path: `current` is a link to it.
RELEASE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
BASE=/opt/whether-zkpi
STATE=/var/lib/whether-zkpi
SECRETS=/etc/whether-zkpi
ACME=/var/www/whether-zkpi-acme
JOB_USER=whether-zkpi
CHAIN_USER=whether-zkpi-chain
READ_UNIT=whether-zkpi-read
# protocol revenue sweep collector, run on a timer as the unprivileged reader user
COLLECT_UNIT=whether-zkpi-collect
# the week's contract, listed by a timer with the platform's key
LIST_UNIT=whether-zkpi-list
MAKER_UNIT=whether-zkpi-maker
CHAIN_UNITS="whether-zkpi-publisher whether-zkpi-link whether-zkpi-keeper whether-zkpi-relayer whether-zkpi-attest whether-zkpi-rfq"
# the vaults' crank and the vaults' service: each is passed over until the settings name the
# vault program
VAULT_UNITS="whether-zkpi-vaults-keeper whether-zkpi-vaults-api"
# the Privacy Ring prover and venue: each is passed over until the ring binary and settings exist
RING_UNITS="whether-zkpi-ring-prover whether-zkpi-ring-venue"
BINARIES="maker perps-publisher perps-link perps-keeper perps-relayer perps-setup kpi-attest kpi-rfq kpi-setup vaults-keeper vaults-api vaults-setup"
KEYS="platform.json house.json keeper.json relayer.json attestor.json quoter.json rfq.json"
SITE=zkpi.whether.market
HEADERS=whether-zkpi-headers.conf
CERT=/etc/letsencrypt/live/$SITE/fullchain.pem
KEEP_RELEASES=5

[ "$(id -u)" -eq 0 ] || { echo "run as root"; exit 1; }
case "$RELEASE" in
  "$BASE"/releases/*) ;;
  *) echo "run this from a release under $BASE/releases, not $RELEASE"; exit 1 ;;
esac
for binary in $BINARIES; do
  [ -x "$RELEASE/bin/$binary" ] || { echo "$RELEASE/bin/$binary is missing: deploy/zkpi/deploy-zkpi.sh builds and copies it"; exit 1; }
done
for unit in $READ_UNIT $COLLECT_UNIT $LIST_UNIT $MAKER_UNIT $CHAIN_UNITS $VAULT_UNITS $RING_UNITS; do
  [ -f "$RELEASE/deploy/zkpi/systemd/$unit.service" ] || { echo "$RELEASE is not a complete release: $unit.service is missing"; exit 1; }
done
for file in deploy/zkpi/systemd/$READ_UNIT.timer deploy/zkpi/systemd/$COLLECT_UNIT.timer deploy/zkpi/systemd/$LIST_UNIT.timer deploy/zkpi/read-job.sh deploy/zkpi/collect-job.sh deploy/zkpi/log_prices.py \
  deploy/zkpi/requirements-host.txt deploy/zkpi/nginx/$SITE.conf deploy/zkpi/nginx/$SITE-http.conf \
  deploy/zkpi/nginx/$HEADERS zkpi/cli.py zkpi/events.py configs/zkpi/cards.yaml \
  site/index.html site/app.js site/model.js site/start/index.html site/start/app.js \
  site/protocols/index.html site/protocols/app.js site/private/index.html site/private/app.js \
  site/perps/index.html site/perps/app.js \
  site/perps/wallet.js site/options/index.html site/strategies/index.html \
  site/strategies/model.js site/portfolio/index.html site/assets/style.css; do
  [ -f "$RELEASE/$file" ] || { echo "$RELEASE is not a complete release: $file is missing"; exit 1; }
done
# each must run on this host before anything is switched to it
"$RELEASE/bin/maker" help | grep -q -- "--chain-outbox" \
  || { echo "$RELEASE/bin/maker does not run here, or has no link to a chain"; exit 1; }
for binary in $BINARIES; do
  [ "$binary" = maker ] || "$RELEASE/bin/$binary" --help >/dev/null \
    || { echo "$RELEASE/bin/$binary does not run on this host"; exit 1; }
done

echo "== python"
if ! python3 -c 'import ensurepip' 2>/dev/null; then
  apt-get install -y python3-venv
fi

echo "== users and folders"
id "$JOB_USER" >/dev/null 2>&1 || useradd --system --user-group --home-dir "$STATE" \
  --no-create-home --shell /usr/sbin/nologin "$JOB_USER"
id "$CHAIN_USER" >/dev/null 2>&1 || useradd --system --user-group --home-dir "$STATE" \
  --no-create-home --shell /usr/sbin/nologin "$CHAIN_USER"
install -d -m 0755 -o root -g root "$BASE" "$BASE/releases" "$STATE" "$ACME"
# The reader's own: its readings and the history, the log the maker reads, the maker's log.
install -d -m 0750 -o "$JOB_USER" -g "$JOB_USER" "$STATE/data" "$STATE/events" "$STATE/maker"
# What the reader's job makes for the chain services: the indices, the price file and the
# file of observations and contracts. A file written here takes the chain user's group,
# which may read it and not write it.
install -d -m 2750 -o "$JOB_USER" -g "$CHAIN_USER" "$STATE/reports"
# the page's copy, which nginx reads
install -d -m 0755 -o "$JOB_USER" -g "$JOB_USER" "$STATE/public"
# The maker leaves each update here and the link removes it once the chain has answered, so
# both write the folder. The maker's unit is given the chain user's group for this and for
# reading the link's log, and the chain user is given nothing of the maker's.
install -d -m 2770 -o "$JOB_USER" -g "$CHAIN_USER" "$STATE/outbox"
install -d -m 0750 -o "$CHAIN_USER" -g "$CHAIN_USER" "$STATE/chain" "$STATE/platform" "$STATE/ring" "$STATE/ring/prover" "$STATE/ring/venue"
install -d -m 0700 -o "$CHAIN_USER" -g "$CHAIN_USER" "$STATE/link"
install -d -m 0700 -o root -g root "$SECRETS"
# the lock the reader's job and a data copy share, the job's user's so it can always open it
[ -e "$STATE/.job.lock" ] || install -m 0660 /dev/null "$STATE/.job.lock"
chown "$JOB_USER:$JOB_USER" "$STATE/.job.lock"
[ -e "$STATE/.collect.lock" ] || install -m 0660 /dev/null "$STATE/.collect.lock"
chown "$JOB_USER:$JOB_USER" "$STATE/.collect.lock"

echo "== virtual environment"
[ -x "$BASE/venv/bin/python" ] || python3 -m venv "$BASE/venv"
"$BASE/venv/bin/python" -m pip install --quiet --disable-pip-version-check --require-hashes \
  --only-binary :all: -r "$RELEASE/deploy/zkpi/requirements-host.txt"
chown -R root:root "$RELEASE"
chmod -R go-w "$RELEASE"
chmod 0755 "$RELEASE"/deploy/zkpi/*.sh
# the reader's code must load on this host, with the cards, before anything is switched to it
(cd "$RELEASE" && PYTHONDONTWRITEBYTECODE=1 "$BASE/venv/bin/python" -m zkpi cards --check --out "$RELEASE/docs/zkpi_cards.md") \
  || { echo "the reader's code does not run on this host, or its cards are not the release's"; exit 1; }

echo "== what Ben puts in $SECRETS"
missing=0
for file in zkpi.env numbers.json $KEYS; do
  if [ -s "$SECRETS/$file" ]; then
    # root's alone: each service is handed its own copy by systemd
    chown root:root "$SECRETS/$file"
    chmod 0600 "$SECRETS/$file"
  else
    echo "  $SECRETS/$file is missing"
    missing=1
  fi
done
if [ -s "$SECRETS/zkpi.env" ]; then
  for name in WHETHER_ZKPI_PERPS_PROGRAM WHETHER_ZKPI_KPI_PROGRAM WHETHER_ZKPI_KEEPER_TOKENS WHETHER_ZKPI_MAKER WHETHER_ZKPI_SLOT_MS; do
    grep -Eq "^$name=.+" "$SECRETS/zkpi.env" || { echo "  $SECRETS/zkpi.env does not set $name"; missing=1; }
  done
  # one RPC, or a list of them to move between
  grep -Eq "^WHETHER_RPC_URLS?=.+" "$SECRETS/zkpi.env" \
    || { echo "  $SECRETS/zkpi.env sets neither WHETHER_RPC_URL nor WHETHER_RPC_URLS"; missing=1; }
fi
# The vault program is deployed after this release is, so its address is not asked for: a
# release that carries the vaults changes nothing here until it is written.
vaults_set=0
if [ -s "$SECRETS/zkpi.env" ] && grep -Eq "^WHETHER_ZKPI_VAULTS_PROGRAM=.+" "$SECRETS/zkpi.env"; then
  vaults_set=1
else
  echo "  $SECRETS/zkpi.env does not set WHETHER_ZKPI_VAULTS_PROGRAM: the vaults' two services wait for it"
fi
ring_set=0
if [ -x "$BASE/ring/bin/whether-ring-venue" ] && [ -s "$SECRETS/ring.env" ]; then
  ring_set=1
  for file in ring.env ring-relayer.json ring-venue.seed; do
    if [ -s "$SECRETS/$file" ]; then
      chown root:root "$SECRETS/$file"
      chmod 0600 "$SECRETS/$file"
    fi
  done
else
  echo "  $BASE/ring/bin/whether-ring-venue or $SECRETS/ring.env is missing: the Privacy Ring services wait for it"
fi
[ -s "$STATE/reports/calibration.json" ] \
  || echo "  $STATE/reports/calibration.json is missing: the reader's job waits for it (deploy/zkpi/push-data.sh on the Mac)"

echo "== release"
ln -sfn "$RELEASE" "$BASE/current.next"
mv -T "$BASE/current.next" "$BASE/current"
echo "current -> $(readlink "$BASE/current")"

echo "== the units"
for unit in $READ_UNIT $COLLECT_UNIT $LIST_UNIT $MAKER_UNIT $CHAIN_UNITS $VAULT_UNITS $RING_UNITS; do
  install -m 0644 "$RELEASE/deploy/zkpi/systemd/$unit.service" "/etc/systemd/system/$unit.service"
done
for unit in $READ_UNIT $COLLECT_UNIT $LIST_UNIT; do
  install -m 0644 "$RELEASE/deploy/zkpi/systemd/$unit.timer" "/etc/systemd/system/$unit.timer"
done
systemctl daemon-reload
# The reader's job runs from now on. The collector and listing timers run too, and each run
# is passed over until the platform's key, the settings and the reader's file are there.
systemctl enable --now "$READ_UNIT.timer" "$COLLECT_UNIT.timer" "$LIST_UNIT.timer"
for unit in $MAKER_UNIT $CHAIN_UNITS $VAULT_UNITS $RING_UNITS; do
  systemctl enable "$unit.service"
done
# the maker holds no key and needs none of Ben's files: it replays its log and carries on
systemctl restart "$MAKER_UNIT.service"
# Each of these starts only when its key and the settings are in place: systemd passes over
# a unit whose condition is not met, and that is not a failure.
for unit in $CHAIN_UNITS; do
  systemctl restart "$unit.service" || echo "  $unit did not start: journalctl -u $unit"
done
# The vaults' two are started only once the settings name the vault program. Until then
# nothing of them runs: this does not start them, and each unit's own condition passes it
# over if anything else does, at a boot for one.
for unit in $VAULT_UNITS; do
  [ "$vaults_set" = 1 ] || continue
  systemctl restart "$unit.service" || echo "  $unit did not start: journalctl -u $unit"
done
# The Privacy Ring prover and venue start only once the ring binary and settings exist.
for unit in $RING_UNITS; do
  [ "$ring_set" = 1 ] || continue
  systemctl restart "$unit.service" || echo "  $unit did not start: journalctl -u $unit"
done

echo "== nginx"
backup="$(mktemp -d)"
for file in "sites-available/$SITE-http.conf" "sites-available/$SITE.conf" "snippets/$HEADERS"; do
  [ -f "/etc/nginx/$file" ] && install -D -m 0644 "/etc/nginx/$file" "$backup/$file"
done
had_http=$([ -L "/etc/nginx/sites-enabled/$SITE-http.conf" ] && echo 1 || echo 0)
had_https=$([ -L "/etc/nginx/sites-enabled/$SITE.conf" ] && echo 1 || echo 0)
install -m 0644 "$RELEASE/deploy/zkpi/nginx/$HEADERS" "/etc/nginx/snippets/$HEADERS"
install -m 0644 "$RELEASE/deploy/zkpi/nginx/$SITE-http.conf" "/etc/nginx/sites-available/$SITE-http.conf"
install -m 0644 "$RELEASE/deploy/zkpi/nginx/$SITE.conf" "/etc/nginx/sites-available/$SITE.conf"
ln -sfn "/etc/nginx/sites-available/$SITE-http.conf" "/etc/nginx/sites-enabled/$SITE-http.conf"
if [ -f "$CERT" ]; then
  ln -sfn "/etc/nginx/sites-available/$SITE.conf" "/etc/nginx/sites-enabled/$SITE.conf"
fi
if ! nginx -t; then
  echo "nginx rejected the configuration: putting the previous files back"
  for file in "sites-available/$SITE-http.conf" "sites-available/$SITE.conf" "snippets/$HEADERS"; do
    if [ -f "$backup/$file" ]; then install -m 0644 "$backup/$file" "/etc/nginx/$file"
    else rm -f "/etc/nginx/$file"; fi
  done
  [ "$had_http" = 1 ] || rm -f "/etc/nginx/sites-enabled/$SITE-http.conf"
  [ "$had_https" = 1 ] || rm -f "/etc/nginx/sites-enabled/$SITE.conf"
  rm -rf "$backup"
  nginx -t && systemctl reload nginx
  exit 1
fi
systemctl reload nginx
rm -rf "$backup"

echo "== old releases"
current="$(readlink -f "$BASE/current")"
mapfile -t old < <(ls -1dt "$BASE"/releases/*/ 2>/dev/null | sed 's:/$::' | tail -n +$((KEEP_RELEASES + 1)))
for dir in "${old[@]}"; do
  [ "$(readlink -f "$dir")" = "$current" ] || rm -rf "$dir"
done

echo
echo "installed the zKPI test from $(basename "$RELEASE")"
echo "  the reader's timer: $(systemctl list-timers "$READ_UNIT.timer" --no-pager --no-legend | head -1)"
echo "  the listing's timer: $(systemctl list-timers "$LIST_UNIT.timer" --no-pager --no-legend | head -1)"
for unit in $MAKER_UNIT $CHAIN_UNITS; do
  echo "  $unit: $(systemctl is-active "$unit.service" || true)"
done
for unit in $VAULT_UNITS; do
  if [ "$vaults_set" = 1 ]; then
    echo "  $unit: $(systemctl is-active "$unit.service" || true)"
  else
    echo "  $unit: waits for the vault program's address (docs/zkpi_devnet.md, section 19)"
  fi
done
[ -f "$CERT" ] || echo "next: once $SITE resolves, run $BASE/current/deploy/zkpi/host-tls-zkpi.sh <acme email>"
if [ "$missing" = 1 ]; then
  echo "next: put what is missing in $SECRETS (docs/zkpi_devnet.md), then run this again:"
  echo "  bash $BASE/current/deploy/zkpi/host-install-zkpi.sh"
else
  echo "next: $BASE/current/deploy/zkpi/host-check-zkpi.sh"
fi
