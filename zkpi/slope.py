"""A slope: the kind of contract an option is made of, in whole numbers.

A slope has two levels, a low and a high, and two sides: 0 is the low side and 1 the high
side. Its value is the sum of the final observations of its window, as a binary's is. Each
unit holds exactly one payout in the escrow, and at settlement the unit is split:

    high side = units * payout * (value held between low and high - low) // (high - low)
    low side  = the rest

A call struck at K is the high side of the slope from K to the index's cap, and a put struck
at K is the low side of the slope from the index's floor to K.

Entering one is entering a binary: the taker pays the price of a unit, rounded up to the
mint's smallest unit, for each unit, and the maker locks the rest. The fee is the lower of
the fee on the payout and a tenth of what the taker pays, each rounded up.

The program's copy (`program/core/src/kpi.rs`) must agree with this one to the last digit:
`python -m zkpi.slope` writes the file both are tested against, and `--check` says whether
the file is what this code gives.

Everything here is for a test on Solana devnet with test tokens that are worth nothing.
"""

from __future__ import annotations

import argparse
import json
import random
import sys
from pathlib import Path
from typing import Any

# what one unit of a contract pays, in the mint's smallest unit, and one as a price
PAYOUT = 1_000_000
PRICE_ONE = 1_000_000
# one as a fee: a fee is in hundredths of a percent of the payout
BPS = 10_000
MAX_FEE_BPS = 1_000
MAX_UNITS = 1_000_000_000
# the most epochs a contract may name
MAX_EPOCHS = 32
# the fee on entering a slope is no more than one part in this many of what the taker pays
FEE_PART = 10
# the largest whole number the program holds
MOST = 2 ** 63 - 1

LOW, HIGH = 0, 1
CASES_SEED = 20261129
CASES = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "zkpi" / "slope_cases.json"


def split(units: int, value: int, low: int, high: int) -> tuple[int, int]:
    """What `units` of a slope from `low` to `high` pay at `value`: the high side's part,
    rounded down to the mint's smallest unit, and the low side's, which is the rest."""
    if not 0 < units <= MAX_UNITS:
        raise ValueError("the units are nothing or beyond the limit")
    if low < 0 or low >= high:
        raise ValueError("a slope's levels rise from a low that is not below nothing")
    if value < 0:
        raise ValueError("a value is never negative")
    total = units * PAYOUT
    above = max(low, min(high, value)) - low
    to_high = total * above // (high - low)
    return to_high, total - to_high


