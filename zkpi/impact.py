"""The house maker's quoting rule and inventory impact curve with floor and cap.

A posted bid and ask protect the house against one trade at a time. They do
not protect it against many trades landing together: fifty agents buying in
the same slot would all fill at the same ask, before the quote has moved.

So the price is a curve in the house's inventory, and a trade pays the average
of the curve along the stretch of inventory it moves the house through:

    reservation(x) = fair - slope * x * (1 + |x| / convex_inventory)

A market with a floor holds the curve at or above the floor; a market with a
cap holds it at or below the cap (by the same rule in a mirror). A market with
a cap is priced only while its fair value is inside the collar.

Sizes are in lots and signed from the trader's side: a buy is positive. The
house's inventory is signed from the house's side, so a buy lowers it.
"""

from __future__ import annotations

import math
from dataclasses import dataclass


@dataclass(frozen=True)
class QuoteParams:
    gamma: float            # risk aversion, per unit of price and inventory
    k: float                # how fast fill rate falls with distance from fair, per unit of price
    arrival: float          # A: fills per unit of time at zero distance
    min_half_spread: float  # never quote tighter than this each side (fees, tick)
    max_inventory: float    # stop adding to a position beyond this many lots
    tick: float = 0.0       # price increment; 0 leaves prices unrounded

    def __post_init__(self) -> None:
        if min(self.gamma, self.k, self.arrival) <= 0:
            raise ValueError("gamma, k and arrival must be positive")
        if self.min_half_spread < 0 or self.max_inventory <= 0 or self.tick < 0:
            raise ValueError("min_half_spread and tick cannot be negative; "
                             "max_inventory must be positive")


@dataclass(frozen=True)
class Quote:
    bid: float | None       # None: no quote on that side, at the inventory limit
    ask: float | None
    reservation: float
    half_spread: float


@dataclass(frozen=True)
class ImpactParams:
    convex_inventory: float   # lots of inventory at which the shade has doubled
    slot_cap: float           # most lots of new exposure the house takes in one slot
    surge: float              # surge charge, in half spreads, when the slot's flow is at the cap

    def __post_init__(self) -> None:
        if self.convex_inventory <= 0 or self.slot_cap <= 0 or self.surge < 0:
            raise ValueError("convex_inventory and slot_cap must be positive; "
                             "surge cannot be negative")


@dataclass(frozen=True)
class Fill:
    size: float           # lots filled, signed from the trader's side; 0 if nothing filled
    price: float | None   # average price paid or received per lot
    impact: float         # distance of that price from fair, always against the trader
    refused: float        # lots asked for and not filled, unsigned


def inventory_slope(sigma: float, params: QuoteParams) -> float:
    """How far one lot of inventory moves the reservation price."""
    ratio = params.gamma / params.k
    return math.sqrt(sigma ** 2 * params.gamma / (2.0 * params.k * params.arrival)
                     * (1.0 + ratio) ** (1.0 + 1.0 / ratio))


def make_quote(fair: float, sigma: float, inventory: float, params: QuoteParams,
               widening: float = 1.0) -> Quote:
    """One market's bid and ask. `widening` multiplies the half spread, for a
    stale fair value or toxic flow; it must be at least 1."""
    if sigma < 0 or widening < 1.0:
        raise ValueError("sigma cannot be negative and widening must be at least 1")
    ratio = params.gamma / params.k
    base = math.log1p(ratio) / params.gamma
    slope = inventory_slope(sigma, params)
    res = fair - inventory * slope
    half = max((base + slope / 2.0) * widening, params.min_half_spread)
    bid: float | None = res - half
    ask: float | None = res + half
    if params.tick > 0:
        bid = math.floor(bid / params.tick) * params.tick
        ask = math.ceil(ask / params.tick) * params.tick
    if inventory >= params.max_inventory:
        bid = None
    if inventory <= -params.max_inventory:
        ask = None
    return Quote(bid=bid, ask=ask, reservation=res, half_spread=half)


def _area(x: float, convex_inventory: float) -> float:
    """The integral of x * (1 + |x| / c) from 0 to x."""
    return x * x / 2.0 + abs(x) ** 3 / (3.0 * convex_inventory)


def reservation(fair: float, slope: float, inventory: float, impact: ImpactParams,
                floor: float | None = None, cap: float | None = None) -> float:
    """The price at which the house is indifferent to one more lot either way,
    never below the market's floor and never above its cap."""
    price = fair - slope * inventory * (1.0 + abs(inventory) / impact.convex_inventory)
    price = price if floor is None else max(price, floor)
    return price if cap is None else min(price, cap)


