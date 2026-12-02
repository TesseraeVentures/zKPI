#!/usr/bin/env python3
"""Reference external Market Maker quoting bot for Whether zKPI Markets (Solana devnet).

Demonstrates the full external market-maker workflow from Spec v1.1 (Sections 7 & 11.2):
1. Pulls live devnet perp curves (`/perps/api/markets`), active KPI contracts (`/api/contracts`),
   and deterministic mainnet replay inputs (`/data/day1_markets.json`).
2. Independently replays the integer 7-epoch EMA across all 9 markets and refuses to quote if
   any index diff is non-zero.
3. Computes collar-bounded, inventory-skewed two-sided perp quotes across standard lot ladders
   (`1`, `5`, `10`, `25` lots), widening spreads automatically on single-protocol indices per
   adverse-selection rules (Section 11.2).
4. Emits canonical 30-second TTL RFQ quote envelopes and displays the signed desk application
   payload for `POST /perps/api/makers/apply`.

Usage:
    python3 examples/maker_bot.py --once
    python3 examples/maker_bot.py --interval 15
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO_ROOT / "sdk" / "python"))

from zkpi_client import (  # noqa: E402
    DEFAULT_BASE_URL,
    USDC_SCALE,
    ZKpiClient,
    indicative_quote_message,
    maker_application_message,
    to_micros,
    verify_day1_replay,
)

# Network-wide indices carry tighter base spreads than single-protocol indices (Spec Sec. 11.2).
NETWORK_WIDE = {"SOL-REV-PERP", "SOL-APY-PERP", "SOL-FEE-PERP", "SOL-TXN-PERP"}
LADDER_LOTS = (1, 5, 10, 25)
QUOTE_TTL_SECS = 30


@dataclass(frozen=True)
class CurveQuote:
    market: str
    tenor: str
    fair_micros: int
    floor_micros: int
    cap_micros: int
    inventory_lots: float
    ladder: list[dict[str, Any]]
    quote_id: str
    expiry_timestamp: int


def clamp_int(val: int, floor: int, cap: int) -> int:
    return max(floor, min(cap, val))


def build_perp_curve(
    row: dict[str, Any],
    *,
    inventory_lots: float = 0.0,
    now_secs: int | None = None,
    collar_bounds: tuple[int, int] | None = None,
) -> CurveQuote:
    """Computes a collar-bounded, inventory-skewed 2-sided perp curve for one market."""
    now = int(time.time()) if now_secs is None else int(now_secs)
    market = str(row["market"])
    tenor = str(row["tenor"])
    fair = int(row["mark"])
    if collar_bounds is not None:
        floor, cap = collar_bounds
    else:
        floor = int(row.get("floor", 0))
        cap = int(row.get("cap", max(fair * 4, fair + 1)))

    # Base half-spread in bps: 35 bps for network-wide, 80 bps for single-protocol indices.
    base_half_bps = 35 if market in NETWORK_WIDE else 80
    # Skew mid against existing net inventory (10 bps per lot long -> shift mid down).
    skew_bps = int(round(-inventory_lots * 10))
    skewed_mid = clamp_int(fair + (fair * skew_bps) // 10_000, floor, cap)

    ladder: list[dict[str, Any]] = []
    for size_lots in LADDER_LOTS:
        # Size impact scales linearly with lot size to limit adverse selection.
        half_bps = base_half_bps + (size_lots - 1) * 6
        delta = max(1, (skewed_mid * half_bps) // 10_000)
        bid = clamp_int(skewed_mid - delta, floor, cap)
        ask = clamp_int(skewed_mid + delta, floor, cap)
        if bid > ask:
            bid = ask = skewed_mid
        ladder.append({
            "lots": f"{size_lots}.000",
            "bid": f"{bid / USDC_SCALE:.6f}",
            "ask": f"{ask / USDC_SCALE:.6f}",
            "bid_micros": bid,
            "ask_micros": ask,
        })

    digest = hashlib.sha256(f"{market}:{tenor}:{skewed_mid}:{now}".encode()).hexdigest()[:12]
    return CurveQuote(
        market=market,
        tenor=tenor,
        fair_micros=fair,
        floor_micros=floor,
        cap_micros=cap,
        inventory_lots=inventory_lots,
        ladder=ladder,
        quote_id=f"q_{digest}",
        expiry_timestamp=now + QUOTE_TTL_SECS,
    )


def run_cycle(client: ZKpiClient, *, inventory: dict[str, float]) -> list[CurveQuote]:
    day1 = client.day1_markets()
    replay = verify_day1_replay(day1)
    if not replay["ok"]:
        raise RuntimeError(f"Refusing to quote: deterministic EMA replay failed ({replay['mismatches']})")

    zkpi = client.zkpi_indices()
    collars: dict[str, tuple[int, int]] = {}
    for entry in zkpi.get("markets", []):
        card = entry.get("card") or {}
        cid = card.get("id")
        collar = entry.get("collar") or card
        if cid and "floor" in collar and "cap" in collar:
            collars[str(cid)] = (to_micros(str(collar["floor"])), to_micros(str(collar["cap"])))

    markets = client.perps_markets()
    quotes: list[CurveQuote] = []
    for row in markets.get("rows", []):
        if row.get("paused"):
            continue
        inv = inventory.get(row["market"], 0.0)
        quotes.append(build_perp_curve(row, inventory_lots=inv, collar_bounds=collars.get(row["market"])))
    return quotes


def main() -> int:
    parser = argparse.ArgumentParser(description="Reference zKPI external Market Maker bot")
    parser.add_argument("--url", default=DEFAULT_BASE_URL, help="zKPI venue base URL")
    parser.add_argument("--once", action="store_true", help="Run one pricing cycle and exit")
    parser.add_argument("--interval", type=int, default=15, help="Polling interval in seconds")
    parser.add_argument("--show-apply-template", action="store_true", help="Print canonical maker application text")
    parser.add_argument("--show-quote-sign-template", action="store_true", help="Print canonical indicative quote signing text")
    args = parser.parse_args()

    if args.show_apply_template:
        print(maker_application_message("<YOUR_MAKER_PUBKEY>", "Example Quant Desk", "<YOUR_QUOTER_PUBKEY>", int(time.time())))
        return 0
    if args.show_quote_sign_template:
        print(
            indicative_quote_message(
                "<YOUR_MAKER_PUBKEY>",
                "SOL-REV-PERP",
                "7E",
                420_000_000,
                424_000_000,
                10_000,
                int(time.time()) + 30,
            )
        )
        return 0

    client = ZKpiClient(base_url=args.url)
    inventory: dict[str, float] = {}
    while True:
        quotes = run_cycle(client, inventory=inventory)
        print(json.dumps([q.__dict__ for q in quotes], indent=2))
        if args.once:
            return 0
        time.sleep(max(5, args.interval))


if __name__ == "__main__":
    raise SystemExit(main())
