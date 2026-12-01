"""Past epochs from Trillium, for the calibration and to start the averages.

The chain cannot give the past: supply is readable only at the present slot, and the tip
accounts of an old epoch are closed. Ben approved Trillium as the source of history on 28
November 2026. Its answers are licensed CC BY 4.0 and ask for the credit in `CREDIT`, which
the page and every file made from them carry.

A value from here is marked with its source and is never passed off as a reading of ours.
From the day the reader starts, the chain's own values replace it.
"""

from __future__ import annotations

import hashlib
import json
import os
import time
from decimal import ROUND_FLOOR, Decimal
from pathlib import Path
from typing import Any, Callable, Protocol

from zkpi.observe import Observation
from zkpi.units import LAMPORTS_IN_MICRO, ONE

SOURCE = "trillium"
URL = "https://api.trillium.so/epoch_data/{epoch}"
CREDIT = "Fueled By Trillium | Solana"
LICENCE = "CC BY 4.0"
BURN_LAMPORTS_A_SIGNATURE = 2_500


class HistoryError(RuntimeError):
    """The history source failed or answered with something unreadable."""


class Getter(Protocol):
    def get(self, url: str) -> bytes: ...


class HttpGetter:
    def __init__(self, timeout: float = 60.0):
        self._timeout = timeout

    def get(self, url: str) -> bytes:
        import urllib.error
        import urllib.request

        request = urllib.request.Request(url, headers={"User-Agent": "kpi-reader/0.1"})
        try:
            with urllib.request.urlopen(request, timeout=self._timeout) as response:
                return response.read()
        except (urllib.error.URLError, TimeoutError, OSError) as error:
            raise HistoryError(f"{url}: {getattr(error, 'reason', error)}") from None


def fetch(epochs: range, folder: Path | str, getter: Getter, pause_seconds: float = 1.0,
          sleep: Callable[[float], None] = time.sleep) -> list[int]:
    """Keep each epoch's answer as it came, one file an epoch. An epoch already kept is not
    asked again. Returns the epochs that were fetched."""
    folder = Path(folder)
    folder.mkdir(parents=True, exist_ok=True)
    fetched = []
    for epoch in epochs:
        path = folder / f"{epoch}.json"
        if path.exists():
            continue
        raw = getter.get(URL.format(epoch=epoch))
        row(raw, epoch)  # refuse an answer that is not this epoch before keeping it
        # named by the process, so two runs at once cannot take each other's file
        partial = path.with_name(f"{path.name}.{os.getpid()}.part")
        partial.write_bytes(raw)
        os.replace(partial, path)
        fetched.append(epoch)
        sleep(pause_seconds)
    return fetched


def row(raw: bytes, epoch: int) -> dict[str, Any]:
    """One epoch's answer, with its numbers read as exact decimals."""
    try:
        document = json.loads(raw, parse_float=Decimal, parse_int=Decimal)
    except ValueError:
        raise HistoryError(f"epoch {epoch}: the answer is not JSON") from None
    if not isinstance(document, dict) or document.get("epoch") != epoch:
        raise HistoryError(f"epoch {epoch}: the answer is not that epoch")
    return document


def _floor(value: Decimal) -> int:
    return int((value * ONE).to_integral_value(rounding=ROUND_FLOOR))


def _number(document: dict[str, Any], key: str) -> Decimal | None:
    value = document.get(key)
    if isinstance(value, Decimal) and value.is_finite() and value >= 0:
        return value
    return None


def observations(folder: Path | str) -> dict[str, dict[int, Observation]]:
    """What the kept answers say, in the three measures' units. A field that is missing
    leaves that measure without an observation for the epoch."""
    out: dict[str, dict[int, Observation]] = {"burn": {}, "tips": {}, "apy": {}}
    folder = Path(folder)
    if not folder.is_dir():
        return out
    for path in sorted(folder.glob("*.json"), key=lambda p: int(p.stem)):
        epoch = int(path.stem)
        raw = path.read_bytes()
        document = row(raw, epoch)
        inputs = (hashlib.sha256(raw).hexdigest(),)

        signatures = _number(document, "total_signatures")
        if signatures is not None and signatures == signatures.to_integral_value():
            lamports = int(signatures) * BURN_LAMPORTS_A_SIGNATURE
            out["burn"][epoch] = Observation(epoch, lamports // LAMPORTS_IN_MICRO, SOURCE, inputs)

        tips = _number(document, "total_mev_earned")
        if tips is not None:
            out["tips"][epoch] = Observation(epoch, _floor(tips), SOURCE, inputs)

        rewards = _number(document, "total_total_inflation_reward")
        stake = _number(document, "total_active_stake")
        a_year = _number(document, "epochs_per_year")
        if None not in (tips, rewards, stake, a_year) and stake > 0:
            rate = (rewards + tips) * a_year * 100 / stake
            out["apy"][epoch] = Observation(epoch, _floor(rate), SOURCE, inputs)
    return out
