"""The page's copy of the zKPI indices and the terminal's list of markets (`zkpi/publish.py`)."""

from __future__ import annotations

import copy
import json
import shutil
from pathlib import Path

import pytest

from zkpi import publish
from zkpi.cli import main

from zkpi_support import FIXTURES, cards_with

PUBLISHED = json.loads((FIXTURES / "index.json").read_bytes())
PRICES = json.loads((FIXTURES / "fair_values.json").read_bytes())
ONCHAIN = json.loads((FIXTURES / "onchain.json").read_bytes())
# what the page's own tests read (`site/test/zkpi-model.test.mjs`)
PAGE = Path(__file__).parent.parent / "site" / "test" / "fixtures" / "zkpi.json"


def made():
    return publish.page(PUBLISHED, PRICES, ONCHAIN, cards_with())


def test_the_pages_fixture_is_the_document_of_epoch_1098():
    assert made() == json.loads(PAGE.read_bytes())


def test_every_figure_of_a_market_is_one_of_the_files_figures():
    page = made()
    assert [market["card"]["id"] for market in page["markets"]] == [
        "SOL-REV-PERP", "JITO-MEV-PERP", "SOL-APY-PERP"]
    assert (page["epoch"], page["index_steps"], page["read_from"]) == (1098, 7, "Solana mainnet")
    assert page["code_sha256"] == PUBLISHED["code_sha256"]
    by_market = {row["market"]: row for row in PRICES["rows"]}
    for market in page["markets"]:
        card_id = market["card"]["id"]
        source = PUBLISHED["indices"][card_id]
        last = source["rows"][-1]
        assert (market["index"], market["average"], market["epoch"]) == (
            last["index"], last["average"], last["epoch"])
        assert market["collar"] == {"floor": source["floor"], "cap": source["cap"],
                                    "status": "approved"}
        assert market["margin_move"] == by_market[card_id]["margin_move"]
        assert market["roll_per_step"] == by_market[card_id]["roll_per_day"]
        assert market["card"]["sha256"] == source["card_sha256"]
        # the history is the newest ninety epochs, each as it was published
        assert len(market["history"]) == publish.HISTORY
        for shown, kept in zip(market["history"], source["rows"][-publish.HISTORY:]):
            assert shown == {key: kept[key] for key in ("epoch", "index", "observation", "source")}
        assert market["inputs"] == list(last["inputs"])
    # the history is Trillium's, so its credit is on the page
    assert page["credits"] == [{"name": "Fueled By Trillium | Solana", "licence": "CC BY 4.0"}]


def test_a_card_says_where_its_inputs_are_read_and_how_it_is_rounded():
    page = made()
    by_id = {market["card"]["id"]: market["card"] for market in page["markets"]}
    assert by_id["SOL-REV-PERP"]["reads"] == ["getSupply, at finalized commitment"]
    assert by_id["JITO-MEV-PERP"]["reads"] == [
        "Every account of the program 4R3gSG8BpU4t19KYj8CfnbtRpnT8gtk4dvTHxVRwc2r7"]
    assert by_id["SOL-APY-PERP"]["reads"] == [
        "The account SysvarEpochRewards1111111111111111111111111",
        "The account SysvarStakeHistory1111111111111111111111111",
        "The account SysvarC1ock11111111111111111111111111111111",
        "Every account of the program 4R3gSG8BpU4t19KYj8CfnbtRpnT8gtk4dvTHxVRwc2r7"]
    contracts = {entry["card"]["id"]: entry["card"] for entry in page["contracts"]}
    for card in [*by_id.values(), *contracts.values()]:
        assert card["rounding"] == "6 decimals, rounded down"
        assert card["read_from"] == "Solana mainnet"
        assert "`" not in json.dumps(card)
    # a contract's inputs are read where its index's are
    for contract, index in (("SOL-BURN-7E", "SOL-REV-PERP"), ("JITO-TIPS-7E", "JITO-MEV-PERP"),
                            ("SOL-APY-7E", "SOL-APY-PERP"), ("SOL-BURN-RANGE-7E", "SOL-REV-PERP")):
        assert contracts[contract]["reads"] == by_id[index]["reads"]
        assert contracts[contract]["measure"] == by_id[index]["measure"]
        assert (contracts[contract]["kind"], by_id[index]["kind"]) == ("binary", "perp")
    # every measure a card has is one whose readings are named (L1 or collected protocol)
    counted = set((cards_with().collected.get("measures") or {}).keys())
    assert {card.measure for card in cards_with().cards} <= set(publish.READS) | counted


