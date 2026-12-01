"""Options on an index: a chain's strikes, the house's price for a side of one, and what that
price would have done on the index's own history.

**What an option is here.** A slope of the contract program (`zkpi.slope`): two levels on the
sum of a window's observations, and a unit of exactly 1.00 that is split between its high
side and its low side by where the sum falls between them. A call struck at K is the high
side of the slope from K up to its cap. A put struck at K is the low side of the slope from
its floor up to K. The cap and the floor are a set number of strike steps beyond the strike,
and not the index's collar: the collars are wide, and a unit backed in full over the whole of
one would lock far more than the option could ever be worth. The other side of each is the
writer's.

**A chain** is a card's contracts for one Friday: an odd number of strikes, a call and a put
at each. A card names its expiries, each a number of Fridays ahead with a lead: the chain's
strikes are set from the epochs that end `lead` epochs before its last epoch. So a chain's
strikes are a rule on its last epoch alone, and the same file is made whenever it is made.
The Friday four weeks on is a far chain now and a near chain later: they are two chains, with
two sets of contracts on the same epochs, since their strikes are set at different epochs.

**The strikes** (`strikes_of`). Over the lookback before the strike epoch, form the sums of a
window's worth of epochs in a row, oldest first. The money is the newest sum. The move is the
median of the differences, without sign, between each sum and the sum a window later. The
step is the move as a mean an epoch, rounded down to two leading digits. The middle strike is
the multiple of the step nearest to the money as a mean an epoch, and the others are whole
steps either side. Every level is a mean times the window's epochs, so each is written as a
mean with nothing rounded.

**A contract's number** on the chain (`number_of`): two for each strike of each expiry of the
card, in the card's order of expiries, lowest strike first, the call and then the put. So a
number that is even is a call and one that is odd is a put, which the chain services rely on.

**The price** (`project` and `share`). The past cases are the ones the contracts' price is
made from (`zkpi.binary`): for every past epoch, the sum of the same number of epochs the same
distance ahead, as a multiple of that epoch's own value, applied to the last epoch observed
now. Each gives a value for the window, rounded down to a millionth, and so a share of the
unit for the high side. The expected share is their mean, with one case of a half added so
that it is never nothing and never the whole. Each side is offered at its expected share plus
a half spread, and not at all below a least price or above one less it.

**The gate.** A card of options that `binary.listed` does not name is proposed: it is priced
and measured here, and `zkpi.chain` gives the chain services no chain of it to list and no
price.

The rule sees whole epochs only, as the contracts' rule does. The backtest measures what a
taker who knows the whole of the next observation would have taken from the house.

Everything is whole numbers: a value in millionths of its unit, a share and a price in
millionths of the unit of 1.00.
"""

from __future__ import annotations

import os
from bisect import bisect_left, bisect_right
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Sequence

from zkpi import binary, history, observe, slope
from zkpi.cards import CardError, Cards
from zkpi.observe import Observation
from zkpi.store import Store
from zkpi.units import ONE, decimal, millionths

# the epochs a chain's strikes are set from, ending at its strike epoch
LOOKBACK = 28
# the half spreads the backtest tries, in millionths of the unit
TRIED = binary.TRIED
CALL, PUT = "call", "put"
# an expiry's name by how many Fridays ahead it is
NAMES = {0: "this Friday", 1: "next Friday"}


class OptionError(ValueError):
    """The cards' settings for the options are not ones the rule can work from."""


@dataclass(frozen=True)
class Settings:
    card: str                # the card of options
    index: str               # the perp card whose observations it sums
    measure: str             # what that index measures
    epochs: int              # the window
    strikes: int             # how many strikes a chain has
    cap_steps: int           # how many steps beyond its strike an option is capped
    expiries: tuple[tuple[int, int], ...]  # Fridays ahead, and the lead of the strike epoch
    listed: bool             # whether the card may be listed and quoted on chain
    min_samples: int         # past cases the price is made from, or there is no quote
    half_spread: int         # millionths of the unit, added to each side's expected share
    least_price: int         # no side is offered below this, or above one less it
    observation_lag: int     # seconds from an epoch's end to its observation being final
    least_open: int          # a chain is listed only if entries stay open this long
    timeout_epochs: int      # epochs after the window's end before a contract pays back


