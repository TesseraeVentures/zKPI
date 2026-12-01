"""A slope's split and the fee on entering one, in whole numbers."""

import json
import random

import pytest

from zkpi import slope
from zkpi.slope import (BPS, CASES, FEE_PART, HIGH, LOW, MAX_FEE_BPS, MAX_UNITS, MOST, PAYOUT,
                        PRICE_ONE, entry, main, paid, split)


def test_the_unit_is_split_by_where_the_value_falls_between_the_levels():
    # one unit of the slope from 100 to 200: nothing to the high side at or below 100, all of
    # it at or above 200, and in between its share of the way up
    assert split(1, 0, 100, 200) == (0, PAYOUT)
    assert split(1, 100, 100, 200) == (0, PAYOUT)
    assert split(1, 125, 100, 200) == (250_000, 750_000)
    assert split(1, 200, 100, 200) == (PAYOUT, 0)
    assert split(1, 10 ** 12, 100, 200) == (PAYOUT, 0)
    # the high side is rounded down to the mint's smallest unit and the low side has the rest
    assert split(1, 1, 0, 3) == (333_333, 666_667)
    assert split(7, 2, 0, 3) == (4_666_666, 2_333_334)


def test_the_two_parts_always_make_exactly_one_payout_a_unit():
    rng = random.Random(11)
    for _ in range(5000):
        low = rng.randrange(0, 10 ** 15)
        high = low + rng.randrange(1, 10 ** 15)
        units, value = rng.randrange(1, MAX_UNITS + 1), rng.randrange(0, 3 * 10 ** 15)
        to_high, to_low = split(units, value, low, high)
        assert to_high >= 0 and to_low >= 0 and to_high + to_low == units * PAYOUT
        assert value > low or to_high == 0
        assert value < high or to_low == 0


def test_the_high_side_does_not_fall_as_the_value_rises():
    rng = random.Random(12)
    for _ in range(2000):
        low = rng.randrange(0, 10 ** 9)
        high = low + rng.randrange(1, 10 ** 9)
        units = rng.randrange(1, MAX_UNITS + 1)
        first, second = sorted(rng.randrange(0, 3 * 10 ** 9) for _ in range(2))
        assert split(units, first, low, high)[0] <= split(units, second, low, high)[0]
        assert split(units, first, low, high)[1] >= split(units, second, low, high)[1]


def test_a_call_and_a_put_are_the_two_sides_of_a_slope():
    # A call struck at 300 on an index capped at 900 is the high side of the slope from 300
    # to 900: nothing at or below the strike, the whole unit at the cap.
    assert paid(HIGH, 10, 300, 300, 900) == (0, 10 * PAYOUT)
    assert paid(HIGH, 10, 600, 300, 900) == (5 * PAYOUT, 5 * PAYOUT)
    assert paid(HIGH, 10, 900, 300, 900) == (10 * PAYOUT, 0)
    # A put struck at 300 on an index with a floor of 100 is the low side of the slope from
    # 100 to 300: the whole unit at the floor, nothing at or above the strike.
    assert paid(LOW, 10, 100, 100, 300) == (10 * PAYOUT, 0)
    assert paid(LOW, 10, 250, 100, 300) == (2_500_000, 7_500_000)
    assert paid(LOW, 10, 300, 100, 300) == (0, 10 * PAYOUT)
    # the taker's part and the maker's are the two parts of the same split
    for side in (LOW, HIGH):
        to_taker, to_maker = paid(side, 3, 1, 0, 7)
        assert to_taker + to_maker == 3 * PAYOUT
    assert paid(LOW, 3, 1, 0, 7)[0] == paid(HIGH, 3, 1, 0, 7)[1]


