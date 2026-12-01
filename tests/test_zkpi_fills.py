"""The fills on markets with a cap that the three copies of the fill rule are held to
(`zkpi/fills.py`, `docs/zkpi_program.md`, part A)."""

from __future__ import annotations

import copy
import json
from pathlib import Path

from zkpi import fills
from zkpi.cli import FILL_CASES, FILL_PRICES, main

PRICES = json.loads(Path(FILL_PRICES).read_text())


def test_each_perp_is_priced_where_its_collar_matters():
    listed = fills.markets(PRICES)
    assert len(listed) == 8 * len(PRICES["rows"]) == 24
    by_name = {market["market"]: market for market in listed}
    burn = PRICES["rows"][0]
    assert burn["market"] == "SOL-REV-PERP"
    at_index = by_name["SOL-REV-PERP index"]
    assert (at_index["fair"], at_index["floor"], at_index["cap"]) == (427.336257, 0.0, 2400.0)
    assert by_name["SOL-REV-PERP at cap"]["fair"] == 2400.0
    assert by_name["SOL-REV-PERP at floor"]["fair"] == 0.0
    assert by_name["SOL-REV-PERP cap only"]["floor"] is None
    narrow = by_name["SOL-APY-PERP narrow"]
    assert narrow["floor"] < narrow["fair"] < narrow["cap"]
    assert narrow["cap"] - narrow["floor"] < 2 * narrow["daily_move"]
    outside = by_name["JITO-MEV-PERP above cap"]
    assert outside["fair"] > outside["cap"]
    # every number a market carries has no more than six decimals, as the program holds it
    for market in listed:
        for name in ("fair", "floor", "cap"):
            value = market[name]
            assert value is None or round(value, 6) == value


def test_the_kept_cases_are_what_the_rule_gives_and_stay_in_their_collars():
    made = fills.cases(PRICES)
    kept = json.loads(Path(FILL_CASES).read_text())
    assert fills.same(kept, made) and main(["cases", "--check"]) == 0
    by_name = {market["market"]: market for market in made["markets"]}
    assert len(made["cases"]) == 24 * len(fills.INVENTORIES) * len(fills.SIZES) * 2 == 1200
    at_cap = at_floor = nothing = part = 0
    for case in made["cases"]:
        market = by_name[case["market"]]
        if case["price"] is None:
            assert case["filled"] == 0.0 and case["refused"] == abs(case["size"])
            nothing += 1
            continue
        assert case["price"] <= market["cap"]
        assert market["floor"] is None or case["price"] >= market["floor"]
        at_cap += case["price"] == market["cap"]
        at_floor += case["price"] == market["floor"]
        part += case["refused"] > 0
    assert at_cap > 100 and at_floor > 100 and part > 100
    # a market above its cap fills nothing, and so does a trade the limits refuse outright
    above = sum(case["market"].endswith("above cap") for case in made["cases"])
    assert nothing > above == 150


def test_a_kept_file_is_held_to_the_code_by_shape_names_and_numbers():
    made = fills.cases(PRICES)
    # the last bit of a price may differ from one machine's logarithm to another's
    near = copy.deepcopy(made)
    near["cases"][0]["price"] *= 1 + 1e-14
    assert fills.same(near, made)
    for change in (
        lambda doc: doc["cases"][0].__setitem__("price", doc["cases"][0]["price"] + 1e-6),
        lambda doc: doc["cases"][0].__setitem__("market", "another"),
        lambda doc: doc["cases"].pop(),
        lambda doc: doc["markets"][0].__setitem__("floor", None),
        lambda doc: doc["cases"][0].__setitem__("price", None),
        lambda doc: doc.__setitem__("extra", 1),
        lambda doc: doc["quoting"].__setitem__("surge", True),
    ):
        other = copy.deepcopy(made)
        change(other)
        assert not fills.same(other, made)
