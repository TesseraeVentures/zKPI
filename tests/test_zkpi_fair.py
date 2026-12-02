"""The price file the perps services read, made from the indices."""

import json
import random

import pytest

from zkpi import fair, index
from zkpi.fair import issue_of, price_file, roll
from zkpi.observe import Observation
from zkpi.units import decimal
from tests.zkpi_support import FIXTURES, cards_with

# what maker/maker-state and program/services/src/numbers.rs read from a row
READ_BY_THE_SERVICES = ("target", "anchor", "fair", "daily_move", "roll_per_day", "floor",
                        "window_days", "margin_move")


def seen(values, source="chain"):
    return {epoch: Observation(epoch, value, source, ("in",)) for epoch, value in
            enumerate(values, 1090)}


def measured(move, rule="none"):
    return {"move": move, "roll": {"rule": rule}}


def made(cards=None, burn=(400_000_000, 440_000_000), rules=None):
    cards = cards or cards_with()
    observations = {"burn": seen(list(burn)), "tips": seen([1_300_000_000, 1_500_000_000]),
                    "apy": seen([5_000_000, 5_100_000], source="trillium")}
    doc = index.document(observations, cards)
    rules = rules or {}
    calibration = {"markets": {
        "SOL-REV-PERP": measured("11.022502", rules.get("burn", "none")),
        "JITO-MEV-PERP": measured("56.902942"),
        "SOL-APY-PERP": measured("0.006674", "persistence")}}
    return cards, doc, calibration


def test_an_epoch_is_written_as_the_date_that_many_days_after_1970():
    assert issue_of(0) == "1970-01-01"
    assert issue_of(1098) == "1973-01-03" and issue_of(1099) == "1973-01-04"


def test_each_perp_is_a_row_the_services_can_read():
    cards, doc, calibration = made()
    file = price_file(doc, calibration, cards, "f" * 64)
    assert file["issue"] == "1972-12-27" and file["epoch"] == 1091
    assert [row["target"] for row in file["rows"]] == ["SOL-REV-PERP", "JITO-MEV-PERP",
                                                       "SOL-APY-PERP"]
    for row in file["rows"]:
        for key in READ_BY_THE_SERVICES:
            assert key in row
            if key not in ("target", "anchor"):
                assert isinstance(row[key], (int, float)) and not isinstance(row[key], bool)
        assert row["anchor"] == "7E" and row["window_days"] == 7
        assert row["daily_move"] > 0 and row["margin_move"] >= row["daily_move"]
        assert row["floor"] <= row["fair"] <= row["cap"]
        assert row["collar_status"] == "approved"
    assert set(file["quoting"]) == {"risk_aversion", "fill_decay", "arrival",
                                    "min_half_spread_moves", "max_inventory",
                                    "convex_inventory", "slot_cap", "surge"}
    assert file["unpriced"] == []
    assert "worth nothing" in file["what"]


def test_fair_is_the_index_and_the_margin_move_is_the_larger_of_the_two():
    cards, doc, calibration = made()
    rows = {row["target"]: row for row in price_file(doc, calibration, cards, "f" * 64)["rows"]}
    burn = rows["SOL-REV-PERP"]
    assert burn["fair"] == 410.0 and burn["average"] == "410"      # (2*440 + 6*400) / 8
    assert burn["margin_move"] == burn["daily_move"] == 11.022502   # above 1% of 410
    stake = rows["SOL-APY-PERP"]
    assert stake["daily_move"] == 0.006674
    assert stake["margin_move"] == 0.05025                          # 1% of 5.025
    assert stake["observation_source"] == "trillium"


def test_the_roll_is_the_step_that_can_be_seen_coming():
    alpha = (2, 8)
    assert roll(400, 440, 0, 10_000, alpha, "none") == 0
    assert roll(400, 440, 0, 10_000, alpha, "persistence") == 10
    assert roll(400, 360, 0, 10_000, alpha, "persistence") == -10
    assert roll(400, None, 0, 10_000, alpha, "persistence") == 0
    # at a bound the index cannot follow the average, so nothing is seen coming
    assert roll(400, 440, 0, 400, alpha, "persistence") == 0
    assert roll(400, 440, 0, 405, alpha, "persistence") == 5
    assert roll(400, 360, 400, 900, alpha, "persistence") == 0
    with pytest.raises(ValueError, match="not a rule"):
        roll(400, 440, 0, 10_000, alpha, "trend")


def test_a_market_gets_a_roll_only_where_the_calibration_found_one():
    cards, doc, calibration = made()
    rows = {row["target"]: row for row in price_file(doc, calibration, cards, "f" * 64)["rows"]}
    assert rows["SOL-REV-PERP"]["roll_per_day"] == 0.0
    assert rows["SOL-REV-PERP"]["roll_by"] == "none"
    # average 5.025, last observation 5.1: a quarter of the way is 0.01875
    assert rows["SOL-APY-PERP"]["roll_per_day"] == 0.01875
    assert rows["SOL-APY-PERP"]["roll_by"] == "persistence"