def test_the_contracts_are_the_ones_the_services_are_given():
    entries = made()["contracts"]
    assert [(entry["card"]["id"], entry["kind"], entry["status"]) for entry in entries] == [
        ("SOL-BURN-7E", "over_under", "listed"), ("JITO-TIPS-7E", "over_under", "proposed"),
        ("SOL-APY-7E", "over_under", "proposed"), ("SOL-BURN-RANGE-7E", "range", "proposed")]
    assert [entry["sides"] for entry in entries] == [["no", "yes"]] * 3 + [["low", "mid", "high"]]
    assert [entry["sums"] for entry in entries][::3] == [
        {"id": "SOL-REV-PERP", "title": "Solana fee burn", "unit": "SOL an epoch"}] * 2
    burn, tips, stake, wide = entries
    assert [(row["first_epoch"], row["last_epoch"], row["levels"]) for row in burn["contracts"]] == [
        (1097, 1103, ["3011.907401"]), (1104, 1110, None)]
    assert [(row["first_epoch"], row["last_epoch"], row["levels"]) for row in tips["contracts"]] == [
        (1097, 1103, ["10240.946975"]), (1103, 1109, None)]
    assert stake["contracts"][0]["levels"] == ["34.858361"]
    assert [(row["first_epoch"], row["last_epoch"], row["levels"]) for row in wide["contracts"]] == [
        (1097, 1103, ["3000.598682", "3053.752522"]), (1104, 1110, None)]
    given = {(row["card"], row["last_epoch"]): row for row in ONCHAIN["binaries"] + ONCHAIN["ranges"]}
    for entry in entries:
        for shown in entry["contracts"]:
            row = given[shown["card"], shown["last_epoch"]]
            assert (shown["closes_at"], shown["settles_on"], shown["times_out_at"]) == (
                row["closes_at"], row["settles_on"], row["times_out_at"])
            assert shown["index"] == row["index"]
    # no price is in the page's file: a price is the quote service's to give, from the chain,
    # and a proposed card has none
    assert "asks" not in json.dumps(entries) and "probabilit" not in json.dumps(entries)
    # before the services' file is made, the page has the indices and the cards and no contract
    bare = publish.page(PUBLISHED, PRICES, None, cards_with())
    assert [entry["contracts"] for entry in bare["contracts"]] == [[]] * 4
    assert bare["written_at"] is None
    assert [entry["status"] for entry in bare["contracts"]] == ["listed"] + ["proposed"] * 3


def test_a_services_file_written_before_a_range_existed_still_gives_the_page_its_contract():
    # what `python -m zkpi onchain` wrote until now: the burn's two contracts, with `level`
    # and no `levels`, and no list of ranges
    old = copy.deepcopy(ONCHAIN)
    del old["ranges"]
    old["binaries"] = [row for row in old["binaries"] if row["card"] == "SOL-BURN-7E"]
    for row in old["binaries"]:
        for added in ("kind", "approved", "as_of", "levels", "probabilities", "side_asks"):
            del row[added]
    page = publish.page(PUBLISHED, PRICES, old, cards_with())
    assert page["contracts"][0] == made()["contracts"][0]
    assert [entry["contracts"] for entry in page["contracts"][1:]] == [[], [], []]


def test_a_card_is_shown_with_how_its_price_did_on_the_published_history():
    from zkpi import binary
    from zkpi.units import millionths

    cards = cards_with()
    for entry in made()["contracts"]:
        rule = binary.settings(cards, entry["card"]["id"])
        values = {row["epoch"]: millionths(row["observation"])
                  for row in PUBLISHED["indices"][rule.index]["rows"] if row["observation"]}
        # the figures are the measurement's own, on the observations the page itself shows
        assert entry["measured"] == binary.summary(binary.measure(binary.cases(values, rule), rule))
        assert (entry["measured"]["windows"], entry["measured"]["epochs"]) == (185, [908, 1098])
    scores = {entry["card"]["id"]: (entry["measured"]["brier"], entry["measured"]["brier_of_even_odds"])
              for entry in made()["contracts"]}
    assert scores == {"SOL-BURN-7E": (0.0686, 0.25), "JITO-TIPS-7E": (0.0691, 0.25),
                      "SOL-APY-7E": (0.0397, 0.25), "SOL-BURN-RANGE-7E": (0.216, 0.6667)}
    # an index too short for the rule to price a window has no figure, and none is made up
    short = copy.deepcopy(PUBLISHED)
    for index in short["indices"].values():
        index["rows"] = index["rows"][-30:]
    assert [entry["measured"] for entry in publish.page(short, PRICES, None, cards)["contracts"]] == [
        None] * 4


