"""The 7-step average, the collar and the binary, in whole numbers."""

import json
import random

import pytest

from zkpi import index
from zkpi.cli import CASES, main
from zkpi.index import hold, level, outcome, series, step, window_sum
from zkpi.observe import Observation
from tests.zkpi_support import cards_with


def seen(values, first=100, source="chain"):
    return {epoch: Observation(epoch, value, source, (f"in-{epoch}",))
            for epoch, value in enumerate(values, first) if value is not None}


def test_the_first_observation_seeds_the_average():
    assert step(None, 123, (2, 8)) == 123


def test_a_step_weighs_the_new_value_at_a_quarter_and_rounds_down():
    assert step(100, 200, (2, 8)) == 125
    assert step(0, 3, (2, 8)) == 0          # 0.75 rounds down
    assert step(7, 7, (2, 8)) == 7
    with pytest.raises(ValueError):
        step(1, -1, (2, 8))


def test_the_average_stays_between_its_last_value_and_the_new_one():
    rng = random.Random(7)
    for _ in range(2000):
        average, value = rng.randrange(10 ** 15), rng.randrange(10 ** 15)
        after = step(average, value, (2, 8))
        assert min(average, value) <= after <= max(average, value)


def test_the_index_is_never_outside_its_collar():
    rng = random.Random(11)
    for _ in range(2000):
        floor = rng.randrange(10 ** 12)
        cap = floor + rng.randrange(10 ** 12)
        value = rng.randrange(3 * 10 ** 12)
        assert floor <= hold(floor, cap, value) <= cap
    assert hold(5, 9, 7) == 7
    with pytest.raises(ValueError):
        hold(9, 5, 7)


def test_an_epoch_with_no_observation_leaves_the_index_where_it_was():
    cards = cards_with()
    card = cards.card("SOL-REV-PERP")
    rows = series(seen([200_000_000, None, 400_000_000]), card, cards)
    assert [row.epoch for row in rows] == [100, 101, 102]
    assert [row.observation for row in rows] == [200_000_000, None, 400_000_000]
    assert [row.average for row in rows] == [200_000_000, 200_000_000, 250_000_000]
    assert rows[1].source is None and rows[1].inputs == ()
    assert rows[2].inputs == ("in-102",)


def test_the_average_is_kept_whole_and_only_the_index_is_held():
    def tight(document):
        document["cards"][0]["collar"] = {"floor": "100", "cap": "300", "status": "proposed"}
    cards = cards_with(tight)
    rows = series(seen([50_000_000, 50_000_000, 2_000_000_000]), cards.card("SOL-REV-PERP"),
                  cards)
    assert [row.index for row in rows] == [100_000_000, 100_000_000, 300_000_000]
    assert rows[2].average == (2 * 2_000_000_000 + 6 * 50_000_000) // 8


def test_no_observation_gives_no_series():
    cards = cards_with()
    assert series({}, cards.card("SOL-REV-PERP"), cards) == []


def test_the_cases_file_is_what_the_code_gives():
    # The program's copy in Rust is tested against this file, so it must not drift.
    assert main(["cases", "--check"]) == 0
    cases = json.loads(CASES.read_text())
    assert len(cases["averages"]) == 44 and len(cases["binaries"]) == 30
    assert len(cases["levels"]) == 20
    for case in cases["averages"]:
        average = None
        alpha = tuple(case["alpha"])
        for value, expect in zip(case["observations"], case["expect"]):
            if value is not None:
                average = step(average, int(value), alpha)
            assert str(average) == expect["average"]
            assert int(case["floor"]) <= int(expect["index"]) <= int(case["cap"])


def test_a_binarys_value_is_the_sum_of_its_seven_epochs():
    values = seen([10, 20, 30, 40, 50, 60, 70, 80])
    assert window_sum(values, 106, 7) == 280
    assert window_sum(values, 107, 7) == 350
    del values[103]
    assert window_sum(values, 106, 7) is None      # an epoch is missing: no value


def test_yes_is_paid_at_or_above_the_level():
    assert outcome(280, 280) == "yes" and outcome(281, 280) == "yes"
    assert outcome(279, 280) == "no"


def test_the_level_is_the_median_of_the_sums_before_the_window():
    flat = seen([10] * 28)
    assert level(flat, 128, 7) == 70
    rising = seen(list(range(28)))
    # 22 sums of seven in a row: 21, 28, ..., 168. The two middle ones are 91 and 98.
    assert level(rising, 128, 7) == (91 + 98) // 2
    assert level(rising, 129, 7) is None            # epoch 128 was never observed
    del rising[110]
    assert level(rising, 128, 7) is None


def test_the_published_document_names_the_card_the_code_and_every_input():
    cards = cards_with()
    observations = {"burn": seen([200_000_000, 210_000_000], source="trillium"),
                    "tips": seen([1_300_000_000]), "apy": {}}
    doc = index.document(observations, cards)
    assert doc["code_sha256"] == index.code_sha256() and len(doc["code_sha256"]) == 64
    assert doc["sources"] == ["chain", "trillium"] and doc["alpha"] == [2, 8]
    burn = doc["indices"]["SOL-REV-PERP"]
    assert burn["card_sha256"] == cards.hash_of("SOL-REV-PERP")
    assert burn["rows"][1] == {"epoch": 101, "observation": "210", "average": "202.5",
                               "index": "202.5", "source": "trillium", "inputs": ["in-101"]}
    assert doc["indices"]["SOL-APY-PERP"]["rows"] == []
    assert index.latest(doc, "SOL-APY-PERP") is None
    assert index.latest(doc, "JITO-MEV-PERP")["epoch"] == 100
    assert "worth nothing" in doc["what"]
    # the same document is always the same bytes
    assert index.dump(doc) == index.dump(json.loads(index.dump(doc)))