def test_the_fee_is_the_lower_of_the_fee_on_the_payout_and_a_tenth_of_what_the_taker_pays():
    # 250 units at 0.62 with a fee of 0.15%: the taker pays 155.00, and the fee on the payout,
    # 0.375, is far below a tenth of that
    assert entry(250, 620_000, 15) == (155 * PAYOUT, 95 * PAYOUT, 375_000)
    # an option far from its strike, at 0.001 a unit: the taker pays 0.25 and the fee is a
    # tenth of that, not the 0.375 the payout would give
    assert entry(250, 1_000, 15) == (250_000, 250 * PAYOUT - 250_000, 25_000)
    # the two meet at a price of 0.015, and each is rounded up
    assert entry(1, 15_000, 15) == (15_000, 985_000, 1_500)
    assert entry(1, 14_999, 15)[2] == 1_500        # a tenth of 14,999, rounded up
    assert entry(1, 15_001, 15)[2] == 1_500        # the fee on the payout
    assert entry(1, 1, 15) == (1, PAYOUT - 1, 1)
    assert entry(1, 1, 0)[2] == 0
    rng = random.Random(13)
    for _ in range(3000):
        units, price = rng.randrange(1, MAX_UNITS + 1), rng.randrange(1, PRICE_ONE)
        fee_bps = rng.randrange(0, MAX_FEE_BPS + 1)
        taker, maker, fee = entry(units, price, fee_bps)
        assert taker > 0 and maker > 0 and taker + maker == units * PAYOUT
        assert fee == min(-(-units * PAYOUT * fee_bps // BPS), -(-taker // FEE_PART))
        assert 0 <= fee <= units * PAYOUT // 10


def test_what_a_slope_cannot_be_is_refused():
    for units in (0, -1, MAX_UNITS + 1):
        with pytest.raises(ValueError):
            split(units, 5, 0, 10)
        with pytest.raises(ValueError):
            entry(units, 500_000, 15)
    for low, high in ((5, 5), (6, 5), (-1, 5)):
        with pytest.raises(ValueError):
            split(1, 5, low, high)
    with pytest.raises(ValueError):
        split(1, -1, 0, 10)
    for price in (0, -1, PRICE_ONE):
        with pytest.raises(ValueError):
            entry(1, price, 15)
    for fee_bps in (-1, MAX_FEE_BPS + 1):
        with pytest.raises(ValueError):
            entry(1, 500_000, fee_bps)
    with pytest.raises(ValueError):
        paid(2, 1, 5, 0, 10)


def test_the_cases_file_is_what_the_code_gives(tmp_path, capsys):
    # The program's copy in Rust is tested against this file, so it must not drift.
    assert main(["--check"]) == 0
    cases = json.loads(CASES.read_text())
    assert cases == slope.cases()
    assert (len(cases["splits"]), len(cases["entries"]), len(cases["contracts"])) == (82, 51, 24)

    below = at_top = between = 0
    for case in cases["splits"]:
        units, value, low, high = (int(case[name]) for name in ("units", "value", "low", "high"))
        assert split(units, value, low, high) == (int(case["to_high"]), int(case["to_low"]))
        below += value <= low
        at_top += value >= high
        between += low < value < high
    assert below > 10 and at_top > 10 and between > 20
    # the largest numbers the program holds are among them
    assert any(int(case["high"]) == MOST and int(case["units"]) == MAX_UNITS
               for case in cases["splits"])

    a_tenth = of_payout = 0
    for case in cases["entries"]:
        units, price, fee_bps = (int(case[name]) for name in ("units", "price", "fee_bps"))
        taker, maker, fee = entry(units, price, fee_bps)
        assert (taker, maker, fee) == (int(case["taker"]), int(case["maker"]), int(case["fee"]))
        if fee < -(-units * PAYOUT * fee_bps // BPS):
            a_tenth += 1
        elif fee < -(-taker // FEE_PART):
            of_payout += 1
    assert a_tenth > 10 and of_payout > 10

    split_in_two = 0
    for case in cases["contracts"]:
        value = sum(int(seen) for seen in case["observations"])
        assert str(value) == case["value"] and 1 <= len(case["observations"]) <= slope.MAX_EPOCHS
        low, high = int(case["low"]), int(case["high"])
        for stake in case["stakes"]:
            units = taker_paid = maker_locked = fees = 0
            for taken in stake["entries"]:
                taker, maker, fee = entry(int(taken["units"]), int(taken["price"]),
                                          case["fee_bps"])
                units, fees = units + int(taken["units"]), fees + fee
                taker_paid, maker_locked = taker_paid + taker, maker_locked + maker
            assert (str(units), str(taker_paid), str(maker_locked), str(fees)) == (
                stake["units"], stake["taker_paid"], stake["maker_locked"], stake["fees"])
            to_taker, to_maker = paid(stake["side"], units, value, low, high)
            assert (str(to_taker), str(to_maker)) == (stake["to_taker"], stake["to_maker"])
            # a claim empties exactly what the stake's two sides put into the escrow
            assert to_taker + to_maker == taker_paid + maker_locked
            split_in_two += to_taker > 0 and to_maker > 0
    assert split_in_two > 20
    assert any(len(case["observations"]) == slope.MAX_EPOCHS for case in cases["contracts"])

    # a file that is not what the code gives is said to be so, and nothing is written over it
    other = tmp_path / "slope_cases.json"
    other.write_text("{}\n")
    assert main(["--check", "--path", str(other)]) == 1
    assert "is not what the code gives" in capsys.readouterr().err
    assert other.read_text() == "{}\n"
    assert main(["--path", str(other)]) == 0
    assert other.read_bytes() == CASES.read_bytes()
