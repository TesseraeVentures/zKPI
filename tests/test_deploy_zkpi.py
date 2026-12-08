"""deploy/zkpi: the units, the scripts, the nginx site and the runbook of the zKPI test on
Solana devnet, for zkpi.whether.market.

The units are read as text and held to the programs' own sources: an option a unit gives is
one the program takes. The scripts are parsed, and the two with logic of their own that can
run anywhere, the reader's job and the logging of the price file, are run. The instance is a
product of its own on the host, and nothing here may touch the weather site's or its perps
services' folders, units or nginx files."""

import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent
ZKPI = ROOT / "deploy" / "zkpi"
UNITS = ZKPI / "systemd"
NGINX = ZKPI / "nginx"
SERVICES = ROOT / "program" / "services"
RUNBOOK = ROOT / "docs" / "zkpi_devnet.md"
FIXTURES = ROOT / "tests" / "fixtures" / "zkpi"
BASE = "/opt/whether-zkpi"
CURRENT = f"{BASE}/current"
STATE = "/var/lib/whether-zkpi"
SECRETS = "/etc/whether-zkpi"
# the services that sign, the program each runs and the key it is handed
CHAIN = {
    "publisher": ("perps-publisher", "platform"),
    "link": ("perps-link", "house"),
    "keeper": ("perps-keeper", "keeper"),
    "relayer": ("perps-relayer", "relayer"),
    "attest": ("kpi-attest", "attestor"),
    "rfq": ("kpi-rfq", "rfq"),
    # The vaults' two: the crank with the keeper's key and the visitors' service with the
    # quote service's own. No key is added to the host for them.
    "vaults-keeper": ("vaults-keeper", "keeper"),
    "vaults-api": ("vaults-api", "rfq"),
}
# the two that wait for the vault program, which is deployed after the release that carries them
VAULTS = ["vaults-keeper", "vaults-api"]
KEYS = ["platform", "house", "keeper", "relayer", "attestor", "quoter", "rfq"]
BINARIES = ["maker", "perps-publisher", "perps-link", "perps-keeper", "perps-relayer", "perps-setup",
            "kpi-attest", "kpi-rfq", "kpi-setup", "vaults-keeper", "vaults-api", "vaults-setup"]
SCRIPTS = ["build-linux.sh", "collect-job.sh", "deploy-zkpi.sh", "host-check-zkpi.sh",
           "host-install-zkpi.sh", "host-setup-zkpi.sh", "host-tls-zkpi.sh", "push-data.sh",
           "read-job.sh", "site.sh"]
SETTINGS = ["WHETHER_RPC_URL", "WHETHER_RPC_URLS", "WHETHER_ZKPI_PERPS_PROGRAM",
            "WHETHER_ZKPI_KPI_PROGRAM", "WHETHER_ZKPI_KEEPER_TOKENS", "WHETHER_ZKPI_MAKER",
            "WHETHER_ZKPI_SLOT_MS", "WHETHER_ZKPI_VAULTS_PROGRAM"]


def unit(name: str) -> str:
    return (UNITS / f"whether-zkpi-{name}.service").read_text()


def exec_start(text: str) -> list[str]:
    lines = [line for line in text.splitlines() if line.startswith("ExecStart=")]
    assert len(lines) == 1
    return lines[0].removeprefix("ExecStart=").split()


def value(words: list[str], option: str) -> str:
    return words[words.index(option) + 1]


def found(pattern: str, text: str) -> str:
    """The first group of a pattern that must be in the text."""
    match = re.search(pattern, text, re.S)
    assert match, pattern
    return match.group(1)


def options_of(program: str) -> set[str]:
    """The options a service takes, from its source: the ones every service takes and its own."""
    cli = (SERVICES / "src" / "cli.rs").read_text()
    shared = found(r"CHAIN_OPTIONS: \[&str; 3\] = \[(.*?)\];", cli)
    source = (SERVICES / "src" / "bin" / f"{program}.rs").read_text()
    own = found(r"options\.extend\(\[(.*?)\]\);", source)
    switches = found(r"Args::parse\(\w+, &options, &\[(.*?)\]\)", source)
    return set(re.findall(r'"([a-z-]+)"', shared + own + switches))


def sandbox(text: str) -> list[str]:
    lines = text.split("[Service]")[1].split("[Install]")[0].splitlines()
    start = lines.index("NoNewPrivileges=yes")
    return [line for line in lines[start:] if line and not line.startswith("InaccessiblePaths=")]


def files() -> list[Path]:
    # what a release holds: Python's cache of log_prices.py is left by a test run and is not in one
    return sorted(path for path in ZKPI.rglob("*") if path.is_file() and "__pycache__" not in path.parts)


def test_the_files_checked_are_a_releases_and_not_pythons_cache(tmp_path, monkeypatch):
    cache = tmp_path / "__pycache__"
    cache.mkdir()
    (cache / "log_prices.cpython-314.pyc").write_bytes(b"+\x0e\r\n\x00\xc7\x12")
    (tmp_path / "read-job.sh").write_text("#!/bin/bash\n")
    monkeypatch.setattr(sys.modules[__name__], "ZKPI", tmp_path)
    assert [path.name for path in files()] == ["read-job.sh"]


def blocks(text: str) -> list[str]:
    """The code blocks of a document, each as its text."""
    return [block.strip("\n") for block in re.findall(r"^```\n(.*?)^```$", text, re.S | re.M)]


# ─── the units ───────────────────────────────────────────────────────────────


def test_the_units_are_these_and_the_install_and_the_check_know_each():
    names = sorted(path.name for path in UNITS.iterdir())
    services = ["attest", "collect", "keeper", "link", "list", "maker", "publisher", "read",
                "relayer", "rfq", "ring-prover", "ring-venue", "vaults-api", "vaults-keeper"]
    assert names == sorted([f"whether-zkpi-{name}.service" for name in services]
                           + ["whether-zkpi-collect.timer", "whether-zkpi-read.timer",
                              "whether-zkpi-list.timer"])
    install = (ZKPI / "host-install-zkpi.sh").read_text()
    check = (ZKPI / "host-check-zkpi.sh").read_text()
    for name in services:
        assert f"whether-zkpi-{name}" in install, name
        assert f"whether-zkpi-{name}" in check, name
        text = unit(name)
        assert "devnet" in text.split("[Unit]")[0]            # the header says what it is
        assert "Description=Whether zKPI, devnet test:" in text
        assert f"Documentation=file://{CURRENT}/docs/zkpi_devnet.md" in text
    for name in ("maker", *CHAIN, "ring-prover", "ring-venue"):
        assert "WantedBy=multi-user.target" in unit(name) and "Restart=always" in unit(name)
    # the timer jobs run once on their timers and are not started with the host themselves
    for name in ("collect", "read", "list"):
        assert "Type=oneshot" in unit(name) and "[Install]" not in unit(name)
        timer = (UNITS / f"whether-zkpi-{name}.timer").read_text()
        assert "WantedBy=timers.target" in timer and "Persistent=true" in timer


@pytest.mark.parametrize("name", list(CHAIN))
def test_a_unit_gives_its_program_only_options_it_takes(name):
    program, key = CHAIN[name]
    words = exec_start(unit(name))
    assert words[0] == f"{CURRENT}/bin/{program}"
    given = {word.removeprefix("--") for word in words[1:] if word.startswith("--")}
    assert given <= options_of(program), given - options_of(program)
    # every option has its value: none is followed by another option or by nothing
    for at, word in enumerate(words[1:], start=1):
        if word.startswith("--"):
            assert at + 1 < len(words) and not words[at + 1].startswith("--"), word
    assert value(words, "--network") == "devnet"
    which = {"perps": "PERPS", "kpi": "KPI", "vaults": "VAULTS"}[program.split("-")[0]]
    assert value(words, "--program") == f"${{WHETHER_ZKPI_{which}_PROGRAM}}"
    assert value(words, "--keypair") == f"%d/{key}"


def test_the_listing_is_the_set_up_programs_own_step_with_the_platforms_key():
    words = exec_start(unit("list"))
    assert words[:2] == [f"{CURRENT}/bin/kpi-setup", "list-contracts"]
    given = {word.removeprefix("--") for word in words[2:] if word.startswith("--")}
    assert given == {"network", "program", "keypair", "file", "slot-ms"}
    assert given <= options_of("kpi-setup")
    source = (SERVICES / "src" / "bin" / "kpi-setup.rs").read_text()
    assert '"list-contracts" =>' in source
    assert value(words, "--network") == "devnet"
    assert value(words, "--program") == "${WHETHER_ZKPI_KPI_PROGRAM}"
    assert value(words, "--keypair") == "%d/platform"
    assert value(words, "--file") == f"{STATE}/reports/onchain.json"
    # the slot's length is the one Ben measured, from the settings, and never a guess
    assert value(words, "--slot-ms") == "${WHETHER_ZKPI_SLOT_MS}"
    text = unit("list")
    assert f"LoadCredential=platform:{SECRETS}/platform.json" in text
    for needed in (f"{SECRETS}/platform.json", f"{SECRETS}/zkpi.env", f"{STATE}/reports/onchain.json"):
        assert f"ConditionPathExists={needed}" in text
    # a listing that is there already is passed over, so a pass every three hours lists once
    library = (SERVICES / "src" / "kpi.rs").read_text()
    listing = library[library.index("pub fn list_contracts("):]
    assert "if held.contract(&address).is_some() {\n            continue;" in listing
    # half an hour after the reader's job, whose file it reads
    assert "OnCalendar=*-*-* 00/3:10:00 UTC" in (UNITS / "whether-zkpi-read.timer").read_text()
    assert "OnCalendar=*-*-* 00/3:40:00 UTC" in (UNITS / "whether-zkpi-list.timer").read_text()


