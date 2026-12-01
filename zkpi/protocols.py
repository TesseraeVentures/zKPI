"""Top-30 Solana protocol revenue measures for the zKPI Protocols board.

Every figure here is counted from every transaction of a protocol's named collection or
buyback account on Solana mainnet (`zkpi/collect.py`). No sampled estimate and no third-party
API figure is used. Protocols whose collection flows are too uneven for leveraged perps are
offered as fully backed weekly binary and range contracts on `program/kpi`.

Standard library only (plus `zkpi.*`). Holds no key and reaches no network.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

from zkpi import collect, index, observe
from zkpi.cards import Cards
from zkpi.observe import Observation
from zkpi.units import decimal

# How many wholly-read epochs a protocol measure needs before a weekly (7-epoch) binary
# contract can set its trailing median level (`docs/zkpi_stage2.md`, section 4).
EPOCHS_NEEDED = 14
FULL_LOOKBACK = 28
WINDOW_EPOCHS = 7
HISTORY = 60

# Metadata for every exact L1 protocol measure defined in `configs/zkpi/cards.yaml`.
# Ranks follow the 30-day revenue snapshot of 30 November 2026 (`docs/zkpi_stage2.md`, section 11).
PROTOCOL_META: dict[str, dict[str, Any]] = {
    "pump_sol": {
        "protocol": "Pump.fun", "ticker": "PUMP-SOL-7E", "category": "Token Platform", "rank": 1,
    },
    "jupiter_jup": {
        "protocol": "Jupiter", "ticker": "JUP-BUYBACK-7E", "category": "DEX / Aggregator", "rank": 2,
    },
    "axiom_sol": {
        "protocol": "Axiom", "ticker": "AXIOM-SOL-7E", "category": "Trading Terminal", "rank": 3,
    },
    "collector_crypt_bank_usdc": {
        "protocol": "Collector Crypt", "ticker": "CCRYPT-USDC-7E", "category": "Collectibles", "rank": 4,
    },
    "phantom_sol": {
        "protocol": "Phantom", "ticker": "PHANTOM-SOL-7E", "category": "Wallet", "rank": 6,
    },
    "phantom_usdc": {
        "protocol": "Phantom", "ticker": "PHANTOM-USDC-7E", "category": "Wallet", "rank": 6,
    },
    "ore_vaulted_sol": {
        "protocol": "ORE", "ticker": "ORE-VAULT-7E", "category": "Mining", "rank": 7,
    },
    "ore_buyback_sol": {
        "protocol": "ORE", "ticker": "ORE-BUYBACK-7E", "category": "Mining", "rank": 7,
    },
    "dexscreener_sol": {
        "protocol": "DEX Screener", "ticker": "DEXS-SOL-7E", "category": "Analytics", "rank": 8,
    },
    "dexscreener_usdc": {
        "protocol": "DEX Screener", "ticker": "DEXS-USDC-7E", "category": "Analytics", "rank": 8,
    },
    "gmx_sol_usdc": {
        "protocol": "GMX on Solana", "ticker": "GMX-USDC-7E", "category": "Perps", "rank": 9,
    },
    "meteora_usdc": {
        "protocol": "Meteora", "ticker": "MET-USDC-7E", "category": "DEX / Pools", "rank": 10,
    },
    "meteora_sol": {
        "protocol": "Meteora", "ticker": "MET-SOL-7E", "category": "DEX / Pools", "rank": 10,
    },
    "raydium_usdc": {
        "protocol": "Raydium", "ticker": "RAY-USDC-7E", "category": "DEX / Pools", "rank": 12,
    },
    "bonkfun_sol": {
        "protocol": "BONK.fun", "ticker": "BONKFUN-SOL-7E", "category": "Token Platform", "rank": 13,
    },
    "orca_usdc": {
        "protocol": "Orca", "ticker": "ORCA-USDC-7E", "category": "DEX / Pools", "rank": 17,
    },
    "bnsol_pool_fee": {
        "protocol": "Binance Staked SOL", "ticker": "BNSOL-FEE-7E", "category": "Liquid Staking", "rank": 21,
    },
    "jito_pool_fee_jitosol": {
        "protocol": "Jito", "ticker": "JITO-POOL-7E", "category": "Liquid Staking", "rank": 22,
    },
    "nullmask_sol": {
        "protocol": "Nullmask", "ticker": "NULLMASK-SOL-7E", "category": "Privacy", "rank": 23,
    },
    "sanctum_infinity_fee_inf": {
        "protocol": "Sanctum", "ticker": "SANCTUM-INF-7E", "category": "Liquid Staking", "rank": 25,
    },
    "trojan_sol": {
        "protocol": "Trojan", "ticker": "TROJAN-SOL-7E", "category": "Trading Terminal", "rank": 27,
    },
    "marinade_bond_fee_sol": {
        "protocol": "Marinade", "ticker": "MNDE-BOND-7E", "category": "Liquid Staking", "rank": 28,
    },
    "marinade_fee_withdrawn_sol": {
        "protocol": "Marinade", "ticker": "MNDE-WD-7E", "category": "Liquid Staking", "rank": 28,
    },
    "beezie_swap_usdc": {
        "protocol": "Beezie", "ticker": "BEEZIE-USDC-7E", "category": "Collectibles", "rank": 29,
    },
    "bonkbot_sol": {
        "protocol": "BONKbot", "ticker": "BONKBOT-SOL-7E", "category": "Trading Terminal", "rank": 31,
    },
}

# Protocols from the top-30 revenue snapshot that do not yet have an exact single-collector
# account rule (`docs/zkpi_stage2.md`, section 11.1). Shown transparently with no invented figure.
UNMEASURED_TOP_30: tuple[dict[str, Any], ...] = (
    {"rank": 5, "protocol": "fomo",
     "why": "Fee account sees over 400,000 transactions a day; needs epoch-boundary balance plus multisig withdrawal tracking."},
    {"rank": 11, "protocol": "GMGN",
     "why": "Fee wallets accumulate for weeks before sweeping, leaving most single epochs at zero."},
    {"rank": 14, "protocol": "StonkFun",
     "why": "Revenue appears as token burns in instruction data rather than balance inflows."},
    {"rank": 16, "protocol": "Graphite Protocol",
     "why": "Only one of nine recipient wallets can be verified on chain to the protocol."},
    {"rank": 18, "protocol": "Pyth",
     "why": "Fees settle once a month, leaving most epochs at zero."},
    {"rank": 19, "protocol": "Geodnet",
     "why": "Daily burn wallet ownership is not independently confirmed on chain."},
    {"rank": 20, "protocol": "Kamino",
     "why": "Fees sweep every two to twelve weeks across more than 250 token mints."},
    {"rank": 24, "protocol": "Phygitals",
     "why": "Inflows and payouts share one high-volume wallet that also receives team top-ups."},
    {"rank": 26, "protocol": "Closer",
     "why": "Vault sweeps mix non-fee balances with protocol earnings."},
    {"rank": 30, "protocol": "Render Network",
     "why": "Revenue appears as token burns in instruction data rather than balance inflows."},
    {"rank": 31, "protocol": "MetaMask",
     "why": "Fee wallets are never swept, see about 3,000 transactions a day, and accept third-party gifts."},
)


def _contiguous_tail(observations: dict[int, Observation]) -> list[int]:
    """The newest uninterrupted run of observed epochs, oldest first."""
    if not observations:
        return []
    last = max(observations)
    run = [last]
    while run[-1] - 1 in observations:
        run.append(run[-1] - 1)
    run.reverse()
    return run


def _ema_rows(observations: dict[int, Observation], alpha: tuple[int, int]) -> list[dict[str, Any]]:
    """Whole-number 7-step EMA over observed epochs, carrying forward across gaps."""
    if not observations:
        return []
    rows: list[dict[str, Any]] = []
    average: int | None = None
    for epoch in range(min(observations), max(observations) + 1):
        seen = observations.get(epoch)
        if seen is not None:
            average = index.step(average, seen.value, alpha)
        assert average is not None
        rows.append({
            "epoch": epoch,
            "observation": None if seen is None else decimal(seen.value),
            "index": decimal(average),
            "source": None if seen is None else seen.source,
            "inputs": [] if seen is None else list(seen.inputs),
        })
    return rows


def _entry(measure: collect.Measure, observations: dict[int, Observation],
           cards: Cards) -> dict[str, Any]:
    meta = PROTOCOL_META.get(measure.id, {
        "protocol": measure.id,
        "ticker": f"{measure.id.upper()}-7E",
        "category": "Protocol",
        "rank": 99,
    })
    rows = _ema_rows(observations, cards.alpha())
    tail = _contiguous_tail(observations)
    observed = len(observations)
    contiguous = len(tail)
    newest = rows[-1] if rows else None

    window_7e = (index.window_sum(observations, tail[-1], WINDOW_EPOCHS)
                 if contiguous >= WINDOW_EPOCHS else None)
    lookback = min(FULL_LOOKBACK, contiguous)
    median_7e = (index.level(observations, tail[-1] + 1, WINDOW_EPOCHS, lookback)
                 if contiguous >= EPOCHS_NEEDED else None)
    ranges_7e = (index.range_levels(observations, tail[-1] + 1, WINDOW_EPOCHS, lookback)
                 if contiguous >= EPOCHS_NEEDED else None)

    if contiguous >= EPOCHS_NEEDED:
        status = "ready"
    elif observed > 0:
        status = "collecting"
    else:
        status = "waiting"

    raw_why = str((cards.collected.get("measures") or {}).get(measure.id, {}).get("why", ""))
    return {
        "id": measure.id,
        "protocol": meta["protocol"],
        "ticker": meta["ticker"],
        "category": meta["category"],
        "rank": meta["rank"],
        "title": measure.title,
        "unit": measure.unit,
        "why": " ".join(raw_why.split()),
        "market_kind": "fully_backed_binary",
        "status": status,
        "epochs_observed": observed,
        "contiguous_epochs": contiguous,
        "epochs_needed": EPOCHS_NEEDED,
        "latest_epoch": None if newest is None else newest["epoch"],
        "latest_value": None if newest is None else newest["observation"],
        "ema_7e": None if newest is None else newest["index"],
        "latest_inputs": [] if newest is None else list(newest["inputs"]),
        "window_7e": None if window_7e is None else decimal(window_7e),
        "median_7e": None if median_7e is None else decimal(median_7e),
        "range_7e": None if ranges_7e is None else [decimal(ranges_7e[0]), decimal(ranges_7e[1])],
        "lookback_epochs": lookback if contiguous >= EPOCHS_NEEDED else 0,
        "verification": {
            "direction": measure.direction,
            "native": measure.native,
            "mints": sorted(measure.mints),
            "accounts": sorted(measure.counted),
            "signed_by": sorted(measure.signed_by),
            "invokes": measure.invokes,
            "command": f"python -m zkpi collect --only {measure.id}",
        },
        "history": [
            {"epoch": row["epoch"], "observation": row["observation"], "index": row["index"]}
            for row in rows[-HISTORY:]
        ],
    }


def document(collected_folder: Path | str | None, cards: Cards,
             observations: dict[str, dict[int, Observation]] | None = None) -> dict[str, Any]:
    """The protocols page's JSON document (`protocols.json`)."""
    measures = collect.measures(cards)
    if observations is None:
        observations = (observe.collected(collected_folder, cards)
                        if collected_folder is not None and Path(collected_folder).exists()
                        else {})
    entries = [_entry(measure, observations.get(key, {}), cards)
               for key, measure in measures.items()]
    entries.sort(key=lambda item: (item["rank"], item["protocol"], item["id"]))
    ready = sum(1 for item in entries if item["status"] == "ready")
    collecting = sum(1 for item in entries if item["status"] == "collecting")
    unique_protocols = len({item["protocol"] for item in entries})
    latest_epoch = max((item["latest_epoch"] for item in entries
                        if item["latest_epoch"] is not None), default=None)
    return {
        "what": "zKPI top-30 Solana protocol revenue measures, exact L1 transaction counts",
        "read_from": cards.chain["name"],
        "latest_epoch": latest_epoch,
        "window_epochs": WINDOW_EPOCHS,
        "epochs_needed": EPOCHS_NEEDED,
        "summary": {
            "measures": len(entries),
            "protocols": unique_protocols,
            "ready": ready,
            "collecting": collecting,
            "waiting": len(entries) - ready - collecting,
        },
        "protocols": entries,
        "unmeasured": [dict(item) for item in UNMEASURED_TOP_30],
    }
