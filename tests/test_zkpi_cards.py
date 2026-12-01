"""The methodology cards are read strictly, and the document people read is made from them."""

import pytest

from zkpi import cards as cards_module
from zkpi.cli import CARDS_DOC, main
from tests.zkpi_support import cards_with


def test_the_cards_are_three_perps_and_four_contracts_of_which_one_is_listed():
    cards = cards_module.load()
    assert [card.id for card in cards.perps()] == ["SOL-REV-PERP", "JITO-MEV-PERP",
                                                   "SOL-APY-PERP"]
    assert [card.id for card in cards.protocols()] == ["RAY-USDC-IDX", "JUP-BUYBACK-IDX"]
    assert [card.id for card in cards.binaries()] == [
        "SOL-BURN-7E", "JITO-TIPS-7E", "SOL-APY-7E", "SOL-BURN-RANGE-7E",
        "RAY-USDC-7E", "JUP-BUYBACK-7E"]
    assert [card.window_epochs for card in cards.binaries()] == [7, 7, 7, 7, 7, 7]
    # an over and under has one level, a range two, and an index none
    assert [card.levels for card in cards.binaries()] == [1, 1, 1, 2, 1, 1]
    assert [card.levels for card in cards.indices()] == [None, None, None, None, None]
    # each contract sums the index of its measure
    assert [cards.index_of(card.id).id for card in cards.binaries()] == [
        "SOL-REV-PERP", "JITO-MEV-PERP", "SOL-APY-PERP", "SOL-REV-PERP",
        "RAY-USDC-IDX", "JUP-BUYBACK-IDX"]
    # listed contracts: SOL-BURN-7E plus the two ready protocol binaries
    assert [cards.listed(card.id) for card in cards.binaries()] == [
        True, False, False, False, True, True]
    assert cards.alpha() == (2, 8)
    assert cards.slots_in_epoch == 432_000


def test_the_cards_that_are_live_keep_their_hashes():
    # A contract or an index on devnet names its card by this hash. Adding a card, or
    # changing a setting of the services, must leave each of them as it was listed.
    cards = cards_module.load()
    assert cards.hash_of("SOL-BURN-7E") == (
        "dfcd399a72a22fb0f987b808b07d462c12293cd360e4e40b340fafe62f81b53b")
    assert "levels" not in cards.card("SOL-BURN-7E").raw
    import json
    from tests.zkpi_support import FIXTURES
    published = json.loads((FIXTURES / "index.json").read_bytes())
    for card in cards.perps():
        assert cards.hash_of(card.id) == published["indices"][card.id]["card_sha256"]


def test_the_document_says_which_contract_cards_are_approved():
    text = cards_module.markdown(cards_module.load())
    assert text.count("- **On chain.** Approved: its contracts may be listed and quoted.") == 3
    assert text.count("- **On chain.** Proposed:") == 3
    # the range states its whole-number rule, and the staking return that it is a sum
    assert "the mean of the 7th and the 8th" in text and "the mean of the 15th and the 16th" in text
    assert "a sum of seven percentages and is not itself a rate" in text
    approved = cards_module.markdown(cards_with(
        lambda document: document["binary"]["listed"].append("SOL-APY-7E")))
    assert approved.count("- **On chain.** Approved:") == 4


def test_the_chain_read_is_solana_mainnet():
    assert cards_module.load().chain["genesis"] == "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"


def test_every_perp_has_a_collar_and_a_value_is_held_inside_it():
    for card in cards_module.load().perps():
        assert card.collar is not None and 0 <= card.collar.floor < card.collar.cap
        assert card.collar.hold(card.collar.floor - 1) == card.collar.floor
        assert card.collar.hold(card.collar.cap + 1) == card.collar.cap
        assert card.collar.status in ("proposed", "approved")


def test_the_document_is_what_the_cards_file_gives():
    # docs/zkpi_cards.md is written by `python -m zkpi cards`, never by hand
    assert main(["cards", "--check"]) == 0
    text = CARDS_DOC.read_text()
    for card in cards_module.load().cards:
        assert f"## {card.id}: {card.title}" in text
    assert "worth nothing" in text
    assert "—" not in text and "–" not in text