@pytest.mark.parametrize("name", [*CHAIN, "list"])
def test_a_key_reaches_a_unit_as_a_credential_and_no_other_way(name):
    text = unit(name)
    handed = re.findall(r"LoadCredential=(\S+?):(\S+)", text)
    expected = {
        "publisher": [("platform", "platform.json"), ("numbers", "numbers.json")],
        "rfq": [("rfq", "rfq.json"), ("quoter", "quoter.json")],
        "list": [("platform", "platform.json")],
    }.get(name, [(CHAIN.get(name, ("", ""))[1], f"{CHAIN.get(name, ('', ''))[1]}.json")])
    assert handed == [(credential, f"{SECRETS}/{file}") for credential, file in expected]
    for _, file in expected:
        assert f"ConditionPathExists={SECRETS}/{file}" in text
    assert f"ConditionPathExists={SECRETS}/zkpi.env" in text
    assert f"EnvironmentFile={SECRETS}/zkpi.env" in text
    assert "User=whether-zkpi-chain" in text and "Group=whether-zkpi-chain" in text
    # no unit is handed a key that is not its own
    mine = {file.removesuffix(".json") for _, file in expected}
    for other in set(KEYS) - mine:
        assert f"{other}.json" not in text, other
    # The folder the keys are in is hidden from the process itself, and so is everything of
    # the other products on the host, and the reader's and the maker's own folders.
    hidden = text.split("InaccessiblePaths=")[1].split("\n")[0].split()
    for path in (SECRETS, "/etc/whether-weather", "/opt/whether-weather", "/var/lib/whether-weather",
                 "/etc/letsencrypt", "/root", f"{STATE}/data", f"{STATE}/maker", f"{STATE}/events"):
        assert f"-{path}" in hidden, path
    # the program takes a credential's file for what it is
    assert "CREDENTIALS_DIRECTORY" in (SERVICES / "src" / "keys.rs").read_text()


def test_the_vaults_two_services_wait_for_the_vault_programs_address():
    """A release that carries the vaults is deployed before the vault program is, and must
    change nothing on the host until its address is written."""
    for name in VAULTS:
        text = unit(name)
        lines = text.split("[Service]")[1].splitlines()
        # passed over, and not failed, while the settings name no vault program: the test
        # fails on an empty address and on none at all, before the program is ever started
        condition = 'ExecCondition=/usr/bin/test "${WHETHER_ZKPI_VAULTS_PROGRAM}" != ""'
        assert lines.count(condition) == 1, name
        start = next(at for at, line in enumerate(lines) if line.startswith("ExecStart="))
        assert lines.index(condition) < start
        assert "does not start until Ben has deployed the vault program" in text.split("[Unit]")[0]
    # no other unit of the instance reads that setting, so none of the live ones waits on it
    for path in sorted(UNITS.glob("*.service")):
        named = path.stem.removeprefix("whether-zkpi-")
        assert ("WHETHER_ZKPI_VAULTS_PROGRAM" in path.read_text()) == (named in VAULTS), named
        assert ("ExecCondition=" in path.read_text()) == (named in VAULTS), named
    # the install asks for the address of no one: it says the two wait, and goes on
    install = (ZKPI / "host-install-zkpi.sh").read_text()
    required = found(r"for name in (WHETHER_ZKPI_PERPS_PROGRAM [A-Z_ ]+); do", install).split()
    assert "WHETHER_ZKPI_VAULTS_PROGRAM" not in required
    assert 'grep -Eq "^WHETHER_ZKPI_VAULTS_PROGRAM=.+" "$SECRETS/zkpi.env"' in install
    waits = install[install.index("vaults_set=0"):install.index('[ -s "$STATE/reports/calibration.json" ]')]
    assert "missing=1" not in waits and "the vaults' two services wait for it" in waits
    assert 'VAULT_UNITS="whether-zkpi-vaults-keeper whether-zkpi-vaults-api"' in install
    # it starts neither while the address is not there
    starts = install[install.index("for unit in $VAULT_UNITS; do\n  [ \"$vaults_set\" = 1 ] || continue"):]
    assert starts.index('[ "$vaults_set" = 1 ] || continue') < starts.index('systemctl restart "$unit.service"')
    assert install.count('systemctl restart "$unit.service"') == 3
    # and the check does not fail for it: it says the vaults are not set up
    check = (ZKPI / "host-check-zkpi.sh").read_text()
    assert 'VAULT_UNITS="whether-zkpi-vaults-keeper whether-zkpi-vaults-api"' in check
    assert 'UNITS="whether-zkpi-maker ' in check and "vaults" not in found(r'\nUNITS="([^"]+)"', check)
    unset = check[check.index('if [ -z "$(setting WHETHER_ZKPI_VAULTS_PROGRAM)" ]; then'):]
    unset, once_set = unset[:unset.index("\nelse\n")], unset[unset.index("\nelse\n"):unset.index("\nfi\n")]
    assert "fail=1" not in unset and "not set up" in unset
    # once it is set, both must run, the program is read, and the service answers on the
    # host and through the site
    assert '[ "$state" = active ] || fail=1' in once_set
    assert "shown vaults-setup WHETHER_ZKPI_VAULTS_PROGRAM || fail=1" in once_set
    assert "http://127.0.0.1:3199/vaults/api/health" in once_set
    assert 'for where in http://127.0.0.1:3199 "https://$SITE"; do' in once_set
    assert 'if command == "show" {' in (SERVICES / "src" / "bin" / "vaults-setup.rs").read_text()
    example = (ZKPI / "zkpi.env.example").read_text()
    assert "WHETHER_ZKPI_VAULTS_PROGRAM=\n" in example and "are passed over when they are started" in example


def test_the_vaults_crank_trades_within_two_hours_and_the_visitors_service_has_its_limits():
    keeper, api = exec_start(unit("vaults-keeper")), exec_start(unit("vaults-api"))
    # a moment chosen at random within two hours of a settlement (docs/zkpi_stage2.md, 6.2)
    assert int(value(keeper, "--window-secs")) == 7200
    library = (SERVICES / "src" / "vaults.rs").read_text()
    assert "pub const WINDOW_SECS: u64 = 7_200;" in library
    stage2 = (ROOT / "docs" / "zkpi_stage2.md").read_text()
    assert "inside two hours of the settlement" in stage2
    # sparing of the RPC, at the pace of the perps' keeper beside it
    assert (value(keeper, "--every-secs"), value(keeper, "--quiet-secs")) == ("10", "60")
    theirs = exec_start(unit("keeper"))
    assert (value(theirs, "--every-secs"), value(theirs, "--quiet-secs")) == ("10", "60")
    # the visitors' service names the markets from the platform's registry, which it only reads
    assert value(api, "--registry") == f"{STATE}/platform/registry.json"
    assert value(api, "--registry") == value(exec_start(unit("relayer")), "--registry")
    # the paper trading limits of the two services beside it, and a bound on the rent it pays
    assert int(value(api, "--requests-per-minute")) == int(value(exec_start(unit("rfq")), "--quotes-per-minute"))
    assert int(value(api, "--holdings-per-hour")) == 60
    assert int(value(api, "--hold-secs")) == int(value(exec_start(unit("rfq")), "--hold-secs"))
    # neither is handed a key of its own: the plan's question 6 gives the crank the keeper's
    assert "The keeper's key that is on\n   the host already, and no new key." in stage2
    assert sorted(KEYS) == sorted({key for _, key in CHAIN.values()} | {"quoter"})


def test_the_quote_service_is_handed_its_two_keys_and_nothing_of_the_houses_money():
    words = exec_start(unit("rfq"))
    assert value(words, "--quoter") == "%d/quoter"
    assert value(words, "--maker") == "${WHETHER_ZKPI_MAKER}"
    assert value(words, "--file") == f"{STATE}/reports/onchain.json"
    # the pages are answered from one look at the chain for a while (docs/zkpi_services.md)
    assert int(value(words, "--hold-secs")) == 20
    # the house's own key, which moves its pool, is the link's alone
    assert "house.json" not in unit("rfq") and "house.json" in unit("link")
    assert "house.json" not in unit("attest")
    assert value(exec_start(unit("attest")), "--file") == f"{STATE}/reports/onchain.json"


def test_the_two_services_a_browser_talks_to_listen_on_the_loopback_address():
    relayer, rfq = exec_start(unit("relayer")), exec_start(unit("rfq"))
    assert value(relayer, "--listen") == "127.0.0.1:3196"
    assert value(relayer, "--prefix") == "/perps"
    assert value(rfq, "--listen") == "127.0.0.1:3197"
    # the quote service's addresses begin at /api, and nginx serves the pages: neither serves a file
    assert "--prefix" not in rfq and "--site" not in rfq and "--site" not in relayer
    # the vaults' service is the third, at /vaults/api, and serves no file either
    vaults = exec_start(unit("vaults-api"))
    assert value(vaults, "--listen") == "127.0.0.1:3199"
    assert value(vaults, "--prefix") == "/vaults" and "--site" not in vaults
    # nothing else of this instance listens, and no other service of the host has these ports
    for name in ("publisher", "link", "keeper", "attest", "maker", "read", "list", "vaults-keeper"):
        assert "--listen" not in unit(name), name
    for other in sorted((ROOT / "deploy").rglob("*")):
        if other.is_file() and ZKPI not in other.parents:
            for port in ("3196", "3197", "3199"):
                assert f"127.0.0.1:{port}" not in other.read_text(), (other.name, port)
    # the local demo's front, which stands in for nginx, has the same three, and its own
    # address is none of them
    demo = (ROOT / "program" / "run-zkpi-demo.sh").read_text()
    assert "ZKPI_DEMO_RELAYER_PORT:-3196" in demo and "ZKPI_DEMO_RFQ_PORT:-3197" in demo
    assert "ZKPI_DEMO_VAULTS_PORT:-3199" in demo and "ZKPI_FRONT_PORT:-3198" in demo


