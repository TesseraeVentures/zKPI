"""The price file the perps services read, made from the published indices.

It has the shape of the weather price file (`reports/fair_values.json`), so the platform's
publisher, the house's maker and the relayer read it as they read that one:

- `fair` is the index: the average held inside its collar. The platform's reference and
  the house's fair value are this one number.
- `daily_move` is the measured spread of one step of the index, from the calibration.
- `margin_move` is the larger of that and a set share of the index.
- `roll_per_day` is the step of the index that can be seen coming, where the calibration
  found that persistence cancels part of it, and zero where it did not.
- `floor` and `cap` are the collar.

`issue` is the epoch, written as the date that many days after 1 January 1970. The
services count issues in days and apply funding once when the issue moves on, and an index
steps once an epoch, not once a calendar day. `epoch` beside it is the plain number.
"""

from __future__ import annotations

import datetime
import hashlib
import json
import os
from pathlib import Path
from typing import Any

from zkpi import history, index
from zkpi.cards import Cards
from zkpi.units import ONE, decimal, millionths

TENOR = "7E"          # one tenor a market: the seven-epoch average
WINDOW_DAYS = 7


def issue_of(epoch: int) -> str:
    """An epoch as the date that many days after 1 January 1970."""
    return (datetime.date(1970, 1, 1) + datetime.timedelta(days=epoch)).isoformat()


def _number(value: int) -> float:
    """A whole number of millionths as the JSON number the services parse. Six decimals
    survive the trip through a float for every value an index can take."""
    return float(decimal(value))


def roll(average: int, observation: int | None, floor: int, cap: int,
         alpha: tuple[int, int], rule: str) -> int:
    """The step of the index that can be seen coming, in millionths.

    Under persistence the next observation is expected to equal the last, so the average
    is expected to take one more step toward it. What is published is the move of the
    index, which is the average held inside its collar: at a bound it is smaller."""
    if rule == "none" or observation is None:
        return 0
    if rule != "persistence":
        raise ValueError(f"`{rule}` is not a rule for the roll")
    expected = index.step(average, observation, alpha)
    return index.hold(floor, cap, expected) - index.hold(floor, cap, average)


