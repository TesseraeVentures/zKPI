"""The contracts on an index: which epochs one names, its levels, the house's price for a
side, and what that price would have done on the index's own history.

A contract card is an over and under, with one level and two sides, or a range, with two
levels and three sides. It sums the observations of the perp card of its measure.

**The window.** A card's number of epochs, the last being the latest one whose observation is
expected to be final before a Friday at 16:00 UTC. An epoch is a little over a day, so two
Fridays' windows may share an epoch. How long an observation takes to be final is a setting
of the card: an epoch's tips are final later than its burn.

**The levels** are the card's. An over and under has the median of the 22 sums of seven
epochs in a row over the 28 epochs before the window (`zkpi.index.level`). A range has the
lower and upper third points of the same sums (`zkpi.index.range_levels`).

**The price.** A side is paid by how many of the levels the sum of the window's observations
reaches: none is side 0, which is NO or LOW, and all of them is the last side, YES or HIGH.
At any moment some of the window's epochs are observed and some are not. For what is not, the
rule looks at how the index has gone before: for every past epoch it takes the sum of the
same number of epochs, the same distance ahead, as a multiple of that epoch's own value, and
applies each multiple to the last epoch observed now. The probability of a side is the share
of those that land on it, with half a count added to every side so that none is 0 or 1. The
probabilities sum to one. Each side is offered at its probability plus a half spread, and not
at all below a least price or above one less it.

**The gate.** The cards file names the cards that may be listed and quoted (`binary.listed`).
A card that is not named is proposed: it is priced and measured here like the others, and
`zkpi.chain` gives the chain services no contract of it to list and no price.

The rule sees whole epochs only. A taker who reads Solana while an epoch is in progress sees
part of the next observation before the house does. The backtest measures what a taker who
knows the whole of the next observation would have taken from the house at each half spread,
which is the most that advantage can be.

Everything is whole numbers: a value in millionths of its unit, a price in millionths of the
payout.
"""

from __future__ import annotations

import os
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Sequence

from zkpi import history, observe
from zkpi.cards import CardError, Cards
from zkpi.index import level as level_of
from zkpi.index import range_levels, window_sum
from zkpi.observe import Observation
from zkpi.store import Store
from zkpi.units import ONE, decimal, millionths

WEEK = 7 * 86_400
# Friday 16:00 UTC, as seconds into a week that starts on Thursday 1 January 1970
FRIDAY_16 = 86_400 + 16 * 3_600
# the half spreads the backtest tries, in millionths of the payout
TRIED = (20_000, 40_000, 60_000, 80_000, 100_000, 150_000)
# a contract's sides, lowest first, by how many it has: the number of a side on the chain is
# its place here
SIDES = {2: ("no", "yes"), 3: ("low", "mid", "high")}
KINDS = {1: "over_under", 2: "range"}


class BinaryError(ValueError):
    """The cards' settings for the contracts are not ones the rule can work from."""


@dataclass(frozen=True)
class Settings:
    card: str                # the contract's card
    index: str               # the perp card whose observations it sums
    measure: str             # what that index measures
    epochs: int              # the window
    levels: int              # one for an over and under, two for a range
    listed: bool             # whether the card may be listed and quoted on chain
    min_samples: int         # past cases the price is made from, or there is no quote
    half_spread: int         # millionths of the payout, added to each side's probability
    least_price: int         # no side is offered below this, or above one less it
    quote_units: int         # the most units one quote names
    quote_slots: int         # how many slots a quote is good for
    observation_lag: int     # seconds from an epoch's end to its observation being final
    least_open: int          # a contract is listed only if entries stay open this long
    timeout_epochs: int      # epochs after the window's end before a contract pays back

    @property
    def kind(self) -> str:
        return KINDS[self.levels]

    @property
    def sides(self) -> tuple[str, ...]:
        """The names of the contract's sides, in the chain's order."""
        return SIDES[self.levels + 1]