def test_the_relayer_and_the_perps_services_read_the_zkpi_price_file():
    prices = f"{STATE}/reports/fair_values.json"
    registry = f"{STATE}/platform/registry.json"
    for name in ("publisher", "link", "relayer"):
        words = exec_start(unit(name))
        assert value(words, "--prices") == prices, name
        assert value(words, "--registry") == registry, name
    assert value(exec_start(unit("relayer")), "--maker") == "${WHETHER_ZKPI_MAKER}"
    assert value(exec_start(unit("publisher")), "--numbers") == "%d/numbers"
    assert value(exec_start(unit("keeper")), "--tokens") == "${WHETHER_ZKPI_KEEPER_TOKENS}"
    # each writes only what is its own, and the keeper, the relayer and the kpi services nothing
    assert f"ReadWritePaths={STATE}/platform\n" in unit("publisher")
    assert f"ReadWritePaths={STATE}/outbox {STATE}/chain {STATE}/link\n" in unit("link")
    for name in ("keeper", "relayer", "attest", "rfq", "list", *VAULTS):
        assert "ReadWritePaths=" not in unit(name), name
    # three markets, so a visitor's rent is paid for three and no more
    assert value(exec_start(unit("relayer")), "--max-positions") == "3"
    # The limits are set for paper trading, which Ben asked for on 28 November 2026. A gift is
    # the margin of 25 lots at the numbers' 10.00 a move and 20 moves a lot, and an hour of
    # gifts at the most is well inside the stock the runbook gives the relayer.
    relayer = exec_start(unit("relayer"))
    gift, wait, hourly = (int(value(relayer, name)) for name in
                          ("--faucet-tokens", "--faucet-every-secs", "--faucet-hourly"))
    numbers = json.loads((ZKPI / "numbers.example.json").read_text())
    a_lot = numbers["move_value"] * numbers["margins"]["default"][0]
    assert (gift, wait, hourly) == (5000, 600, 120) and gift == 25 * a_lot
    assert int(value(relayer, "--relays-per-minute")) == 120
    assert int(value(exec_start(unit("rfq")), "--quotes-per-minute")) == 120
    # the quote service is told the cluster's slot, so the page's countdown is the chain's
    assert value(exec_start(unit("rfq")), "--slot-ms") == "${WHETHER_ZKPI_SLOT_MS}"
    runbook = (ROOT / "docs" / "zkpi_devnet.md").read_text()
    stock = int(found(r"spl-token mint \$MINT (\d+) \$RELAYER_TOKENS", runbook))
    house = int(found(r"spl-token mint \$MINT (\d+) \$HOUSE_TOKENS", runbook))
    pools = [int(amount) for amount in re.findall(r"fund-pool [^\n]*--amount (\d+)", runbook)]
    assert stock == 5_000_000 and stock >= 8 * gift * hourly
    assert pools == [500_000, 100_000] and house == 700_000 and sum(pools) <= house
    # a quote names 500 units at most, which a gift pays for whatever the price
    assert json.loads((FIXTURES / "onchain.json").read_bytes())["quote"]["units"] * 1 <= gift
    assert '"give enough limits for users to be able to properly papertrade\n  the markets"' in runbook
    assert "once we are running a\n  working market" in runbook
    rows = json.loads((FIXTURES / "fair_values.json").read_bytes())["rows"]
    assert len(rows) == 3


def test_the_units_that_sign_share_one_sandbox():
    boxes = [sandbox(unit(name)) for name in (*CHAIN, "list")]
    assert all(box == boxes[0] for box in boxes)
    for line in ("ProtectSystem=strict", "CapabilityBoundingSet=", "SystemCallFilter=@system-service",
                 "RestrictAddressFamilies=AF_INET AF_INET6", "PrivateTmp=yes", "ProtectHome=yes"):
        assert line in boxes[0]
    for name in (*CHAIN, "list", "maker"):
        assert "MemoryDenyWriteExecute=yes" in unit(name), name


def test_the_maker_holds_no_key_and_reaches_no_network():
    text = unit("maker")
    words = exec_start(text)
    assert words[:2] == [f"{CURRENT}/bin/maker", "run"]
    usage = (ROOT / "maker" / "maker-cli" / "src" / "main.rs").read_text()
    run_usage = usage[usage.index("maker run --dir DIR"):usage.index("maker replay --dir DIR")]
    for word in words[2:]:
        if word.startswith("--"):
            assert word in run_usage, word
    assert value(words, "--dir") == f"{STATE}/maker"
    # its inbox is the log the reader's job keeps the price file in
    assert value(words, "--inbox") == f"{STATE}/events"
    assert value(words, "--chain-outbox") == f"{STATE}/outbox"
    assert value(words, "--chain-inbox") == f"{STATE}/chain"
    assert value(words, "--network") == "solana-devnet"
    assert "--listen" not in words and "--settings" not in words
    assert "IPAddressDeny=any" in text
    for absent in ("LoadCredential", "EnvironmentFile", ".json"):
        assert absent not in text.split("[Unit]")[1], absent
    assert "User=whether-zkpi\n" in text and "SupplementaryGroups=whether-zkpi-chain" in text
    assert f"ReadWritePaths={STATE}/maker {STATE}/outbox\n" in text
    assert f"-{SECRETS} " in text.split("InaccessiblePaths=")[1]
    # the link reads the outbox the maker writes, and writes the log the maker reads
    link = exec_start(unit("link"))
    assert value(link, "--outbox") == f"{STATE}/outbox" and value(link, "--log") == f"{STATE}/chain"


def test_the_reader_holds_no_key_and_reads_solanas_public_rpc():
    text = unit("read")
    assert exec_start(text) == [f"{CURRENT}/deploy/zkpi/read-job.sh"]
    assert f"WorkingDirectory={CURRENT}\n" in text
    assert f"Environment=ZKPI_HOME={STATE}" in text
    assert f"Environment=PYTHON={BASE}/venv/bin/python" in text
    # optional root-owned mainnet RPC override (e.g. OrbitFlare); still holds no key
    assert f"EnvironmentFile=-{SECRETS}/rpc.env" in text
    cli = (ROOT / "zkpi" / "cli.py").read_text()
    assert 'os.environ.get("ZKPI_MAINNET_RPC") or PUBLIC_RPC' in cli
    for absent in ("LoadCredential", "WHETHER_RPC_URL", "zkpi.env"):
        assert absent not in text, absent
    assert "User=whether-zkpi\n" in text
    assert f"-{SECRETS} " in text.split("InaccessiblePaths=")[1]
    # It writes its own four folders and its lock. What it writes is read by nginx and by the
    # chain services: `python -m zkpi publish` leaves a file's mode to the umask.
    assert (f"ReadWritePaths={STATE}/data {STATE}/reports {STATE}/public {STATE}/events "
            f"{STATE}/.job.lock\n") in text
    assert "UMask=0022" in text
    install = (ZKPI / "host-install-zkpi.sh").read_text()
    assert 'install -d -m 2750 -o "$JOB_USER" -g "$CHAIN_USER" "$STATE/reports"' in install
    assert 'install -d -m 0755 -o "$JOB_USER" -g "$JOB_USER" "$STATE/public"' in install
    # every three hours, as the plan measured the reader at (36 requests a day)
    assert "every three hours" in (UNITS / "whether-zkpi-read.timer").read_text()
    assert "three-hour timer" in (ROOT / "docs" / "zkpi_plan.md").read_text()


def test_every_setting_a_unit_reads_is_in_the_example_and_none_is_filled_in():
    example = (ZKPI / "zkpi.env.example").read_text()
    names = re.findall(r"^([A-Z_]+)=(.*)$", example, re.M)
    assert [name for name, _ in names] == SETTINGS
    assert all(given == "" for _, given in names)                       # nothing filled in
    read = set()
    for path in sorted(UNITS.glob("*.service")):
        read |= set(re.findall(r"\$\{([A-Z_]+)\}", path.read_text()))
    assert read == set(SETTINGS) - {"WHETHER_RPC_URL", "WHETHER_RPC_URLS"}
    rpc = (SERVICES / "src" / "rpc.rs").read_text()
    assert '"WHETHER_RPC_URL"' in rpc and '"WHETHER_RPC_URLS"' in rpc
    install = (ZKPI / "host-install-zkpi.sh").read_text()
    for name in SETTINGS:
        assert name in install or name.startswith("WHETHER_RPC_URL"), name
    assert 'grep -Eq "^WHETHER_RPC_URLS?=.+"' in install
    # the example names Solana's public devnet RPC and no hosted one
    assert "https://api.devnet.solana.com" in example and "helius" not in example.lower()


# ─── nginx ───────────────────────────────────────────────────────────────────


