"""zKPI Solana KPI Markets: deterministic L1 calculators, replay, quoting, and unified REST feed.

Implements all nine collared L1 market suites defined in `configs/zkpi/day1_markets.yaml`:
  Network & Validator (5):
    1. JITO-TIP     (7-Epoch Collared Perp + Weekly Binary, Featured)
    2. SOL-BURN     (7-Epoch Collared Perp + Weekly Binary, linked to SOL-REV-PERP)
    3. VAT-BURN     (7-Epoch Collared Perp + Epoch Binary, companion VAL-CNT)
    4. STK-FLOW     (Epoch-Bounded Signed Collared Perp + Binary)
    5. SOL-SOFR     (7-Epoch Collared Rate Perp, Featured)
  Ecosystem & RWA (4):
    6. PRIV-TX      (7-Epoch Collared Perp + Monthly Binary, companion PRIV-TVL, Featured)
    7. EQTY-MCAP    (7-Epoch Collared Perp)
    8. X402-VOL     (7-Epoch Collared Perp + Weekly Binary)
    9. RWA-PUMP     (Collared Ratio Perp, RWA / PUMP)

Every index calculation uses exact whole-number arithmetic in millionths (6 decimals, rounded
down) and exact collared quoting from `zkpi.impact`. Standard library + PyYAML only; holds no
keys and touches no network.
"""

from __future__ import annotations

import hashlib
import json
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import yaml

from zkpi.cards import Cards
from zkpi.impact import ImpactParams, QuoteParams, fill
from zkpi.units import ONE, decimal, millionths

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_CONFIG = ROOT / "configs" / "zkpi" / "day1_markets.yaml"
DEFAULT_READINGS = ROOT / "tests" / "fixtures" / "zkpi" / "day1_readings.json"
DEFAULT_PUBLISHED = ROOT / "tests" / "fixtures" / "zkpi" / "day1_index.json"
DEFAULT_DOC = ROOT / "docs" / "zkpi_day1_markets.md"

LAMPORTS_PER_SOL = 1_000_000_000
MSOL_LAMPORTS = 1_000_000_000_000_000  # 1,000,000 SOL in lamports
VAT_SOL_MILLIONTHS = 800_000           # 0.8 SOL per admitted validator (SIMD-0357)
BPS_SCALE = 10_000

VALID_TRACKS = ("fundamentals", "narratives")
VALID_KINDS = (
    "jito_tips",
    "sol_burn",
    "vat_burn",
    "stk_flow",
    "sol_sofr",
    "priv_tx",
    "eqty_mcap",
    "x402_vol",
    "rwa_pump",
)


class Day1Error(ValueError):
    """Invalid Day 1 market specification, reading, or replay mismatch."""


@dataclass(frozen=True)
class SignedCollar:
    floor: int
    cap: int
    rule: str
    status: str

    def hold(self, value: int) -> int:
        return max(self.floor, min(self.cap, value))


@dataclass(frozen=True)
class Day1Market:
    id: str
    aliases: tuple[str, ...]
    linked_card: str | None
    companion_ticker: str | None
    companion_unit: str | None
    companion_collar: SignedCollar | None
    onchain_index_id: int
    track: str
    track_label: str
    priority: str
    flagship: bool
    title: str
    unit: str
    instrument: str
    binary_ticker: str | None
    binary_cadence: str | None
    hedgers: tuple[str, ...]
    thesis: str
    formula: str
    l1_source: dict[str, Any]
    collar: SignedCollar
    quoting_daily_move: float
    raw: dict[str, Any]

    def sha256(self, shared: dict[str, Any]) -> str:
        body = json.dumps(
            {"market": self.raw, "shared": shared},
            sort_keys=True,
            separators=(",", ":"),
            ensure_ascii=True,
        )
        return hashlib.sha256(body.encode()).hexdigest()


