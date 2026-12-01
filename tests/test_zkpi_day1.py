"""Tests for all 9 Day 1 institutional market suites (`configs/zkpi/day1_markets.yaml`,
`zkpi/day1.py`, `docs/zkpi_day1_markets.md`, deterministic replay, and Polysights API feed).
"""

from __future__ import annotations

import copy
import json
from pathlib import Path

import pytest

from zkpi import cards as cards_module
from zkpi import day1
from zkpi.cli import main
from zkpi.units import ONE, millionths

ROOT = Path(__file__).resolve().parents[1]


def test_all_nine_day1_market_suites_are_specified_with_exact_tracks_and_flagships():
    spec = day1.load_spec()
    assert [m.id for m in spec.markets] == [
        "JITO-TIP",
        "SOL-BURN",
        "VAT-BURN",
        "STK-FLOW",
        "SOL-SOFR",
        "PRIV-TX",
        "EQTY-MCAP",
        "X402-VOL",
        "RWA-PUMP",
    ]
    fundamentals = [m.id for m in spec.markets if m.track == "fundamentals"]
    narratives = [m.id for m in spec.markets if m.track == "narratives"]
    assert len(fundamentals) == 5
    assert len(narratives) == 4
    assert [m.id for m in spec.flagship_markets()] == ["JITO-TIP", "SOL-SOFR", "PRIV-TX"]
    # Alias resolution covers every alternate ticker in the hackathon specification
    assert spec.resolve("JITO-MEV-PERP").id == "JITO-TIP"
    assert spec.resolve("SOL-REV-PERP").id == "SOL-BURN"
    assert spec.resolve("VAL-CNT").id == "VAT-BURN"
    assert spec.resolve("PRIV-TVL").id == "PRIV-TX"
    assert spec.resolve("RWA / PUMP").id == "RWA-PUMP"


def test_config_and_doc_have_no_em_dashes_or_partner_names_and_stay_in_sync():
    banned_names = (
        "RockawayX", "Solmate", "STS Flagship", "SOL Strategies",
        "Chorus One", "GSR", "Re7", "Backpack", "Polysights", "Wintermute", "Selini",
    )
    for path in (day1.DEFAULT_CONFIG, day1.DEFAULT_DOC):
        text = path.read_text()
        assert "\u2014" not in text and "\u2013" not in text
        for name in banned_names:
            assert name.lower() not in text.lower(), f"unexpected partner/fund name {name!r} in {path}"
    assert main(["day1", "--check"]) == 0


def test_deterministic_l1_observation_calculators_exact_arithmetic():
    # VAT-BURN: 1,400 validators * 0.8 SOL = 1,120.000000 SOL, VAL-CNT = 1,400.000000
    obs, comp = day1.compute_observation("vat_burn", {"admitted_validators": 1400})
    assert obs == 1120 * ONE
    assert comp == 1400 * ONE

    # STK-FLOW: signed negative flow (-1.25 M SOL)
    obs, comp = day1.compute_observation(
        "stk_flow",
        {"activating_lamports": 2_000_000 * 10**9, "deactivating_lamports": 3_250_000 * 10**9},
    )
    assert obs == -1_250_000
    assert comp is None

    # SOL-SOFR: TVL-weighted borrow APR in bps
    obs, _ = day1.compute_observation(
        "sol_sofr",
        {
            "reserves": [
                {"usdc_tvl_micro": 300, "borrow_apr_bps_millionths": 800 * ONE},
                {"usdc_tvl_micro": 100, "borrow_apr_bps_millionths": 1200 * ONE},
            ]
        },
    )
    assert obs == 900 * ONE

    # PRIV-TX / PRIV-TVL: exact floor bps
    obs, comp = day1.compute_observation(
        "priv_tx",
        {
            "privacy_txs": 250,
            "non_vote_txs": 10_000,
            "shielded_tvl_usd_micro": 150,
            "defi_tvl_usd_micro": 10_000,
        },
    )
    assert obs == 250 * ONE
    assert comp == 150 * ONE

    # RWA-PUMP: divide-by-zero safely clamps to 10,000 bps (100% cap)
    obs_zero, _ = day1.compute_observation(
        "rwa_pump", {"rwa_volume_usd_micro": 500, "pump_volume_usd_micro": 0}
    )
    assert obs_zero == 10_000 * ONE
    obs_ratio, _ = day1.compute_observation(
        "rwa_pump", {"rwa_volume_usd_micro": 25, "pump_volume_usd_micro": 100}
    )
    assert obs_ratio == 2500 * ONE


def test_every_day1_market_replays_deterministically_and_respects_collar_and_quotes():
    spec = day1.load_spec()
    cards = cards_module.load()
    readings = json.loads(day1.DEFAULT_READINGS.read_text())
    published = json.loads(day1.DEFAULT_PUBLISHED.read_text())

    board = day1.build_board(spec, readings, cards)
    assert board == published
    assert len(board["markets"]) == 9

    for market in board["markets"]:
        fl = millionths(market["collar"]["floor"])
        cp = millionths(market["collar"]["cap"])
        assert fl < cp
        for row in market["history"]:
            idx = millionths(row["index"])
            assert fl <= idx <= cp
        bid = millionths(market["quote"]["bid"])
        ask = millionths(market["quote"]["ask"])
        assert fl <= bid <= ask <= cp

    # CLI replay succeeds for all 9 tickers individually and together
    for market in spec.markets:
        assert main(["replay", "--market", market.id, "--epoch", "1098"]) == 0
    assert main(["replay", "--market", "ALL", "--epoch", "1098"]) == 0

    # Tampering with any raw L1 reading hash is rejected immediately
    bad = copy.deepcopy(readings)
    bad["markets"]["SOL-SOFR"][-1]["payload"]["reserves"][0]["borrow_apr_bps_millionths"] += 1
    with pytest.raises(day1.Day1Error, match="sha256 mismatch"):
        day1.replay_market(spec, bad, cards, "SOL-SOFR", 1098, published)


def test_market_feed_aligns_with_all_nine_markets_and_privacy_ring_erfq():
    feed = json.loads((ROOT / "site/test/fixtures/market_feed.json").read_text())
    assert len(feed["markets"]) == 9
    assert feed["featured"] == ["JITO-TIP", "SOL-SOFR", "PRIV-TX"]
    assert feed["verification"]["lean_theorems"] == 111
    assert feed["verification"]["conformance_vectors"] == 3310
    fee = feed["privacy_ring_erfq"]["builder_fee_bps"]
    assert fee["min"] == 2000 and fee["max"] == 3000
    for item in feed["markets"]:
        assert item["erfq_quote"]["bid"] is not None
        assert item["erfq_quote"]["ask"] is not None
        assert item["lean4_badge"] == "Lean 4 · 111 theorems"
        assert item["replay_command"].startswith("python -m zkpi replay --market ")