def test_the_cards_file_has_no_em_dash():
    text = cards_module.DEFAULT.read_text()
    assert "—" not in text and "–" not in text


def test_a_cards_hash_changes_with_the_card_and_with_what_the_cards_share():
    plain = cards_with()
    def formula(document):
        document["cards"][0]["formula"] += " And more."
    def start(document):
        document["readings"]["supply"]["from_slot_index"] = 5000
    was = plain.hash_of("SOL-REV-PERP")
    assert cards_with().hash_of("SOL-REV-PERP") == was
    assert cards_with(formula).hash_of("SOL-REV-PERP") != was
    assert cards_with(formula).hash_of("JITO-MEV-PERP") == plain.hash_of("JITO-MEV-PERP")
    assert cards_with(start).hash_of("JITO-MEV-PERP") != plain.hash_of("JITO-MEV-PERP")


def _drop(*path):
    def change(document):
        at = document
        for key in path[:-1]:
            at = at[key]
        del at[path[-1]]
    return change


def _set(value, *path):
    def change(document):
        at = document
        for key in path[:-1]:
            at = at[key]
        at[path[-1]] = value
    return change


@pytest.mark.parametrize("change, says", [
    (_drop("chain", "genesis"), "no genesis hash"),
    (_set(0, "chain", "slots_in_epoch"), "slots_in_epoch"),
    (_set(5, "index", "decimals"), "six decimals"),
    (_set(430_000, "readings", "supply", "min_span_slots"), "that far apart"),
    (_set(432_000, "readings", "tips", "from_slot_index"), "past the epoch's end"),
    (_drop("readings", "clock"), "no `clock`"),
    (_set("wide", "quoting", "surge"), "must be a number"),
    (_set(True, "quoting", "surge"), "must be a number"),
    (_set("0", "margin", "move_share_of_index"), "above 0"),
    (_set(20, "margin", "maintenance_moves"), "below initial"),
    (_set("option", "cards", 0, "kind"), "a perp, a protocol index"),
    (_set("fees", "cards", 0, "measure"), "its measure is one of"),
    (_drop("cards", 0, "formula"), "no formula"),
    (_drop("cards", 0, "collar"), "needs a collar"),
    (_set({"floor": "5", "cap": "5", "status": "proposed"}, "cards", 0, "collar"),
     "below the cap"),
    (_set({"floor": "1", "cap": "5", "status": "final"}, "cards", 0, "collar"),
     "proposed or approved"),
    (_set({"floor": "1.0000001", "cap": "5", "status": "proposed"}, "cards", 0, "collar"),
     "not two numbers"),
    (_set("pump_sol", "cards", 3, "measure"), "no index measures the pump_sol"),
    (_drop("cards", 3, "window_epochs"), "window_epochs"),
    (_set(3, "cards", 3, "levels"), "one level or two"),
    (_set(True, "cards", 3, "levels"), "one level or two"),
    (_set(1, "cards", 0, "levels"), "an index has no levels"),
    (_set(["SOL-REV-PERP"], "binary", "listed"), "SOL-REV-PERP is not a contract's card"),
    (_set(["SOL-FEES-7E"], "binary", "listed"), "SOL-FEES-7E is not a contract's card"),
    (_set(["SOL-BURN-7E", "SOL-BURN-7E"], "binary", "listed"), "each once"),
    (_set("SOL-BURN-7E", "binary", "listed"), "a list of contract cards"),
    (_set({"SOL-REV-PERP": {}}, "binary", "cards"), "SOL-REV-PERP is not a contract's card"),
    (_set({"SOL-BURN-7E": {"quote_units": 5}}, "binary", "cards"), "may set only"),
    (_set([], "binary", "cards"), "a mapping of contract card to settings"),
    (_set([], "cards"), "lists no card"),
])
def test_a_cards_file_the_code_would_have_to_guess_at_is_refused(change, says):
    with pytest.raises(cards_module.CardError, match=says):
        cards_with(change)


def test_a_card_listed_twice_is_refused():
    def twice(document):
        document["cards"].append(dict(document["cards"][0]))
    with pytest.raises(cards_module.CardError, match="listed twice"):
        cards_with(twice)
