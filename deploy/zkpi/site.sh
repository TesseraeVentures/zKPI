#!/usr/bin/env bash
# The zKPI site's pages, put together as zkpi.whether.market serves them:
#
#   /              the board of the three indices and the weekly binary (site/zkpi)
#   /options/      the chains of options (site/zkpi/options)
#   /strategies/   the vaults (site/zkpi/strategies)
#   /portfolio/    what one address holds across the test (site/zkpi/portfolio)
#   /perps/        the perp terminal's own scripts and styles (site/perps), under the page
#                  that words it for these markets (site/zkpi/perps/index.html)
#   /assets/       the site's stylesheet and fonts
#
#   deploy/zkpi/site.sh DEST
#
# DEST is a folder that is not there yet, or is empty. The deploy runs this on the release it
# packs, and program/run-zkpi-demo.sh on this machine, so the pages tried here are the ones a
# host is given. It copies files of this repository and reads nothing else.
set -euo pipefail

dest="${1:?name the folder to put the site in}"
src="$(cd "$(dirname "$0")/../.." && pwd)/site"
if [ -e "$dest" ] && [ -n "$(ls -A "$dest")" ]; then
  echo "$dest is not empty: name a new folder"
  exit 1
fi
install -d -m 0755 "$dest" "$dest/start" "$dest/protocols" "$dest/private" "$dest/makers" "$dest/docs" "$dest/options" "$dest/strategies" "$dest/portfolio" "$dest/perps" "$dest/assets/fonts"
for file in index.html app.js model.js day1-model.js shell.js wallet-connect.js verify-model.js zkpi.css; do
  install -m 0644 "$src/zkpi/$file" "$dest/$file"
done
# the start onboarding page, which takes the board's model and styles from the folder above it
for file in index.html app.js model.js start.css; do
  install -m 0644 "$src/zkpi/start/$file" "$dest/start/$file"
done
# the top-30 protocol revenue board, which takes the board's model and styles from the folder above it
for file in index.html app.js model.js protocols.css; do
  install -m 0644 "$src/zkpi/protocols/$file" "$dest/protocols/$file"
done
# the Privacy Ring page, which connects to /ring/api/ and /ring/wallet/
for file in index.html app.js model.js private.css; do
  install -m 0644 "$src/zkpi/private/$file" "$dest/private/$file"
done
# the Maker Desk page (/makers/)
for file in index.html app.js model.js makers.css; do
  install -m 0644 "$src/zkpi/makers/$file" "$dest/makers/$file"
done
# the Developer & Market Maker API reference (/docs/) and OpenAPI 3.1 spec
install -m 0644 "$src/zkpi/docs/index.html" "$dest/docs/index.html"
install -m 0644 "$src/../docs/api/openapi.yaml" "$dest/docs/openapi.yaml"
install -m 0644 "$src/../docs/MARKET_MAKER_AND_API_SPEC.md" "$dest/docs/spec.md"
# the options page, which takes the board's model and styles from the folder above it
for file in index.html app.js model.js options.css; do
  install -m 0644 "$src/zkpi/options/$file" "$dest/options/$file"
done
# the vaults' page, which takes the board's model and styles from the folder above it
for file in index.html app.js model.js strategies.css; do
  install -m 0644 "$src/zkpi/strategies/$file" "$dest/strategies/$file"
done
# the portfolio, which takes its figures' words from the vaults' model and its styles too
for file in index.html app.js model.js; do
  install -m 0644 "$src/zkpi/portfolio/$file" "$dest/portfolio/$file"
done
install -m 0644 "$src/zkpi/perps/index.html" "$dest/perps/index.html"
# what the terminal's page loads, and what those import
for file in app.js model.js wallet.js perps.css; do
  install -m 0644 "$src/perps/$file" "$dest/perps/$file"
done
install -m 0644 "$src/assets/style.css" "$dest/assets/style.css"
for file in archivo.woff2 archivo-italic.woff2 jetbrains-mono.woff2 OFL-Archivo.txt OFL-JetBrainsMono.txt; do
  install -m 0644 "$src/assets/fonts/$file" "$dest/assets/fonts/$file"
done
install -m 0644 "$src/favicon.svg" "$src/robots.txt" "$dest/"
echo "the zKPI site is in $dest"