def test_nginx_serves_the_site_and_routes_the_two_services():
    site = (NGINX / "zkpi.whether.market.conf").read_text()
    assert site.count("server_name zkpi.whether.market;") == 1
    assert f"root {CURRENT}/site;" in site
    locations = re.findall(r"^    location (.+?) \{", site, re.M)
    assert locations == ["~ /\\.", "~ \\.part$", "/api/", "= /perps", "= /perps/api/stream", "/perps/api/", "/vaults/api/",
                         "/ring/", "@zkpi_service_down", "/data/", "/assets/fonts/", "= /",
                         "= /markets", "= /markets/",
                         "= /perps/", "= /options", "= /options/", "= /strategies", "= /strategies/",
                         "= /portfolio", "= /portfolio/", "= /start", "= /start/",
                         "= /protocols", "= /protocols/", "= /private", "= /private/",
                         "= /makers", "= /makers/", "= /docs", "= /docs/", "/"]

    def location(name: str) -> str:
        start = site.index(f"    location {name} {{")
        return site[start:site.index("\n    }\n", start)]

    api, stream, perps, vaults, ring = (
        location("/api/"), location("= /perps/api/stream"), location("/perps/api/"), location("/vaults/api/"), location("/ring/"))
    assert "proxy_pass http://127.0.0.1:3197;" in api and "proxy_pass http://127.0.0.1:3196;" in perps
    assert "proxy_pass http://127.0.0.1:3196;" in stream and 'proxy_set_header Upgrade $http_upgrade;' in stream
    assert "proxy_pass http://127.0.0.1:3199;" in vaults and "proxy_pass http://127.0.0.1:3198;" in ring
    assert site.count("proxy_pass ") == 5
    for routed in (api, perps, vaults):
        assert "limit_req zone=zkpi_trade" in routed
        assert "limit_except GET POST { deny all; }" in routed
        assert 'proxy_set_header X-Forwarded-For "";' in routed       # no visitor's address goes on
        assert "include snippets/whether-zkpi-headers.conf;" in routed
        assert 'add_header Cache-Control "no-store" always;' in routed
        assert "error_page 502 503 504 = @zkpi_service_down;" in routed
    # an entry is sent to the chain and waited for before it is answered, and so is a
    # visitor's request of a vault
    assert "proxy_read_timeout 60s;" in api and "proxy_read_timeout 60s;" in vaults
    # each of the two pages is its own index, and its folder's name alone goes to it
    for page in ("strategies", "portfolio"):
        assert f"return 308 /{page}/;" in location(f"= /{page}")
        assert f"try_files /{page}/index.html =404;" in location(f"= /{page}/")
        assert "limit_except GET { deny all; }" in location(f"= /{page}/")
    # the three services' requests fit one body
    # a request's body fits what the services read, and the local demo's front allows the same
    largest = int(found(r"MAX_BODY: usize = (\d+) \* 1024;",
                        (ROOT / "maker" / "maker-run" / "src" / "http.rs").read_text()))
    assert int(found(r"client_max_body_size (\d+)k;", api)) == largest
    assert int(found(r"client_max_body_size (\d+)k;", vaults)) == largest
    front = (ROOT / "program" / "demo-front-zkpi.py").read_text()
    assert f"MAX_BODY = {largest} * 1024" in front
    # the local demo's front routes the same three and sends a folder's name to its page
    for prefix, service in (("/api/", "rfq"), ("/perps/api/", "relayer"), ("/vaults/api/", "vaults")):
        assert f'if path.startswith("{prefix}"):\n        return "{service}"' in front
    assert 'elif path in ("/perps", "/options", "/strategies", "/portfolio"):' in front
    # the page's data is the folder the reader's job publishes to, and only read
    data = location("/data/")
    assert f"alias {STATE}/public/;" in data and "limit_except GET { deny all; }" in data
    # Every answer carries the headers, and none is kept: Cloudflare rewrote `no-cache` on a
    # script to four hours once.
    assert site.count("include snippets/whether-zkpi-headers.conf;") == site.count("add_header Cache-Control") + 1
    assert '"no-cache"' not in site
    # unlisted, and reached only through Cloudflare
    assert "if ($zkpi_via_cloudflare = 0) { return 444; }" in site
    headers = (NGINX / "whether-zkpi-headers.conf").read_text()
    assert 'add_header X-Robots-Tag "noindex, nofollow" always;' in headers
    assert "script-src 'self' 'wasm-unsafe-eval';" in headers and "connect-src 'self';" in headers
    # the port 80 site is the challenge and the redirect, and nothing else
    http = (NGINX / "zkpi.whether.market-http.conf").read_text()
    assert re.findall(r"^    location (.+?) \{", http, re.M) == ["^~ /.well-known/acme-challenge/", "/"]
    assert "root /var/www/whether-zkpi-acme;" in http and "return 301 https://$host$request_uri;" in http


def test_the_site_shares_no_name_with_another_site_of_the_host():
    site = (NGINX / "zkpi.whether.market.conf").read_text()
    zones = set(re.findall(r"zone=(\w+)", site))
    variables = set(re.findall(r"^geo \S+ (\$\w+)", site, re.M))
    named = set(re.findall(r"location (@\w+)", site))
    assert zones == {"zkpi_site", "zkpi_trade", "zkpi_conn"}
    assert variables == {"$zkpi_via_cloudflare"} and named == {"@zkpi_service_down"}
    snippets = set(re.findall(r"include (snippets/\S+);", site))
    assert snippets == {"snippets/whether-zkpi-headers.conf"}
    ranges = lambda text: re.findall(r"^    ([0-9a-f.:]+/\d+) 1;", text, re.M)  # noqa: E731
    assert len(ranges(site)) == 22


def test_the_site_serves_what_the_script_puts_together_and_the_page_asks_for(tmp_path):
    made = tmp_path / "site"
    ran = subprocess.run(["bash", str(ZKPI / "site.sh"), str(made)], capture_output=True, text=True)
    assert ran.returncode == 0, ran.stderr
    install = (ZKPI / "host-install-zkpi.sh").read_text()
    for file in re.findall(r"\bsite/[\w./-]+", install):
        assert (made / file.removeprefix("site/")).is_file(), file
    check = (ZKPI / "host-check-zkpi.sh").read_text()
    paths = found(r"for path in (/ /app\.js .*?); do", check).replace("\\\n", " ").split()
    for path in paths:
        if path.startswith(("/data/", "/api/", "/perps/api/")):
            continue
        assert (made / (path.lstrip("/") + ("index.html" if path.endswith("/") else ""))).is_file(), path
    # the page's data is the two files the reader's job publishes, and no price file
    publish = (ROOT / "zkpi" / "publish.py").read_text()
    assert '_write(public / "zkpi.json", made)' in publish and '_write(public / "markets.json"' in publish
    assert "/data/zkpi.json" in paths and "/data/markets.json" in paths
    assert "fair_values" not in publish.split("def run(")[1].split("_write(")[1]
    assert '"https://$SITE/data/fair_values.json"' in check and '[ "$code" = 404 ] || fail=1' in check
    # a folder that holds something is not written over
    again = subprocess.run(["bash", str(ZKPI / "site.sh"), str(made)], capture_output=True, text=True)
    assert again.returncode == 1 and "is not empty" in again.stdout


# ─── a product of its own ────────────────────────────────────────────────────


def test_nothing_here_touches_the_weather_site_or_its_services():
    for path in files():
        for line in path.read_text().splitlines():
            if line.startswith("InaccessiblePaths="):
                continue                # a unit names the other products' folders to hide them
            for theirs in ("whether-weather", "weather.whether.market", "/opt/whether-market",
                           "/etc/whether-market", "/var/lib/whether-market"):
                assert theirs not in line, (path.name, line)
    install = (ZKPI / "host-install-zkpi.sh").read_text()
    # every folder it names is this instance's own, apart from the system's places for a
    # unit, a site and a certificate
    for script in ("host-install-zkpi.sh", "host-check-zkpi.sh", "host-setup-zkpi.sh",
                   "host-tls-zkpi.sh", "push-data.sh"):
        folders = set(re.findall(r"/(?:opt|etc|var/lib|var/www|var/log)/[\w.-]+", (ZKPI / script).read_text()))
        assert folders <= {BASE, STATE, SECRETS, "/var/www/whether-zkpi-acme", "/etc/letsencrypt",
                           "/etc/systemd", "/etc/nginx"}, (script, folders)
    assert {BASE, STATE, SECRETS} <= set(re.findall(r"/(?:opt|etc|var/lib)/[\w.-]+", install))
    # of nginx it writes its own three files and its two links, and no other site's
    written = set(re.findall(r'"?/etc/nginx/([\w./$-]+)', install))
    assert written == {"$file", "snippets/$HEADERS", "sites-available/$SITE-http.conf",
                       "sites-available/$SITE.conf", "sites-enabled/$SITE-http.conf",
                       "sites-enabled/$SITE.conf"}, written
    assert "SITE=zkpi.whether.market" in install and "HEADERS=whether-zkpi-headers.conf" in install
    # every unit it installs, starts or stops is one of this folder's
    for name in re.findall(r"whether-[a-z-]+(?=[\s\"@.]|$)", install, re.M):
        assert name.startswith("whether-zkpi") or name == "whether-ring-venue", name
    for line in install.splitlines():
        if "systemctl" in line and "nginx" not in line and "daemon-reload" not in line:
            assert re.search(r"\$\{?(READ_UNIT|LIST_UNIT|MAKER_UNIT|unit)\b", line), line
    # a configuration nginx rejects is undone before the install stops
    rejected = install[install.index("nginx rejected the configuration"):]
    assert rejected.index('rm -f "/etc/nginx/$file"') < rejected.index("exit 1")
    # and the check and the listing helper change nothing at all
    for script in ("host-check-zkpi.sh", "host-setup-zkpi.sh"):
        text = (ZKPI / script).read_text()
        for changes in ("systemctl restart", "systemctl start ", "systemctl enable", "rm ", "install -",
                        "mv ", " > /"):
            assert changes not in text.replace("systemctl start whether-zkpi-read.service)", ""), (script, changes)


