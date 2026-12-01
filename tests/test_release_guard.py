"""deploy/release-guard.sh: a deploy goes on only from the commit the host runs or one after
it, and both deploys ask the host and run the guard before they test, build or copy.

The guard is run here on a small repository with two lines of work. The deploy scripts are
read as text: running them would be a deploy."""

import re
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent
DEPLOY = ROOT / "deploy"
GUARD = DEPLOY / "release-guard.sh"


@pytest.fixture()
def lines(tmp_path):
    """A repository with two lines of work that part after their first commit, as the perps
    line and the site's line do: `perps` has two commits of its own and `site` has one.
    Gives each commit's name as a release is named, and the guard run on a checkout of a line."""
    repo = tmp_path / "repo"
    repo.mkdir()

    def git(*words: str) -> str:
        done = subprocess.run(
            ["git", "-c", "user.name=test", "-c", "user.email=test@example.invalid", *words],
            cwd=repo, capture_output=True, text=True, check=True)
        return done.stdout.strip()

    def commit(message: str) -> str:
        git("commit", "-q", "--allow-empty", "-m", message)
        return git("rev-parse", "--short=12", "HEAD")

    git("init", "-q", "-b", "perps")
    names = {"shared": commit("what both lines began from")}
    names["perps-1"] = commit("the perps line's services")
    names["perps-2"] = commit("the perps line's next change")
    git("checkout", "-q", "-b", "site", names["shared"])
    names["site-1"] = commit("the site's change")

    def guard(line: str, release: str, replaces: str = "") -> tuple[int, str]:
        git("checkout", "-q", line)
        done = subprocess.run(["bash", str(GUARD), release, replaces],
                              cwd=repo, capture_output=True, text=True, timeout=30)
        return done.returncode, done.stdout + done.stderr

    return names, guard


def test_the_deploy_goes_on_from_the_hosts_release_or_a_commit_after_it(lines):
    names, guard = lines
    assert guard("perps", names["perps-2"])[0] == 0       # the same commit, deployed again
    assert guard("perps", names["perps-1"])[0] == 0       # the line's next commit
    assert guard("perps", names["shared"])[0] == 0
    code, said = guard("perps", "")                       # a host with no release yet
    assert code == 0 and "no release yet" in said


def test_the_deploy_stops_on_another_line_than_the_one_the_host_runs(lines):
    """On 28 November 2026 the perps deploy was run from the site's checkout. Its tests
    passed, since they test that branch's own older services, and it replaced the host's."""
    names, guard = lines
    code, said = guard("site", names["perps-2"])
    assert code == 1
    assert names["perps-2"] in said and names["site-1"] in said
    assert "That release is on: perps" in said            # where to deploy from instead
    assert f"REPLACES={names['perps-2']}" in said         # and how to go back on purpose
    assert guard("site", names["perps-1"])[0] == 1
    # and the other way round: the perps line is not a commit after the site's
    code, said = guard("perps", names["site-1"])
    assert code == 1 and "That release is on: site" in said
    # an earlier commit of the host's own line would take it back, which is not asked for here
    code, said = guard("perps~1", names["perps-2"])
    assert code == 1 and f"REPLACES={names['perps-2']}" in said


def test_going_back_on_purpose_names_the_release_that_is_replaced(lines):
    names, guard = lines
    code, said = guard("site", names["perps-2"], names["perps-2"])
    assert code == 0 and "on purpose" in said
    # a name left over from another day, or one for a host with nothing on it, replaces nothing
    code, said = guard("site", names["perps-2"], names["perps-1"])
    assert code == 1 and "nothing is replaced" in said
    assert guard("perps", names["perps-2"], names["perps-1"])[0] == 1
    assert guard("site", "", names["perps-2"])[0] == 1


@pytest.mark.parametrize("release", ["0123456789ab", "abc", "current", "a1b2c3d4e5f6; touch ran",
                                     "$(touch ran)", "../../etc"])
def test_a_release_the_repository_does_not_know_stops_the_deploy(lines, release, tmp_path):
    _, guard = lines
    code, said = guard("perps", release)
    assert code == 1 and said.strip()
    assert not (tmp_path / "repo" / "ran").exists()       # the host's answer is never run


def test_the_guard_reads_the_repository_and_reaches_nothing_else():
    assert subprocess.run(["bash", "-n", str(GUARD)]).returncode == 0
    assert GUARD.stat().st_mode & 0o111
    guard = GUARD.read_text()
    assert guard.startswith("#!/usr/bin/env bash") and "set -euo pipefail" in guard
    for word in ("ssh", "scp", "curl", "rm ", "git fetch", "git checkout", "eval"):
        assert not re.search(rf"^\s*[^#\n]*\b{re.escape(word)}", guard, re.M), word


def test_the_zkpi_deploy_asks_the_host_what_it_runs_before_it_tests_builds_or_copies():
    deploy = (DEPLOY / "zkpi" / "deploy-zkpi.sh").read_text()
    asks = 'on_host="$(ssh "$SSH_USER@$HOST" "readlink $base/current 2>/dev/null || true")"'
    guards = 'deploy/release-guard.sh "${on_host##*/}" "${REPLACES:-}"'
    assert deploy.count(asks) == 1 and deploy.count(guards) == 1
    assert deploy.count("base=/opt/whether-zkpi\n") == 1
    assert deploy.index("base=/opt/whether-zkpi\n") < deploy.index(asks)
    assert deploy.index("push $branch first") < deploy.index(asks) < deploy.index(guards)
    for step in ('echo "== tests"', 'deploy/zkpi/build-linux.sh "$stage', "git archive", "scp -q",
                 'host-install-zkpi.sh"'):
        assert deploy.index(guards) < deploy.index(step), step
    assert deploy.index('cd "$(git rev-parse --show-toplevel)"') < deploy.index(guards)
    assert "set -euo pipefail" in deploy