def test_approving_a_card_changes_its_status_on_the_page_and_nothing_else():
    def approve(document):
        document["binary"]["listed"].append("SOL-BURN-RANGE-7E")
    approved = publish.page(PUBLISHED, PRICES, ONCHAIN, cards_with(approve))
    plain = made()
    assert [entry["status"] for entry in approved["contracts"]] == [
        "listed", "proposed", "proposed", "listed"]
    for entry in approved["contracts"]:
        entry["status"] = "proposed" if entry["card"]["id"] != "SOL-BURN-7E" else "listed"
    assert approved == plain


def test_indices_made_under_another_card_are_not_published():
    stale = copy.deepcopy(PUBLISHED)
    stale["indices"]["JITO-MEV-PERP"]["card_sha256"] = "0" * 64
    with pytest.raises(ValueError, match="JITO-MEV-PERP: the indices were made under another card"):
        publish.page(stale, PRICES, ONCHAIN, cards_with())


def test_the_terminals_list_names_each_index_by_its_card():
    page = made()
    listed = publish.catalogue(page)
    assert [(row["id"], row["place"], row["region"]) for row in listed["markets"]] == [
        ("SOL-REV-PERP", "Solana fee burn", "Solana mainnet"),
        ("JITO-MEV-PERP", "Jito tips", "Solana mainnet"),
        ("SOL-APY-PERP", "Solana staking return", "Solana mainnet"),
    ]
    burn = listed["markets"][0]
    assert {row["measure_name"] for row in listed["markets"]} == {"Index"}
    assert [fact["label"] for fact in burn["facts"]] == [
        "What is measured", "How it is worked out", "The index", "What is in it", "What is not",
        "A missing input", "To check it", "What sets the price"]
    by_label = {fact["label"]: fact["text"] for fact in burn["facts"]}
    assert by_label["What is measured"] == page["markets"][0]["card"]["summary"]
    assert by_label["The index"] == (
        "An average over 7 steps of one observation an epoch, held between 0 and 2400 SOL an "
        "epoch.")
    assert "proposed" not in json.dumps(listed)
    # nothing of the weather markets' words, which the terminal has for a place
    words = json.dumps(listed).lower()
    assert not any(word in words for word in ("weather", "forecast", "grid cell", "station"))

    # a collar that is still a proposal is said to be one
    waiting = copy.deepcopy(page)
    waiting["markets"][0]["collar"]["status"] = "proposed"
    assert "The collar is proposed." in publish.catalogue(waiting)["markets"][0]["facts"][2]["text"]


def test_publish_writes_both_files_and_says_what_is_missing(tmp_path, capsys):
    reports, public = tmp_path / "reports", tmp_path / "public"
    reports.mkdir()
    assert main(["--reports", str(reports), "publish", "--public", str(public)]) == 1
    assert "run `python -m zkpi index` first" in capsys.readouterr().out
    for name in ("index.json", "fair_values.json", "onchain.json"):
        shutil.copy(FIXTURES / name, reports / name)
    assert main(["--reports", str(reports), "publish", "--public", str(public)]) == 0
    assert sorted(path.name for path in public.iterdir()) == [
        "day1_markets.json", "market_feed.json", "markets.json",
        "options.json", "protocols.json", "zkpi.json"]
    # a web server reads them, whatever umask the job ran under
    assert {path.stat().st_mode & 0o777 for path in public.iterdir()} == {0o644}
    assert json.loads((public / "zkpi.json").read_bytes()) == made()
    catalogue = json.loads((public / "markets.json").read_bytes())
    assert len(catalogue["markets"]) == 10
    assert {m["id"] for m in catalogue["markets"]} == {
        "SOL-REV-PERP", "JITO-MEV-PERP", "SOL-APY-PERP",
        "VAT-BURN", "STK-FLOW", "SOL-SOFR", "PRIV-TX",
        "EQTY-MCAP", "X402-VOL", "RWA-PUMP",
    }
    assert catalogue["markets"][:3] == publish.catalogue(made())["markets"]
