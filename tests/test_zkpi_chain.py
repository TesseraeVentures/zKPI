"""What the services beside `program/kpi` are given (`zkpi/chain.py`)."""

from __future__ import annotations

import copy
import json

import pytest

from zkpi import chain
from zkpi.chain import Timing
from zkpi.cli import main
from zkpi.store import Store

from zkpi_support import FIXTURES, RECORDED, cards_with

PUBLISHED = json.loads((FIXTURES / "index.json").read_bytes())
WHEN = Timing(1098, 1_795_829_273, 92_778)
NOW = 1_795_915_862
CONTRACTS = ["SOL-BURN-7E", "JITO-TIPS-7E", "SOL-APY-7E", "SOL-BURN-RANGE-7E"]


def approve_all(document):
    """Every contract card named as one that may be listed, as the owner would approve them."""
    document["binary"]["listed"] = list(CONTRACTS)


def test_the_file_of_epoch_1098_made_on_28_november_2026():
    made = chain.document(PUBLISHED, cards_with(), WHEN, NOW)
    assert made == json.loads((FIXTURES / "onchain.json").read_bytes())
    assert (made["epoch"], made["written_at"], made["epoch_seconds"]) == (1098, NOW, 92_778)
    assert made["quote"] == {"units": 500, "slots": 150}
    burn = made["indices"]["SOL-REV-PERP"]
    assert (burn["id"], burn["floor"], burn["cap"], burn["steps"]) == (1, 0, 2_400_000_000, 7)
    assert [made["indices"][card]["id"] for card in
            ("SOL-REV-PERP", "JITO-MEV-PERP", "SOL-APY-PERP")] == [1, 2, 3]
    rows = burn["observations"]
    assert len(rows) == chain.ROWS and [row["epoch"] for row in rows] == list(range(1075, 1099))
    assert rows[-1] == {"epoch": 1098, "value": 393_205_907, "average": 427_336_257,
                        "index": 427_336_257, "inputs_sha256": rows[-1]["inputs_sha256"]}
    # this Friday's contract, with two of its epochs observed, and next Friday's
    this, following = made["binaries"][:2]
    assert (this["card"], following["card"]) == ("SOL-BURN-7E", "SOL-BURN-7E")
    assert (this["first_epoch"], this["last_epoch"], this["level"]) == (1097, 1103, 3_011_907_401)
    assert (this["probability_yes"], this["samples"], this["observed"]) == (44_186, 214, 2)
    assert this["asks"] == {"yes": 104_186, "no": None} and this["listable"]
    assert following["level"] is None and not following["listable"]
    assert following["asks"] == {"yes": None, "no": None}
    # and what a contract of any kind carries: its sides by number, NO then YES
    assert (this["kind"], this["approved"], this["as_of"]) == ("over_under", True, 1098)
    assert (this["levels"], this["probabilities"]) == ([3_011_907_401], [955_814, 44_186])
    assert this["side_asks"] == [None, 104_186]
    assert (following["levels"], following["side_asks"]) == (None, [None, None])


# what an over and under entry held before a range existed, which the services that were
# built then still read
BEFORE = {"asks", "card", "closes_at", "epochs", "first_epoch", "index", "last_epoch", "level",
          "listable", "observed", "probability_yes", "samples", "settles_on", "times_out_at"}


