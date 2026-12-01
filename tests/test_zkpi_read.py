"""The reader, run against the answers Solana mainnet gave on 28 November 2026."""

import base64
import json
import struct

import pytest

from zkpi import read
from zkpi.read import ReadingError, place, values_of
from zkpi.rpc import RpcError
from zkpi.store import Store
from tests.zkpi_support import (GENESIS, RECORDED, Recorded, Scripted, answer, deep,
                                one_epoch_back, quiet)


def recorded_run(tmp_path):
    cards = one_epoch_back()
    transport = Recorded(Store(RECORDED))
    store = Store(tmp_path / "readings")
    lines = read.take(quiet(transport), store, cards, clock=lambda: 1_795_897_800)
    return cards, transport, store, lines


def by_kind(store):
    return {reading["kind"]: reading for reading in store.readings()}


def test_a_run_reads_supply_the_clock_the_rewards_the_stake_and_the_tips(tmp_path):
    _, transport, store, lines = recorded_run(tmp_path)
    assert lines == [
        "supply: epoch 1099, slot index 320334",
        "clock: epoch 1099",
        "epoch_rewards and stake_history: epoch 1098",
        "tips: epoch 1098, 608 accounts, final",
    ]
    assert transport.asked == ["getGenesisHash", "getEpochInfo", "getSupply", "getAccountInfo",
                               "getAccountInfo", "getAccountInfo", "getProgramAccounts",
                               "getProgramAccounts"]
    got = by_kind(store)
    # what mainnet said that day, to the lamport
    assert got["supply"]["values"] == {"slot": 475_088_334, "slot_index": 320_334,
                                       "total": 638_346_272_047_845_485}
    assert got["clock"]["values"]["epoch_start_timestamp"] == 1_795_829_273
    rewards = got["epoch_rewards"]
    assert rewards["epoch"] == 1098
    assert rewards["values"]["total_rewards"] == 61_831_614_574_163
    assert rewards["values"]["distributed_rewards"] == 61_741_229_884_032
    assert rewards["values"]["num_partitions"] == 522 and rewards["values"]["active"] is False
    newest = got["stake_history"]["values"]["entries"][0]
    assert newest == {"epoch": 1098, "effective": 424_208_798_297_117_268,
                      "activating": 644_879_241_318_412, "deactivating": 1_344_090_432_191_714}
    assert got["tips"]["values"] == {
        "slot": 475_088_400, "with_root": 608, "without_root": 0, "final": True,
        "sum_lamports": 1_318_040_408_104, "held_without_root_lamports": 0}


def test_a_run_is_the_store_the_fixture_was_made_from(tmp_path):
    _, _, store, _ = recorded_run(tmp_path)
    again = [{k: v for k, v in r.items() if k != "taken"} for r in store.readings()]
    kept = [{k: v for k, v in r.items() if k != "taken"} for r in Store(RECORDED).readings()]
    assert again == kept


def test_every_raw_answer_is_kept_under_its_hash(tmp_path):
    _, _, store, _ = recorded_run(tmp_path)
    for reading in store.readings():
        for part in reading["parts"]:
            assert store.raw(part["sha256"]) == Store(RECORDED).raw(part["sha256"])


def test_a_second_run_does_not_ask_again_for_what_it_has(tmp_path):
    cards, _, store, _ = recorded_run(tmp_path)
    transport = Recorded(Store(RECORDED))
    lines = read.take(quiet(transport), store, cards)
    assert lines == ["supply: epoch 1099, slot index 320334", "clock: epoch 1099"]
    assert "getProgramAccounts" not in transport.asked


def test_an_rpc_that_is_not_mainnet_is_read_from_not_at_all(tmp_path):
    devnet = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG"
    transport = Recorded(Store(RECORDED), genesis=devnet)
    store = Store(tmp_path / "readings")
    with pytest.raises(RpcError, match="not the chain the cards name"):
        read.take(quiet(transport), store, one_epoch_back())
    assert transport.asked == ["getGenesisHash"]
    assert store.readings() == []