def test_an_epoch_with_no_observation_is_marked_stale():
    cards = cards_with()
    observations = {"burn": {1090: Observation(1090, 400_000_000, "chain", ()),
                             1092: Observation(1092, 400_000_000, "chain", ())},
                    "tips": seen([1, 2]), "apy": seen([5_000_000, 5_000_000])}
    doc = index.document(observations, cards)
    _, _, calibration = made()
    file = price_file(doc, calibration, cards, "f" * 64)
    assert file["epoch"] == 1091            # the newest epoch every market has a value for
    burn = file["rows"][0]
    assert burn["stale"] is True and burn["observation"] is None and burn["fair"] == 400.0


def test_trillium_is_credited_only_where_its_values_are_used():
    cards, doc, calibration = made()
    assert price_file(doc, calibration, cards, "f" * 64)["credits"] == [
        "Read from Solana mainnet", "Fueled By Trillium | Solana (CC BY 4.0)"]
    doc["sources"] = ["chain"]
    assert price_file(doc, calibration, cards, "f" * 64)["credits"] == [
        "Read from Solana mainnet"]


def test_prices_made_under_another_card_are_refused():
    cards, doc, calibration = made()
    def change(document):
        document["cards"][0]["formula"] += " Changed."
    with pytest.raises(ValueError, match="made under another card"):
        price_file(doc, calibration, cards_with(change), "f" * 64)


def test_a_market_with_no_value_yet_stops_the_file():
    cards = cards_with()
    doc = index.document({"burn": seen([1, 2]), "tips": {}, "apy": seen([1, 2])}, cards)
    with pytest.raises(ValueError, match="no index value yet for JITO-MEV-PERP"):
        price_file(doc, made()[2], cards, "f" * 64)


def test_a_market_that_was_not_calibrated_is_listed_as_unpriced():
    cards, doc, calibration = made()
    del calibration["markets"]["JITO-MEV-PERP"]
    calibration["markets"]["SOL-REV-PERP"]["move"] = "0"
    file = price_file(doc, calibration, cards, "f" * 64)
    assert [row["target"] for row in file["rows"]] == ["SOL-APY-PERP"]
    assert file["unpriced"] == [{"target": "SOL-REV-PERP", "why": "its measured move is zero"},
                                {"target": "JITO-MEV-PERP", "why": "not calibrated"}]


def test_six_decimals_survive_the_trip_through_a_json_number():
    # the services round a JSON number to the nearest millionth
    rng = random.Random(5)
    for _ in range(5000):
        value = rng.randrange(0, 10 ** 13)
        through = json.loads(json.dumps(float(decimal(value))))
        assert round(through * 1_000_000) == value


def test_the_price_file_of_epoch_1098_made_on_28_november_2026():
    # The file as it was made that day from mainnet's readings and Trillium's history.
    # program/services/tests/zkpi_prices.rs reads the same file with the services' parser.
    file = json.loads((FIXTURES / "fair_values.json").read_text())
    assert file["issue"] == "1973-01-03" and file["epoch"] == 1098
    rows = {row["target"]: row for row in file["rows"]}
    assert rows["SOL-REV-PERP"]["fair"] == 427.336257
    assert rows["JITO-MEV-PERP"]["fair"] == 1478.442565
    assert rows["SOL-APY-PERP"]["fair"] == 5.044975
    for row in rows.values():
        for key in READ_BY_THE_SERVICES:
            assert key in row
        assert row["collar_status"] == "approved"


def test_the_command_says_what_is_missing(tmp_path, capsys):
    cards = cards_with()
    assert fair.run(cards, tmp_path / "index.json", tmp_path / "calibration.json",
                    tmp_path / "out.json") == 1
    assert "run `python -m zkpi index` first" in capsys.readouterr().out
    cards, doc, calibration = made()
    (tmp_path / "index.json").write_bytes(index.dump(doc))
    (tmp_path / "calibration.json").write_text(json.dumps(calibration))
    assert fair.run(cards, tmp_path / "index.json", tmp_path / "calibration.json",
                    tmp_path / "out.json") == 0
    written = json.loads((tmp_path / "out.json").read_text())
    assert len(written["rows"]) == 10 and len(written["index_sha256"]) == 64
    targets = {row["target"] for row in written["rows"]}
    assert targets == {
        "SOL-REV-PERP", "JITO-MEV-PERP", "SOL-APY-PERP",
        "VAT-BURN", "STK-FLOW", "SOL-SOFR", "PRIV-TX",
        "EQTY-MCAP", "X402-VOL", "RWA-PUMP",
    }
    for row in written["rows"]:
        assert row["floor"] <= row["fair"] <= row["cap"]
        assert row["daily_move"] > 0
        assert row["margin_move"] >= row["daily_move"]
    by_id = {row["target"]: row for row in written["rows"]}
    assert by_id["STK-FLOW"]["daily_move"] == 0.45
    assert by_id["SOL-SOFR"]["daily_move"] == 42.0
