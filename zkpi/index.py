"""The index: a 7-step average of an epoch's observations, held inside a collar.

All of it is whole numbers of millionths, and division rounds down once a step. The
program's copy must agree with this one to the last digit: `cases` writes the file both are
tested against.

    average' = (2 * observation + (steps - 1) * average) // (steps + 1)
    index    = max(floor, min(cap, average))

The first observation seeds the average. An epoch with no observation leaves it as it was.
"""

from __future__ import annotations

import hashlib
import json
import random
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from zkpi.cards import Card, Cards
from zkpi.observe import Observation
from zkpi.units import decimal

CODE = ("units.py", "cards.py", "rpc.py", "store.py", "read.py", "collect.py", "observe.py",
        "history.py", "index.py")
CASES_SEED = 20261128


def step(average: int | None, observation: int, alpha: tuple[int, int]) -> int:
    """The average after one more observation."""
    if observation < 0:
        raise ValueError("an observation is never negative")
    if average is None:
        return observation
    weight, of = alpha
    return (weight * observation + (of - weight) * average) // of


def hold(floor: int, cap: int, value: int) -> int:
    """A value held inside its collar."""
    if floor > cap:
        raise ValueError("the floor is above the cap")
    return max(floor, min(cap, value))


@dataclass(frozen=True)
class Row:
    epoch: int
    observation: int | None
    average: int
    index: int
    source: str | None
    inputs: tuple[str, ...]


def series(observations: dict[int, Observation], card: Card, cards: Cards) -> list[Row]:
    """The index for every epoch from the first observation to the last."""
    if not observations or card.collar is None:
        return []
    alpha = cards.alpha()
    rows: list[Row] = []
    average: int | None = None
    for epoch in range(min(observations), max(observations) + 1):
        seen = observations.get(epoch)
        if seen is not None:
            average = step(average, seen.value, alpha)
        assert average is not None  # the first epoch always has an observation
        rows.append(Row(epoch, seen.value if seen else None, average,
                        hold(card.collar.floor, card.collar.cap, average),
                        seen.source if seen else None, seen.inputs if seen else ()))
    return rows


def window_sum(observations: dict[int, Observation], last_epoch: int, epochs: int) -> int | None:
    """The sum of a binary's epochs, or nothing if any of them has no observation."""
    wanted = range(last_epoch - epochs + 1, last_epoch + 1)
    if any(epoch not in observations for epoch in wanted):
        return None
    return sum(observations[epoch].value for epoch in wanted)


def trailing_sums(observations: dict[int, Observation], first_epoch: int, epochs: int,
                  lookback: int = 28) -> list[int] | None:
    """The sums a contract's levels are set from, in rising order: every sum of `epochs`
    epochs in a row over the `lookback` epochs before the window. Nothing if any of those
    epochs has no observation."""
    before = range(first_epoch - lookback, first_epoch)
    if any(epoch not in observations for epoch in before):
        return None
    values = [observations[epoch].value for epoch in before]
    return sorted(sum(values[start:start + epochs]) for start in range(lookback - epochs + 1))


def level(observations: dict[int, Observation], first_epoch: int, epochs: int,
          lookback: int = 28) -> int | None:
    """A binary's level, set at listing: the median of the sums of `epochs` epochs in a row
    over the `lookback` epochs before the window. The mean of the two middle sums, rounded
    down. Nothing if any of those epochs has no observation."""
    sums = trailing_sums(observations, first_epoch, epochs, lookback)
    if sums is None:
        return None
    middle = len(sums) // 2
    if len(sums) % 2:
        return sums[middle]
    return (sums[middle - 1] + sums[middle]) // 2


def range_levels(observations: dict[int, Observation], first_epoch: int, epochs: int,
                 lookback: int = 28) -> tuple[int, int] | None:
    """A range's two levels, set at listing from the sums a binary's level is set from. With
    `n` sums in rising order and `third = n // 3`, the lower level is the mean of the sums
    numbered `third` and `third + 1`, counting from one, and the upper the mean of those
    numbered `n - third` and `n - third + 1`, each rounded down. With the 22 sums of seven
    epochs in 28 those are the 7th and 8th, and the 15th and 16th, so about a third of the
    sums fall on each side. Nothing if any of those epochs has no observation, if there are
    fewer than three sums, or if the two levels are equal, since a range's levels rise."""
    sums = trailing_sums(observations, first_epoch, epochs, lookback)
    if sums is None or len(sums) < 3:
        return None
    third = len(sums) // 3
    lower = (sums[third - 1] + sums[third]) // 2
    upper = (sums[len(sums) - third - 1] + sums[len(sums) - third]) // 2
    return (lower, upper) if lower < upper else None


def outcome(value: int, at_level: int) -> str:
    """Which side a binary pays: YES at or above the level."""
    return "yes" if value >= at_level else "no"


