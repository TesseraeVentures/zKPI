"""One observation an epoch for each measure, in whole numbers, from the readings."""

from fractions import Fraction

import pytest

from zkpi import observe, read
from zkpi.observe import Observation, apy_value, burn_value, from_readings, merged, tips_value
from zkpi.rpc import Answer, result_of
from zkpi.store import Store
from tests.zkpi_support import FIXTURES, RECORDED, cards_with, one_epoch_back

SLOTS = 432_000
YEAR = 31_536_000


def supply(epoch, slot_index, total, name=None):
    slot = epoch * SLOTS + slot_index
    return {"kind": "supply", "epoch": epoch,
            "parts": [{"sha256": name or f"supply-{slot}"}],
            "values": {"slot": slot, "slot_index": slot_index, "total": total}}


def clock(epoch, started):
    return {"kind": "clock", "epoch": epoch, "parts": [{"sha256": f"clock-{epoch}"}],
            "values": {"slot": epoch * SLOTS + 10, "epoch_start_timestamp": started,
                       "unix_timestamp": started + 5}}


def rewards(epoch, total):
    return {"kind": "epoch_rewards", "epoch": epoch, "parts": [{"sha256": f"rewards-{epoch}"}],
            "values": {"slot": (epoch + 1) * SLOTS + 5000, "total_rewards": total}}


def stake(epoch, effective):
    return {"kind": "stake_history", "epoch": epoch, "parts": [{"sha256": f"stake-{epoch}"}],
            "values": {"slot": 1, "entries": [{"epoch": epoch, "effective": effective},
                                              {"epoch": epoch - 1, "effective": effective + 7}]}}


def tips(epoch, total, final=True, slot=None):
    slot = slot or (epoch + 1) * SLOTS + 216_000
    return {"kind": "tips", "epoch": epoch, "parts": [{"sha256": f"tips-{epoch}-{slot}"}],
            "values": {"slot": slot, "sum_lamports": total, "final": final}}


def test_burn_from_the_two_supply_answers_mainnet_gave_95_slots_apart(tmp_path):
    # Recorded on 28 November 2026. The card wants half an epoch between readings, so this
    # test asks for less to work the sum on what was really read.
    def near(document):
        document["readings"]["supply"]["min_span_slots"] = 50
    cards = cards_with(near)
    pair = FIXTURES / "supply_pair"
    info = (pair / "epoch.json").read_bytes()
    store = Store(tmp_path / "readings")
    for name in ("supply.json", "supply2.json"):
        raw = (pair / name).read_bytes()
        answers = [
            Answer({"method": "getEpochInfo", "params": [read.FINAL]}, info,
                   result_of("getEpochInfo", info)),
            Answer({"method": "getSupply", "params": [
                {**read.FINAL, "excludeNonCirculatingAccountsList": True}]}, raw,
                result_of("getSupply", raw)),
        ]
        read._record(store, "supply", 1099, answers, cards, 0)
    first, last = store.readings()
    assert first["values"]["total"] - last["values"]["total"] == 85_010_000
    assert last["values"]["slot"] - first["values"]["slot"] == 95
    seen = from_readings(store.readings(), cards)["burn"][1099]
    assert seen.value == int(Fraction(85_010_000 * SLOTS, 95 * 1000))
    assert seen.value == 386_571_789  # 386.571789 SOL an epoch at that 38 seconds' rate
    assert seen.source == "chain" and len(seen.inputs) == 3


def test_burn_is_the_fall_between_the_first_and_last_reading_scaled_to_an_epoch():
    cards = one_epoch_back()
    readings = [
        supply(7, 3_999, 10 ** 18 + 5 * 10 ** 12),   # before the rewards are paid: not used
        supply(7, 10_000, 10 ** 18),
        supply(7, 200_000, 10 ** 18 - 150 * 10 ** 9),
        supply(7, 410_000, 10 ** 18 - 400 * 10 ** 9),
    ]
    seen = from_readings(readings, cards)["burn"][7]
    assert seen.value == (400 * 10 ** 9 * SLOTS) // (400_000 * 1000)
    assert seen.value == 432_000_000  # 400 SOL over 400,000 slots is 432 an epoch
    assert seen.inputs == (f"supply-{7 * SLOTS + 10_000}", f"supply-{7 * SLOTS + 410_000}")


@pytest.mark.parametrize("readings", [
    [supply(7, 10_000, 100)],                                  # one reading
    [supply(7, 10_000, 100), supply(7, 225_999, 90)],          # less than half an epoch apart
    [supply(7, 100, 100), supply(7, 300_000, 90)],             # the first is too early
    [supply(7, 10_000, 100), supply(7, 300_000, 101)],         # supply rose
    [supply(7, 10_000, 100), supply(8, 10_000, 90)],           # two epochs
])
def test_an_epoch_without_two_good_readings_has_no_burn(readings):
    assert from_readings(readings, one_epoch_back())["burn"] == {}