def settings(cards: Cards, card_id: str) -> Settings:
    """One contract card's settings: the section's, with what the card sets apart."""
    section = cards.binary
    if not section:
        raise BinaryError("the cards file has no `binary` section")
    try:
        card = cards.card(card_id)
    except CardError as error:
        raise BinaryError(str(error)) from error
    if card.kind != "binary" or card.window_epochs is None or card.levels is None:
        raise BinaryError(f"{card.id} is not a contract's card")
    own = dict(section) | dict((section.get("cards") or {}).get(card.id) or {})

    def whole(key: str, least: int) -> int:
        value = own.get(key)
        if isinstance(value, bool) or not isinstance(value, int) or value < least:
            raise BinaryError(f"binary: {key} is a whole number of {least} or more")
        return value

    def share(key: str) -> int:
        try:
            value = millionths(str(own[key]))
        except (KeyError, ValueError) as error:
            raise BinaryError(f"binary: {key} is not a number ({error})") from error
        if not 0 < value < ONE // 2:
            raise BinaryError(f"binary: {key} is above 0 and below a half")
        return value

    return Settings(
        card=card.id, index=cards.index_of(card.id).id, measure=card.measure,
        epochs=card.window_epochs, levels=card.levels, listed=cards.listed(card.id),
        min_samples=whole("min_samples", 1), half_spread=share("half_spread"),
        least_price=share("least_price"), quote_units=whole("quote_units", 1),
        quote_slots=whole("quote_slots", 1),
        observation_lag=whole("observation_lag_seconds", 0),
        least_open=whole("least_open_seconds", 0), timeout_epochs=whole("timeout_epochs", 1))


def rules(cards: Cards) -> list[Settings]:
    """The settings of every contract card, in the cards' order."""
    return [settings(cards, card.id) for card in cards.binaries()]


def levels_of(observations: dict[int, Observation], first_epoch: int, rule: Settings
              ) -> tuple[int, ...] | None:
    """The levels of the contract whose window starts at `first_epoch`, as its card sets
    them, or nothing if they cannot be made yet."""
    if rule.levels == 1:
        one = level_of(observations, first_epoch, rule.epochs)
        return None if one is None else (one,)
    return range_levels(observations, first_epoch, rule.epochs)


def side_of(value: int, levels: Sequence[int]) -> int:
    """Which side a value pays: how many of the rising levels it is at or above."""
    return sum(1 for at_level in levels if value >= at_level)


# ─── the price ───────────────────────────────────────────────────────────────

@dataclass(frozen=True)
class Price:
    sides: tuple[int, ...]   # each side's probability in millionths, lowest side first
    samples: int             # how many past cases it was made from
    counts: tuple[int, ...]  # how many of them land on each side
    observed: int            # how many of the window's epochs were observed
    counted: int             # their sum

    @property
    def yes(self) -> int:
        """The probability of YES, for an over and under."""
        if len(self.sides) != 2:
            raise BinaryError("only an over and under has a YES")
        return self.sides[1]

    @property
    def reached(self) -> int:
        """How many past cases reach every level."""
        return self.counts[-1]