def test_nothing_here_holds_a_secret_or_writes_to_another_cluster():
    for path in [*files(), RUNBOOK]:
        text = path.read_text()
        assert not re.search(r"api-key=\w", text), path.name
        assert not re.search(r"\[(\d{1,3}, ?){20,}", text), path.name          # no keypair
        assert "helius-rpc" not in text.lower(), path.name
        assert "—" not in text, path.name
        assert "testnet" not in text, path.name
        for sends in ("--url mainnet", "-um ", "api.mainnet-beta", "--network mainnet"):
            assert sends not in text, (path.name, sends)
    # the services refuse any cluster but devnet or a local validator, whatever they are pointed at
    rpc = (SERVICES / "src" / "rpc.rs").read_text()
    assert "MAINNET" in rpc and 'LOCALNET: &str = "localnet"' in rpc
    # every step of the set-up tools that the scripts and the runbook give names devnet
    for text in ((ZKPI / "host-setup-zkpi.sh").read_text(), (ZKPI / "host-check-zkpi.sh").read_text()):
        assert "--network devnet" in text and "--network localnet" not in text
    # Mainnet is read by the reader alone, which can ask only the read methods it lists.
    assert "ZKPI_MAINNET_RPC" in (ZKPI / "read-job.sh").read_text()
    methods = found(r"READ_METHODS = frozenset\(\{(.*?)\}\)", (ROOT / "zkpi" / "rpc.py").read_text())
    # an account's list of signatures is read: reading it signs nothing
    assert not re.search(r"send|sign|simulate|airdrop",
                         methods.replace("getSignaturesForAddress", "get-list"), re.I)
    # no script copies a key to the host: the keys are Ben's to copy
    for script in ("deploy-zkpi.sh", "push-data.sh"):
        assert not re.search(r"(scp|rsync)[^\n]*\.json\b(?!\")", (ZKPI / script).read_text().replace(
            "calibration.json", "calibration")), script


# ─── the scripts ─────────────────────────────────────────────────────────────


def test_the_scripts_parse_and_the_deploy_ships_what_the_install_needs():
    assert shutil.which("bash")
    scripts = sorted(ZKPI.glob("*.sh"))
    assert [path.name for path in scripts] == SCRIPTS
    for script in scripts:
        assert subprocess.run(["bash", "-n", str(script)]).returncode == 0, script.name
        assert os.access(script, os.X_OK), script.name
    deploy = (ZKPI / "deploy-zkpi.sh").read_text()
    build = (ZKPI / "build-linux.sh").read_text()
    install = (ZKPI / "host-install-zkpi.sh").read_text()
    shipped = found(r"git archive .*? HEAD \\\n(.*?)\| tar", deploy).replace("\\\n", " ").split()
    assert shipped == ["deploy/zkpi", "zkpi", "configs/zkpi",
                       "tests/fixtures/zkpi/day1_readings.json",
                       "docs/zkpi_devnet.md", "docs/zkpi_services.md",
                       "docs/zkpi_cards.md", "docs/zkpi_day1_markets.md"]
    for path in shipped:
        assert (ROOT / path).exists(), path
    # everything the install asks of the release is shipped, built or put together
    for file in re.findall(r"(?<![\w/$])(?:deploy/zkpi|zkpi|configs)/[\w./$-]+", install):
        file = file.replace("$SITE", "zkpi.whether.market").replace("$HEADERS", "whether-zkpi-headers.conf")
        file = file.replace("$READ_UNIT", "whether-zkpi-read").replace("$LIST_UNIT", "whether-zkpi-list")
        if "$" in file or file.endswith("/"):
            continue
        assert (ROOT / file).exists(), file
        assert any(file == path or file.startswith(f"{path}/") for path in shipped), file
    assert 'deploy/zkpi/site.sh "$stage/$commit/site"' in deploy
    assert 'deploy/zkpi/build-linux.sh "$stage/$commit/bin"' in deploy
    # the twelve binaries are built, checked and asked for under the same names
    services = [binary for binary in BINARIES if binary != "maker"]
    assert f'BINARIES="{" ".join(services)}"' in build
    assert f'BINARIES="{" ".join(BINARIES)}"' in install
    for binary in services:
        assert (SERVICES / "src" / "bin" / f"{binary}.rs").is_file(), binary
    named = {exec_start(path.read_text())[0] for path in UNITS.glob("*.service")}
    assert {name.removeprefix(f"{CURRENT}/bin/") for name in named if name.startswith(f"{CURRENT}/bin/")} <= set(BINARIES)
    assert install.index("does not run on this host") < install.index('mv -T "$BASE/current.next"')
    # the reader's code and its one package are tried on the host before the switch as well
    assert install.index("-m zkpi cards --check") < install.index('mv -T "$BASE/current.next"')
    assert "--require-hashes" in install and "deploy/zkpi/requirements-host.txt" in install
    # the deploy guards, tests, builds, checks the pack on the host, and never copies a key
    assert 'base=/opt/whether-zkpi\n' in deploy
    assert 'on_host="$(ssh "$SSH_USER@$HOST" "readlink $base/current 2>/dev/null || true")"' in deploy
    guard = deploy.index('deploy/release-guard.sh "${on_host##*/}" "${REPLACES:-}"')
    assert guard < deploy.index('echo "== tests"') < deploy.index("deploy/zkpi/build-linux.sh \"$stage")
    assert (ROOT / "deploy" / "release-guard.sh").is_file()
    for tested in ("tests/test_zkpi_*.py", "tests/test_deploy_zkpi.py", "cargo test --locked --quiet)",
                   "-p whether-perps-services", "-p whether-kpi-tests", "-p whether-vaults-tests",
                   "node --test site/test/"):
        assert tested in deploy, tested
    # the services' tests run the vault program's build too, so it is built with the others
    assert "[ ! -f program/target/deploy/whether_vaults.so ]" in deploy
    assert "sbf --manifest-path vaults/Cargo.toml" in (ROOT / "program" / "build-sbf.sh").read_text()
    assert "sha256sum -c --quiet SHA256SUMS" in deploy
    assert "git status --porcelain" in deploy and "git branch -r --contains HEAD" in deploy
    # the install keys' names are the units' own
    assert f'KEYS="{" ".join(f"{key}.json" for key in KEYS)}"' in install
    assert f'KEYS="{" ".join(f"{key}.json" for key in KEYS)}"' in (ZKPI / "host-check-zkpi.sh").read_text()


def test_the_deploy_asks_the_host_what_it_runs_before_it_tests_builds_or_copies():
    """As the site's and the perps services' deploys do (tests/test_release_guard.py), against
    this instance's own release folder and no other."""
    deploy = (ZKPI / "deploy-zkpi.sh").read_text()
    asks = 'on_host="$(ssh "$SSH_USER@$HOST" "readlink $base/current 2>/dev/null || true")"'
    guards = 'deploy/release-guard.sh "${on_host##*/}" "${REPLACES:-}"'
    assert deploy.count(asks) == 1 and deploy.count(guards) == 1
    assert deploy.count("base=/opt/whether-zkpi\n") == 1
    assert deploy.index("base=/opt/whether-zkpi\n") < deploy.index(asks)
    # after the checkout is known to be clean and pushed, and before anything that takes time
    assert deploy.index("push $branch first") < deploy.index(asks) < deploy.index(guards)
    for step in ('echo "== tests"', 'deploy/zkpi/build-linux.sh "$stage', "git archive", "scp -q",
                 'host-install-zkpi.sh"'):
        assert deploy.index(guards) < deploy.index(step), step
    assert deploy.index('cd "$(git rev-parse --show-toplevel)"') < deploy.index(guards)
    assert "set -euo pipefail" in deploy          # so a host that cannot be asked stops it too
    # the release it unpacks, checks and installs is under that folder and nowhere else
    assert "tar -xzf $remote -C $base/releases" in deploy
    assert "bash $base/releases/$commit/deploy/zkpi/host-install-zkpi.sh" in deploy
    install = (ZKPI / "host-install-zkpi.sh").read_text()
    assert 'BASE=/opt/whether-zkpi\n' in install and '"$BASE"/releases/*) ;;' in install


def test_the_readers_one_package_is_pinned_with_hashes():
    ours = (ZKPI / "requirements-host.txt").read_text()
    pinned = "".join(line for line in ours.splitlines(keepends=True) if not line.startswith("#"))
    assert pinned.startswith("pyyaml==")
    assert pinned.count("pyyaml==") == 1 and "==" not in pinned.split("pyyaml==", 1)[1].replace("pyyaml", "")
    assert pinned.count("--hash=sha256:") > 10
    # and it is all the reader's job loads beyond the standard library
    imported = set()
    for path in [*(ROOT / "zkpi").glob("*.py"), ZKPI / "log_prices.py"]:
        imported |= set(re.findall(r"^(?:import|from) (\w+)", path.read_text(), re.M))
    import sys
    outside = {name for name in imported if name not in sys.stdlib_module_names} - {"zkpi", "__future__"}
    assert outside == {"yaml"}, outside


@pytest.fixture()
def job(tmp_path):
    """The reader's job with a Python that only says what it was asked, and fails where told."""
    home = tmp_path / "home"
    (home / "reports").mkdir(parents=True)
    (home / "reports" / "calibration.json").write_text("{}")
    tools = tmp_path / "tools"
    tools.mkdir()
    (tools / "flock").write_text("#!/bin/sh\nexit 0\n")
    (tools / "python").write_text(
        '#!/bin/sh\n'
        'case "$1" in -m) what="$7" ;; *) what=log ;; esac\n'
        'echo "$what" >> "$ASKED"\n'
        'case " $FAILS " in *" $what "*) exit 1 ;; esac\n'
        'exit 0\n')
    for tool in tools.iterdir():
        tool.chmod(0o755)
    asked = tmp_path / "asked"

    def run(fails: str = "", **extra: str):
        asked.write_text("")
        ran = subprocess.run(
            ["bash", str(ZKPI / "read-job.sh")], cwd=ROOT, capture_output=True, text=True,
            env={"PATH": f"{tools}:{os.environ['PATH']}", "ZKPI_HOME": str(home),
                 "PYTHON": str(tools / "python"), "ASKED": str(asked), "FAILS": fails, **extra})
        return ran.returncode, asked.read_text().split(), ran.stdout + ran.stderr
    return run, home