def test_burn_rounds_down_once():
    assert burn_value(1_000_000_999, 1_000_000_000, SLOTS, SLOTS) == 0
    assert burn_value(1_000_001_000, 1_000_000_000, SLOTS, SLOTS) == 1
    assert burn_value(10 ** 9 + 2_999, 10 ** 9, 3 * SLOTS, SLOTS) == 0
    with pytest.raises(ValueError):
        burn_value(1, 2, 10, SLOTS)
    with pytest.raises(ValueError):
        burn_value(2, 1, 0, SLOTS)


def test_tips_are_the_first_final_reading():
    readings = [tips(5, 111, final=False, slot=10), tips(5, 2_000_000, slot=20),
                tips(5, 9_000_000, slot=30), tips(6, 5_000, final=False)]
    seen = from_readings(readings, one_epoch_back())["tips"]
    assert set(seen) == {5} and seen[5].value == 2_000 and seen[5].inputs == ("tips-5-20",)
    assert tips_value(1_318_040_408_104) == 1_318_040_408


def test_the_staking_return_of_epoch_1098_from_what_mainnet_said():
    # Rewards, stake and tips as read from mainnet. The epoch's length is not in the
    # recording, because the reader started in the next epoch: 91,500 seconds stands in.
    recorded = {r["kind"]: r for r in Store(RECORDED).readings()}
    paid = recorded["epoch_rewards"]["values"]["total_rewards"]
    tipped = recorded["tips"]["values"]["sum_lamports"]
    staked = recorded["stake_history"]["values"]["entries"][0]["effective"]
    value = apy_value(paid, tipped, staked, 91_500, YEAR)
    exact = Fraction((paid + tipped) * YEAR * 100, staked * 91_500)
    assert value == int(exact * 1_000_000)
    assert 5.0 < value / 1e6 < 5.2
    # and at 365 epochs of exactly a day it is the 5.3% the plan quotes, tips included
    assert 5.4 < apy_value(paid, tipped, staked, 86_400, YEAR) / 1e6 < 5.5


def whole_epoch(epoch, with_tips=True, with_next_clock=True):
    readings = [clock(epoch, 1_000_000), rewards(epoch, 60_000 * 10 ** 9),
                stake(epoch, 400_000_000 * 10 ** 9)]
    if with_next_clock:
        readings.append(clock(epoch + 1, 1_000_000 + 90_000))
    if with_tips:
        readings.append(tips(epoch, 1_300 * 10 ** 9))
    return readings


def test_the_staking_return_needs_rewards_tips_stake_and_both_clocks():
    cards = one_epoch_back()
    seen = from_readings(whole_epoch(20), cards)["apy"][20]
    assert seen.value == ((60_000 + 1_300) * 10 ** 9 * YEAR * 100 * 10 ** 6) // (
        400_000_000 * 10 ** 9 * 90_000)
    assert set(seen.inputs) == {"rewards-20", "tips-20-" + str(21 * SLOTS + 216_000),
                                "stake-20", "clock-20", "clock-21"}
    assert from_readings(whole_epoch(20, with_tips=False), cards)["apy"] == {}
    assert from_readings(whole_epoch(20, with_next_clock=False), cards)["apy"] == {}
    no_stake = [r for r in whole_epoch(20) if r["kind"] != "stake_history"]
    assert from_readings(no_stake, cards)["apy"] == {}
    no_clock = [r for r in whole_epoch(20) if not (r["kind"] == "clock" and r["epoch"] == 20)]
    assert from_readings(no_clock, cards)["apy"] == {}


def test_a_stake_history_read_later_still_gives_an_earlier_epochs_stake():
    cards = one_epoch_back()
    readings = [r for r in whole_epoch(20) if r["kind"] != "stake_history"] + [
        stake(21, 400_000_000 * 10 ** 9 - 7)]   # its second entry is epoch 20
    assert 20 in from_readings(readings, cards)["apy"]


def test_a_rate_refuses_a_stake_or_a_length_of_zero():
    for args in ((1, 1, 0, 1), (1, 1, 1, 0), (-1, 1, 1, 1)):
        with pytest.raises(ValueError):
            apy_value(*args, YEAR)


def test_the_chains_own_observation_stands_over_historys():
    past = {"burn": {5: Observation(5, 100, "trillium", ("a",)),
                     6: Observation(6, 200, "trillium", ("b",))}}
    ours = {"burn": {6: Observation(6, 250, "chain", ("c",))}, "tips": {}, "apy": {}}
    got = merged(ours, past)
    assert got["burn"][5].source == "trillium" and got["burn"][6].value == 250
    assert got["tips"] == {} and got["apy"] == {}
    assert observe.merged({}, {}) == {"burn": {}, "tips": {}, "apy": {}}