def test_an_over_and_under_keeps_every_field_it_had_and_a_range_is_kept_apart():
    made = chain.document(PUBLISHED, cards_with(), WHEN, NOW)
    assert [(row["card"], row["kind"]) for row in made["binaries"]] == [
        (card, "over_under") for card in CONTRACTS[:3] for _ in range(2)]
    assert [(row["card"], row["kind"]) for row in made["ranges"]] == [
        ("SOL-BURN-RANGE-7E", "range")] * 2
    for row in made["binaries"]:
        assert BEFORE <= set(row) and set(row["asks"]) == {"yes", "no"}
        assert row["level"] == (None if row["levels"] is None else row["levels"][0])
        assert row["asks"] == {"no": row["side_asks"][0], "yes": row["side_asks"][1]}
        if row["probabilities"] is not None:
            assert row["probability_yes"] == row["probabilities"][1]
            assert sum(row["probabilities"]) == 1_000_000
    # a range has none of the over and under's own fields: a service that knows no range
    # reads `binaries` alone and never meets one
    for row in made["ranges"]:
        assert not {"level", "asks", "probability_yes"} & set(row)
        assert len(row["side_asks"]) == 3
    wide = made["ranges"][0]
    assert (wide["first_epoch"], wide["last_epoch"], wide["index"]) == (1097, 1103, 1)
    assert wide["levels"] == [3_000_598_682, 3_053_752_522]
    assert wide["probabilities"] == [948_957, 20_881, 30_162] and wide["samples"] == 214
    # the range of a Friday is on the epochs of that Friday's over and under, and closes with it
    this = made["binaries"][0]
    for key in ("first_epoch", "last_epoch", "settles_on", "closes_at", "times_out_at", "as_of"):
        assert wide[key] == this[key]


def test_a_proposed_card_is_priced_and_has_nothing_to_list_and_no_ask():
    made = chain.document(PUBLISHED, cards_with(), WHEN, NOW)
    rows = made["binaries"] + made["ranges"]
    assert {row["card"] for row in rows if row["approved"]} == {"SOL-BURN-7E"}
    proposed = [row for row in rows if not row["approved"]]
    assert {row["card"] for row in proposed} == set(CONTRACTS[1:])
    for row in proposed:
        assert row["listable"] is False
        assert all(ask is None for ask in row["side_asks"])
        if row["kind"] == "over_under":
            assert row["asks"] == {"yes": None, "no": None}
    # priced all the same: this Friday's contract of each has its levels and probabilities
    priced = {row["card"]: row for row in proposed if row["levels"] is not None}
    assert set(priced) == set(CONTRACTS[1:])
    assert priced["JITO-TIPS-7E"]["levels"] == [10_240_946_975]
    assert priced["JITO-TIPS-7E"]["probabilities"] == [713_954, 286_046]
    assert priced["SOL-APY-7E"]["levels"] == [34_858_361]
    assert priced["SOL-APY-7E"]["probability_yes"] == 965_116
    # and nothing of the file says a proposed contract may be listed, whatever the moment
    for moment in (NOW, NOW + 86_400, 1_796_200_385):
        later = chain.document(PUBLISHED, cards_with(), WHEN, moment)
        assert not any(row["listable"] or any(row["side_asks"])
                       for row in later["binaries"] + later["ranges"] if not row["approved"])


def test_the_owner_approves_a_card_by_naming_it_and_then_it_lists_and_quotes():
    made = chain.document(PUBLISHED, cards_with(approve_all), WHEN, NOW)
    assert made == json.loads((FIXTURES / "onchain_approved.json").read_bytes())
    rows = {(row["card"], row["last_epoch"]): row for row in made["binaries"] + made["ranges"]}
    assert all(row["approved"] for row in rows.values())
    assert [key for key, row in rows.items() if row["listable"]] == [
        (card, 1103) for card in CONTRACTS]
    assert rows["JITO-TIPS-7E", 1103]["asks"] == {"no": 773_954, "yes": 346_046}
    assert rows["SOL-APY-7E", 1103]["asks"] == {"no": 94_884, "yes": None}
    # a range's three sides: LOW is too sure to be offered, and MID and HIGH are
    assert rows["SOL-BURN-RANGE-7E", 1103]["side_asks"] == [None, 80_881, 90_162]
    # approving one card changes nothing of another's contracts
    plain = chain.document(PUBLISHED, cards_with(), WHEN, NOW)
    assert made["binaries"][:2] == plain["binaries"][:2] and made["indices"] == plain["indices"]
    one = chain.document(PUBLISHED, cards_with(
        lambda doc: doc["binary"]["listed"].append("SOL-BURN-RANGE-7E")), WHEN, NOW)
    assert one["binaries"] == plain["binaries"] and one["ranges"] == made["ranges"]