def _day1_rows(day1_board: dict[str, Any], epoch: int, share: int,
               existing_ids: set[str]) -> list[dict[str, Any]]:
    """Build perps price rows for Day-1 markets not already represented by a linked base card."""
    rows = []
    for market in day1_board.get("markets") or []:
        linked = market.get("linked_card")
        if linked and linked in existing_ids:
            continue
        mid = str(market["id"])
        if mid in existing_ids:
            continue
        latest = market.get("latest") or {}
        collar = market.get("collar") or {}
        if latest.get("index") is None or collar.get("floor") is None or collar.get("cap") is None:
            continue
        value = millionths(str(latest["index"]))
        floor = millionths(str(collar["floor"]))
        cap = millionths(str(collar["cap"]))
        value = max(floor, min(cap, value))
        quote_move = (market.get("quote") or {}).get("daily_move") or market.get("quoting_daily_move")
        move = millionths(str(quote_move)) if quote_move is not None else 0
        if move <= 0:
            move = max(1, abs(cap - floor) // 100)
        margin_move = max(move, abs(value) * share // ONE)
        rows.append({
            "target": mid,
            "market": mid,
            "anchor": TENOR,
            "window_days": WINDOW_DAYS,
            "issue": issue_of(epoch),
            "epoch": epoch,
            "unit": str(market.get("unit") or "index"),
            "title": str(market.get("title") or mid),
            "settles_on": "index",
            "priced_by": "index",
            "fair": _number(value),
            "average": str(latest.get("average") or latest["index"]),
            "observation": None if latest.get("observation") is None else str(latest["observation"]),
            "observation_source": "chain",
            "stale": False,
            "floor": _number(floor),
            "cap": _number(cap),
            "collar_status": str(collar.get("status") or "approved"),
            "daily_move": _number(move),
            "margin_move": _number(margin_move),
            "roll_per_day": 0.0,
            "roll_by": "none",
            "card_sha256": str(market.get("card_sha256") or ""),
        })
    return rows


def price_file(doc: dict[str, Any], calibration: dict[str, Any], cards: Cards,
               index_sha256: str, day1_board: dict[str, Any] | None = None) -> dict[str, Any]:
    """The price file for the newest epoch every market has a value for."""
    alpha = cards.alpha()
    # A market is priced, and so listed, only once Ben has approved its collar: a card
    # whose collar is still proposed has its index published and nothing more.
    listed = [card for card in cards.perps()
              if card.collar is not None and card.collar.status == "approved"]
    newest = {card.id: index.latest(doc, card.id) for card in listed}
    missing = sorted(card_id for card_id, row in newest.items() if row is None)
    if missing:
        raise ValueError(f"no index value yet for {', '.join(missing)}")
    epoch = min(row["epoch"] for row in newest.values())
    share = millionths(str(cards.margin["move_share_of_index"]))
    rows = []
    unpriced = [{"target": card.id, "why": "its collar is not approved"}
                for card in cards.perps() if card not in listed]
    for card in listed:
        made = doc["indices"][card.id]
        if made["card_sha256"] != cards.hash_of(card.id):
            raise ValueError(f"{card.id}: the indices were made under another card")
        row = next(row for row in made["rows"] if row["epoch"] == epoch)
        measured = calibration["markets"].get(card.id)
        if measured is None:
            unpriced.append({"target": card.id, "why": "not calibrated"})
            continue
        assert card.collar is not None
        average, value = millionths(row["average"]), millionths(row["index"])
        seen = None if row["observation"] is None else millionths(row["observation"])
        move = millionths(measured["move"])
        if move <= 0:
            unpriced.append({"target": card.id, "why": "its measured move is zero"})
            continue
        margin_move = max(move, value * share // ONE)
        expected = roll(average, seen, card.collar.floor, card.collar.cap, alpha,
                        measured["roll"]["rule"])
        rows.append({
            "target": card.id,
            "market": card.id,
            "anchor": TENOR,
            "window_days": WINDOW_DAYS,
            "issue": issue_of(epoch),
            "epoch": epoch,
            "unit": card.unit,
            "title": card.title,
            "settles_on": "index",
            "priced_by": "index",
            "fair": _number(value),
            "average": row["average"],
            "observation": row["observation"],
            "observation_source": row["source"],
            "stale": row["observation"] is None,
            "floor": _number(card.collar.floor),
            "cap": _number(card.collar.cap),
            "collar_status": card.collar.status,
            "daily_move": _number(move),
            "margin_move": _number(margin_move),
            "roll_per_day": _number(expected),
            "roll_by": measured["roll"]["rule"],
            "card_sha256": made["card_sha256"],
        })
    if day1_board is not None:
        existing_ids = {row["target"] for row in rows}
        rows.extend(_day1_rows(day1_board, epoch, share, existing_ids))
    credits = ["Read from Solana mainnet"]
    if history.SOURCE in doc.get("sources", []):
        credits.append(f"{history.CREDIT} ({history.LICENCE})")
    return {
        "what": "zKPI prices, for a test on Solana devnet with test tokens worth nothing",
        "issue": issue_of(epoch),
        "epoch": epoch,
        "index_sha256": index_sha256,
        "code_sha256": doc["code_sha256"],
        "credits": credits,
        "quoting": dict(cards.quoting),
        "margins": {"initial_moves": cards.margin["initial_moves"],
                    "maintenance_moves": cards.margin["maintenance_moves"]},
        "rows": rows,
        "unpriced": unpriced,
    }


def run(cards: Cards, published: Path, calibration: Path, out: Path) -> int:
    for path, what in ((published, "`python -m zkpi index`"),
                       (calibration, "`python -m zkpi calibrate`")):
        if not path.exists():
            print(f"zkpi fair: {path} is not there: run {what} first")
            return 1
    data = published.read_bytes()
    day1_board = None
    from zkpi import day1
    if day1.DEFAULT_CONFIG.exists() and day1.DEFAULT_READINGS.exists():
        spec = day1.load_spec()
        readings_doc = json.loads(day1.DEFAULT_READINGS.read_bytes())
        day1_board = day1.build_board(spec, readings_doc, cards)
    try:
        made = price_file(json.loads(data), json.loads(calibration.read_bytes()), cards,
                          hashlib.sha256(data).hexdigest(), day1_board=day1_board)
    except ValueError as error:
        print(f"zkpi fair: {error}")
        return 1
    out.parent.mkdir(parents=True, exist_ok=True)
    partial = out.with_name(f"{out.name}.{os.getpid()}.part")
    partial.write_bytes((json.dumps(made, indent=1, sort_keys=True) + "\n").encode())
    os.replace(partial, out)
    for row in made["rows"]:
        print(f"{row['target']}: epoch {row['epoch']}, fair {row['fair']} {row['unit']}, "
              f"move {row['daily_move']}, margin move {row['margin_move']}, "
              f"roll {row['roll_per_day']}")
    print(f"wrote {out}")
    return 0