@dataclass(frozen=True)
class Day1Spec:
    version: int
    chain: dict[str, Any]
    index: dict[str, Any]
    verification: dict[str, Any]
    api_feed: dict[str, Any]
    markets: tuple[Day1Market, ...]

    @property
    def shared(self) -> dict[str, Any]:
        return {"chain": self.chain, "index": self.index}

    @property
    def alpha(self) -> tuple[int, int]:
        return 2, int(self.index["ema_steps"]) + 1

    def resolve(self, ticker: str) -> Day1Market:
        needle = ticker.strip().upper().replace(" ", "")
        for market in self.markets:
            names = {market.id.upper(), *(a.upper() for a in market.aliases)}
            if market.companion_ticker:
                names.add(market.companion_ticker.upper())
            if needle in names:
                return market
        known = ", ".join(m.id for m in self.markets)
        raise Day1Error(f"unknown Day 1 market {ticker!r}; expected one of: {known}")

    def flagship_markets(self) -> tuple[Day1Market, ...]:
        return tuple(m for m in self.markets if m.flagship)


def _parse_collar(raw: dict[str, Any], where: str) -> SignedCollar:
    try:
        fl = millionths(str(raw["floor"]))
        cp = millionths(str(raw["cap"]))
    except (KeyError, ValueError) as exc:
        raise Day1Error(f"{where}: invalid collar bounds ({exc})") from exc
    if fl >= cp:
        raise Day1Error(f"{where}: floor ({fl}) must be strictly below cap ({cp})")
    status = str(raw.get("status", "approved"))
    if status not in ("proposed", "approved"):
        raise Day1Error(f"{where}: collar status must be proposed or approved")
    return SignedCollar(fl, cp, str(raw.get("rule", "")), status)


def parse_spec(doc: Any) -> Day1Spec:
    if not isinstance(doc, dict):
        raise Day1Error("day1_markets.yaml must be a mapping")
    for key in ("version", "chain", "index", "verification", "api_feed", "markets"):
        if key not in doc:
            raise Day1Error(f"day1_markets.yaml missing `{key}`")
    markets: list[Day1Market] = []
    seen_ids: set[str] = set()
    seen_onchain: set[int] = set()
    for raw in doc["markets"]:
        mid = str(raw["id"])
        if mid in seen_ids:
            raise Day1Error(f"duplicate market id {mid}")
        seen_ids.add(mid)
        track = str(raw["track"])
        if track not in VALID_TRACKS:
            raise Day1Error(f"{mid}: unknown track {track!r}")
        kind = str(raw["l1_source"]["kind"])
        if kind not in VALID_KINDS:
            raise Day1Error(f"{mid}: unknown l1_source kind {kind!r}")
        oid = int(raw["onchain_index_id"])
        if oid in seen_onchain or not 1 <= oid < 65_536:
            raise Day1Error(f"{mid}: invalid or duplicate onchain_index_id {oid}")
        seen_onchain.add(oid)
        comp_collar = (
            _parse_collar(raw["companion_collar"], f"{mid}.companion_collar")
            if raw.get("companion_collar")
            else None
        )
        markets.append(
            Day1Market(
                id=mid,
                aliases=tuple(str(a) for a in raw.get("aliases", ())),
                linked_card=raw.get("linked_card"),
                companion_ticker=raw.get("companion_ticker"),
                companion_unit=raw.get("companion_unit"),
                companion_collar=comp_collar,
                onchain_index_id=oid,
                track=track,
                track_label=str(raw["track_label"]),
                priority=str(raw["priority"]),
                flagship=bool(raw.get("flagship", False)),
                title=str(raw["title"]),
                unit=str(raw["unit"]),
                instrument=str(raw["instrument"]),
                binary_ticker=raw.get("binary_ticker"),
                binary_cadence=raw.get("binary_cadence"),
                hedgers=tuple(str(h) for h in raw.get("hedgers", ())),
                thesis=" ".join(str(raw["thesis"]).split()),
                formula=" ".join(str(raw["formula"]).split()),
                l1_source=dict(raw["l1_source"]),
                collar=_parse_collar(raw["collar"], mid),
                quoting_daily_move=float(raw["quoting_daily_move"]),
                raw=dict(raw),
            )
        )
    if len(markets) != 9:
        raise Day1Error(f"Day 1 specification requires 9 market suites, found {len(markets)}")
    return Day1Spec(
        version=int(doc["version"]),
        chain=dict(doc["chain"]),
        index=dict(doc["index"]),
        verification=dict(doc["verification"]),
        api_feed=dict(doc["api_feed"]),
        markets=tuple(markets),
    )