def test_the_readers_job_runs_its_steps_in_order_and_logs_only_what_it_read(job):
    run, home = job
    steps = ["read", "index", "fair", "onchain", "publish"]
    assert run()[:2] == (0, [*steps, "log"])
    # A reader that did not finish: the indices are made from what is on disk, the price file
    # is not logged for the maker, and the run shows as failed.
    code, asked, said = run(fails="read")
    assert (code, asked) == (1, steps) and "not logged for the maker" in said
    # the maker pauses every market when it has seen no price file for that long
    reconcile = (ROOT / "maker" / "maker-reconcile" / "src" / "lib.rs").read_text()
    assert "pause_after_secs: 18 * 3_600," in reconcile
    assert "18 hours" in (ZKPI / "read-job.sh").read_text()
    # no index or no price file: nothing after it is made, so the last good files stay
    assert run(fails="index")[:2] == (1, ["read", "index"])
    assert run(fails="fair")[:2] == (1, ["read", "index", "fair"])
    # the page's copy and the file for the chain services do not hold each other back
    assert run(fails="onchain")[:2] == (1, [*steps, "log"])
    assert run(fails="publish")[:2] == (1, [*steps, "log"])
    assert run(fails="log")[:2] == (1, [*steps, "log"])
    # an optional mainnet RPC override is accepted without printing the endpoint or key
    code, asked, said = run(ZKPI_MAINNET_RPC="https://fra.rpc.orbitflare.com?api_key=SECRET-TEST")
    assert (code, asked) == (0, [*steps, "log"]) and "SECRET-TEST" not in said
    # and with no calibration there is no price file to make, so nothing is read either
    (home / "reports" / "calibration.json").unlink()
    code, asked, said = run()
    assert (code, asked) == (2, []) and "push-data.sh" in said


def test_the_job_gives_each_command_the_hosts_folders():
    text = (ZKPI / "read-job.sh").read_text()
    assert '"$python" -m zkpi --data "$home/data" --reports "$home/reports" "$@"' in text
    assert 'zkpi publish --public "$home/public"' in text
    assert '--prices "$home/reports/fair_values.json" --log "$home/events"' in text
    # each step is a command of the reader's own
    cli = (ROOT / "zkpi" / "cli.py").read_text()
    for command in re.findall(r"^\s*(?:if ! )?zkpi (\w+)", text, re.M):
        assert f'commands.add_parser("{command}"' in cli, command