def code_sha256() -> str:
    """The hash of the code that makes a value: the modules between an RPC's answer and the
    index, in a fixed order."""
    digest = hashlib.sha256()
    folder = Path(__file__).resolve().parent
    for name in CODE:
        digest.update(name.encode() + b"\0" + (folder / name).read_bytes() + b"\0")
    return digest.hexdigest()


def document(observations: dict[str, dict[int, Observation]], cards: Cards) -> dict[str, Any]:
    """What is published: every index with each epoch's observation, its inputs, the card
    it was made under and the hash of the code."""
    indices: dict[str, Any] = {}
    for card in cards.indices():
        rows = series(observations.get(card.measure, {}), card, cards)
        assert card.collar is not None
        indices[card.id] = {
            "title": card.title,
            "unit": card.unit,
            "measure": card.measure,
            "card_version": card.version,
            "card_sha256": cards.hash_of(card.id),
            "floor": decimal(card.collar.floor),
            "cap": decimal(card.collar.cap),
            "collar_status": card.collar.status,
            "rows": [{
                "epoch": row.epoch,
                "observation": None if row.observation is None else decimal(row.observation),
                "average": decimal(row.average),
                "index": decimal(row.index),
                "source": row.source,
                "inputs": list(row.inputs),
            } for row in rows],
        }
    sources = sorted({row["source"] for index in indices.values() for row in index["rows"]
                      if row["source"]})
    return {
        "what": "zKPI indices, for a test on Solana devnet with test tokens worth nothing",
        "read_from": cards.chain["name"],
        "cards_version": cards.version,
        "code_sha256": code_sha256(),
        "alpha": list(cards.alpha()),
        "sources": sources,
        "indices": indices,
    }


def dump(doc: dict[str, Any]) -> bytes:
    """The bytes a document is written as: the same document always gives the same bytes."""
    return (json.dumps(doc, sort_keys=True, indent=1, ensure_ascii=True) + "\n").encode()


def latest(doc: dict[str, Any], card_id: str) -> dict[str, Any] | None:
    rows = doc["indices"].get(card_id, {}).get("rows") or []
    return rows[-1] if rows else None


def cases() -> dict[str, Any]:
    """The cases the program's copy of the average, the collar and the binary is held to.
    The same seed always gives the same file."""
    rng = random.Random(CASES_SEED)
    averages = []
    for number in range(40):
        steps_n = rng.choice((1, 3, 7, 7, 7, 14))
        alpha = (2, steps_n + 1)
        scale = rng.choice((10 ** 3, 10 ** 6, 10 ** 9, 10 ** 12))
        floor = rng.randrange(0, scale)
        cap = floor + rng.randrange(1, 2 * scale)
        observations: list[int | None] = []
        expect = []
        average: int | None = None
        for position in range(rng.randrange(1, 30)):
            missing = position > 0 and rng.random() < 0.15
            seen = None if missing else rng.randrange(0, 3 * scale)
            observations.append(seen)
            if seen is not None:
                average = step(average, seen, alpha)
            assert average is not None
            expect.append({"average": str(average), "index": str(hold(floor, cap, average))})
        averages.append({
            "alpha": list(alpha), "floor": str(floor), "cap": str(cap),
            "observations": [None if seen is None else str(seen) for seen in observations],
            "expect": expect,
        })
    # the edges, written out: a value at each bound, and the largest numbers the program holds
    top = 10 ** 12 * 1_000_000
    for floor, cap, seen in ((0, 1, [0, 1, 2]), (5, 5, [4, 5, 6]), (0, top, [top, top, 0]),
                             (top - 1, top, [0, top])):
        average = None
        expect = []
        for value in seen:
            average = step(average, value, (2, 8))
            expect.append({"average": str(average), "index": str(hold(floor, cap, average))})
        averages.append({"alpha": [2, 8], "floor": str(floor), "cap": str(cap),
                         "observations": [str(value) for value in seen], "expect": expect})

    binaries = []
    for number in range(30):
        values = [rng.randrange(0, 10 ** 9) for _ in range(7)]
        total = sum(values)
        at_level = rng.choice((total, total + 1, total - 1, rng.randrange(0, 7 * 10 ** 9)))
        at_level = max(0, at_level)
        binaries.append({"observations": [str(value) for value in values],
                         "level": str(at_level), "value": str(total),
                         "outcome": outcome(total, at_level)})

    levels = []
    for number in range(20):
        values = [rng.randrange(0, 10 ** 9) for _ in range(28)]
        history = {epoch: Observation(epoch, value, "case", ()) for epoch, value in
                   enumerate(values, 100)}
        levels.append({"observations": [str(value) for value in values], "epochs": 7,
                       "level": str(level(history, 128, 7))})
    return {"seed": CASES_SEED, "note": "every number is a whole number of millionths",
            "averages": averages, "binaries": binaries, "levels": levels}