def load_spec(path: Path | str = DEFAULT_CONFIG) -> Day1Spec:
    with open(path, encoding="utf-8") as handle:
        return parse_spec(yaml.safe_load(handle))


# ─── Deterministic L1 Observation Calculators (exact integer millionths) ──────

def payload_sha256(payload: dict[str, Any]) -> str:
    canonical = json.dumps(payload, sort_keys=True, separators=(",", ":"), ensure_ascii=True)
    return hashlib.sha256(canonical.encode()).hexdigest()


def step_ema(average: int | None, observation: int, alpha: tuple[int, int]) -> int:
    """Exact integer EMA step (rounded down via floor division), valid for signed values too."""
    if average is None:
        return observation
    num, den = alpha
    return (num * observation + (den - num) * average) // den


def compute_observation(kind: str, payload: dict[str, Any]) -> tuple[int, int | None]:
    """Deterministic L1 formula for each Day 1 market suite.

    Returns `(primary_millionths, companion_millionths)` rounded down to 6 decimals.
    Zero floats enter any index observation calculation.
    """
    if kind == "jito_tips":
        if "tip_lamports" in payload:
            total_lamports = int(payload["tip_lamports"])
        else:
            total_lamports = sum(int(v) for v in payload["account_lamports"].values())
        if total_lamports < 0:
            raise Day1Error("jito_tips: negative lamports")
        return (total_lamports * ONE) // LAMPORTS_PER_SOL, None

    if kind == "sol_burn":
        if "supply_start_lamports" in payload and "supply_end_lamports" in payload:
            burned = int(payload["supply_start_lamports"]) - int(payload["supply_end_lamports"])
            slot_span = int(payload["slot_span"])
            slots_in_epoch = int(payload.get("slots_in_epoch", 432_000))
            if burned < 0 or slot_span <= 0:
                raise Day1Error("sol_burn: invalid supply delta or slot span")
            burn_m = (burned * slots_in_epoch * ONE) // (slot_span * LAMPORTS_PER_SOL)
        else:
            burn_m = millionths(str(payload["burn_sol"]))
        app_m = int(payload.get("app_fee_sol_millionths", 0))
        if app_m < 0:
            raise Day1Error("sol_burn: negative app fee")
        return burn_m + app_m, None

    if kind == "vat_burn":
        admitted = int(payload["admitted_validators"])
        if admitted < 0:
            raise Day1Error("vat_burn: negative validator count")
        vat_burn_m = admitted * VAT_SOL_MILLIONTHS
        val_cnt_m = admitted * ONE
        return vat_burn_m, val_cnt_m

    if kind == "stk_flow":
        activating = int(payload["activating_lamports"])
        deactivating = int(payload["deactivating_lamports"])
        if activating < 0 or deactivating < 0:
            raise Day1Error("stk_flow: negative stake lamports")
        net_lamports = activating - deactivating
        return (net_lamports * ONE) // MSOL_LAMPORTS, None

    if kind == "sol_sofr":
        reserves = payload["reserves"]
        if not reserves:
            raise Day1Error("sol_sofr: empty reserve list")
        weighted_num = 0
        total_tvl = 0
        for row in reserves:
            tvl = int(row["usdc_tvl_micro"])
            apr_bps_m = int(row["borrow_apr_bps_millionths"])
            if tvl < 0 or apr_bps_m < 0:
                raise Day1Error("sol_sofr: negative reserve tvl or rate")
            weighted_num += tvl * apr_bps_m
            total_tvl += tvl
        if total_tvl <= 0:
            raise Day1Error("sol_sofr: total reserve TVL must be positive")
        return weighted_num // total_tvl, None

    if kind == "priv_tx":
        priv_txs = int(payload["privacy_txs"])
        non_vote_txs = int(payload["non_vote_txs"])
        if priv_txs < 0 or non_vote_txs <= 0 or priv_txs > non_vote_txs:
            raise Day1Error("priv_tx: invalid transaction counts")
        priv_tx_bps_m = (priv_txs * BPS_SCALE * ONE) // non_vote_txs
        comp = None
        if "shielded_tvl_usd_micro" in payload and "defi_tvl_usd_micro" in payload:
            sh = int(payload["shielded_tvl_usd_micro"])
            tot = int(payload["defi_tvl_usd_micro"])
            if sh < 0 or tot <= 0 or sh > tot:
                raise Day1Error("priv_tx: invalid TVL counts")
            comp = (sh * BPS_SCALE * ONE) // tot
        return priv_tx_bps_m, comp

    if kind == "eqty_mcap":
        mints = payload["mints"]
        if not mints:
            raise Day1Error("eqty_mcap: empty mint registry")
        total_micro_usd = 0
        for item in mints:
            supply = int(item["circulating_supply"])
            price_micro = int(item["twap_usd_micro"])
            if supply < 0 or price_micro < 0:
                raise Day1Error("eqty_mcap: negative supply or price")
            total_micro_usd += supply * price_micro
        # Convert micro-USD (10^-6 USD) to M USD in millionths (10^-6 of 10^6 USD = 1 USD):
        # 1 USD = 1 millionth of 1 M USD, so divide micro-USD by 10^6!
        return total_micro_usd // ONE, None

    if kind == "x402_vol":
        usdc_raw = int(payload["usdc_raw_6dec"])
        if usdc_raw < 0:
            raise Day1Error("x402_vol: negative USDC volume")
        # 1 raw USDC (10^-6 USDC) = 10^-9 K USDC -> multiply by 10^6 / 10^9 = divide by 10^3
        return (usdc_raw * ONE) // 1_000_000_000, None

    if kind == "rwa_pump":
        rwa_vol = int(payload["rwa_volume_usd_micro"])
        pump_vol = int(payload["pump_volume_usd_micro"])
        if rwa_vol < 0 or pump_vol < 0:
            raise Day1Error("rwa_pump: negative volume")
        if pump_vol == 0:
            return BPS_SCALE * ONE, None
        return (rwa_vol * BPS_SCALE * ONE) // pump_vol, None

    raise Day1Error(f"unsupported l1_source kind: {kind!r}")


