#!/usr/bin/env bash
# Deploys the zKPI test on Solana devnet to the shared host: the site of zkpi.whether.market,
# the reader's job and the services. Ben runs it, from the repository root, on a clean
# checkout that is pushed:
#
#   HOST=37.27.223.56 PYTHON=/path/to/the/venv/bin/python deploy/zkpi/deploy-zkpi.sh
#
# It first asks the host which release of this instance it runs, and stops unless this commit
# is that one or comes after it (deploy/release-guard.sh).
#
# Then it runs the reader's, the maker's, the services' and the pages' tests, builds twelve
# static Linux binaries (deploy/zkpi/build-linux.sh), puts the site together
# (deploy/zkpi/site.sh), packs them with this folder, the reader's code, the cards and the
# runbook, copies the pack to the host and runs deploy/zkpi/host-install-zkpi.sh there as
# root.
#
# It sends nothing to any chain and copies no key: the keys are Ben's to make and to put on
# the host (docs/zkpi_devnet.md). It is a product of its own beside the weather site and its
# perps services, and changes nothing of either: its own releases under /opt/whether-zkpi,
# its own state under /var/lib/whether-zkpi, its own files under /etc/whether-zkpi, its own
# units and its own nginx site.
set -euo pipefail

HOST="${HOST:?set HOST, for example HOST=37.27.223.56}"
SSH_USER="${SSH_USER:-root}"
PYTHON="${PYTHON:-python3}"
cd "$(git rev-parse --show-toplevel)"

command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
for tool in cargo rustup clang node ssh scp shasum file tar; do
  command -v "$tool" >/dev/null 2>&1 || { echo "$tool is not on the path: the deploy needs it"; exit 1; }
done
"$PYTHON" -c 'import pytest, yaml' 2>/dev/null \
  || { echo "$PYTHON has no pytest or no PyYAML: set PYTHON to the repository's own Python"; exit 1; }
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  echo "the checkout has uncommitted changes: commit them first"
  exit 1
fi
git fetch --quiet origin
branch="$(git rev-parse --abbrev-ref HEAD)"
if ! git branch -r --contains HEAD | grep -q .; then
  echo "HEAD is not on any branch at origin: push $branch first"
  exit 1
fi
# The host's release of this instance must be this commit or one before it, or this is
# another line of work than the one the host runs (deploy/release-guard.sh). To go back to an
# earlier commit on purpose, name the release it replaces: REPLACES=<that release>.
base=/opt/whether-zkpi
on_host="$(ssh "$SSH_USER@$HOST" "readlink $base/current 2>/dev/null || true")"
deploy/release-guard.sh "${on_host##*/}" "${REPLACES:-}"
# The services' tests run against the programs' SBF build. It must be built from this commit's
# sources: a stale build passed the tests once while the deploy's own code had moved on.
want="$(program/sources-hash.sh)"
have="$(cat program/target/deploy/sources.sha256 2>/dev/null || true)"
if [ ! -f program/target/deploy/whether_kpi.so ] || [ ! -f program/target/deploy/whether_vaults.so ] \
  || [ "$have" != "$want" ]; then
  sbf="${CARGO_BUILD_SBF:-$HOME/.local/share/whether-solana/bin/cargo-build-sbf}"
  if [ -x "$sbf" ] || command -v "$sbf" >/dev/null 2>&1; then
    echo "== the programs, built again from this commit's sources"
    CARGO_BUILD_SBF="$sbf" program/build-sbf.sh
  else
    echo "the programs are not built from this commit's sources, and the services' tests run"
    echo "against them. In program/ (cargo install solana-cargo-build-sbf --version 4.0.0 --locked):"
    echo "  CARGO_BUILD_SBF=\$HOME/.local/share/whether-solana/bin/cargo-build-sbf ./build-sbf.sh"
    exit 1
  fi
fi
commit="$(git rev-parse --short=12 HEAD)"
echo "== deploying the zKPI test of $commit ($branch) to $HOST"

echo "== tests"
"$PYTHON" -m pytest -q -p no:warnings tests/test_zkpi_*.py tests/test_deploy_zkpi.py \
  tests/test_release_guard.py < /dev/null
(cd maker && cargo test --locked --quiet)
(cd program && cargo test --locked --quiet -p whether-perps-services)
(cd program && cargo test --locked --quiet -p whether-kpi-tests)
(cd program && cargo test --locked --quiet -p whether-vaults-tests)
node --test site/test/

stage="$(mktemp -d -t whether-zkpi.XXXXXX)"
archive="$stage.tar.gz"
trap 'rm -rf "$stage" "$archive"' EXIT
# The reader's code and its cards, this folder and the documents the units name.
git archive --format=tar --prefix="$commit/" HEAD \
  deploy/zkpi zkpi configs/zkpi tests/fixtures/zkpi/day1_readings.json \
  docs/zkpi_devnet.md docs/zkpi_services.md docs/zkpi_cards.md docs/zkpi_day1_markets.md \
  | tar -x -C "$stage"
deploy/zkpi/build-linux.sh "$stage/$commit/bin"
# the pages as nginx serves them, from this commit's site/
deploy/zkpi/site.sh "$stage/$commit/site"
(cd "$stage/$commit" && shasum -a 256 bin/* > SHA256SUMS)

echo "== pack"
# without the Mac's own file attributes, which the host's tar would only warn about
COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata -czf "$archive" -C "$stage" "$commit"

echo "== copy and install"
remote="$base/incoming-$commit.tar.gz"
ssh "$SSH_USER@$HOST" "install -d -m 0755 $base $base/releases"
scp -q "$archive" "$SSH_USER@$HOST:$remote"
ssh "$SSH_USER@$HOST" "set -e
  rm -rf $base/releases/$commit
  tar -xzf $remote -C $base/releases
  rm -f $remote
  cd $base/releases/$commit
  sha256sum -c --quiet SHA256SUMS
  bash $base/releases/$commit/deploy/zkpi/host-install-zkpi.sh"
echo "== deployed the zKPI test of $commit"