def test_an_epoch_of_another_length_is_refused(tmp_path):
    info = {"absoluteSlot": 1_000_000, "epoch": 2, "slotIndex": 136_000, "slotsInEpoch": 864_000}
    transport = Scripted({"getGenesisHash": GENESIS, "getEpochInfo": info})
    with pytest.raises(ReadingError, match="the cards say 432000"):
        read.take(quiet(transport), Store(tmp_path / "readings"), one_epoch_back())


def test_a_slot_is_placed_in_its_epoch_from_the_reading_beside_it():
    info = {"absoluteSlot": 475_080_873, "epoch": 1099, "slotIndex": 312_873,
            "slotsInEpoch": 432_000}
    first = 475_080_873 - 312_873
    assert place(info, first) == (1099, 0)
    assert place(info, 475_080_875) == (1099, 312_875)
    assert place(info, first + 432_000) == (1100, 0)
    assert place(info, first - 1) == (1098, 431_999)


def parts_and_raws(kind):
    store = Store(RECORDED)
    reading = by_kind(store)[kind]
    return reading, deep(reading["parts"]), [store.raw(p["sha256"]) for p in reading["parts"]]


def test_tips_asked_for_one_epoch_are_not_taken_as_anothers():
    reading, parts, raws = parts_and_raws("tips")
    cards = one_epoch_back()
    assert values_of("tips", 1098, parts, raws, cards) == reading["values"]
    with pytest.raises(ReadingError, match="not the card's for epoch 1097"):
        values_of("tips", 1097, parts, raws, cards)


def test_tips_asked_of_another_program_are_refused():
    _, parts, raws = parts_and_raws("tips")
    parts[0]["request"]["params"][0] = "T1pyyaTNZsKv2WcRAB8oVnk93mLJw2XzjtVYqCsaHqt"
    with pytest.raises(ReadingError, match="not the card's"):
        values_of("tips", 1098, parts, raws, one_epoch_back())


def tip_answers(claims, waiting_lamports):
    rooted = [{"pubkey": f"rooted{n}", "account": {
        "data": [base64.b64encode(struct.pack("<Q", claim)).decode(), "base64"],
        "lamports": 1}} for n, claim in enumerate(claims)]
    waiting = [{"pubkey": f"waiting{n}", "account": {"data": ["", "base64"], "lamports": held}}
               for n, held in enumerate(waiting_lamports)]
    return [answer({"context": {"slot": 9}, "value": rooted}),
            answer({"context": {"slot": 9}, "value": waiting})]


def tip_parts(cards, epoch):
    return [{"request": {"method": "getProgramAccounts",
                         "params": read._tips_request(cards, epoch, rooted)}, "sha256": "x"}
            for rooted in (True, False)]


def test_tips_are_not_final_while_an_account_waits_for_its_root():
    cards = one_epoch_back()
    values = values_of("tips", 5, tip_parts(cards, 5), tip_answers([10, 0, 5], [7, 8]), cards)
    assert values["sum_lamports"] == 15 and values["with_root"] == 3
    assert values["without_root"] == 2 and values["held_without_root_lamports"] == 15
    assert values["final"] is False


def test_tips_are_not_final_when_no_account_has_a_root():
    cards = one_epoch_back()
    assert values_of("tips", 5, tip_parts(cards, 5), tip_answers([], []), cards)["final"] is False
    assert values_of("tips", 5, tip_parts(cards, 5), tip_answers([0], []), cards)["final"] is True


def test_an_account_listed_twice_is_refused():
    cards = one_epoch_back()
    raws = tip_answers([10, 5], [])
    doubled = json.loads(raws[0])
    doubled["result"]["value"][1]["pubkey"] = doubled["result"]["value"][0]["pubkey"]
    with pytest.raises(ReadingError, match="listed twice"):
        values_of("tips", 5, tip_parts(cards, 5), [json.dumps(doubled).encode(), raws[1]], cards)


def test_rewards_are_of_the_epoch_before_the_one_they_are_read_in():
    reading, parts, raws = parts_and_raws("epoch_rewards")
    cards = one_epoch_back()
    assert values_of("epoch_rewards", 1098, parts, raws, cards) == reading["values"]
    with pytest.raises(ReadingError, match="pays epoch 1098, not 1099"):
        values_of("epoch_rewards", 1099, parts, raws, cards)