def price(values: dict[int, int], first_epoch: int, epochs: int,
          levels: int | Sequence[int], as_of: int, min_samples: int) -> Price | None:
    """The probability of each side for the window that starts at `first_epoch`, from the
    observations up to `as_of` and no later. `levels` is one level or the rising levels.
    Nothing if the outcome is already known, if an epoch of the window was missed, so that
    the contract will pay back, or if there are too few past cases.

    Every side but the lowest is its count with half a count added, over the cases with half
    a count added for every side, rounded down. The lowest side takes what is left, so the
    probabilities sum to exactly one."""
    rising = (levels,) if isinstance(levels, int) else tuple(levels)
    window = range(first_epoch, first_epoch + epochs)
    seen = [epoch for epoch in window if epoch <= as_of]
    left = [epoch for epoch in window if epoch > as_of]
    base = values.get(as_of)
    if not left or base is None or base <= 0 or any(epoch not in values for epoch in seen):
        return None
    counted = sum(values[epoch] for epoch in seen)
    gap, ahead = left[0] - as_of - 1, len(left)
    samples = 0
    counts = [0] * (len(rising) + 1)
    for epoch in sorted(values):
        future = range(epoch + gap + 1, epoch + gap + ahead + 1)
        if future[-1] > as_of:
            break
        then = values[epoch]
        if then <= 0 or any(later not in values for later in future):
            continue
        samples += 1
        # counted + base * (the future's sum / that epoch's value) reaches a level
        projected = base * sum(values[later] for later in future)
        counts[sum(1 for at_level in rising if projected >= (at_level - counted) * then)] += 1
    if samples < min_samples:
        return None
    upper = [(2 * count + 1) * ONE // (2 * samples + len(counts)) for count in counts[1:]]
    return Price((ONE - sum(upper), *upper), samples, tuple(counts), len(seen), counted)


def side_asks(sides: Sequence[int], half_spread: int, least_price: int) -> list[int | None]:
    """What each side is offered at, lowest side first: its probability and the half spread.
    A side whose price would be below the least price or above one less it is not offered."""
    def offered(probability: int) -> int | None:
        ask = probability + half_spread
        return ask if least_price <= ask <= ONE - least_price else None
    return [offered(probability) for probability in sides]


def asks(yes: int, half_spread: int, least_price: int) -> dict[str, int | None]:
    """What YES and NO of an over and under are offered at."""
    no, at_yes = side_asks((ONE - yes, yes), half_spread, least_price)
    return {"yes": at_yes, "no": no}


# ─── the window ──────────────────────────────────────────────────────────────

def friday_after(moment: int) -> int:
    """The first Friday at 16:00 UTC after `moment`, in seconds since 1970."""
    return (moment - FRIDAY_16) // WEEK * WEEK + WEEK + FRIDAY_16


@dataclass(frozen=True)
class Window:
    first_epoch: int
    last_epoch: int
    settles_on: int      # the Friday at 16:00 UTC it is named for
    closes_at: int       # when its last epoch is expected to begin: entries stop
    times_out_at: int    # when a contract that has not settled pays back


def windows(as_of: int, ended_at: int, epoch_seconds: int, now: int, rule: Any,
            weeks: Sequence[int] = (0, 1)) -> list[Window]:
    """The windows of the Fridays `weeks` weeks after the next one: the next two Fridays
    unless told otherwise. `as_of` is the last epoch observed, which ended at `ended_at`,
    and an epoch lasts `epoch_seconds`. `rule` says how many epochs a window has, how long an
    observation takes to be final, and how many epochs pass before a contract pays back: a
    contract card's settings, or a card of options' (`zkpi.option`)."""
    if epoch_seconds <= 0:
        raise BinaryError("an epoch lasts more than no time")
    out = []
    for week in weeks:
        friday = friday_after(now) + week * WEEK
        # the latest epoch whose observation is expected to be final before the Friday
        ahead = (friday - rule.observation_lag - ended_at) // epoch_seconds
        last = as_of + ahead
        out.append(Window(
            first_epoch=last - rule.epochs + 1, last_epoch=last, settles_on=friday,
            closes_at=ended_at + (ahead - 1) * epoch_seconds,
            times_out_at=ended_at + (ahead + rule.timeout_epochs) * epoch_seconds))
    return out


def listable(window: Window, as_of: int, now: int, rule: Settings) -> bool:
    """Whether a contract may be listed now: its level can be made, which takes every epoch
    before its window to be observed, and its entries stay open long enough to be worth it."""
    return window.first_epoch <= as_of + 1 and window.closes_at - now >= rule.least_open


# ─── the backtest ────────────────────────────────────────────────────────────

def cases(values: dict[int, int], rule: Settings) -> list[dict[str, Any]]:
    """Every window the history holds whole, priced at each moment from the eve of its first
    epoch to the eve of its last, from what was known then, with how it came out."""
    out: list[dict[str, Any]] = []
    if not values:
        return out
    history_of = {epoch: Observation(epoch, value, "history", ())
                  for epoch, value in values.items()}
    for first in range(min(values), max(values) - rule.epochs + 2):
        levels = levels_of(history_of, first, rule)
        total = window_sum(history_of, first + rule.epochs - 1, rule.epochs)
        if levels is None or total is None:
            continue
        paid = side_of(total, levels)
        known = [ONE if side == paid else 0 for side in range(len(levels) + 1)]
        for as_of in range(first - 1, first + rule.epochs - 1):
            made = price(values, first, rule.epochs, levels, as_of, rule.min_samples)
            # what a taker who already knows the next epoch's observation makes of it
            ahead = price(values, first, rule.epochs, levels, as_of + 1, rule.min_samples)
            if made is None:
                continue
            out.append({
                "first_epoch": first, "as_of": as_of, "observed": made.observed,
                "sides": list(made.sides), "samples": made.samples, "outcome": paid,
                "ahead": known if ahead is None else list(ahead.sides),
            })
    return out


def _score(sides: Sequence[int], outcome: int) -> float:
    """One price's squared distance from what happened. For an over and under it is taken on
    YES alone, and for a range it is summed over the three sides."""
    if len(sides) == 2:
        return (sides[1] / ONE - (outcome == 1)) ** 2
    return sum((probability / ONE - (side == outcome)) ** 2
               for side, probability in enumerate(sides))


def _brier(priced: list[dict[str, Any]]) -> float:
    return sum(_score(case["sides"], case["outcome"]) for case in priced) / len(priced)


def _shares(priced: list[dict[str, Any]], sides: int) -> list[float]:
    return [round(sum(1 for case in priced if case["outcome"] == side) / len(priced), 4)
            for side in range(sides)]


def measure(priced: list[dict[str, Any]], rule: Settings, regime: int | None = None
            ) -> dict[str, Any]:
    """What the backtest's cases say: how good the probabilities are, and what the house
    would have made at each half spread from a taker who knows the next observation.
    `regime` is an epoch the newest windows are scored apart from: those that begin at it or
    later."""
    if not priced:
        raise BinaryError(f"{rule.card}: the history holds no window the rule can price")
    count = rule.levels + 1
    since = [case for case in priced if regime is not None and case["first_epoch"] >= regime]
    by_observed = []
    for observed in sorted({case["observed"] for case in priced}):
        part = [case for case in priced if case["observed"] == observed]
        by_observed.append({"observed": observed, "cases": len(part),
                            "brier": round(_brier(part), 4)})
    # a probability against whether its side was paid: YES alone for an over and under,
    # where NO is its mirror, and every side for a range
    pairs = [(case["sides"][side], int(case["outcome"] == side)) for case in priced
             for side in (range(count) if count > 2 else (1,))]
    buckets = []
    for low in range(0, ONE, ONE // 5):
        part = [(p, paid) for p, paid in pairs if low <= p < low + ONE // 5]
        if part:
            buckets.append({
                "from": decimal(low), "to": decimal(low + ONE // 5), "cases": len(part),
                "mean_probability": round(sum(p for p, _ in part) / len(part) / ONE, 4),
                "share_paid": round(sum(paid for _, paid in part) / len(part), 4)})
    spreads = []
    for half in TRIED:
        offered = taken = 0
        to_house = 0.0
        for case in priced:
            for side, ask in enumerate(side_asks(case["sides"], half, rule.least_price)):
                if ask is None:
                    continue
                offered += 1
                # the taker who knows the next observation buys what it says is worth more
                if case["ahead"][side] > ask:
                    taken += 1
                    to_house += (ask - (ONE if case["outcome"] == side else 0)) / ONE
        spreads.append({
            "half_spread": decimal(half), "offered": offered, "taken": taken,
            "house_per_unit_taken": round(to_house / taken, 4) if taken else None,
            "house_per_unit_offered": round(to_house / offered, 4) if offered else None})
    even = [ONE - (count - 1) * (ONE // count)] + [ONE // count] * (count - 1)
    return {
        "card": rule.card,
        "kind": rule.kind,
        "listed": rule.listed,
        "sides": list(rule.sides),
        "cases": len(priced),
        "windows": len({case["first_epoch"] for case in priced}),
        "epochs": [min(case["first_epoch"] for case in priced),
                   max(case["first_epoch"] for case in priced) + rule.epochs - 1],
        # the share of the prices whose window paid each side, lowest side first
        "shares": _shares(priced, count),
        "brier": round(_brier(priced), 4),
        # even odds every time, for comparison: a half each, or a third each
        "brier_of_even_odds": round(_brier([{"sides": even, "outcome": case["outcome"]}
                                            for case in priced]), 4),
        "since_regime": None if not since else {
            "from_epoch": regime, "cases": len(since), "brier": round(_brier(since), 4),
            "shares": _shares(since, count)},
        "by_observed": by_observed,
        "calibration": buckets,
        "spreads": spreads,
        "settings": {"half_spread": decimal(rule.half_spread),
                     "least_price": decimal(rule.least_price),
                     "min_samples": rule.min_samples},
    }


def values_of(observations: dict[str, dict[int, Observation]], rule: Settings) -> dict[int, int]:
    """The observations a contract sums: those of its measure."""
    return {epoch: seen.value for epoch, seen in observations.get(rule.measure, {}).items()}


def summary(result: dict[str, Any]) -> dict[str, Any]:
    """The few figures of a measurement that a page shows beside a card."""
    return {key: result[key] for key in ("windows", "cases", "epochs", "shares", "brier",
                                         "brier_of_even_odds")}


def _paid(shares: Sequence[float], sides: Sequence[str]) -> str:
    """The share of prices whose window paid each side, in words."""
    if len(sides) == 2:
        return f"YES was paid in {shares[1]:.0%}"
    told = [f"{name.upper()} in {share:.0%}" for name, share in zip(sides, shares)]
    return f"{told[0].replace(' in ', ' was paid in ')}, {', '.join(told[1:-1])} and {told[-1]}"


def _section(result: dict[str, Any], rule: Settings, cards: Cards) -> list[str]:
    card = cards.card(rule.card)
    first, last = result["epochs"]
    told = result["settings"]
    over_under = rule.levels == 1
    lines = [
        f"## {rule.card}: {card.title}",
        "",
        ("Approved: its contracts are listed and quoted." if rule.listed
         else "Proposed: priced and measured here, and not listed or quoted."),
        "",
        (f"- An over and under on `{rule.index}` summed over {rule.epochs} epochs." if over_under
         else f"- A range of three on `{rule.index}` summed over {rule.epochs} epochs."),
        f"- It quotes with {told['min_samples']} past cases or more. Each side is offered at",
        f"  its probability plus {told['half_spread']}, and not below {told['least_price']}",
        "  or above one less that.",
        f"- Measured on {result['windows']} windows whose epochs run from {first} to {last}:",
        f"  {result['cases']} prices.",
        f"- Of those prices' windows, {_paid(result['shares'], rule.sides)}.",
    ]
    if rule.measure == "burn":
        lines += [
            "- The history spans the change of October 2026, when the burn fell to a third.",
            "  The rule works in multiples of the burn, so it reads across the change, and",
            "  the windows that straddle it are in the figures.",
        ]
    lines += [
        f"- The rule scores {result['brier']}. Even odds every time score"
        f" {result['brier_of_even_odds']}.",
    ]
    recent = result["since_regime"]
    if recent:
        lines += [
            f"- On the windows that begin at epoch {recent['from_epoch']} or later alone:",
            f"  {recent['brier']}, on {recent['cases']} prices. Of their windows,",
            f"  {_paid(recent['shares'], rule.sides)}. It rests on few windows.",
        ]
    lines += [
        "",
        "| Epochs of the window observed | Prices | Brier score |",
        "| --- | --- | --- |",
    ]
    for row in result["by_observed"]:
        lines.append(f"| {row['observed']} | {row['cases']} | {row['brier']} |")
    lines += [
        "",
        ("| Probability of YES | Prices | Mean probability | Share that paid YES |" if over_under
         else "| Probability of a side | Sides priced | Mean probability | Share that was paid |"),
        "| --- | --- | --- | --- |",
    ]
    for row in result["calibration"]:
        lines.append(f"| {row['from']} to {row['to']} | {row['cases']} |"
                     f" {row['mean_probability']} | {row['share_paid']} |")
    lines += [
        "",
        "| Half spread | Sides offered | Taken by that taker | House, a unit taken |"
        " House, a side offered |",
        "| --- | --- | --- | --- | --- |",
    ]
    for row in result["spreads"]:
        taken = "none" if row["house_per_unit_taken"] is None else row["house_per_unit_taken"]
        offered = ("none" if row["house_per_unit_offered"] is None
                   else row["house_per_unit_offered"])
        lines.append(f"| {row['half_spread']} | {row['offered']} | {row['taken']} | {taken} |"
                     f" {offered} |")
    made = [row["house_per_unit_taken"] for row in result["spreads"]
            if row["house_per_unit_taken"] is not None]
    lines.append("")
    if made and max(made) < 0:
        lines += [
            "No half spread in the table stops the taker who knows the next observation: the",
            f"house loses between {-max(made)} and {-min(made)} of the payout on each unit",
            "that taker chooses to take.",
        ]
    elif made:
        kept = [row["half_spread"] for row in result["spreads"]
                if row["house_per_unit_taken"] is not None and row["house_per_unit_taken"] >= 0]
        lines += [
            "The house does not lose to the taker who knows the next observation at a half",
            f"spread of {', '.join(kept)}, and loses at the others in the table.",
        ]
    else:
        lines.append("That taker takes nothing at any half spread in the table.")
    lines += [
        "",
        f"The half spread in the settings is {decimal(rule.half_spread)}: a setting, to be",
        "judged against this table, and not a measurement.",
        "",
    ]
    return lines


def markdown(results: dict[str, dict[str, Any]], cards: Cards) -> str:
    """The report: what the rule is, how to read a card's figures, and a section a card."""
    lines = [
        "# zKPI: the contracts' prices, on each index's history",
        "",
        "Written by `python -m zkpi binary`. Every figure is measured on kept history. It is",
        "for a test on Solana devnet with test tokens that are worth nothing.",
        "",
        "## The rule",
        "",
        "- An over and under pays 1.00 a unit to YES if its index, summed over the",
        "  contract's epochs, reaches its level, and to NO if not. A range of three has two",
        "  levels and pays LOW below the lower, MID from the lower up to the upper, and HIGH",
        "  at or above the upper. The levels are the ones each card gives.",
        "- For the epochs of a window not yet observed, the rule takes every past case of",
        "  the same number of epochs the same distance ahead, as a multiple of the value of",
        "  the epoch it is seen from, and applies each to the last epoch observed. The",
        "  probability of a side is the share of those that land on it, with half a count",
        "  added to every side. The probabilities of a contract's sides sum to one.",
        "- It quotes only with enough past cases. Each side is offered at its probability",
        "  plus a half spread, and not below a least price or above one less it.",
        "- A card that is proposed is priced and measured here like the others. No contract",
        "  of it is listed, and the house quotes no price for it, until it is approved.",
        "",
        "## How to read a card's figures",
        "",
        "- Every window the history holds whole is priced on the eve of each of its epochs,",
        "  from what was observed by then and nothing later.",
        "- The windows overlap: one starts every epoch. So the prices are not independent,",
        "  and the figures are steadier than that many separate weeks would give.",
        "- The Brier score is the mean squared distance between the probability and what",
        "  happened. Lower is better. For an over and under it is taken on YES, and a half",
        "  every time scores 0.25. For a range it is summed over the three sides, and a third",
        "  each every time scores 0.6667.",
        "- The last table of a card is one taker: one who already knows the next epoch's",
        "  observation, prices the window with it by the same rule, and buys a side whenever",
        "  that says it is worth more than the house asks. A taker with no view pays the half",
        "  spread on every unit instead. Amounts are in units of the 1.00 payout, and a",
        "  figure below nothing is what the house loses.",
        "- That taker is the most anyone can gain from reading Solana while an epoch is in",
        "  progress. The rule prices from whole epochs, and the epoch in progress can be read",
        "  from Solana by anyone. How much of it a taker can really see is between nothing",
        "  and these tables. It would be less if the house's price read the epoch in progress",
        "  too, which this rule does not.",
        "",
    ]
    for rule in rules(cards):
        if rule.card in results:
            lines += _section(results[rule.card], rule, cards)
    return "\n".join(lines)


def run(store: Store, past: Path, cards: Cards, out: Path, report: Path,
        regime: int | None = None, collected: Path | None = None) -> int:
    import json

    chain_obs = {**observe.from_readings(store.readings(), cards),
                 **observe.collected(collected, cards)}
    observations = observe.merged(chain_obs, history.observations(past))
    results: dict[str, dict[str, Any]] = {}
    try:
        for rule in rules(cards):
            priced = cases(values_of(observations, rule), rule)
            if not priced and cards.card(rule.index).kind == "protocol":
                continue
            results[rule.card] = measure(priced, rule, regime)
    except BinaryError as error:
        print(f"zkpi binary: {error}")
        return 1
    document = {"what": "zKPI: each contract card's price measured on kept history, for a test "
                        "on Solana devnet with test tokens worth nothing",
                "cards": results}
    for path, data in ((out, (json.dumps(document, indent=1, sort_keys=True) + "\n").encode()),
                       (report, markdown(results, cards).encode())):
        path.parent.mkdir(parents=True, exist_ok=True)
        partial = path.with_name(f"{path.name}.{os.getpid()}.part")
        partial.write_bytes(data)
        os.replace(partial, path)
        print(f"wrote {path}")
    for card_id, result in results.items():
        print(f"{card_id}: {result['brier']} on {result['cases']} prices, against "
              f"{result['brier_of_even_odds']} for even odds")
    return 0