# ─── Quoting, Board Building, Replay, and Polysights API Feed ────────────────

def _quote_two_way(
    fair_m: int,
    market: Day1Market,
    quoting: dict[str, float],
) -> dict[str, Any]:
    fair_f = fair_m / ONE
    floor_f = market.collar.floor / ONE
    cap_f = market.collar.cap / ONE
    move = market.quoting_daily_move
    qparams = QuoteParams(
        gamma=quoting["risk_aversion"] / move,
        k=quoting["fill_decay"] / move,
        arrival=quoting["arrival"],
        min_half_spread=quoting["min_half_spread_moves"] * move,
        max_inventory=quoting["max_inventory"],
    )
    iparams = ImpactParams(
        convex_inventory=quoting["convex_inventory"],
        slot_cap=quoting["slot_cap"],
        surge=quoting["surge"],
    )
    ask_fill = fill(fair_f, move, 0.0, 1.0, qparams, iparams, floor=floor_f, cap=cap_f)
    bid_fill = fill(fair_f, move, 0.0, -1.0, qparams, iparams, floor=floor_f, cap=cap_f)
    bid_m = None if bid_fill.price is None else round(bid_fill.price * ONE)
    ask_m = None if ask_fill.price is None else round(ask_fill.price * ONE)
    spread_m = None if (bid_m is None or ask_m is None) else max(0, ask_m - bid_m)
    return {
        "size_lots": "1.0",
        "bid": None if bid_m is None else decimal(bid_m),
        "mid": decimal(fair_m),
        "ask": None if ask_m is None else decimal(ask_m),
        "spread": None if spread_m is None else decimal(spread_m),
        "daily_move": decimal(round(move * ONE)),
        "quoting_mode": "zkTEE eRFQ + Privacy Rings",
    }


