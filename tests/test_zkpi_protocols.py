"""Top-30 Solana protocol revenue measures and protocols.json publisher (`zkpi/protocols.py`)."""

from __future__ import annotations

import json
import shutil
from pathlib import Path

from zkpi import collect, index, protocols, publish
from zkpi.observe import Observation
from zkpi.units import ONE, decimal

from zkpi_support import FIXTURES, cards_with

PROTO_FIXTURE = Path(__file__).parent.parent / "site" / "test" / "fixtures" / "protocols.json"


def test_every_collected_measure_has_protocol_metadata_and_unique_ticker():
    cards = cards_with()
    known = collect.measures(cards)
    assert set(known) == set(protocols.PROTOCOL_META)
    tickers = [meta["ticker"] for meta in protocols.PROTOCOL_META.values()]
    assert len(tickers) == len(set(tickers)) == 25
    for meta in protocols.PROTOCOL_META.values():
        assert meta["protocol"] and meta["category"] and meta["rank"] >= 1


def test_empty_collected_folder_publishes_all_measures_as_waiting():
    cards = cards_with()
    doc = protocols.document(None, cards)
    assert doc["summary"] == {
        "measures": 25,
        "protocols": 20,
        "ready": 0,
        "collecting": 0,
        "waiting": 25,
    }
    assert doc["latest_epoch"] is None
    assert len(doc["protocols"]) == 25
    assert len(doc["unmeasured"]) == 11
    for entry in doc["protocols"]:
        assert entry["status"] == "waiting"
        assert entry["epochs_observed"] == 0
        assert entry["latest_value"] is None
        assert entry["median_7e"] is None
        assert entry["verification"]["accounts"]


def test_status_transitions_ema_window_and_levels_match_core_index_rules():
    cards = cards_with()
    # 16 contiguous epochs for raydium_usdc (ready), 5 for pump_sol (collecting)
    ray_obs = {
        1085 + i: Observation(1085 + i, (10_000 + i * 500) * ONE, "chain", (f"h{i}",))
        for i in range(16)
    }
    pump_obs = {
        1096 + i: Observation(1096 + i, (5_000 + i * 100) * ONE, "chain", (f"p{i}",))
        for i in range(5)
    }
    doc = protocols.document(None, cards, observations={
        "raydium_usdc": ray_obs,
        "pump_sol": pump_obs,
    })
    assert doc["summary"]["ready"] == 1
    assert doc["summary"]["collecting"] == 1
    assert doc["summary"]["waiting"] == 23
    by_id = {entry["id"]: entry for entry in doc["protocols"]}

    ray = by_id["raydium_usdc"]
    assert ray["status"] == "ready"
    assert (ray["epochs_observed"], ray["contiguous_epochs"], ray["lookback_epochs"]) == (16, 16, 16)
    assert ray["latest_epoch"] == 1100
    assert ray["latest_value"] == decimal((10_000 + 15 * 500) * ONE)
    expected_window = index.window_sum(ray_obs, 1100, 7)
    expected_level = index.level(ray_obs, 1101, 7, 16)
    expected_range = index.range_levels(ray_obs, 1101, 7, 16)
    assert ray["window_7e"] == decimal(expected_window)
    assert ray["median_7e"] == decimal(expected_level)
    assert ray["range_7e"] == [decimal(expected_range[0]), decimal(expected_range[1])]
    assert len(ray["history"]) == 16

    pump = by_id["pump_sol"]
    assert pump["status"] == "collecting"
    assert pump["epochs_observed"] == 5
    assert pump["window_7e"] is None
    assert pump["median_7e"] is None
    assert pump["range_7e"] is None


def test_gap_limits_contiguous_tail_for_readiness():
    cards = cards_with()
    # 14 epochs total, but a gap at epoch 1095 leaves only 5 contiguous epochs at the tail
    obs = {
        epoch: Observation(epoch, 1_000 * ONE, "chain", ("h",))
        for epoch in (*range(1086, 1095), *range(1096, 1101))
    }
    doc = protocols.document(None, cards, observations={"axiom_sol": obs})
    axiom = next(entry for entry in doc["protocols"] if entry["id"] == "axiom_sol")
    assert axiom["epochs_observed"] == 14
    assert axiom["contiguous_epochs"] == 5
    assert axiom["status"] == "collecting"
    assert axiom["median_7e"] is None


def test_publish_run_writes_protocols_json_beside_zkpi_files(tmp_path):
    reports = tmp_path / "reports"
    reports.mkdir()
    for name in ("index.json", "fair_values.json", "onchain.json"):
        shutil.copy(FIXTURES / name, reports / name)
    public = tmp_path / "public"
    assert publish.run(cards_with(), reports, public) == 0
    written = json.loads((public / "protocols.json").read_bytes())
    assert written["summary"]["measures"] == 25
    assert len(written["unmeasured"]) == 11


def test_the_measured_protocols_fixture_is_valid_and_has_real_epoch_data():
    doc = json.loads(PROTO_FIXTURE.read_bytes())
    assert doc["summary"]["measures"] == 25
    assert doc["summary"]["protocols"] == 20
    assert doc["summary"]["ready"] >= 2
    assert doc["latest_epoch"] >= 1100
    by_id = {entry["id"]: entry for entry in doc["protocols"]}
    assert by_id["raydium_usdc"]["status"] == "ready"
    assert by_id["jupiter_jup"]["status"] == "ready"
    assert by_id["raydium_usdc"]["median_7e"] is not None
    assert by_id["jupiter_jup"]["median_7e"] is not None
    # no em dash or en dash anywhere in the published text
    raw = PROTO_FIXTURE.read_text(encoding="utf-8")
    assert "—" not in raw and "–" not in raw