def settings(cards: Cards, card_id: str) -> Settings:
    """One card of options' settings: the card's own terms and the section's."""
    section = cards.option
    if not section:
        raise OptionError("the cards file has no `option` section")
    try:
        card = cards.card(card_id)
    except CardError as error:
        raise OptionError(str(error)) from error
    if card.kind != "options" or card.option is None or card.window_epochs is None:
        raise OptionError(f"{card.id} is not a card of options")

    def whole(key: str, least: int) -> int:
        value = section.get(key)
        if isinstance(value, bool) or not isinstance(value, int) or value < least:
            raise OptionError(f"option: {key} is a whole number of {least} or more")
        return value

    def part(key: str) -> int:
        try:
            value = millionths(str(section[key]))
        except (KeyError, ValueError) as error:
            raise OptionError(f"option: {key} is not a number ({error})") from error
        if not 0 < value < ONE // 2:
            raise OptionError(f"option: {key} is above 0 and below a half")
        return value

    if LOOKBACK < 2 * card.window_epochs:
        raise OptionError(f"{card.id}: its window is too long to measure a move in {LOOKBACK} epochs")
    return Settings(
        card=card.id, index=cards.index_of(card.id).id, measure=card.measure,
        epochs=card.window_epochs, strikes=card.option.strikes, cap_steps=card.option.cap_steps,
        expiries=card.option.expiries, listed=cards.listed(card.id),
        min_samples=whole("min_samples", 1), half_spread=part("half_spread"),
        least_price=part("least_price"), observation_lag=whole("observation_lag_seconds", 0),
        least_open=whole("least_open_seconds", 0), timeout_epochs=whole("timeout_epochs", 1))


def rules(cards: Cards) -> list[Settings]:
    """The settings of every card of options, in the cards' order."""
    return [settings(cards, card.id) for card in cards.options()]


def expiry_name(weeks: int) -> str:
    """What an expiry is called, by how many Fridays ahead it is."""
    return NAMES.get(weeks, f"the Friday {weeks} weeks on")


# ─── a chain's strikes ───────────────────────────────────────────────────────

@dataclass(frozen=True)
class Strikes:
    anchor: int               # the strike epoch: the last epoch the strikes were set from
    money: int                # the newest sum of a window's worth of epochs, as a sum
    move: int                 # the median move of such a sum over one window, as a sum
    step: int                 # the strike step, as a mean an epoch
    middle: int               # the middle strike, as a mean an epoch
    strikes: tuple[int, ...]  # every strike as a sum, lowest first


def two_digits(value: int) -> int:
    """A whole number rounded down to its two leading digits."""
    if value < 100:
        return value
    unit = 10 ** (len(str(value)) - 2)
    return value // unit * unit


