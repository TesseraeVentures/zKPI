"""Past epochs from Trillium: read exactly, marked with their source, and checked against
what the chain itself said for the same epoch."""

from decimal import Decimal

import pytest

from zkpi import history
from zkpi.history import HistoryError, fetch, observations
from zkpi.store import Store
from tests.zkpi_support import FIXTURES, RECORDED

RECORDED_HISTORY = FIXTURES / "trillium"


def test_epoch_1098_in_the_three_measures():
    got = observations(RECORDED_HISTORY)
    burn, tips, apy = got["burn"][1098], got["tips"][1098], got["apy"][1098]
    # 157,282,363 signatures at 2,500 lamports burned each
    assert burn.value == 157_282_363 * 2_500 // 1_000 == 393_205_907
    assert tips.value == 1_318_040_410
    exact = (Decimal("61713.99008") + Decimal("1318.04041")) * Decimal("339.91") * 100 / \
        Decimal("424207451.0")
    assert apy.value == int(exact * 1_000_000)
    assert 5.0 < apy.value / 1e6 < 5.1
    for seen in (burn, tips, apy):
        assert seen.source == "trillium" and len(seen.inputs) == 1 and len(seen.inputs[0]) == 64


def test_it_agrees_with_what_the_chain_said_for_the_same_epoch():
    chain = {r["kind"]: r for r in Store(RECORDED).readings()}
    got = observations(RECORDED_HISTORY)
    # tips to the lamport on chain, to five decimals from Trillium
    ours = chain["tips"]["values"]["sum_lamports"] // 1_000
    assert abs(got["tips"][1098].value - ours) <= 10
    row = history.row((RECORDED_HISTORY / "1098.json").read_bytes(), 1098)
    paid = Decimal(chain["epoch_rewards"]["values"]["total_rewards"]) / 10 ** 9
    assert abs(row["total_total_inflation_reward"] - paid) / paid < Decimal("0.005")
    staked = Decimal(chain["stake_history"]["values"]["entries"][0]["effective"]) / 10 ** 9
    assert abs(row["total_active_stake"] - staked) / staked < Decimal("0.0001")


def test_the_licence_and_the_credit_are_the_sources_own():
    row = history.row((RECORDED_HISTORY / "1098.json").read_bytes(), 1098)
    assert row["_Trillium_License"] == history.LICENCE == "CC BY 4.0"
    assert row["_Trillium_Attribution"] == history.CREDIT == "Fueled By Trillium | Solana"


def test_a_missing_field_leaves_that_measure_out(tmp_path):
    import json
    row = json.loads((RECORDED_HISTORY / "1098.json").read_text())
    row["total_mev_earned"] = None
    row["total_signatures"] = None
    (tmp_path / "1098.json").write_text(json.dumps(row))
    got = observations(tmp_path)
    assert got == {"burn": {}, "tips": {}, "apy": {}}


def test_no_folder_is_no_history(tmp_path):
    assert observations(tmp_path / "none") == {"burn": {}, "tips": {}, "apy": {}}


class Getter:
    def __init__(self, answers):
        self.answers = answers
        self.asked = []

    def get(self, url):
        self.asked.append(url)
        return self.answers[url]


def test_an_epoch_already_kept_is_not_asked_for_again(tmp_path):
    raw = (RECORDED_HISTORY / "1098.json").read_bytes()
    getter = Getter({"https://api.trillium.so/epoch_data/1098": raw})
    waits = []
    assert fetch(range(1098, 1099), tmp_path, getter, 1.5, waits.append) == [1098]
    assert (tmp_path / "1098.json").read_bytes() == raw and waits == [1.5]
    assert fetch(range(1098, 1099), tmp_path, getter, 1.5, waits.append) == []
    assert len(getter.asked) == 1 and waits == [1.5]
    assert sorted(path.name for path in tmp_path.iterdir()) == ["1098.json"]


def test_an_answer_for_another_epoch_is_not_kept(tmp_path):
    raw = (RECORDED_HISTORY / "1098.json").read_bytes()
    getter = Getter({"https://api.trillium.so/epoch_data/1097": raw})
    with pytest.raises(HistoryError, match="not that epoch"):
        fetch(range(1097, 1098), tmp_path, getter, 0, lambda s: None)
    assert list(tmp_path.iterdir()) == []


def test_an_answer_that_is_not_json_is_refused():
    with pytest.raises(HistoryError, match="not JSON"):
        history.row(b"<html>", 5)