def load_log_prices():
    spec = importlib.util.spec_from_file_location("zkpi_log_prices", ZKPI / "log_prices.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_the_price_file_is_logged_for_the_maker(tmp_path):
    from zkpi.events import read_log

    log_prices = load_log_prices()
    prices = FIXTURES / "fair_values.json"
    now = datetime(2026, 11, 28, 21, 10, 7, 250_000, tzinfo=timezone.utc)
    ours = tmp_path / "ours"
    sha256 = log_prices.log_price_file(prices, ours, now)
    day = "2026-11-28.jsonl"
    assert (ours / "prices" / f"{sha256}.json").read_bytes() == prices.read_bytes()
    [event] = list(read_log(ours / day))
    assert (event.type, event.source) == ("price.file", "pricing")
    assert event.body == {"issue": "1973-01-03", "rows": 3, "path": f"prices/{sha256}.json",
                          "sha256": sha256}
    # the same file again is another event and no second copy: the maker hears the reader ran
    log_prices.log_price_file(prices, ours, now)
    assert len(list(read_log(ours / day))) == 2
    assert [path.name for path in (ours / "prices").iterdir()] == [f"{sha256}.json"]


def test_a_price_file_that_is_not_one_is_not_logged(tmp_path, capsys):
    log_prices = load_log_prices()
    good = json.loads((FIXTURES / "fair_values.json").read_bytes())
    assert log_prices.problems(good) == []

    def changed(change) -> list[str]:
        made = json.loads(json.dumps(good))
        change(made)
        return log_prices.problems(made)

    assert changed(lambda file: file.update(issue="epoch 1098")) == ["the file has no valid issue"]
    assert changed(lambda file: file.update(rows=[])) == ["the file has no rows"]
    assert "priced twice" in changed(lambda file: file["rows"].append(file["rows"][0]))[0]
    assert "outside its collar" in changed(lambda file: file["rows"][0].update(fair=2500.0))[0]
    assert "no fair value, floor or cap" in changed(lambda file: file["rows"][0].pop("cap"))[0]
    assert log_prices.problems([]) == ["the file is not an object"]
    broken = tmp_path / "fair_values.json"
    broken.write_text('{"issue": "1973-01-03", "rows": []}')
    assert log_prices.main(["--prices", str(broken), "--log", str(tmp_path / "log")]) == 1
    assert "not logged" in capsys.readouterr().out and not (tmp_path / "log").exists()
    assert log_prices.main(["--prices", str(tmp_path / "none.json"), "--log", str(tmp_path / "log")]) == 1


# ─── the numbers ─────────────────────────────────────────────────────────────


def test_the_numbers_are_the_approved_ones_and_ones_the_publisher_is_tested_on():
    numbers = json.loads((ZKPI / "numbers.example.json").read_text())
    # margins of 20 and 5 moves and a fee of 8 hundredths of a percent of notional: the plan's
    # question 10, which Ben approved as proposed on 28 November 2026
    assert numbers["margins"] == {"default": [20, 5]}
    assert numbers["fee_of_notional"] == 0.0008 and "fee" not in numbers
    plan = (ROOT / "docs" / "zkpi_plan.md").read_text()
    assert "Test-token fees of 8 basis points on perps and 15 on binaries" in plan
    prices = json.loads((FIXTURES / "fair_values.json").read_bytes())
    assert prices["margins"] == {"initial_moves": 20, "maintenance_moves": 5}
    # they are, key for key, the numbers the publisher lists the three perps with on a local
    # SVM and on a local validator
    for test in ("zkpi_publish.rs", "kpi_localnet.rs"):
        source = (SERVICES / "tests" / test).read_text()
        block = found(r'json!\(\{\s*("move_value".*?)\}\)', source)
        block = re.sub(r"//[^\n]*", "", block)
        tested = json.loads("{" + block.rstrip().rstrip(",") + "}")
        assert tested == numbers, test
    # the binary's fee and the attestors are the set-up's, in the runbook
    runbook = RUNBOOK.read_text()
    assert "--attestors $ATTESTOR --needed 1 --window 18000 --fee-bps 15" in runbook


# ─── the runbook ─────────────────────────────────────────────────────────────


def test_every_command_of_the_runbook_is_alone_in_its_block_and_begins_with_its_cd():
    runbook = RUNBOOK.read_text()
    assert runbook.count("```") % 2 == 0
    commands = blocks(runbook)
    assert len(commands) > 35
    for command in commands:
        assert "\n" not in command, command                 # one command, on one line
        assert re.match(r"cd (~|/)\S* && \S", command), command
    # A command of the repository names this worktree, so that it is never run from another
    # branch's copy, and the three of the host's scripts are run from the Mac over ssh.
    worktree = "/Volumes/BHOBAN256/WhetherAlphaPerps/.claude/worktrees/zkpi-5e0cc7"
    for command in commands:
        if "deploy/zkpi/" in command and "ssh " not in command:
            assert command.startswith(f"cd {worktree} && "), command
        if "target/release/" in command or "build-sbf" in command or "cargo " in command:
            assert (command.startswith(f"cd {worktree}/program && ")
                    or command.startswith("cd /Volumes/BHOBAN256/zKPI/rings && ")), command
    # zsh ties `path` to PATH: no loop here uses it
    assert not re.search(r"for path in", runbook)


def test_the_runbook_gives_the_set_up_tools_only_what_they_take():
    runbook = RUNBOOK.read_text()
    commands = blocks(runbook)
    steps = {"perps-setup": [], "kpi-setup": [], "vaults-setup": []}
    for command in commands:
        for tool in steps:
            if f"target/release/{tool} " in command:
                steps[tool].append(command.split(f"target/release/{tool} ", 1)[1])
    assert [step.split()[0] for step in steps["perps-setup"]] == ["initialize", "admit", "fund-pool", "show"]
    assert [step.split()[0] for step in steps["kpi-setup"]] == [
        "initialize", "admit", "fund-pool", "set-quoter", "pause"]
    assert [step.split()[0] for step in steps["vaults-setup"]] == ["initialize", "create", "create", "show"]
    for tool, given in steps.items():
        taken = options_of(tool)
        source = (SERVICES / "src" / "bin" / f"{tool}.rs").read_text()
        for step in given:
            assert f'"{step.split()[0]}"' in source, step
            for option in re.findall(r"--([a-z-]+)", step):
                assert option in taken, (tool, option)
            assert "--network devnet" in step
            program = {"perps-setup": "$PERPS_PROGRAM", "kpi-setup": "$KPI_PROGRAM",
                       "vaults-setup": "$VAULTS_PROGRAM"}[tool]
            assert f"--program {program}" in step, step
        # each is sent to Solana's public devnet RPC, named in the command itself
        for command in commands:
            if f"target/release/{tool} " in command:
                assert "WHETHER_RPC_URL=https://api.devnet.solana.com target/release/" in command
                assert "source ~/whether-zkpi-devnet/addresses.env" in command
    # who signs each step: the upgrade authority, the platform, the house
    signed = {step.split()[0]: found(r"--keypair ~/whether-zkpi-devnet/(\w+)\.json", step)
              for step in steps["kpi-setup"]}
    assert signed == {"initialize": "deployer", "admit": "platform", "fund-pool": "house",
                      "set-quoter": "house", "pause": "platform"}
    # the vault program: its upgrade authority initializes it and the platform makes each
    # vault. What it holds is read with no key.
    keyed = [(step.split()[0], re.search(r"--keypair ~/whether-zkpi-devnet/(\w+)\.json", step))
             for step in steps["vaults-setup"]]
    assert [(name, key and key.group(1)) for name, key in keyed] == [
        ("initialize", "deployer"), ("create", "platform"), ("create", "platform"), ("show", None)]
    # the listings are the host's, by the helper, whose steps it names as they are
    helper = (ZKPI / "host-setup-zkpi.sh").read_text()
    for step in ("from-epoch", "list-indices EPOCH", "list-contracts"):
        assert f"host-setup-zkpi.sh {step}" in runbook, step
        assert f"  {step.split()[0]})" in helper or f'= {step.split()[0]} ]' in helper, step
    # both programs are deployed at this instance's own addresses, on the present test mint
    assert "--program-id ~/whether-zkpi-devnet/perps-program.json" in runbook
    assert "--program-id ~/whether-zkpi-devnet/kpi-program.json" in runbook
    mint = found(r'echo "MINT=(\w+)" >> addresses\.env', runbook)
    assert len(mint) >= 32
    assert "--program-id ~/whether-zkpi-devnet/vaults-program.json" in runbook
    for program in ("whether_perps_collateral.so", "whether_kpi.so", "whether_vaults.so"):
        assert f"target/deploy/{program}" in runbook
        assert program in (ROOT / "program" / "build-sbf.sh").read_text()


def test_the_runbook_names_what_is_here_and_says_what_it_is():
    runbook = RUNBOOK.read_text()
    for named in ("deploy/zkpi/deploy-zkpi.sh", "deploy/zkpi/push-data.sh", "host-install-zkpi.sh",
                  "host-check-zkpi.sh", "host-tls-zkpi.sh", "host-setup-zkpi.sh",
                  "deploy/zkpi/numbers.example.json", "deploy/release-guard.sh", "REPLACES=RELEASE",
                  f"{SECRETS}/numbers.json", f"{SECRETS}/zkpi.env", "docs/zkpi_services.md",
                  "docs/zkpi_binary.md", "zkpi.whether.market", "37.27.223.56"):
        assert named in runbook, named
    for setting in SETTINGS:
        assert setting in runbook or setting == "WHETHER_RPC_URLS", setting
    # every key the host is given is copied by Ben, under the name its unit is handed
    copied = found(r"scp ((?:\w+\.json ?)+)root@37\.27\.223\.56:/etc/whether-zkpi/", runbook).split()
    assert copied == [f"{key}.json" for key in KEYS]
    made = found(r"for name in (deployer [\w -]+); do solana-keygen new", runbook).split()
    assert set(KEYS) < set(made) and len(made) == 12
    # every unit it tells Ben to stop is one of this instance's
    stopped = found(r"systemctl disable --now (whether-zkpi-read\.timer [\w. -]+)", runbook).split()
    assert sorted(name.split(".")[0] for name in stopped) == sorted(
        path.stem for path in UNITS.glob("*.service"))
    assert "worth nothing" in runbook and "No mainnet\ntransaction is sent" in runbook
    # it says how far Ben has run it, and what has not been checked on the live instance
    assert "the seven services run on the host" in runbook and "## 17. What has been run" in runbook
    assert "Not checked: a trade on the live site" in runbook
    assert "| Section 11, the indices | Listed from epoch 1096 as indices 1, 2 and 3 |" in runbook
    assert "| Section 10.1, the deploy | Release `391b30d38c43` is installed" in runbook
    # the risk, said once
    assert runbook.count("can be picked off") == 1 and "about a fifth of the\n  payout" in runbook
    # The collars are approved on the cards, so the runbook lists them as decided and no
    # longer as left to Ben. What stays true is said once: a perp keeps the cap it is listed with.
    cards = (ROOT / "configs" / "zkpi" / "cards.yaml").read_text()
    assert cards.count("status: approved") == 5 and "status: proposed" not in cards
    assert '"Approve collars"' in runbook and "The collars are proposed" not in runbook
    assert runbook.count("A perp keeps the cap it was listed with") == 1
    # no hosted RPC's address, and no word the rules keep out
    for word in ("helius", "launch", "formally verified", "licence", "real money"):
        assert word not in runbook.lower(), word


# ─── the second stage's steps ────────────────────────────────────────────────


def section(number: int) -> str:
    """One numbered section of the runbook, from its heading to the next."""
    runbook = RUNBOOK.read_text()
    start = runbook.index(f"\n## {number}. ")
    end = runbook.find(f"\n## {number + 1}. ", start)
    return runbook[start:end if end > 0 else len(runbook)]


def test_the_second_stages_steps_follow_what_has_been_run_and_say_none_of_them_has():
    runbook = RUNBOOK.read_text()
    titles = re.findall(r"^## (\d+)\. (.+)$", runbook, re.M)
    assert [int(number) for number, _ in titles] == list(range(1, 23))
    assert [title for _, title in titles[16:]] == [
        "What has been run", "The second stage: upgrade the index and contract program",
        "The vault program", "The release with the vaults, and its two services",
        "Approve a proposed card", "The Privacy Ring on devnet"]
    # what has been run stands as it was, and the new sections say they have not been
    assert "| Section 13, the check | Every check passed on 29 November 2026" in section(17)
    assert "None of their steps has been run: section 17 speaks of sections 3\nto 13." in section(18)
    # each new section has commands, and every one of them is Ben's to run
    for number in (18, 19, 20, 21):
        assert len(blocks(section(number))) >= 3, number


def test_the_upgrade_makes_the_account_longer_by_what_the_new_build_needs_and_no_more():
    upgrade = section(18)
    commands = blocks(upgrade)
    # the first build's size is the account's, and the build with the slope is 5,296 longer
    program = (ROOT / "docs" / "zkpi_program.md").read_text()
    assert "105,968 bytes |" in program and "111,264 bytes, from 105,968" in program
    assert "105,968 bytes" in upgrade and "111,264 bytes" in upgrade and "5,296 more" in upgrade
    assert 111_264 - 105_968 == 5_296
    assert "solana rent 364480 --url devnet && solana rent 105968 --url devnet" in section(5)
    built = ROOT / "program" / "target" / "deploy" / "whether_kpi.so"
    # the build, the longer account, its rent, the upgrade, and two ways to check it
    build, extend, rent, deploy, show, held = commands
    assert "./build-sbf.sh" in build and "rm -f target/deploy/*-keypair.json" in build
    # The number is taken from the build that is deployed, less what the account holds. It
    # is the program's address that is made longer, by the upgrade authority's key.
    assert ("solana program extend $KPI_PROGRAM $(( $(wc -c < target/deploy/whether_kpi.so) - 105968 )) "
            "--keypair ~/whether-zkpi-devnet/deployer.json --url devnet") in extend
    if built.is_file() and shutil.which("bash"):
        script = extend.split(" && ")[-1].split("solana program extend $KPI_PROGRAM ")[1].split(" --keypair")[0]
        ran = subprocess.run(["bash", "-c", f"echo {script}"], cwd=ROOT / "program", capture_output=True, text=True)
        assert int(ran.stdout) == built.stat().st_size - 105_968 and int(ran.stdout) >= 0
    assert rent.endswith("solana rent 5296 --url devnet")
    assert deploy.split(" && ")[-1] == (
        "solana program deploy target/deploy/whether_kpi.so "
        "--program-id ~/whether-zkpi-devnet/kpi-program.json --buffer ~/whether-zkpi-devnet/kpi-buffer.json "
        "--upgrade-authority ~/whether-zkpi-devnet/deployer.json --keypair ~/whether-zkpi-devnet/deployer.json "
        "--url devnet")
    assert upgrade.index("solana program extend") < upgrade.index("solana program deploy")
    assert "solana program show $KPI_PROGRAM --url devnet" in show
    assert held.endswith("host-setup-zkpi.sh show")
    assert "  show)" in (ZKPI / "host-setup-zkpi.sh").read_text()
    # every `solana` line of the new sections names devnet, and the options are the ones the
    # command line of 29 November 2026 takes (solana-cli 4.4.1)
    taken = {"extend": {"keypair", "url"}, "deploy": {"program-id", "buffer", "upgrade-authority", "keypair", "url"},
             "show": {"url"}}
    for command in [*commands, *blocks(section(19)), *blocks(section(20))]:
        for line in re.findall(r"solana (?:program \w+|rent|balance) [^&|]*", command):
            assert "--url devnet" in line, line
            step = re.match(r"solana program (\w+)", line)
            if step:
                assert set(re.findall(r" --([a-z-]+)", line)) <= taken[step.group(1)], line
    # nothing lists a slope by the upgrade alone: no card of options is approved
    cards = (ROOT / "configs" / "zkpi" / "cards.yaml").read_text()
    listed = found(r"\n  listed:\n((?:  - \S+\n)+)", cards).split()
    assert "OPT" not in " ".join(listed) and "No card of options is approved" in upgrade


def lots_at_1x(value: int, index: int, point_value: int) -> int:
    """`whether_program_core::vault::lots_at_1x`: thousandths of a lot, rounded down."""
    return value * 10**9 // (index * point_value)


def test_the_two_vaults_caps_are_inside_what_the_house_takes_and_the_runbook_shows_the_sum():
    vaults = section(19)
    commands = blocks(vaults)
    prices = json.loads((FIXTURES / "fair_values.json").read_bytes())
    numbers = json.loads((ZKPI / "numbers.example.json").read_text())
    bound = round(prices["quoting"]["max_inventory"] * 1000)
    assert bound == 20_000 and '"Leave it at 20"' in RUNBOOK.read_text()

    def market(name: str) -> tuple[int, int]:
        row = next(row for row in prices["rows"] if row["market"] == name)
        assert row["anchor"] == "7E" and row["window_days"] == 7
        # `Numbers::point_value`: what one unit of the index pays a lot, so that a margin
        # move is worth the numbers' own
        index, move = round(row["fair"] * 10**6), round(row["margin_move"] * 10**6)
        return index, round(numbers["move_value"] * 10**6 * 10**6 / move)

    made = [command.split("target/release/vaults-setup create ", 1)[1] for command in commands
            if "vaults-setup create " in command]
    assert len(made) == 2
    taken = options_of("vaults-setup")
    wanted = []
    for step in made:
        words = step.split()
        given = {word.removeprefix("--"): words[at + 1] for at, word in enumerate(words) if word.startswith("--")}
        assert set(given) <= taken, set(given) - taken
        assert given["maker"] == "$HOUSE" and given["registry"] == "~/whether-zkpi-devnet/registry.json"
        # a week from Thursday 00:00 UTC, and terms no older than about two epochs at the
        # slot time measured
        assert (given["period-secs"], given["max-age-slots"], given["min-deposit"]) == ("604800", "1500000", "10")
        wanted.append((given["number"], given["rule"], given["markets"].split(","), int(given["cap"])))
    assert wanted == [
        ("1", "yield-lock", ["SOL-APY-PERP:7E"], 10_000),
        ("2", "basket", ["SOL-REV-PERP:7E", "JITO-MEV-PERP:7E", "SOL-APY-PERP:7E"], 3_000)]
    library = (SERVICES / "src" / "vaults.rs").read_text()
    for _, rule, _, _ in wanted:
        assert f'"{rule}" => Ok(Rule::' in library
    assert 1_500_000 * 240 / 1000 / 86_400 > 4 and "1,500,000 slots" in vaults and "240 milliseconds" in vaults
    # what each cap buys at the index, as the table says it, and that it is inside the bound
    said = {}
    for _, rule, markets, cap in wanted:
        part = cap if rule == "yield-lock" else cap // len(markets)
        for name in markets:
            index, point_value = market(name.split(":")[0])
            lots = lots_at_1x(part * 10**6, index, point_value)
            assert lots <= bound, (name, lots)
            said[(rule, name.split(":")[0])] = lots
    assert said == {("yield-lock", "SOL-APY-PERP"): 9_999, ("basket", "SOL-REV-PERP"): 2_579,
                    ("basket", "JITO-MEV-PERP"): 3_848, ("basket", "SOL-APY-PERP"): 999}
    for lots in said.values():
        assert f"| {lots // 1000}.{lots % 1000:03d} lots |" in vaults
    assert said[("yield-lock", "SOL-APY-PERP")] <= bound // 2
    # at the floor of its collar the short is larger, and still inside the bound
    index, point_value = market("SOL-APY-PERP")
    floor = round(next(row for row in prices["rows"] if row["market"] == "SOL-APY-PERP")["floor"] * 10**6)
    short = said[("yield-lock", "SOL-APY-PERP")]
    gained = 10_000 * 10**6 + short * (index - floor) * point_value // 10**9
    at_floor = lots_at_1x(gained, floor, point_value)
    assert at_floor == 14_609 <= bound and "short 14.609 lots, still inside 20" in vaults
    assert f"{(index - floor) / index:.1%}" == "18.7%" and "made 18.7%" in vaults
    # the same figures are the services' own test's, with how much of each the curve fills
    tested = (SERVICES / "tests" / "vaults.rs").read_text()
    assert "assert_eq!(short, 9_999);" in tested and "(11_872, 14_609)" in tested
    for line, words in (('("SOL-REV-PERP", 2_579, 1_564, 0, 606)', "1.564 of the burn's\n  2.579 lots"),
                        ('("JITO-MEV-PERP", 3_848, 128, 0, 33)', "0.128 of the tips' 3.848"),
                        ('("SOL-APY-PERP", 999, 999, 0, 999)', "the whole of the staking return's part")):
        assert line in tested and words in vaults, line
    assert 999 + 606 + 33 == 1_638 and "about 1,638 of the 3,000" in vaults
    # the basket is said to stand in for the index that does not exist
    assert "FUND-IDX-PERP does not\n  exist" in vaults
    # the program's own key is made by Ben, beside the twelve, and nothing of it goes to the host
    assert ("for name in vaults-program vaults-buffer; do solana-keygen new --no-bip39-passphrase --silent "
            "--outfile $name.json; done") in vaults
    assert 'echo "VAULTS_PROGRAM=$(solana-keygen pubkey vaults-program.json)" >> addresses.env' in vaults
    assert "scp " not in vaults and "scp " not in section(20)
    assert vaults.index("solana program deploy target/deploy/whether_vaults.so") < vaults.index("vaults-setup initialize")
    assert vaults.index("vaults-setup initialize") < vaults.index("vaults-setup create")
    # the registry is the platform's own, as the relayer serves it
    assert "curl -s https://zkpi.whether.market/perps/api/registry -o registry.json" in vaults
    assert '("GET", "registry") => self.registry(chain, now),' in (SERVICES / "src" / "relayer.rs").read_text()


def test_the_release_with_the_vaults_adds_two_units_and_no_key_and_waits_for_the_address():
    release = section(20)
    commands = blocks(release)
    assert commands[0] == blocks(section(10))[0], "the deploy is the one of section 10.1"
    for name in VAULTS:
        assert f"`whether-zkpi-{name}`" in release
        key = CHAIN[name][1]
        assert f"`{key}.json`" in release.split(f"`whether-zkpi-{name}`")[1].split("\n")[0]
    assert "No new key goes on the host." in release
    assert "127.0.0.1:3199" in release
    # the address is added to the settings that are there, and never written over them
    assert ("echo \"WHETHER_ZKPI_VAULTS_PROGRAM=$VAULTS_PROGRAM\" | ssh root@37.27.223.56 "
            "'cat >> /etc/whether-zkpi/zkpi.env'") in release
    assert "cat > /etc/whether-zkpi/zkpi.env" not in release
    units = " ".join(f"whether-zkpi-{name}" for name in VAULTS)
    assert f"systemctl restart {units}" in release and f"systemctl disable --now {units}" in release
    assert release.index("cat >> /etc/whether-zkpi/zkpi.env") < release.index(f"systemctl restart {units}")
    assert release.index(f"systemctl restart {units}") < release.index("host-check-zkpi.sh")
    # what it says of a release deployed before the vault program is the units' own condition
    assert "may be deployed before section 19 is done" in release
    assert "twelve binaries where it built nine" in release and len(BINARIES) == 12
    # the limit on what the service pays is the unit's
    assert "60 first holdings an hour" in release
    assert value(exec_start(unit("vaults-api")), "--holdings-per-hour") == "60"
    assert f"Holding::LEN" in (SERVICES / "src" / "vaults.rs").read_text()
    assert "pub const LEN: usize = 128;" in (ROOT / "program" / "vaults" / "src" / "state.rs").read_text()
    assert "solana rent 128 --url devnet" in release


def test_a_card_is_approved_by_one_line_of_the_cards_and_the_runbooks_edit_makes_it(tmp_path):
    approve = section(21)
    commands = blocks(approve)
    assert "by its id in `binary.listed` of\n`configs/zkpi/cards.yaml`, and by nothing else" in approve
    edit = commands[0].split(" && ", 1)[1]
    assert edit.endswith(" configs/zkpi/cards.yaml") and edit.startswith("perl -0pi -e ")
    assert commands[1].endswith("-m zkpi cards") and "tests/test_zkpi_cards.py" in commands[2]
    perl = shutil.which("perl")
    if perl is None:
        pytest.skip("no perl on this machine")
    from zkpi import cards

    before = cards.load()
    (tmp_path / "configs" / "zkpi").mkdir(parents=True)
    copy = tmp_path / "configs" / "zkpi" / "cards.yaml"
    copy.write_text(cards.DEFAULT.read_text())
    ran = subprocess.run(["bash", "-c", edit.replace("CARD", "SOL-BURN-RANGE-7E")], cwd=tmp_path,
                         capture_output=True, text=True)
    assert ran.returncode == 0, ran.stderr
    after = cards.load(copy)
    assert not before.listed("SOL-BURN-RANGE-7E") and after.listed("SOL-BURN-RANGE-7E")
    assert after.listed("SOL-BURN-7E") and not after.listed("JITO-TIPS-7E")
    # one line is added, in the list, and nothing else of the file is touched
    was, now = cards.DEFAULT.read_text().splitlines(), copy.read_text().splitlines()
    assert len(now) == len(was) + 1
    at = now.index("  - SOL-BURN-RANGE-7E")
    assert now[at - 1] == "  - JUP-BUYBACK-7E" and now[:at] + now[at + 1:] == was
    # and no card is approved by anything here: the list is as Ben left it
    assert [card.id for card in before.binaries() if before.listed(card.id)] == [
        "SOL-BURN-7E", "RAY-USDC-7E", "JUP-BUYBACK-7E"]