def test_each_index_is_priced_from_its_own_last_epoch():
    # the tips of epoch 1098 are not final yet: the tips, and the staking return made from
    # them, stand at 1097 while the burn stands at 1098
    behind = copy.deepcopy(PUBLISHED)
    for card in ("JITO-MEV-PERP", "SOL-APY-PERP"):
        behind["indices"][card]["rows"].pop()
    earlier = Timing(1097, WHEN.ended_at - WHEN.seconds, WHEN.seconds)
    made = chain.document(behind, cards_with(approve_all), {1098: WHEN, 1097: earlier}, NOW)
    rows = {(row["card"], row["last_epoch"]): row for row in made["binaries"] + made["ranges"]}
    assert rows["SOL-BURN-7E", 1103]["as_of"] == 1098
    tips = rows["JITO-TIPS-7E", 1103]
    # the same window, priced with one epoch of it observed where the burn has two
    assert (tips["as_of"], tips["observed"], tips["first_epoch"]) == (1097, 1, 1097)
    assert tips["closes_at"] == rows["SOL-BURN-7E", 1103]["closes_at"] and tips["listable"]
    assert rows["SOL-APY-7E", 1103]["as_of"] == 1097
    # the file's own epoch is the newest any index has observed
    assert (made["epoch"], made["ended_at"]) == (1098, WHEN.ended_at)
    assert made["indices"]["JITO-MEV-PERP"]["observations"][-1]["epoch"] == 1097
    # with no timing kept for 1097, the cards on those indices have no contract here
    burn_only = chain.document(behind, cards_with(approve_all), WHEN, NOW)
    assert {row["card"] for row in burn_only["binaries"] + burn_only["ranges"]} == {
        "SOL-BURN-7E", "SOL-BURN-RANGE-7E"}


def test_an_observations_hash_covers_what_it_was_made_from():
    row = PUBLISHED["indices"]["JITO-MEV-PERP"]["rows"][-1]
    held = chain.inputs_sha256("JITO-MEV-PERP", row)
    assert len(held) == 64 and held == chain.inputs_sha256("JITO-MEV-PERP", copy.deepcopy(row))
    for change in (
        lambda r: r.__setitem__("observation", "1318.040409"),
        lambda r: r.__setitem__("epoch", 1099),
        lambda r: r.__setitem__("source", "trillium"),
        lambda r: r["inputs"].pop(),
    ):
        other = copy.deepcopy(row)
        change(other)
        assert chain.inputs_sha256("JITO-MEV-PERP", other) != held
    assert chain.inputs_sha256("SOL-APY-PERP", row) != held


def test_an_epochs_timing_is_the_chains_clock_or_the_kept_history():
    store = Store(RECORDED)
    # the recorded store has the clock of epoch 1099 alone: 1098's timing is the history's
    assert chain.timing(store, FIXTURES / "trillium", 1098) == WHEN
    assert chain.timing(store, FIXTURES / "trillium", 1097) is None
    assert chain.timing(store, None, 1098) is None


def test_the_clock_is_used_where_it_has_both_ends_of_an_epoch(tmp_path):
    store = Store(tmp_path)
    for epoch, started in ((1098, 1_795_736_495), (1099, 1_795_829_273)):
        store.add({"kind": "clock", "epoch": epoch, "taken": started + 5, "parts": [],
                   "values": {"epoch_start_timestamp": started, "slot": 1, "unix_timestamp": 2}})
    assert chain.timing(store, None, 1098) == WHEN
    assert chain.timing(store, None, 1099) is None


