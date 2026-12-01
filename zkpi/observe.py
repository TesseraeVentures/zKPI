"""From readings to one observation an epoch for each measure, in whole numbers.

- burn: the fall in total supply inside the epoch, scaled to a whole epoch, in SOL.
- tips: the sum of the epoch's tip distribution accounts, in SOL.
- apy: the epoch's inflation and tips over the stake in effect, as a simple rate a year,
  in percent.

Every value is a whole number of millionths, rounded down once. An epoch whose inputs are
not all there has no observation.
"""

from __future__ import annotations

import hashlib
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from zkpi.cards import Cards
from zkpi.units import LAMPORTS_IN_MICRO, ONE


@dataclass(frozen=True)
class Observation:
    epoch: int
    value: int                 # millionths of the measure's unit
    source: str                # "chain", or the name of a history source
    inputs: tuple[str, ...]    # the hashes of the raw answers it was made from


def burn_value(first_total: int, last_total: int, span_slots: int, slots_in_epoch: int) -> int:
    """SOL burned an epoch, in millionths, from two supply readings `span_slots` apart."""
    if span_slots <= 0 or last_total > first_total:
        raise ValueError("the later reading must be later and not hold more")
    return ((first_total - last_total) * slots_in_epoch) // (span_slots * LAMPORTS_IN_MICRO)


def tips_value(sum_lamports: int) -> int:
    """SOL of tips, in millionths."""
    if sum_lamports < 0:
        raise ValueError("tips are never negative")
    return sum_lamports // LAMPORTS_IN_MICRO


def apy_value(rewards: int, tips: int, stake: int, epoch_seconds: int,
              seconds_in_year: int) -> int:
    """Percent a year, in millionths: what the stake earned in the epoch, at a simple rate."""
    if min(rewards, tips) < 0 or stake <= 0 or epoch_seconds <= 0:
        raise ValueError("the stake and the epoch's length are above zero")
    return ((rewards + tips) * seconds_in_year * 100 * ONE) // (stake * epoch_seconds)


def _hashes(*readings: dict[str, Any]) -> tuple[str, ...]:
    seen: list[str] = []
    for reading in readings:
        for part in reading["parts"]:
            if part["sha256"] not in seen:
                seen.append(part["sha256"])
    return tuple(seen)


def from_readings(readings: list[dict[str, Any]], cards: Cards) -> dict[str, dict[int, Observation]]:
    """Every observation the kept readings give, by measure and epoch."""
    slots = cards.slots_in_epoch
    rules = cards.readings
    by_kind: dict[str, dict[int, list[dict[str, Any]]]] = {}
    for reading in readings:
        by_kind.setdefault(reading["kind"], {}).setdefault(reading["epoch"], []).append(reading)

    burn: dict[int, Observation] = {}
    for epoch, taken in by_kind.get("supply", {}).items():
        usable = sorted(
            (r for r in taken if r["values"]["slot_index"] >= rules["supply"]["from_slot_index"]),
            key=lambda r: r["values"]["slot"])
        if len(usable) < 2:
            continue
        first, last = usable[0], usable[-1]
        span = last["values"]["slot"] - first["values"]["slot"]
        if span < rules["supply"]["min_span_slots"]:
            continue
        if last["values"]["total"] > first["values"]["total"]:
            continue  # supply rose inside the epoch: not a burn, so no observation
        burn[epoch] = Observation(
            epoch, burn_value(first["values"]["total"], last["values"]["total"], span, slots),
            "chain", _hashes(first, last))

    tips: dict[int, Observation] = {}
    tip_readings: dict[int, dict[str, Any]] = {}
    for epoch, taken in by_kind.get("tips", {}).items():
        final = [r for r in taken if r["values"]["final"]]
        if not final:
            continue
        # the first final reading stands: a later one is kept and changes nothing
        reading = min(final, key=lambda r: r["values"]["slot"])
        tip_readings[epoch] = reading
        tips[epoch] = Observation(epoch, tips_value(reading["values"]["sum_lamports"]),
                                  "chain", _hashes(reading))

    started: dict[int, dict[str, Any]] = {}
    for epoch, taken in by_kind.get("clock", {}).items():
        started[epoch] = min(taken, key=lambda r: r["values"]["slot"])
    stake: dict[int, tuple[int, dict[str, Any]]] = {}
    for taken in by_kind.get("stake_history", {}).values():
        for reading in taken:
            for entry in reading["values"]["entries"]:
                stake.setdefault(entry["epoch"], (entry["effective"], reading))

    apy: dict[int, Observation] = {}
    for epoch, taken in by_kind.get("epoch_rewards", {}).items():
        rewards = min(taken, key=lambda r: r["values"]["slot"])
        if epoch not in tip_readings or epoch not in stake:
            continue
        if epoch not in started or epoch + 1 not in started:
            continue
        seconds = (started[epoch + 1]["values"]["epoch_start_timestamp"]
                   - started[epoch]["values"]["epoch_start_timestamp"])
        effective, history = stake[epoch]
        if seconds <= 0 or effective <= 0:
            continue
        apy[epoch] = Observation(
            epoch,
            apy_value(rewards["values"]["total_rewards"],
                      tip_readings[epoch]["values"]["sum_lamports"], effective, seconds,
                      int(cards.index["seconds_in_year"])),
            "chain",
            _hashes(rewards, tip_readings[epoch], history, started[epoch], started[epoch + 1]))
    return {"burn": burn, "tips": tips, "apy": apy}


def collected(folder: Path | str | None, cards: Cards) -> dict[str, dict[int, Observation]]:
    """What each protocol collected in every epoch that is wholly read, by measure. An
    observation's input is the hash of the transactions it was counted from: each one's
    signature and what it moved, in the order of their signatures."""
    from zkpi import collect

    out: dict[str, dict[int, Observation]] = {}
    if folder is None:
        return out
    slots = cards.slots_in_epoch
    for key, measure in collect.measures(cards).items():
        kept = collect.Kept(folder, measure)
        figures = collect.epochs(kept, slots)
        if not figures:
            continue
        lines: dict[int, list[str]] = {epoch: [] for epoch in figures}
        for row in sorted(kept.rows().values(), key=lambda row: row["signature"]):
            epoch = row["slot"] // slots
            if epoch in lines:
                lines[epoch].append(f"{row['signature']} {row['amount']}")
        out[key] = {
            epoch: Observation(epoch, made["value"], "chain", (hashlib.sha256(
                "\n".join([key, str(epoch), *lines[epoch]]).encode()).hexdigest(),))
            for epoch, made in figures.items()}
    return out


def merged(chain: dict[str, dict[int, Observation]],
           history: dict[str, dict[int, Observation]]) -> dict[str, dict[int, Observation]]:
    """The chain's own observations, with history filling the epochs before the reader
    started. Where both have an epoch, the chain's stands."""
    out: dict[str, dict[int, Observation]] = {}
    for measure in sorted(set(history) | set(chain) | {"burn", "tips", "apy"}):
        out[measure] = {**history.get(measure, {}), **chain.get(measure, {})}
    return out
