"""Tests for OpenAPI 3.1 spec, Python SDK, and Reference Market Maker bot."""

from __future__ import annotations

import json
import sys
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "sdk" / "python"))
sys.path.insert(0, str(ROOT / "examples"))

import maker_bot  # noqa: E402
from zkpi_client import maker_application_message, verify_day1_replay  # noqa: E402


def test_openapi_spec_is_valid_and_covers_all_live_surfaces():
    spec = yaml.safe_load((ROOT / "docs" / "api" / "openapi.yaml").read_text())
    assert spec["openapi"] == "3.1.0"
    paths = set(spec["paths"].keys())
    required = {
        "/ring/api/health",
        "/ring/api/ring/info",
        "/ring/api/quote",
        "/ring/api/ring/faucet",
        "/ring/api/ring/leaves",
        "/ring/api/ring/request",
        "/ring/api/ring/positions",
        "/ring/api/ring/audit",
        "/perps/api/health",
        "/perps/api/info",
        "/perps/api/markets",
        "/perps/api/makers/apply",
        "/perps/api/stream",
        "/perps/api/partner/me",
        "/perps/api/partner/bulk/prepare",
        "/api/contracts",
        "/api/options",
        "/api/quote",
        "/api/enter",
        "/vaults/api/vaults",
        "/data/day1_markets.json",
    }
    assert required <= paths, required - paths


def test_maker_application_message_matches_rust_relayer_canonical_format():
    msg = maker_application_message("Maker111", "Quant Desk", "Quoter222", 1796220000)
    assert msg == (
        "whether.market devnet maker application\n"
        "maker: Maker111\n"
        "name: Quant Desk\n"
        "quoter: Quoter222\n"
        "at: 1796220000"
    )
    none_msg = maker_application_message("Maker111", "Quant Desk", None, 1796220000)
    assert "quoter: none\n" in none_msg
    rust_src = (ROOT / "program" / "services" / "src" / "relayer" / "applications.rs").read_text()
    assert '"whether.market devnet maker application\\nmaker: {maker}\\nname: {name}\\nquoter: {}\\nat: {at}"' in rust_src


def test_python_sdk_replays_all_9_day1_markets_with_zero_diff():
    day1 = json.loads((ROOT / "site" / "test" / "fixtures" / "day1_markets.json").read_text())
    result = verify_day1_replay(day1)
    assert result["ok"] is True
    assert result["markets"] == 9
    assert result["steps"] == 216
    assert result["mismatches"] == []


def test_reference_maker_bot_respects_collars_and_spreads_by_market_type():
    network_row = {
        "market": "SOL-REV-PERP", "tenor": "7E",
        "mark": 425_000_000, "floor": 0, "cap": 2_400_000_000,
    }
    protocol_row = {
        "market": "JITO-MEV-PERP", "tenor": "7E",
        "mark": 1_391_000_000, "floor": 0, "cap": 11_000_000_000,
    }
    net_q = maker_bot.build_perp_curve(network_row, inventory_lots=0.0, now_secs=1_796_220_000)
    proto_q = maker_bot.build_perp_curve(protocol_row, inventory_lots=2.0, now_secs=1_796_220_000)

    assert net_q.expiry_timestamp == 1_796_220_030
    assert len(net_q.ladder) == 4
    for rung in net_q.ladder:
        assert 0 <= rung["bid_micros"] <= rung["ask_micros"] <= 2_400_000_000
    # Spread widens as size grows (adverse-selection protection)
    spread_1 = net_q.ladder[0]["ask_micros"] - net_q.ladder[0]["bid_micros"]
    spread_25 = net_q.ladder[-1]["ask_micros"] - net_q.ladder[-1]["bid_micros"]
    assert spread_25 > spread_1
    # Long inventory shifts mid down to attract offsetting sells
    assert proto_q.ladder[0]["bid_micros"] < protocol_row["mark"]