def test_without_timing_no_contract_is_named_and_a_closed_one_is_not_offered():
    cards = cards_with()
    bare = chain.document(PUBLISHED, cards, None, NOW)
    assert bare["binaries"] == [] and bare["ranges"] == []
    assert (bare["epoch"], bare["ended_at"], bare["epoch_seconds"]) == (1098, None, None)
    # timing of another epoch than the last observed is no timing
    assert chain.document(PUBLISHED, cards, Timing(1097, 1, 2), NOW)["binaries"] == []
    # past the moment its entries stop, the week's contract has no offer and is not listed
    late = chain.document(PUBLISHED, cards, WHEN, 1_796_200_385)
    assert late["binaries"][0]["asks"] == {"yes": None, "no": None}
    assert not late["binaries"][0]["listable"]
    assert late["binaries"][0]["probability_yes"] == 44_186


def test_an_index_with_no_number_is_left_out_and_a_bad_number_is_refused():
    fewer = cards_with(lambda doc: doc["onchain"]["indices"].pop("SOL-APY-PERP"))
    made = chain.document(PUBLISHED, fewer, WHEN, NOW)
    assert sorted(made["indices"]) == ["JITO-MEV-PERP", "SOL-REV-PERP"]
    # and a card on an index with no number has no contract the chain could hold
    assert "SOL-APY-7E" not in {row["card"] for row in made["binaries"]}
    with pytest.raises(chain.ChainError, match="no index a number"):
        chain.document(PUBLISHED, cards_with(lambda doc: doc["onchain"].pop("indices")), WHEN, NOW)
    for change, said in (
        (lambda doc: doc["onchain"]["indices"].__setitem__("SOL-APY-PERP", 1), "one number"),
        (lambda doc: doc["onchain"]["indices"].__setitem__("SOL-APY-PERP", 0), "from 1 to"),
        (lambda doc: doc["onchain"]["indices"].__setitem__("SOL-BURN-7E", 9), "not an index"),
        (lambda doc: doc.__setitem__("onchain", []), "not a mapping"),
    ):
        with pytest.raises(Exception, match=said):
            cards_with(change)


def test_the_command_writes_the_file_and_says_what_is_missing(tmp_path, capsys):
    reports = tmp_path / "reports"
    args = ["--data", str(tmp_path / "data"), "--reports", str(reports)]
    assert main(args + ["onchain"]) == 1
    assert "run `python -m zkpi index` first" in capsys.readouterr().out
    reports.mkdir()
    (reports / "index.json").write_bytes((FIXTURES / "index.json").read_bytes())
    # with no timing kept, the indices are written and no contract is named
    assert main(args + ["onchain"]) == 0
    assert "no contract is named" in capsys.readouterr().out
    written = json.loads((reports / "onchain.json").read_bytes())
    assert written["binaries"] == [] and written["ranges"] == [] and len(written["indices"]) == 3
    assert written["indices"] == chain.document(PUBLISHED, cards_with(), WHEN, NOW)["indices"]


def test_the_command_names_every_cards_contracts_and_says_which_are_proposed(tmp_path, capsys):
    reports = tmp_path / "reports"
    reports.mkdir()
    (reports / "index.json").write_bytes((FIXTURES / "index.json").read_bytes())
    # the kept history gives epoch 1098's timing, which is the last epoch of all three indices
    past = tmp_path / "data" / "history" / "trillium"
    past.mkdir(parents=True)
    (past / "1098.json").write_bytes((FIXTURES / "trillium" / "1098.json").read_bytes())
    assert main(["--data", str(tmp_path / "data"), "--reports", str(reports), "onchain"]) == 0
    said = capsys.readouterr().out
    assert "no contract is named" not in said
    written = json.loads((reports / "onchain.json").read_bytes())
    assert [row["card"] for row in written["binaries"]] == [
        card for card in CONTRACTS[:3] for _ in range(2)]
    assert [row["card"] for row in written["ranges"]] == ["SOL-BURN-RANGE-7E"] * 2
    assert (written["epoch"], written["ended_at"], written["epoch_seconds"]) == (
        1098, WHEN.ended_at, WHEN.seconds)
    for card in CONTRACTS[1:]:
        assert f"{card} epochs" in said
    assert said.count("(proposed, not to be listed)") == 6
    # what each line says of the burn's own contracts depends on the day the test is run
    assert said.count("SOL-BURN-7E epochs") == 2