def in_collar(fair: float, floor: float | None, cap: float | None) -> bool:
    """Whether a market may be priced at `fair`. One with a cap is priced only
    inside its collar. One with no cap is priced at any fair value."""
    return cap is None or (fair <= cap and (floor is None or fair >= floor))


def floor_crossing(fair: float, slope: float, floor: float, impact: ImpactParams) -> float:
    """The house's inventory at which the curve meets the floor. Longer than
    this, the curve is held at the floor."""
    room = fair - floor
    if slope <= 0:
        return math.inf if room >= 0 else -math.inf
    convex = impact.convex_inventory
    size = (math.sqrt(convex * convex + 4.0 * abs(room) * convex / slope) - convex) / 2.0
    return math.copysign(size, room)


def average_reservation(fair: float, slope: float, start: float, end: float,
                        impact: ImpactParams, floor: float | None = None,
                        cap: float | None = None) -> float:
    """The mean of the reservation price as inventory moves from start to end,
    with the curve held at the market's floor and at its cap. With a cap, the
    fair value is inside the collar."""
    if cap is None:
        return _average_above(fair, slope, start, end, impact, floor)
    if not in_collar(fair, floor, cap):
        raise ValueError("a market with a cap is priced only inside its collar")
    if start == end:
        return reservation(fair, slope, start, impact, floor, cap)
    low, high = min(start, end), max(start, end)
    if floor is None or high <= 0:
        return -_average_above(-fair, slope, -start, -end, impact, -cap)
    if low >= 0:
        return _average_above(fair, slope, start, end, impact, floor)
    short = -_average_above(-fair, slope, -low, 0.0, impact, -cap)
    long = _average_above(fair, slope, 0.0, high, impact, floor)
    return (short * -low + long * high) / (high - low)


def _average_above(fair: float, slope: float, start: float, end: float,
                   impact: ImpactParams, floor: float | None) -> float:
    """`average_reservation` for a market with no cap."""
    if start == end:
        return reservation(fair, slope, start, impact, floor)
    low, high = min(start, end), max(start, end)
    meets = math.inf if floor is None else floor_crossing(fair, slope, floor, impact)
    if meets >= high:
        area = _area(end, impact.convex_inventory) - _area(start, impact.convex_inventory)
        return fair - slope * area / (end - start)
    meets = max(low, meets)
    area = _area(meets, impact.convex_inventory) - _area(low, impact.convex_inventory)
    above = fair * (meets - low) - slope * area
    return (above + floor * (high - meets)) / (high - low)


def exposure_added(inventory: float, size: float) -> float:
    """Lots of new exposure a trade of `size` gives the house: how far it
    carries the house's inventory away from zero. A trade that only reduces
    the house's position adds none."""
    return max(0.0, abs(inventory - size) - abs(inventory))


def fill(fair: float, sigma: float, inventory: float, size: float, quoting: QuoteParams,
         impact: ImpactParams, slot_flow: float = 0.0, slot_exposure: float = 0.0,
         widening: float = 1.0, floor: float | None = None,
         cap: float | None = None) -> Fill:
    """Price a trade of `size` lots against the house. `floor` is the least the
    market's index can be, if it has one, and `cap` the most. A market with a
    cap fills nothing while its fair value is outside the collar."""
    if size == 0:
        return Fill(0.0, None, 0.0, 0.0)
    side = 1.0 if size > 0 else -1.0
    asked = abs(size)
    quote = make_quote(fair, sigma, 0.0, quoting, widening)
    slope = inventory_slope(sigma, quoting)

    reducing = max(0.0, min(asked, side * inventory))
    room = max(0.0, min(impact.slot_cap - slot_exposure,
                        quoting.max_inventory - max(0.0, -side * inventory)))
    allowed = min(asked, reducing + room)
    if allowed <= 0 or not in_collar(fair, floor, cap):
        return Fill(0.0, None, 0.0, asked)

    end = inventory - side * allowed
    mid = average_reservation(fair, slope, inventory, end, impact, floor, cap)
    same_way = max(0.0, side * slot_flow) + allowed / 2.0
    adds = exposure_added(inventory, side * allowed) > 0
    surge = impact.surge * (same_way / impact.slot_cap) ** 2 if adds else 0.0
    half = quote.half_spread * (1.0 + surge)
    price = mid + side * half
    if floor is not None and side < 0:
        price = max(price, floor)
    if cap is not None and side > 0:
        price = min(price, cap)
    return Fill(side * allowed, price, side * (price - fair), asked - allowed)
