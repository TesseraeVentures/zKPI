"""What the history says each market's collar, move and margin should be.

Nothing here is on the path of a published index value. It measures, and proposes: the
collars it writes are for Ben to approve: a card marks its collar proposed until he has.

For each perp:

- **The collar** holds twice the range the index covered over the history: half the range
  again below its lowest value and half again above its highest, never below zero, with the
  floor rounded down and the cap rounded up to two figures.
- **The move** is the spread of the index's change in one step, measured only since the
  first epoch under today's rules, on an average started fresh at that epoch. An average
  carried over from the old rules would spend its first weeks falling to the new level,
  which is not a move a trader will see again.
- **The margin move** is the larger of that move and a set share of the index.
- **The test** is the specification's: maintenance margin must cover the 99th percentile
  move over six hours. The index steps once an epoch, so within six hours it moves by one
  step or not at all, and the test is run on one step.
- **The roll** is the step everyone can see coming. Two rules are scored on the history:
  none, and persistence, which expects the next observation to equal the last. The price
  file uses persistence only where it cancelled part of the step.
"""

from __future__ import annotations

import json
import math
import os
import statistics
from pathlib import Path
from typing import Any

from zkpi import history, index, observe
from zkpi.cards import Card, Cards
from zkpi.observe import Observation
from zkpi.store import Store
from zkpi.units import ONE, decimal, millionths


def round_figures(value: int, figures: int, up: bool) -> int:
    """A whole number of millionths rounded to so many figures, down or up."""
    if value <= 0:
        return 0
    digits = len(str(value))
    if digits <= figures:
        return value
    unit = 10 ** (digits - figures)
    return (value // unit + (1 if up and value % unit else 0)) * unit


def collar(low: int, high: int) -> tuple[int, int]:
    """A collar that holds twice the range from `low` to `high`."""
    half = (high - low) // 2
    floor = round_figures(max(0, low - half), 2, up=False)
    cap = round_figures(high + half + (1 if (high - low) % 2 else 0), 2, up=True)
    if cap <= floor:
        cap = floor + 1
    return floor, cap


def _averages(observations: dict[int, Observation], first: int, last: int,
              alpha: tuple[int, int]) -> dict[int, int]:
    """The average at each epoch from `first` to `last`, started at the first observation
    at or after `first`."""
    out: dict[int, int] = {}
    average: int | None = None
    for epoch in range(first, last + 1):
        seen = observations.get(epoch)
        if seen is not None:
            average = index.step(average, seen.value, alpha)
        if average is not None:
            out[epoch] = average
    return out


def _percentile(values: list[float], share: float) -> float:
    """The value at a share of the way through the sorted list, the next one up."""
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, math.ceil(share * len(ordered)) - 1)]