def _median_7e(obs_values: list[int]) -> int | None:
    if len(obs_values) < 7:
        return None
    sums = sorted(sum(obs_values[i : i + 7]) for i in range(len(obs_values) - 6))
    mid = len(sums) // 2
    if len(sums) % 2 == 1:
        return sums[mid]
    return (sums[mid - 1] + sums[mid]) // 2


def build_board(
    spec: Day1Spec,
    readings_doc: dict[str, Any],
    cards: Cards,
) -> dict[str, Any]:
    """Build the complete deterministic Day 1 market board from raw L1 readings."""
    if readings_doc.get("genesis") != spec.chain["genesis"]:
        raise Day1Error("readings genesis mismatch")
    by_market_raw = readings_doc.get("markets") or {}
    markets_out: list[dict[str, Any]] = []

    for market in spec.markets:
        entries = by_market_raw.get(market.id)
        if not entries:
            raise Day1Error(f"missing readings for {market.id}")
        entries_sorted = sorted(entries, key=lambda r: int(r["epoch"]))
        avg: int | None = None
        comp_avg: int | None = None
        rows: list[dict[str, Any]] = []
        obs_series: list[int] = []

        for item in entries_sorted:
            epoch = int(item["epoch"])
            payload = item["payload"]
            digest = payload_sha256(payload)
            expected_hash = item.get("sha256")
            if expected_hash is not None and expected_hash != digest:
                raise Day1Error(
                    f"{market.id} epoch {epoch}: raw payload sha256 mismatch "
                    f"(expected {expected_hash}, got {digest})"
                )
            obs_m, comp_m = compute_observation(market.l1_source["kind"], payload)
            avg = step_ema(avg, obs_m, spec.alpha)
            held = market.collar.hold(avg)
            obs_series.append(obs_m)

            row: dict[str, Any] = {
                "epoch": epoch,
                "observation": decimal(obs_m),
                "average": decimal(avg),
                "index": decimal(held),
                "source": str(item.get("source", "chain")),
                "input_sha256": digest,
            }
            if comp_m is not None and market.companion_collar is not None:
                comp_avg = step_ema(comp_avg, comp_m, spec.alpha)
                comp_held = market.companion_collar.hold(comp_avg)
                row["companion_observation"] = decimal(comp_m)
                row["companion_index"] = decimal(comp_held)
            rows.append(row)

        latest = rows[-1]
        latest_idx_m = millionths(latest["index"])
        quote = _quote_two_way(latest_idx_m, market, cards.quoting)
        median_7e = _median_7e(obs_series)
        collar_span = market.collar.cap - market.collar.floor
        collar_pct = round(((latest_idx_m - market.collar.floor) / collar_span) * 100.0, 2)

        market_entry: dict[str, Any] = {
            "id": market.id,
            "aliases": list(market.aliases),
            "linked_card": market.linked_card,
            "onchain_index_id": market.onchain_index_id,
            "card_sha256": market.sha256(spec.shared),
            "track": market.track,
            "track_label": market.track_label,
            "priority": market.priority,
            "flagship": market.flagship,
            "title": market.title,
            "unit": market.unit,
            "instrument": market.instrument,
            "hedgers": list(market.hedgers),
            "thesis": market.thesis,
            "formula": market.formula,
            "l1_source": market.l1_source,
            "collar": {
                "floor": decimal(market.collar.floor),
                "cap": decimal(market.collar.cap),
                "rule": market.collar.rule,
                "status": market.collar.status,
                "position_pct": collar_pct,
            },
            "latest": latest,
            "quote": quote,
            "binary": {
                "ticker": market.binary_ticker,
                "cadence": market.binary_cadence,
                "window_epochs": 7 if market.binary_cadence == "weekly" else 30,
                "trailing_7e_median": None if median_7e is None else decimal(median_7e),
                "payout_usdc": "1.000000",
            },
            "verification": dict(spec.verification),
            "replay_command": f"python -m zkpi replay --market {market.id} --epoch {latest['epoch']}",
            "history": rows,
        }
        if market.companion_ticker and market.companion_collar is not None:
            market_entry["companion"] = {
                "ticker": market.companion_ticker,
                "unit": market.companion_unit,
                "collar": {
                    "floor": decimal(market.companion_collar.floor),
                    "cap": decimal(market.companion_collar.cap),
                    "status": market.companion_collar.status,
                },
                "latest_index": latest.get("companion_index"),
                "latest_observation": latest.get("companion_observation"),
            }
        markets_out.append(market_entry)

    latest_epoch = max(m["latest"]["epoch"] for m in markets_out)
    return {
        "what": "zKPI Full Day 1 Institutional Market Board, for a test on Solana devnet with test tokens worth nothing",
        "version": spec.version,
        "read_from": spec.chain["name"],
        "genesis": spec.chain["genesis"],
        "latest_epoch": latest_epoch,
        "index_steps": int(spec.index["ema_steps"]),
        "summary": {
            "total_suites": len(markets_out),
            "track_a_fundamentals": sum(1 for m in markets_out if m["track"] == "fundamentals"),
            "track_b_narratives": sum(1 for m in markets_out if m["track"] == "narratives"),
            "flagship_live_slate": [m["id"] for m in markets_out if m["flagship"]],
        },
        "verification": dict(spec.verification),
        "markets": markets_out,
    }


