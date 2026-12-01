#!/usr/bin/env python3
"""Log the zKPI price file for the house maker.

    log_prices.py --prices REPORTS/fair_values.json --log EVENTS_DIR

The maker reads price files from an event log, as the weather maker does: the file is kept
under its SHA-256 in `EVENTS_DIR/prices` and a `price.file` event naming it is appended to the
day's log (`wat/events.py`, contract one of `docs/maker_stack_spec.md`). `python -m wat
publish --log` does this for the weather price file, with checks that are the weather
markets' own. This does it for the file `python -m zkpi fair` wrote, with the checks below.

The reader's job runs it after every run in which the reader finished, whether or not the
file changed. The maker pauses every market when it has seen no price file for 18 hours, so
a reader that cannot read for that long stops the house's quotes.

It holds no key and reaches no network. Standard library, and `wat.events` from the release
it is in.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
from datetime import date, datetime, timezone
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from zkpi.events import exclusive_writer  # noqa: E402 - after the path is set


class Unusable(ValueError):
    """The price file is not one to hand the maker."""


def problems(result: Any) -> list[str]:
    """Why a price file must not be logged. Empty means it can be."""
    if not isinstance(result, dict):
        return ["the file is not an object"]
    try:
        date.fromisoformat(str(result.get("issue")))
    except ValueError:
        return ["the file has no valid issue"]
    rows = result.get("rows")
    if not isinstance(rows, list) or not rows:
        return ["the file has no rows"]
    found: list[str] = []
    seen: set[tuple[str, str]] = set()
    for row in rows:
        if not isinstance(row, dict):
            found.append("a row is not an object")
            continue
        key = (str(row.get("target")), str(row.get("anchor")))
        if key in seen:
            found.append(f"{key[0]} {key[1]}: priced twice")
        seen.add(key)
        fair, floor, cap = row.get("fair"), row.get("floor"), row.get("cap")
        numbers = all(isinstance(value, (int, float)) and not isinstance(value, bool)
                      for value in (fair, floor, cap))
        if not numbers:
            found.append(f"{key[0]} {key[1]}: no fair value, floor or cap")
        elif not floor <= fair <= cap:
            found.append(f"{key[0]} {key[1]}: the fair value {fair} is outside its collar")
    return found


def _keep(path: Path, data: bytes) -> None:
    """Write beside the final name and rename, so a reader never sees half a file."""
    path.parent.mkdir(parents=True, exist_ok=True)
    partial = path.with_name(f".{path.name}.{os.getpid()}.part")
    with open(partial, "wb") as handle:
        handle.write(data)
        handle.flush()
        os.fsync(handle.fileno())
    os.chmod(partial, 0o644)
    os.replace(partial, path)


def log_price_file(prices: Path, log: Path, now: datetime) -> str:
    """Keep the file under its hash and append the event that names it. Returns the hash."""
    data = prices.read_bytes()
    try:
        result = json.loads(data)
    except ValueError as error:
        raise Unusable(f"{prices} is not JSON: {error}") from error
    wrong = problems(result)
    if wrong:
        raise Unusable("; ".join(wrong[:5]))
    sha256 = hashlib.sha256(data).hexdigest()
    archive = log / "prices" / f"{sha256}.json"
    if not archive.exists():
        _keep(archive, data)
    ts = int(now.timestamp()) * 1_000_000_000 + now.microsecond * 1_000
    with exclusive_writer(log / f"{now.astimezone(timezone.utc):%Y-%m-%d}.jsonl") as writer:
        writer.append(max(ts, writer.last_ts), "price.file", "pricing", {
            "issue": str(result["issue"]), "rows": len(result["rows"]),
            "path": f"prices/{sha256}.json", "sha256": sha256})
    return sha256


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--prices", type=Path, required=True, help="the zKPI price file")
    parser.add_argument("--log", type=Path, required=True, help="the maker's inbox")
    args = parser.parse_args(argv)
    try:
        sha256 = log_price_file(args.prices, args.log, datetime.now(timezone.utc))
    except (OSError, Unusable) as error:
        print(f"not logged, the maker keeps the last price file: {error}")
        return 1
    print(f"logged the price file {sha256[:12]} for the maker")
    return 0


if __name__ == "__main__":
    sys.exit(main())