def test_rewards_read_in_an_epochs_first_slots_are_refused():
    _, parts, raws = parts_and_raws("epoch_rewards")
    info = json.loads(raws[0])
    account = json.loads(raws[1])
    first = info["result"]["absoluteSlot"] - info["result"]["slotIndex"]
    account["result"]["context"]["slot"] = first + 3_999
    with pytest.raises(ReadingError, match="before the epoch's rewards were set"):
        values_of("epoch_rewards", 1098, parts, [raws[0], json.dumps(account).encode()],
                  one_epoch_back())


def test_the_stake_history_must_start_at_the_epoch_it_is_kept_for():
    reading, parts, raws = parts_and_raws("stake_history")
    cards = one_epoch_back()
    assert values_of("stake_history", 1098, parts, raws, cards) == reading["values"]
    assert len(reading["values"]["entries"]) == 8
    with pytest.raises(ReadingError, match="newest entry is not epoch 1097"):
        values_of("stake_history", 1097, parts, raws, cards)


def test_a_reading_of_another_account_is_refused():
    _, parts, raws = parts_and_raws("clock")
    parts[0]["request"]["params"][0] = "SysvarRent111111111111111111111111111111111"
    with pytest.raises(ReadingError, match="not for SysvarC1ock"):
        values_of("clock", 1099, parts, raws, one_epoch_back())


def test_a_supply_reading_is_of_the_epoch_its_slot_is_in():
    reading, parts, raws = parts_and_raws("supply")
    cards = one_epoch_back()
    assert values_of("supply", 1099, parts, raws, cards) == reading["values"]
    with pytest.raises(ReadingError, match="of epoch 1099, not 1098"):
        values_of("supply", 1098, parts, raws, cards)


def test_a_supply_that_was_not_asked_at_a_finalized_slot_is_refused():
    _, parts, raws = parts_and_raws("supply")
    parts[1]["request"]["params"][0]["commitment"] = "processed"
    with pytest.raises(ReadingError, match="finalized"):
        values_of("supply", 1099, parts, raws, one_epoch_back())


def test_an_unknown_kind_of_reading_is_refused():
    with pytest.raises(ReadingError, match="not a kind of reading"):
        values_of("price", 1, [], [], one_epoch_back())


def test_a_run_across_an_epochs_end_keeps_no_half_of_the_rewards(tmp_path):
    # The epoch reading says slot index 431,990. The sysvars answer ten slots into the next
    # epoch, where they hold the next epoch's values: nothing of them is kept.
    first = 474_768_000 + 432_000
    info = {"absoluteSlot": first + 431_990, "epoch": 1100, "slotIndex": 431_990,
            "slotsInEpoch": 432_000}
    clock = struct.pack("<QqQQq", first + 431_995, 1_795_900_000, 1100, 1101, 1_795_990_000)
    rewards = struct.pack("<QQ", 1, 2) + bytes(32) + bytes(16) + struct.pack("<QQ", 9, 9) + b"\0"
    history = struct.pack("<Q", 512) + struct.pack("<QQQQ", 1100, 5, 0, 0) * 8
    late = first + 432_000 + 10

    def account(params):
        data = {"SysvarC1ock11111111111111111111111111111111": (clock, first + 431_995),
                "SysvarEpochRewards1111111111111111111111111": (rewards, late),
                "SysvarStakeHistory1111111111111111111111111": (history, late)}[params[0]]
        return {"context": {"slot": data[1]},
                "value": {"data": [base64.b64encode(data[0]).decode(), "base64"]}}

    transport = Scripted({
        "getGenesisHash": GENESIS, "getEpochInfo": info,
        "getSupply": {"context": {"slot": first + 431_992}, "value": {"total": 10 ** 18}},
        "getAccountInfo": account,
        "getProgramAccounts": {"context": {"slot": late}, "value": []},
    })
    store = Store(tmp_path / "readings")
    lines = read.take(quiet(transport), store, one_epoch_back())
    assert [reading["kind"] for reading in store.readings()] == ["supply", "clock", "tips"]
    assert not any("epoch_rewards" in line for line in lines)