def entry(units: int, price: int, fee_bps: int) -> tuple[int, int, int]:
    """The money of an entry of `units` at `price` into a slope: what the taker pays into the
    escrow, what the maker locks there beside it, and the fee the taker pays on top."""
    if not 0 < units <= MAX_UNITS:
        raise ValueError("the units are nothing or beyond the limit")
    if not 0 < price < PRICE_ONE:
        raise ValueError("a price is above nothing and below one")
    if not 0 <= fee_bps <= MAX_FEE_BPS:
        raise ValueError("the fee is beyond the limit")
    total = units * PAYOUT
    taker = units * -(-price * PAYOUT // PRICE_ONE)
    of_payout = -(-total * fee_bps // BPS)
    a_tenth = -(-taker // FEE_PART)
    return taker, total - taker, min(of_payout, a_tenth)


def paid(side: int, units: int, value: int, low: int, high: int) -> tuple[int, int]:
    """Who a stake's escrow goes to once the slope has settled at `value`: the taker is paid
    their side's part, and the maker the other."""
    if side not in (LOW, HIGH):
        raise ValueError("a slope has a low side, 0, and a high side, 1")
    to_high, to_low = split(units, value, low, high)
    return (to_high, to_low) if side == HIGH else (to_low, to_high)


def _a_split(units: int, value: int, low: int, high: int) -> dict[str, str]:
    to_high, to_low = split(units, value, low, high)
    return {"units": str(units), "value": str(value), "low": str(low), "high": str(high),
            "to_high": str(to_high), "to_low": str(to_low)}


def _an_entry(units: int, price: int, fee_bps: int) -> dict[str, str]:
    taker, maker, fee = entry(units, price, fee_bps)
    return {"units": str(units), "price": str(price), "fee_bps": str(fee_bps),
            "taker": str(taker), "maker": str(maker), "fee": str(fee)}


def cases() -> dict[str, Any]:
    """The cases the program's copy of the split and of the fee is held to. The same seed
    always gives the same file."""
    rng = random.Random(CASES_SEED)

    splits = []
    for number in range(60):
        scale = rng.choice((10, 10 ** 3, 10 ** 6, 10 ** 9, 10 ** 12, 10 ** 15))
        low = rng.randrange(0, scale)
        high = low + rng.randrange(1, 2 * scale)
        value = rng.choice((
            rng.randrange(0, low + 1), low, low + 1, high - 1, high, high + 1,
            rng.randrange(low, high + 1), rng.randrange(low, high + 1),
            rng.randrange(high, high + 2 * scale),
        ))
        units = rng.choice((1, 2, 3, 7, rng.randrange(1, 1_000), rng.randrange(1, MAX_UNITS + 1),
                            MAX_UNITS))
        splits.append(_a_split(units, value, low, high))
    # the edges, written out: a value at and beside each level, a slope one wide, a third that
    # does not divide, and the largest numbers the program holds
    for units, value, low, high in (
        (1, 0, 0, 1), (1, 1, 0, 1), (1, 2, 0, 1),
        (5, 99, 100, 200), (5, 100, 100, 200), (5, 101, 100, 200),
        (5, 199, 100, 200), (5, 200, 100, 200), (5, 201, 100, 200),
        (1, 1, 0, 3), (1, 2, 0, 3), (7, 1, 0, 3), (7, 2, 0, 3),
        (MAX_UNITS, 1, 0, 3), (MAX_UNITS, 2, 0, 3),
        (MAX_UNITS, MOST - 1, 0, MOST), (MAX_UNITS, MOST, 0, MOST),
        (MAX_UNITS, MOST - 1, MOST - 2, MOST), (MAX_UNITS, MOST, MOST - 1, MOST),
        (MAX_UNITS, 1, 0, MOST), (1, MOST // 2, 0, MOST), (MAX_UNITS, MOST // 3, 1, MOST - 1),
    ):
        splits.append(_a_split(units, value, low, high))

    entries = []
    for number in range(40):
        units = rng.choice((1, 2, 10, rng.randrange(1, 10_000), rng.randrange(1, MAX_UNITS + 1)))
        price = rng.choice((1, 9, 10, 11, 1_499, 1_500, 1_501, 15_000, PRICE_ONE - 1,
                            rng.randrange(1, 20_000), rng.randrange(1, PRICE_ONE)))
        fee_bps = rng.choice((0, 1, 15, 15, 15, 100, MAX_FEE_BPS))
        entries.append(_an_entry(units, price, fee_bps))
    # At 15 hundredths of a percent the two fees meet at a price of 0.015: below it the tenth
    # of what the taker pays is the lower, above it the fee on the payout. And the limits.
    for units, price, fee_bps in (
        (1, 1, 15), (1, 14_999, 15), (1, 15_000, 15), (1, 15_001, 15), (250, 620_000, 15),
        (3, 5, 15), (1, 1, 0), (1, 1, MAX_FEE_BPS), (MAX_UNITS, 1, MAX_FEE_BPS),
        (MAX_UNITS, PRICE_ONE - 1, MAX_FEE_BPS), (MAX_UNITS, 333_333, 15),
    ):
        entries.append(_an_entry(units, price, fee_bps))

    contracts = []
    for number in range(24):
        epochs = rng.choice((1, 2, 7, 7, 14, 28, MAX_EPOCHS))
        observations = [rng.randrange(0, 10 ** 9) for _ in range(epochs)]
        value = sum(observations)
        width = rng.randrange(1, max(2, value // 2 + 2))
        # most with the value between the levels, some with it at or beyond one of them
        low = max(0, rng.choice((value - width // 2, value - width // 3, value - width + 1,
                                 value + 1, value - 2 * width, value)))
        high = low + width
        fee_bps = rng.choice((0, 15, 15, 100))
        stakes = []
        for side in (LOW, HIGH, rng.choice((LOW, HIGH))):
            units, taker_paid, maker_locked, fees = 0, 0, 0, 0
            taken = []
            for _ in range(rng.randrange(1, 4)):
                size, price = rng.randrange(1, 5_000), rng.randrange(1, PRICE_ONE)
                taker, maker, fee = entry(size, price, fee_bps)
                units, fees = units + size, fees + fee
                taker_paid, maker_locked = taker_paid + taker, maker_locked + maker
                taken.append({"units": str(size), "price": str(price)})
            to_taker, to_maker = paid(side, units, value, low, high)
            assert to_taker + to_maker == taker_paid + maker_locked == units * PAYOUT
            stakes.append({"side": side, "entries": taken, "units": str(units),
                           "taker_paid": str(taker_paid), "maker_locked": str(maker_locked),
                           "fees": str(fees), "to_taker": str(to_taker),
                           "to_maker": str(to_maker)})
        contracts.append({"observations": [str(seen) for seen in observations],
                          "low": str(low), "high": str(high), "value": str(value),
                          "fee_bps": fee_bps, "stakes": stakes})
    return {"seed": CASES_SEED,
            "note": "every number is a whole number: a value and a level in millionths of the "
                    "index's unit, money in the mint's smallest unit, a price in millionths of "
                    "the payout. Side 0 is the low side and side 1 the high side.",
            "splits": splits, "entries": entries, "contracts": contracts}


def dump(doc: dict[str, Any]) -> bytes:
    """The bytes the cases are written as: the same cases always give the same bytes."""
    return (json.dumps(doc, indent=1, sort_keys=True) + "\n").encode()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="python -m zkpi.slope",
        description="Write the cases the program's copy of a slope's split and fee is held to.")
    parser.add_argument("--check", action="store_true",
                        help="write nothing: say whether the file is what the code gives")
    parser.add_argument("--path", type=Path, default=CASES)
    args = parser.parse_args(argv)
    text = dump(cases())
    if args.check:
        if not args.path.exists() or args.path.read_bytes() != text:
            print(f"{args.path} is not what the code gives: run `python -m zkpi.slope`",
                  file=sys.stderr)
            return 1
        return 0
    args.path.parent.mkdir(parents=True, exist_ok=True)
    args.path.write_bytes(text)
    print(f"wrote {args.path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