def test_protocol_revenue_indices_and_binaries_flow_to_onchain_when_observed():
    from zkpi import index as index_mod
    from zkpi.observe import Observation

    cards = cards_with()
    # Synthesize 45 epochs of Raydium USDC & Jupiter JUP sweeps ending at epoch 1098
    ray = {e: Observation(e, 10_000_000_000 + (e % 7) * 500_000_000, "chain", (f"r-{e}",))
           for e in range(1054, 1099)}
    jup = {e: Observation(e, 500_000_000_000 + (e % 5) * 20_000_000_000, "chain", (f"j-{e}",))
           for e in range(1054, 1099)}
    pub = copy.deepcopy(PUBLISHED)
    extra = index_mod.document({"raydium_usdc": ray, "jupiter_jup": jup}, cards)
    pub["indices"]["RAY-USDC-IDX"] = extra["indices"]["RAY-USDC-IDX"]
    pub["indices"]["JUP-BUYBACK-IDX"] = extra["indices"]["JUP-BUYBACK-IDX"]
    made = chain.document(pub, cards, WHEN, NOW)
    assert made["indices"]["RAY-USDC-IDX"]["id"] == 4
    assert made["indices"]["JUP-BUYBACK-IDX"]["id"] == 5
    by_card = {row["card"]: row for row in made["binaries"] if row["levels"] is not None}
    assert "RAY-USDC-7E" in by_card and by_card["RAY-USDC-7E"]["approved"]
    assert by_card["RAY-USDC-7E"]["index"] == 4 and by_card["RAY-USDC-7E"]["listable"]
    assert "JUP-BUYBACK-7E" in by_card and by_card["JUP-BUYBACK-7E"]["approved"]
    assert by_card["JUP-BUYBACK-7E"]["index"] == 5 and by_card["JUP-BUYBACK-7E"]["listable"]


def test_onchain_holds_back_in_progress_epoch_when_live_readings_exist(tmp_path):
    reports = tmp_path / "reports"
    reports.mkdir()
    pub = copy.deepcopy(PUBLISHED)
    # Simulate an intra-epoch SOL-REV-PERP reading for in-progress epoch 1099
    last = dict(pub["indices"]["SOL-REV-PERP"]["rows"][-1])
    last["epoch"] = 1099
    pub["indices"]["SOL-REV-PERP"]["rows"].append(last)
    (reports / "index.json").write_bytes(json.dumps(pub).encode())
    readings_dir = tmp_path / "data" / "readings"
    readings_dir.mkdir(parents=True)
    (readings_dir / "readings.jsonl").write_text(
        json.dumps({"epoch": 1098, "kind": "clock", "parts": [], "taken": 1,
                    "values": {"epoch_start_timestamp": 1_795_800_000, "slot": 1, "unix_timestamp": 1}}) + "\n"
        + json.dumps({"epoch": 1099, "kind": "clock", "parts": [], "taken": 2,
                      "values": {"epoch_start_timestamp": 1_795_891_500, "slot": 2, "unix_timestamp": 2}}) + "\n"
    )
    assert main(["--data", str(tmp_path / "data"), "--reports", str(reports), "onchain"]) == 0
    written = json.loads((reports / "onchain.json").read_bytes())
    burn_epochs = [row["epoch"] for row in written["indices"]["SOL-REV-PERP"]["observations"]]
    assert 1098 in burn_epochs and 1099 not in burn_epochs
    assert written["epoch"] == 1098
