#!/usr/bin/env bash
# The deploys' guard against putting another line of work over the one the host runs. Both
# deploy/deploy.sh (the site) and deploy/perps/deploy-perps.sh (the perps services) run it
# before they test or build.
#
#   deploy/release-guard.sh RELEASE [REPLACES]
#
# RELEASE is the commit of the release the host runs now: the name of the folder its `current`
# link points at, or nothing on a host that has no release yet. The deploy may go on (exit 0)
# when this checkout's commit is that one or comes after it. Otherwise this commit was not
# made from what the host runs, and the guard stops the deploy (exit 1) and says so.
#
# The site and the perps services are deployed from two branches, and each branch holds a
# copy of the other's deploy. On 28 November 2026 the perps deploy was run from the site's
# branch, whose copy of the perps services is an older one. It passed its own tests and
# replaced the host's services for 36 minutes: the publisher would not start and the ledger's
# files were gone.
#
# Going back to an earlier commit on purpose is said by naming the release it replaces, as
# REPLACES. A name that is not the host's release is refused, so a setting left over from
# another day replaces nothing.
#
# It reads the repository it is run in and writes nothing.
set -euo pipefail

release="${1-}"
replaces="${2-}"
head="$(git rev-parse --short=12 HEAD)"
branch="$(git rev-parse --abbrev-ref HEAD)"

if [ -z "$release" ]; then
  if [ -n "$replaces" ]; then
    echo "REPLACES names $replaces, and the host has no release to replace"
    exit 1
  fi
  echo "the host has no release yet"
  exit 0
fi
if [ -n "$replaces" ]; then
  if [ "$replaces" != "$release" ]; then
    echo "REPLACES names $replaces, and the host runs $release: nothing is replaced"
    exit 1
  fi
  echo "the host runs $release, replaced on purpose by $head ($branch)"
  exit 0
fi
case "$release" in
  *[!0-9a-f]*)
    echo "the host's release is named '$release', which is not a commit"
    exit 1 ;;
esac
if [ "${#release}" -lt 7 ] || ! git cat-file -e "$release^{commit}" 2>/dev/null; then
  echo "the host runs $release, a commit this repository does not have: fetch the branch it"
  echo "is on, and deploy from that line's checkout"
  exit 1
fi
if git merge-base --is-ancestor "$release" HEAD; then
  echo "the host runs $release, and $head ($branch) comes after it"
  exit 0
fi
echo "the host runs $release, and this commit, $head ($branch), does not come after it."
lines="$(git branch --all --contains "$release" --format='%(refname:short)' | tr '\n' ' ')"
[ -z "$lines" ] || echo "That release is on: $lines"
echo "Deploying from here would put this line's copy over what the host runs."
echo "Run the deploy from the checkout of the line the host runs. To go back to this commit"
echo "on purpose, name the release it replaces: REPLACES=$release"
exit 1