def measure(card: Card, observations: dict[int, Observation], cards: Cards, first: int,
            regime: int) -> dict[str, Any]:
    """One market's calibration, from its observations."""
    alpha = cards.alpha()
    epochs = sorted(epoch for epoch in observations if epoch >= first)
    if len(epochs) < 2 or regime > epochs[-1]:
        raise ValueError(f"{card.id}: there is too little history to calibrate from")
    last = epochs[-1]
    whole = _averages(observations, first, last, alpha)
    low, high = min(whole.values()), max(whole.values())
    floor, cap = collar(low, high)

    fresh = _averages(observations, regime, last, alpha)
    held = sorted(fresh)
    steps, none_left, persisted_left = [], [], []
    for epoch in held[1:]:
        if epoch - 1 not in fresh or epoch not in observations:
            continue
        change = fresh[epoch] - fresh[epoch - 1]
        steps.append(change / ONE)
        none_left.append(change / ONE)
        before = observations.get(epoch - 1)
        if before is not None:
            expected = index.step(fresh[epoch - 1], before.value, alpha) - fresh[epoch - 1]
            persisted_left.append((change - expected) / ONE)
    if len(steps) < 8:
        raise ValueError(f"{card.id}: fewer than eight steps since epoch {regime}")
    move = statistics.pstdev(steps)
    sizes = [abs(step) for step in steps]
    worst, at_99 = max(sizes), _percentile(sizes, 0.99)
    left = math.sqrt(sum(value * value for value in persisted_left) / len(persisted_left))
    plain = math.sqrt(sum(value * value for value in none_left) / len(none_left))
    cancelled = 1.0 - (left * left) / (plain * plain) if plain > 0 else 0.0

    now = whole[last]
    share = millionths(str(cards.margin["move_share_of_index"]))
    move_m = int(round(move * ONE))
    margin_move = max(move_m, now * share // ONE)
    maintenance = margin_move * int(cards.margin["maintenance_moves"])
    initial = margin_move * int(cards.margin["initial_moves"])
    sources = sorted({observations[epoch].source for epoch in epochs})
    return {
        "unit": card.unit,
        "history": {"first_epoch": epochs[0], "last_epoch": last, "epochs": len(epochs),
                    "sources": sources},
        "index_now": decimal(now),
        "observation_now": decimal(observations[last].value),
        "range": {"low": decimal(low), "high": decimal(high)},
        "collar": {"floor": decimal(floor), "cap": decimal(cap)},
        "place_in_collar": round((now - floor) / (cap - floor), 4),
        "regime": {"first_epoch": regime, "steps": len(steps)},
        "move": decimal(move_m),
        "step_99th": decimal(int(round(at_99 * ONE))),
        "step_largest": decimal(int(round(worst * ONE))),
        "margin_move": decimal(margin_move),
        "margin_move_from": "the measured move" if move_m >= now * share // ONE
        else "the share of the index",
        "maintenance": decimal(maintenance),
        "initial": decimal(initial),
        "maintenance_share_of_index": round(maintenance / now, 4) if now else None,
        "initial_share_of_index": round(initial / now, 4) if now else None,
        "maintenance_covers_99th": maintenance >= int(round(at_99 * ONE)),
        "maintenance_covers_largest": maintenance >= int(round(worst * ONE)),
        "roll": {
            "rule": "persistence" if cancelled > 0 else "none",
            "share_cancelled_by_persistence": round(cancelled, 4),
            "left_with_none": decimal(int(round(plain * ONE))),
            "left_with_persistence": decimal(int(round(left * ONE))),
        },
    }


# how many whole epochs of its own a measure of what a protocol collects needs before it is
# calibrated: eight steps, which is the least `measure` takes
OWN_EPOCHS = 9


def _own(card: Card, seen: dict[int, Observation], cards: Cards) -> dict[str, Any] | None:
    """The calibration of a measure that has no history but the reader's own: all of it is
    under today's rules, so the collar, the move and the margin are measured from its
    first whole epoch. Nothing if it has too few epochs yet."""
    if len(seen) < OWN_EPOCHS or max(seen) - min(seen) + 1 != len(seen):
        return None
    return measure(card, seen, cards, min(seen), min(seen))


def calibrate(observations: dict[str, dict[int, Observation]], cards: Cards, first: int,
              regime: int) -> dict[str, Any]:
    from zkpi import collect

    counted = collect.measures(cards)
    markets: dict[str, Any] = {}
    waiting: dict[str, Any] = {}
    carded = set()
    for card in cards.perps():
        seen = observations.get(card.measure, {})
        if card.measure not in counted:
            markets[card.id] = measure(card, seen, cards, first, regime)
            continue
        carded.add(card.measure)
        made = _own(card, seen, cards)
        if made is None:
            waiting[card.id] = {"epochs": len(seen), "needed": OWN_EPOCHS}
        else:
            markets[card.id] = made
    # A measure with no card yet: what its history gives, so that a card can be written
    # with the collar it proposes. A perp's card cannot be written without a collar.
    measures: dict[str, Any] = {}
    for key, one in counted.items():
        if key in carded:
            continue
        seen = observations.get(key, {})
        stand_in = Card(id=key, version=1, kind="perp", title=one.title,
                        unit=f"{one.unit} an epoch", measure=key, collar=None,
                        window_epochs=None, raw={})
        made = _own(stand_in, seen, cards)
        measures[key] = made if made is not None else {
            "waiting": {"epochs": len(seen), "needed": OWN_EPOCHS}}
    return {
        "what": "zKPI calibration: measured figures, and the collars the history gives",
        "history_from_epoch": first,
        "regime_from_epoch": regime,
        "cards_version": cards.version,
        "credits": [f"{history.CREDIT} ({history.LICENCE})"],
        "markets": markets,
        "waiting": waiting,
        "measures": measures,
    }


def card_differences(result: dict[str, Any], cards: Cards) -> list[str]:
    """Where a card's collar is not the one the history gives."""
    wrong = []
    for card in cards.perps():
        if card.id not in result["markets"]:
            continue                      # too few epochs yet to say
        proposed = result["markets"][card.id]["collar"]
        assert card.collar is not None
        if (decimal(card.collar.floor), decimal(card.collar.cap)) != (
                proposed["floor"], proposed["cap"]):
            wrong.append(f"{card.id}: the card says {decimal(card.collar.floor)} to "
                         f"{decimal(card.collar.cap)}, the history gives {proposed['floor']} "
                         f"to {proposed['cap']}")
    return wrong


def markdown(result: dict[str, Any], cards: Cards) -> str:
    first, regime = result["history_from_epoch"], result["regime_from_epoch"]
    # what the cards say of the collars this history gives: Ben's to approve, or approved
    statuses = {card.collar.status for card in cards.perps() if card.collar is not None}
    standing = ("The collars are the ones on the cards, which Ben has approved."
                if statuses == {"approved"} else
                "The collars are proposals for Ben: a card marks its collar proposed until he\n"
                "approves it.")
    lines = [
        "# zKPI calibration: collars, moves and margins from measured history",
        "",
        "Written by `python -m zkpi calibrate`. Every figure is measured.",
        standing,
        "",
        "All of it is for a test on Solana devnet with test tokens that are worth nothing.",
        "",
        "## What it was measured on",
        "",
        f"- History from epoch {first}. The collars are set from all of it.",
        f"- Today's rules from epoch {regime}. Moves and margins are measured from there, on an",
        "  average started fresh at that epoch.",
        "- An epoch is 432,000 slots. Until August 2026 that was about two days. Since October",
        "  2026 it is about a day, so a figure \"an epoch\" from before then covers about twice",
        "  the time.",
        "- Before the first epoch under today's rules, every validator's vote was a transaction",
        "  and paid a base fee, so the burn was about three times what it is now.",
        f"- Past epochs are from Trillium ({history.LICENCE}, \"{history.CREDIT}\"). Its burn",
        "  is signatures times 2,500 lamports, which is the fee part alone. The reader's own",
        "  burn is the fall in supply, which also counts anything else the chain destroys. The",
        "  two are compared as the reader's epochs come in.",
        "",
        "## The collars the history gives",
        "",
        "Each holds twice the range the index covered: half the range again below its lowest",
        "value and half again above its highest, never below zero, rounded outward to two",
        "figures.",
        "",
        "| Market | Unit | Lowest | Highest | Floor | Cap | Index now |"
        " Where it sits |",
        "| --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for card_id, made in result["markets"].items():
        lines.append(
            f"| {card_id} | {made['unit']} | {made['range']['low']} | {made['range']['high']} |"
            f" {made['collar']['floor']} | {made['collar']['cap']} | {made['index_now']} |"
            f" {made['place_in_collar']:.0%} of the way up |")
    lines += [
        "",
        "## Moves and margins",
        "",
        "The move is the spread of the index's change in one step. The margin move is the",
        f"larger of it and {cards.margin['move_share_of_index']} of the index. Maintenance is",
        f"{cards.margin['maintenance_moves']} margin moves and initial margin"
        f" {cards.margin['initial_moves']}.",
        "",
        "| Market | Steps | Move | 99th percentile step | Largest step | Margin move |"
        " Maintenance | Share of the index | Initial | Share of the index |"
        " Covers the 99th | Covers the largest |",
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for card_id, made in result["markets"].items():
        lines.append(
            f"| {card_id} | {made['regime']['steps']} | {made['move']} | {made['step_99th']} |"
            f" {made['step_largest']} | {made['margin_move']} ({made['margin_move_from']}) |"
            f" {made['maintenance']} | {made['maintenance_share_of_index']:.1%} |"
            f" {made['initial']} | {made['initial_share_of_index']:.1%} |"
            f" {'yes' if made['maintenance_covers_99th'] else 'no'} |"
            f" {'yes' if made['maintenance_covers_largest'] else 'no'} |")
    lines += [
        "",
        "Where the measured move is the larger, initial margin is more than the 20% of the",
        "index the specification starts from, and the most a position can be geared is the",
        "index divided by the initial margin. That is the specification's own rule: a market",
        "whose moves are too large for the margin starts with less leverage.",
        "",
        "The specification asks for at least twelve months of history under one set of rules.",
        f"There are {min(m['regime']['steps'] for m in result['markets'].values())} steps under",
        "today's. The moves above rest on that, and should be measured again as epochs come in.",
        "",
        "## The roll",
        "",
        "The roll is the part of the next step that can be seen coming, which funding takes",
        "back from whoever would gain it. Scored on the same steps: what is left of a step",
        "with no roll, and with a roll that expects the next observation to equal the last.",
        "",
        "| Market | Left with no roll | Left with persistence | Share of the step cancelled |"
        " The price file uses |",
        "| --- | --- | --- | --- | --- |",
    ]
    for card_id, made in result["markets"].items():
        roll = made["roll"]
        lines.append(
            f"| {card_id} | {roll['left_with_none']} | {roll['left_with_persistence']} |"
            f" {roll['share_cancelled_by_persistence']:.0%} | {roll['rule']} |")
    lines += [
        "",
        "A share below zero means persistence made the step harder to see coming, and the",
        "price file publishes no roll for that market.",
        "",
    ]
    waiting, measures = result.get("waiting") or {}, result.get("measures") or {}
    if waiting or measures:
        lines += [
            "## What a protocol collects",
            "",
            "A measure counted from every transaction of an account has no history but the",
            "reader's own. All of it is under today's rules, so its collar, move and margin",
            f"are measured from its first whole epoch, once it has {OWN_EPOCHS} in a row. A market",
            "on one is in the tables above once it has.",
            "",
        ]
        for card_id, made in waiting.items():
            lines.append(f"- {card_id} waits: {made['epochs']} whole epochs of {made['needed']}.")
        for key, made in measures.items():
            if "waiting" in made:
                lines.append(f"- `{key}` has no card and waits: {made['waiting']['epochs']} whole"
                             f" epochs of {made['waiting']['needed']}.")
            else:
                lines.append(
                    f"- `{key}` has no card. On epochs {made['history']['first_epoch']} to"
                    f" {made['history']['last_epoch']} its index ran from {made['range']['low']}"
                    f" to {made['range']['high']} {made['unit']} and stands at"
                    f" {made['index_now']}. The collar that gives is {made['collar']['floor']}"
                    f" to {made['collar']['cap']}, the move {made['move']}, the largest step"
                    f" {made['step_largest']}, and initial margin"
                    f" {made['initial_share_of_index']:.0%} of the index.")
        lines.append("")
    return "\n".join(lines)


def run(store: Store, past: Path, cards: Cards, first: int, regime: int, out: Path,
        report: Path, collected: Path | None = None) -> int:
    observations = observe.merged(
        {**observe.from_readings(store.readings(), cards), **observe.collected(collected, cards)},
        history.observations(past))
    try:
        result = calibrate(observations, cards, first, regime)
    except ValueError as error:
        print(f"zkpi calibrate: {error}")
        return 1
    for path, data in ((out, (json.dumps(result, indent=1, sort_keys=True) + "\n").encode()),
                       (report, markdown(result, cards).encode())):
        path.parent.mkdir(parents=True, exist_ok=True)
        partial = path.with_name(f"{path.name}.{os.getpid()}.part")
        partial.write_bytes(data)
        os.replace(partial, path)
        print(f"wrote {path}")
    wrong = card_differences(result, cards)
    for line in wrong:
        print(line)
    if wrong:
        print("the cards' collars are not the history's: set them, or say why not")
    return 0
