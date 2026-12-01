"""Trades on markets with a cap, priced by `wat.impact.fill`, for the other two copies of the
fill rule to be checked against (`docs/zkpi_program.md`, part A).

The weather markets' cases are in `aomi-app/tests/fill_cases.json` and are not touched: no
weather market has a cap. These are made from a zKPI price file: each perp at its real index,
its real move and its card's collar, and the same market moved to where the collar matters.
"""

from __future__ import annotations

import math
from typing import Any

from zkpi.impact import ImpactParams, QuoteParams, fill

SIZES = (0.5, 3.0, 8.0, 12.0, 25.0)
INVENTORIES = (0.0, 4.0, -6.0, 19.0, -20.0)
# how close two prices must be for a kept file to count as what the code gives: the
# logarithm in the half spread may differ in its last bit from one machine to another
TOLERANCE = 1e-12


def _six(value: float) -> float:
    return round(value, 6)


def markets(price_file: dict[str, Any]) -> list[dict[str, Any]]:
    """Each perp of the price file in eight places: at its index, at and beside each end of
    its collar, in a collar narrow enough for one trade to meet both ends, with a cap and no
    floor, and above its cap, where nothing fills."""
    out = []
    for row in price_file["rows"]:
        name, move = row["market"], float(row["daily_move"])
        fair, floor, cap = float(row["fair"]), float(row["floor"]), float(row["cap"])
        places = (
            ("index", fair, floor, cap),
            ("at cap", cap, floor, cap),
            ("below cap", cap - move / 2, floor, cap),
            ("at floor", floor, floor, cap),
            ("above floor", floor + move / 2, floor, cap),
            ("narrow", fair, fair - 0.6 * move, fair + 0.6 * move),
            ("cap only", cap - 0.3 * move, None, cap),
            ("above cap", cap + move, floor, cap),
        )
        for place, at, low, high in places:
            out.append({"market": f"{name} {place}", "fair": _six(at), "daily_move": move,
                        "floor": None if low is None else _six(low), "cap": _six(high)})
    return out


def cases(price_file: dict[str, Any]) -> dict[str, Any]:
    """The cases file: the quoting settings, the markets and every trade's answer."""
    quoting = {key: float(value) for key, value in price_file["quoting"].items()}
    impact = ImpactParams(convex_inventory=quoting["convex_inventory"],
                          slot_cap=quoting["slot_cap"], surge=quoting["surge"])
    listed = markets(price_file)
    trades = []
    for market in listed:
        move = market["daily_move"]
        params = QuoteParams(gamma=quoting["risk_aversion"] / move,
                             k=quoting["fill_decay"] / move, arrival=quoting["arrival"],
                             min_half_spread=quoting["min_half_spread_moves"] * move,
                             max_inventory=quoting["max_inventory"])
        for inventory in INVENTORIES:
            for size in SIZES:
                for side in (1.0, -1.0):
                    got = fill(market["fair"], move, inventory, side * size, params, impact,
                               floor=market["floor"], cap=market["cap"])
                    trades.append({"market": market["market"], "inventory": inventory,
                                   "size": side * size, "filled": got.size,
                                   "refused": got.refused, "price": got.price})
    return {"what": "fills on markets with a cap, priced by wat/impact.py",
            "epoch": price_file["epoch"], "quoting": quoting, "markets": listed,
            "cases": trades}


def same(kept: Any, made: Any) -> bool:
    """Whether a kept cases file is what the code gives: the same shape, the same names, and
    every number within `TOLERANCE` of its size."""
    if isinstance(made, dict):
        return (isinstance(kept, dict) and kept.keys() == made.keys()
                and all(same(kept[key], made[key]) for key in made))
    if isinstance(made, list):
        return (isinstance(kept, list) and len(kept) == len(made)
                and all(same(a, b) for a, b in zip(kept, made)))
    if isinstance(made, float) and isinstance(kept, (int, float)) and not isinstance(kept, bool):
        return math.isclose(kept, made, rel_tol=TOLERANCE, abs_tol=TOLERANCE)
    return type(kept) is type(made) and kept == made