def replay_market(
    spec: Day1Spec,
    readings_doc: dict[str, Any],
    cards: Cards,
    ticker: str,
    target_epoch: int | None = None,
    published_board: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Deterministically replay one Day 1 market (or all 9 if `ticker == 'ALL'`) from raw L1 readings."""
    rebuilt = build_board(spec, readings_doc, cards)
    by_id = {m["id"]: m for m in rebuilt["markets"]}
    pub_by_id = (
        {m["id"]: m for m in published_board.get("markets", [])}
        if published_board is not None
        else {}
    )

    if ticker.strip().upper() == "ALL":
        targets = list(spec.markets)
    else:
        targets = [spec.resolve(ticker)]

    results: list[dict[str, Any]] = []
    differences: list[str] = []

    for market in targets:
        entry = by_id[market.id]
        rows = entry["history"]
        if target_epoch is not None:
            matched = [r for r in rows if r["epoch"] == target_epoch]
            if not matched:
                raise Day1Error(
                    f"{market.id}: epoch {target_epoch} not found in readings "
                    f"(available {rows[0]['epoch']}..{rows[-1]['epoch']})"
                )
            row = matched[0]
        else:
            row = rows[-1]

        if market.id in pub_by_id:
            pub_rows = {r["epoch"]: r for r in pub_by_id[market.id]["history"]}
            pub_row = pub_rows.get(row["epoch"])
            if pub_row != row:
                differences.append(
                    f"{market.id} epoch {row['epoch']}: published {pub_row!r} != replayed {row!r}"
                )

        results.append(
            {
                "market": market.id,
                "requested": ticker,
                "epoch": row["epoch"],
                "observation": row["observation"],
                "average": row["average"],
                "index": row["index"],
                "unit": market.unit,
                "collar": entry["collar"],
                "input_sha256": row["input_sha256"],
                "card_sha256": entry["card_sha256"],
                "companion": (
                    {
                        "ticker": market.companion_ticker,
                        "index": row.get("companion_index"),
                        "observation": row.get("companion_observation"),
                    }
                    if market.companion_ticker
                    else None
                ),
            }
        )

    return {
        "verified": len(differences) == 0,
        "differences": differences,
        "replayed": results,
    }


def market_feed(board: dict[str, Any], spec: Day1Spec) -> dict[str, Any]:
    """Unified REST / WebSocket read payload + Privacy Rings eRFQ write schema."""
    tickers = []
    for m in board["markets"]:
        tickers.append(
            {
                "ticker": m["id"],
                "aliases": m["aliases"],
                "onchain_index_id": m["onchain_index_id"],
                "track": m["track"],
                "priority": m["priority"],
                "flagship": m["flagship"],
                "title": m["title"],
                "instrument": m["instrument"],
                "unit": m["unit"],
                "epoch": m["latest"]["epoch"],
                "index_7e": m["latest"]["index"],
                "observation": m["latest"]["observation"],
                "input_sha256": m["latest"]["input_sha256"],
                "collar": {
                    "floor": m["collar"]["floor"],
                    "cap": m["collar"]["cap"],
                    "status": m["collar"]["status"],
                    "position_pct": m["collar"]["position_pct"],
                },
                "erfq_quote": m["quote"],
                "earnings_friday": m["binary"],
                "replay_command": m["replay_command"],
                "lean4_badge": m["verification"]["badge_label"],
            }
        )
    return {
        "what": "zKPI unified Solana KPI market feed (devnet test tokens)",
        "api_version": spec.api_feed["api_version"],
        "read_from": board["read_from"],
        "latest_epoch": board["latest_epoch"],
        "featured": board["summary"]["flagship_live_slate"],
        "verification": board["verification"],
        "privacy_ring_erfq": {
            "settlement_program_perps": spec.api_feed["settlement_program_perps"],
            "settlement_program_kpi": spec.api_feed["settlement_program_kpi"],
            "quote_ttl_slots": spec.api_feed["erfq_quote_ttl_slots"],
            "builder_fee_bps": {
                "min": spec.api_feed["builder_fee_bps_min"],
                "max": spec.api_feed["builder_fee_bps_max"],
                "default": spec.api_feed["builder_fee_bps_default"],
            },
            "write_endpoints": {
                "perp_ring_trade": "/api/ring/trade",
                "perp_ring_close": "/api/ring/close",
                "kpi_ring_enter": "/api/ring/enter-contract",
                "kpi_ring_claim": "/api/ring/claim-contract",
            },
        },
        "markets": tickers,
    }


def markdown(spec: Day1Spec) -> str:
    """Generate `docs/zkpi_day1_markets.md` from `configs/zkpi/day1_markets.yaml`."""
    lines = [
        "# zKPI Solana KPI Market Specifications",
        "",
        "Written from `configs/zkpi/day1_markets.yaml` by `python -m zkpi day1`. Do not edit by",
        "hand: change the config and regenerate. A test fails when the two disagree.",
        "",
        "Every market here is for a test on Solana devnet with test tokens worth nothing.",
        "Inputs are read from Solana mainnet by a read-only reader that holds no key and sends",
        "nothing. All core arithmetic, collar bounds, liquidation sizing, and Privacy Ring",
        f"dispatch properties are kernel-checked in Lean 4 ({spec.verification['lean_theorems']}",
        f"theorems across {spec.verification['lean_modules']} modules, "
        f"{spec.verification['conformance_vectors']:,} conformance vectors).",
        "",
        "## Summary Matrix (9 Collared L1 Markets)",
        "",
        "| Ticker | Category | Instrument | Collar | Status |",
        "| --- | --- | --- | --- | --- |",
    ]
    for m in spec.markets:
        fl = decimal(m.collar.floor)
        cp = decimal(m.collar.cap)
        flag = "Featured" if m.flagship else m.priority
        lines.append(
            f"| `{m.id}` | {m.track_label} | {m.instrument} | `[{fl}, {cp}]` {m.unit} | {flag} |"
        )
    for m in spec.markets:
        lines += [
            "",
            f"## {m.id}: {m.title}",
            "",
            f"Category: {m.track_label}. On-chain index ID: `{m.onchain_index_id}`. "
            f"Card hash: `{m.sha256(spec.shared)}`.",
            "",
            m.thesis,
            "",
            f"- **Instrument.** {m.instrument}.",
            f"- **Unit.** {m.unit}.",
            f"- **Formula.** {m.formula}",
            f"- **Deterministic L1 Source.** {m.l1_source['description'].strip()}",
            f"- **Collar.** `{decimal(m.collar.floor)}` to `{decimal(m.collar.cap)}` {m.unit} "
            f"({m.collar.rule}).",
            f"- **Primary Participants.** {', '.join(m.hedgers)}.",
            f"- **Replay Verification.** `python -m zkpi replay --market {m.id} --epoch <TARGET_EPOCH>`",
        ]
        if m.companion_ticker and m.companion_collar is not None:
            lines.append(
                f"- **Companion Index.** `{m.companion_ticker}` ({m.companion_unit}), collar "
                f"`[{decimal(m.companion_collar.floor)}, {decimal(m.companion_collar.cap)}]`."
            )
    return "\n".join(lines) + "\n"