def strikes_of(values: dict[int, int], last_epoch: int, lead: int, rule: Settings
               ) -> Strikes | None:
    """The strikes of the chain whose window ends at `last_epoch`, set `lead` epochs before
    it. Nothing if an epoch of the lookback has no observation, or if the step comes out as
    nothing."""
    anchor = last_epoch - lead
    before = range(anchor - LOOKBACK + 1, anchor + 1)
    if any(epoch not in values for epoch in before):
        return None
    seen = [values[epoch] for epoch in before]
    sums = [sum(seen[start:start + rule.epochs]) for start in range(LOOKBACK - rule.epochs + 1)]
    moves = sorted(abs(later - sooner) for sooner, later in zip(sums, sums[rule.epochs:]))
    money, move = sums[-1], moves[len(moves) // 2]
    step = two_digits(move // rule.epochs)
    if step <= 0:
        return None
    # the multiple of the step nearest to money / epochs, the upper one if two are as near
    middle = (2 * money + rule.epochs * step) // (2 * rule.epochs * step) * step
    half = rule.strikes // 2
    return Strikes(anchor, money, move, step, middle, tuple(
        (middle + (place - half) * step) * rule.epochs for place in range(rule.strikes)))


@dataclass(frozen=True)
class Option:
    number: int      # the contract's number on the chain
    kind: str        # a call or a put
    position: int    # its strike's place in the chain, the lowest strike first
    strike: int      # as a sum
    low: int         # the slope's two levels, as sums
    high: int
    side: int        # the side of the slope that is the option: 1 for a call, 0 for a put

    @property
    def far(self) -> int:
        """A call's cap, or a put's floor."""
        return self.high if self.kind == CALL else self.low


def number_of(rule: Settings, slot: int, position: int, kind: str) -> int:
    """A contract's number among the slopes of its index and last epoch: two for each strike
    of each expiry, in the card's order of expiries, the lowest strike first, the call and
    then the put."""
    return (slot * rule.strikes + position) * 2 + (0 if kind == CALL else 1)


def chain_of(rule: Settings, slot: int, made: Strikes) -> list[Option]:
    """The contracts of one chain: a call and a put at each strike, lowest strike first. A
    contract whose lower level would be below nothing is not made."""
    width = rule.cap_steps * made.step * rule.epochs
    out = []
    for position, strike in enumerate(made.strikes):
        for kind, low, high, side in ((CALL, strike, strike + width, slope.HIGH),
                                      (PUT, strike - width, strike, slope.LOW)):
            if low >= 0:
                out.append(Option(number_of(rule, slot, position, kind), kind, position,
                                  strike, low, high, side))
    return out


# ─── the price ───────────────────────────────────────────────────────────────

@dataclass(frozen=True)
class Projected:
    values: tuple[int, ...]  # what each past case gives for the window's sum, in rising order
    observed: int            # how many of the window's epochs were observed
    counted: int             # their sum

    @property
    def samples(self) -> int:
        return len(self.values)


def project(values: dict[int, int], first_epoch: int, epochs: int, as_of: int,
            min_samples: int) -> Projected | None:
    """What the window that starts at `first_epoch` may sum to, from the observations up to
    `as_of` and no later: one value for each past case, as `zkpi.binary.price` takes them,
    each rounded down to a millionth. Nothing if the sum is already known, if an epoch of the
    window was missed, or if there are too few past cases."""
    window = range(first_epoch, first_epoch + epochs)
    seen = [epoch for epoch in window if epoch <= as_of]
    left = [epoch for epoch in window if epoch > as_of]
    base = values.get(as_of)
    if not left or base is None or base <= 0 or any(epoch not in values for epoch in seen):
        return None
    counted = sum(values[epoch] for epoch in seen)
    gap, ahead = left[0] - as_of - 1, len(left)
    out = []
    for epoch in sorted(values):
        future = range(epoch + gap + 1, epoch + gap + ahead + 1)
        if future[-1] > as_of:
            break
        then = values[epoch]
        if then <= 0 or any(later not in values for later in future):
            continue
        out.append(counted + base * sum(values[later] for later in future) // then)
    if len(out) < min_samples:
        return None
    return Projected(tuple(sorted(out)), len(seen), counted)


def paid(value: int, low: int, high: int) -> int:
    """The share of a unit a slope pays its high side at `value`, in millionths: the
    settlement rule itself, for one unit."""
    return slope.split(1, value, low, high)[0] * ONE // slope.PAYOUT


def share(projected: Projected, low: int, high: int) -> int:
    """The expected share of a unit for the high side of the slope from `low` to `high`: the
    mean of what each past case would pay it, with one case of a half added, rounded down."""
    values, width = projected.values, high - low
    if low < 0 or width <= 0:
        raise OptionError("a slope's levels rise from a low that is not below nothing")
    # a case at or below the low level pays the high side nothing, and one at or above the
    # high level the whole unit
    below, above = bisect_right(values, low), bisect_left(values, high)
    total = (len(values) - above) * ONE + sum((value - low) * ONE // width
                                              for value in values[below:above])
    return (2 * total + ONE) // (2 * len(values) + 2)


def side_asks(high: int, rule: Settings) -> list[int | None]:
    """What the low side and the high side are offered at, in that order."""
    return binary.side_asks((ONE - high, high), rule.half_spread, rule.least_price)


# ─── the backtest ────────────────────────────────────────────────────────────

def cases(values: dict[int, int], rule: Settings) -> list[dict[str, Any]]:
    """Every chain the history holds whole, for each of the card's expiries: each contract
    priced on the eve of each of the first epochs after its strike epoch, as many as a
    window has, from what was known then, with what it paid."""
    out: list[dict[str, Any]] = []
    if not values:
        return out
    made: dict[tuple[int, int], Projected | None] = {}

    def projected(first: int, as_of: int) -> Projected | None:
        if (first, as_of) not in made:
            made[first, as_of] = project(values, first, rule.epochs, as_of, rule.min_samples)
        return made[first, as_of]

    for last in range(min(values), max(values) + 1):
        first = last - rule.epochs + 1
        if any(epoch not in values for epoch in range(first, last + 1)):
            continue
        total = sum(values[epoch] for epoch in range(first, last + 1))
        for slot, (weeks, lead) in enumerate(rule.expiries):
            strikes = strikes_of(values, last, lead, rule)
            if strikes is None:
                continue
            chain = chain_of(rule, slot, strikes)
            inside = strikes.strikes[0] <= total <= strikes.strikes[-1]
            for as_of in range(last - lead, min(last - lead + rule.epochs, last)):
                house = projected(first, as_of)
                if house is None:
                    continue
                # what a taker who already knows the next epoch's observation makes of it
                taker = projected(first, as_of + 1)
                for option in chain:
                    out.append({
                        "slot": slot, "weeks": weeks, "last_epoch": last, "as_of": as_of,
                        "observed": house.observed, "samples": house.samples,
                        "option": option.kind, "position": option.position,
                        "inside": inside,
                        "share": share(house, option.low, option.high),
                        "paid": paid(total, option.low, option.high),
                        "ahead": (paid(total, option.low, option.high) if taker is None
                                  else share(taker, option.low, option.high)),
                    })
    return out


def _error(priced: Sequence[dict[str, Any]]) -> float:
    """The mean squared distance between the expected share and the share paid."""
    return sum(((case["share"] - case["paid"]) / ONE) ** 2 for case in priced) / len(priced)


def _half(priced: Sequence[dict[str, Any]]) -> float:
    """The same for a half every time."""
    return sum((0.5 - case["paid"] / ONE) ** 2 for case in priced) / len(priced)


def _bias(priced: Sequence[dict[str, Any]]) -> float:
    """The mean of the expected share less the share paid."""
    return sum(case["share"] - case["paid"] for case in priced) / len(priced) / ONE


def _chains(priced: Sequence[dict[str, Any]]) -> dict[tuple[int, int], bool]:
    return {(case["slot"], case["last_epoch"]): case["inside"] for case in priced}


def measure(priced: list[dict[str, Any]], rule: Settings, regime: int | None = None
            ) -> dict[str, Any]:
    """What the backtest's cases say: how far the expected share is from what was paid, how
    often a window's sum landed among its chain's strikes, and what the house would have made
    at each half spread from a taker who knows the next observation. `regime` is an epoch the
    newest chains are scored apart from: those whose window begins at it or later."""
    if not priced:
        raise OptionError(f"{rule.card}: the history holds no chain the rule can price")
    since = [case for case in priced
             if regime is not None and case["last_epoch"] - rule.epochs + 1 >= regime]
    by_expiry = []
    for slot, (weeks, lead) in enumerate(rule.expiries):
        part = [case for case in priced if case["slot"] == slot]
        if not part:
            continue
        chains = _chains(part)
        by_expiry.append({
            "weeks": weeks, "lead_epochs": lead, "chains": len(chains), "cases": len(part),
            "error": round(_error(part), 4), "error_of_a_half": round(_half(part), 4),
            "bias": round(_bias(part), 4),
            # the share of the chains whose window summed to between its lowest strike and
            # its highest
            "inside": round(sum(chains.values()) / len(chains), 4)})
    by_kind = []
    for kind in (CALL, PUT):
        part = [case for case in priced if case["option"] == kind]
        if part:
            by_kind.append({
                "option": kind, "cases": len(part), "error": round(_error(part), 4),
                "error_of_a_half": round(_half(part), 4), "bias": round(_bias(part), 4),
                # what the option itself was paid, a unit, on average: the call is the high
                # side and the put the low side
                "mean_paid": round(sum(case["paid"] if kind == CALL else ONE - case["paid"]
                                       for case in part) / len(part) / ONE, 4)})
    buckets = []
    for low in range(0, ONE, ONE // 5):
        part = [case for case in priced if low <= case["share"] < low + ONE // 5]
        if part:
            buckets.append({
                "from": decimal(low), "to": decimal(low + ONE // 5), "cases": len(part),
                "mean_share": round(sum(case["share"] for case in part) / len(part) / ONE, 4),
                "mean_paid": round(sum(case["paid"] for case in part) / len(part) / ONE, 4)})
    spreads = []
    for half in TRIED:
        offered = taken = 0
        to_house = 0.0
        for case in priced:
            sides = ((ONE - case["share"], ONE - case["ahead"], ONE - case["paid"]),
                     (case["share"], case["ahead"], case["paid"]))
            asks = binary.side_asks((sides[0][0], sides[1][0]), half, rule.least_price)
            for ask, (_, known, got) in zip(asks, sides):
                if ask is None:
                    continue
                offered += 1
                # the taker who knows the next observation buys what it says is worth more
                if known > ask:
                    taken += 1
                    to_house += (ask - got) / ONE
        spreads.append({
            "half_spread": decimal(half), "offered": offered, "taken": taken,
            "house_per_unit_taken": round(to_house / taken, 4) if taken else None,
            "house_per_unit_offered": round(to_house / offered, 4) if offered else None})
    chains = _chains(priced)
    return {
        "card": rule.card,
        "listed": rule.listed,
        "cases": len(priced),
        "chains": len(chains),
        "epochs": [min(case["last_epoch"] for case in priced) - rule.epochs + 1,
                   max(case["last_epoch"] for case in priced)],
        "error": round(_error(priced), 4),
        "error_of_a_half": round(_half(priced), 4),
        "bias": round(_bias(priced), 4),
        "inside": round(sum(chains.values()) / len(chains), 4),
        "since_regime": None if not since else {
            "from_epoch": regime, "cases": len(since), "error": round(_error(since), 4),
            "error_of_a_half": round(_half(since), 4), "bias": round(_bias(since), 4)},
        "by_expiry": by_expiry,
        "by_option": by_kind,
        "calibration": buckets,
        "spreads": spreads,
        "settings": {"half_spread": decimal(rule.half_spread),
                     "least_price": decimal(rule.least_price),
                     "min_samples": rule.min_samples},
    }


def values_of(observations: dict[str, dict[int, Observation]], rule: Settings) -> dict[int, int]:
    """The observations a card of options sums: those of its measure."""
    return {epoch: seen.value for epoch, seen in observations.get(rule.measure, {}).items()}


def summary(result: dict[str, Any]) -> dict[str, Any]:
    """The few figures of a measurement that a page shows beside a card."""
    return {key: result[key] for key in ("chains", "cases", "epochs", "error",
                                         "error_of_a_half", "bias", "inside", "by_expiry")}


def _section(result: dict[str, Any], rule: Settings, cards: Cards) -> list[str]:
    card = cards.card(rule.card)
    first, last = result["epochs"]
    told = result["settings"]
    lines = [
        f"## {rule.card}: {card.title}",
        "",
        ("Approved: its chains are listed and quoted." if rule.listed
         else "Proposed: priced and measured here, and not listed or quoted."),
        "",
        f"- Capped calls and floored puts on `{rule.index}` summed over {rule.epochs} epochs:",
        f"  {rule.strikes} strikes a chain, each option capped {rule.cap_steps} steps beyond",
        "  its strike.",
        f"- It quotes with {told['min_samples']} past cases or more. Each side is offered at",
        f"  its expected share plus {told['half_spread']}, and not below {told['least_price']}",
        "  or above one less that.",
        f"- Measured on {result['chains']} chains whose epochs run from {first} to {last}:",
        f"  {result['cases']} prices.",
        f"- The rule's error is {result['error']}. A half every time has {result['error_of_a_half']}.",
        f"- The expected share is {_signed(result['bias'])} on average.",
        f"- The window's sum landed among its chain's strikes in {result['inside']:.0%} of the",
        "  chains.",
    ]
    recent = result["since_regime"]
    if recent:
        lines += [
            f"- On the chains whose window begins at epoch {recent['from_epoch']} or later",
            f"  alone: an error of {recent['error']} on {recent['cases']} prices, where a half",
            f"  has {recent['error_of_a_half']}. It rests on few chains.",
        ]
    lines += [
        "",
        "| Chain | Strikes set, in epochs before the last | Chains | Prices | Error |"
        " A half's error | Expected less paid | Sum among the strikes |",
        "| --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for row in result["by_expiry"]:
        lines.append(
            f"| {expiry_name(row['weeks'])} | {row['lead_epochs']} | {row['chains']} |"
            f" {row['cases']} | {row['error']} | {row['error_of_a_half']} | {row['bias']} |"
            f" {row['inside']:.0%} |")
    lines += [
        "",
        "| Option | Prices | Error | A half's error | Expected less paid |"
        " What the option was paid, a unit |",
        "| --- | --- | --- | --- | --- | --- |",
    ]
    for row in result["by_option"]:
        lines.append(f"| {row['option']} | {row['cases']} | {row['error']} |"
                     f" {row['error_of_a_half']} | {row['bias']} | {row['mean_paid']} |")
    lines += [
        "",
        "| Expected share of the high side | Prices | Mean expected | Mean paid |",
        "| --- | --- | --- | --- |",
    ]
    for row in result["calibration"]:
        lines.append(f"| {row['from']} to {row['to']} | {row['cases']} | {row['mean_share']} |"
                     f" {row['mean_paid']} |")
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
            f"house loses between {-max(made)} and {-min(made)} of the unit on each unit that",
            "taker chooses to take.",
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


def _signed(bias: float) -> str:
    """A mean error in words: which way the expected share leans."""
    if bias == 0:
        return "neither above nor below what was paid"
    return f"{abs(bias)} {'above' if bias > 0 else 'below'} what the high side was paid"


def markdown(results: dict[str, dict[str, Any]], cards: Cards) -> str:
    """The report: what the rule is, how to read a card's figures, and a section a card."""
    lines = [
        "# zKPI: the options' prices, on each index's history",
        "",
        "Written by `python -m zkpi option`. Every figure is measured on kept history. It is",
        "for a test on Solana devnet with test tokens that are worth nothing.",
        "",
        "## The rule",
        "",
        "- An option is a slope of the contract program: two levels on an index summed over a",
        "  window's epochs, and a unit of exactly 1.00 split between its high side and its",
        "  low side by where the sum falls between the levels. A call struck at K is the high",
        "  side of the slope from K up to its cap. A put struck at K is the low side of the",
        "  slope from its floor up to K. The other side of each is the writer's.",
        "- A chain is a card's options for one Friday: its strikes, with a call and a put at",
        "  each. Its strikes are set from the 28 epochs that end at its strike epoch, a set",
        "  number of epochs before its last, by the rule the card states. The money is the sum",
        "  of the newest seven of them, and the step a typical move of such a sum.",
        "- For the epochs of a window not yet observed, the rule takes the past cases the",
        "  contracts' price takes (`docs/zkpi_binary.md`): the same number of epochs the same",
        "  distance ahead, as a multiple of the value of the epoch it is seen from, applied to",
        "  the last epoch observed. Each gives a value for the window, and so a share of the",
        "  unit for the high side. The expected share is their mean, with one case of a half",
        "  added. The low side's is the rest of the unit.",
        "- It quotes only with enough past cases. Each side is offered at its expected share",
        "  plus a half spread, and not below a least price or above one less it.",
        "- A card that is proposed is priced and measured here like any other. No chain of it",
        "  is listed, and the house quotes no price for it, until it is approved.",
        "",
        "## How to read a card's figures",
        "",
        "- Every chain the history holds whole is made for each of the card's expiries, with",
        "  the strikes its rule gives at its strike epoch. Each of its contracts is priced on",
        "  the eve of each of the seven epochs that follow the strike epoch, from what was",
        "  observed by then and nothing later. That is about the week a chain is quoted for.",
        "- The chains overlap: one ends every epoch, and its contracts share one outcome. So",
        "  the prices are not independent, and the figures are steadier than that many",
        "  separate options would give.",
        "- The error is the mean squared distance between the expected share of the high side",
        "  and the share it was paid, both between 0 and 1. Lower is better. Where a contract",
        "  ends wholly on one side it is the Brier score of `docs/zkpi_binary.md`. A half",
        "  every time is given beside it.",
        "- Expected less paid is the mean of the expected share of the high side less what it",
        "  was paid. Above nothing, the rule expects more for the high side than came. What an",
        "  option was paid is the mean share of the unit its buyer received: the high side's",
        "  for a call and the low side's for a put.",
        "- The last table of a card is one taker: one who already knows the next epoch's",
        "  observation, prices the window with it by the same rule, and buys a side whenever",
        "  that says it is worth more than the house asks. A taker with no view pays the half",
        "  spread on every unit instead. Amounts are in units of 1.00, and a figure below",
        "  nothing is what the house loses.",
        "- That taker is the most anyone can gain from reading Solana while an epoch is in",
        "  progress. The rule prices from whole epochs, and the epoch in progress can be read",
        "  from Solana by anyone. How much of it a taker can really see is between nothing",
        "  and these tables. This is the options' main weakness as built, as it is the",
        "  contracts'.",
        "",
    ]
    for rule in rules(cards):
        if rule.card in results:
            lines += _section(results[rule.card], rule, cards)
    return "\n".join(lines)


def run(store: Store, past: Path, cards: Cards, out: Path, report: Path,
        regime: int | None = None) -> int:
    import json

    observations = observe.merged(observe.from_readings(store.readings(), cards),
                                  history.observations(past))
    results: dict[str, dict[str, Any]] = {}
    try:
        for rule in rules(cards):
            results[rule.card] = measure(cases(values_of(observations, rule), rule), rule,
                                         regime)
    except (OptionError, binary.BinaryError) as error:
        print(f"zkpi option: {error}")
        return 1
    document = {"what": "zKPI: each card of options' price measured on kept history, for a "
                        "test on Solana devnet with test tokens worth nothing",
                "cards": results}
    for path, data in ((out, (json.dumps(document, indent=1, sort_keys=True) + "\n").encode()),
                       (report, markdown(results, cards).encode())):
        path.parent.mkdir(parents=True, exist_ok=True)
        partial = path.with_name(f"{path.name}.{os.getpid()}.part")
        partial.write_bytes(data)
        os.replace(partial, path)
        print(f"wrote {path}")
    for card_id, result in results.items():
        print(f"{card_id}: an error of {result['error']} on {result['cases']} prices, against "
              f"{result['error_of_a_half']} for a half every time")
    return 0
