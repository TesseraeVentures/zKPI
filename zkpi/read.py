"""The reader: what it asks Solana mainnet, and what each answer says.

One run takes a supply reading and a clock reading, and, when they are due, the epoch's
rewards with the stake history and the tips of the epochs that have ended. `configs/zkpi/
cards.yaml` says where and when. A run costs four to eight requests.

`values_of` turns a reading's kept parts into its values. It is the only place an answer is
decoded, so a replay decodes exactly as the reader did. It trusts nothing in the reading's
line but the requests and the hashes: an epoch is read out of the request's own filter, and
an account out of its own bytes.
"""

from __future__ import annotations

import base64
import struct
import time
from typing import Any, Callable

from zkpi.cards import Cards
from zkpi.rpc import Answer, Rpc, RpcError, base58, result_of
from zkpi.store import Store

FINAL = {"commitment": "finalized"}
STAKE_HISTORY_ENTRIES = 8


class ReadingError(RuntimeError):
    """An answer does not say what a reading of its kind must say."""


def _account(result: Any, what: str, least: int) -> tuple[int, bytes]:
    try:
        slot = int(result["context"]["slot"])
        data = base64.b64decode(result["value"]["data"][0], validate=True)
    except (KeyError, TypeError, ValueError, IndexError):
        raise ReadingError(f"{what}: the answer holds no account") from None
    if len(data) < least:
        raise ReadingError(f"{what}: the account is {len(data)} bytes, not {least}")
    return slot, data


def _info(result: Any, cards: Cards) -> dict[str, int]:
    try:
        info = {key: int(result[key]) for key in ("absoluteSlot", "epoch", "slotIndex",
                                                   "slotsInEpoch")}
    except (KeyError, TypeError, ValueError):
        raise ReadingError("getEpochInfo: the answer is not an epoch") from None
    if info["slotsInEpoch"] != cards.slots_in_epoch:
        raise ReadingError(
            f"an epoch is {info['slotsInEpoch']} slots, and the cards say {cards.slots_in_epoch}")
    if not 0 <= info["slotIndex"] < info["slotsInEpoch"] <= info["absoluteSlot"] + 1:
        raise ReadingError("getEpochInfo: the slot index is outside its epoch")
    return info


def place(info: dict[str, int], slot: int) -> tuple[int, int]:
    """The epoch a slot is in and its index there, from an epoch reading taken beside it."""
    first = info["absoluteSlot"] - info["slotIndex"]
    epochs, index = divmod(slot - first, info["slotsInEpoch"])
    return info["epoch"] + epochs, index


def _asks(part: dict[str, Any], method: str, what: str) -> list[Any]:
    request = part.get("request") or {}
    if request.get("method") != method or not isinstance(request.get("params"), list):
        raise ReadingError(f"{what}: its request is not {method}")
    return request["params"]


def _asked_account(part: dict[str, Any], address: str, what: str) -> None:
    params = _asks(part, "getAccountInfo", what)
    if not params or params[0] != address:
        raise ReadingError(f"{what}: the request is not for {address}")
    if len(params) < 2 or params[1].get("commitment") != "finalized":
        raise ReadingError(f"{what}: the request is not for a finalized slot")


def _tips_filter(cards: Cards, epoch: int, rooted: bool) -> list[dict[str, Any]]:
    rules = cards.readings["tips"]
    offset = rules["epoch_offset_with_root"] if rooted else rules["epoch_offset_without_root"]
    return [
        {"memcmp": {"offset": offset, "bytes": base58(struct.pack("<Q", epoch))}},
        {"memcmp": {"offset": rules["root_flag_offset"],
                    "bytes": base58(b"\x01" if rooted else b"\x00")}},
    ]


def _tips_request(cards: Cards, epoch: int, rooted: bool) -> list[Any]:
    rules = cards.readings["tips"]
    piece = {"offset": rules["claim_offset"], "length": 8} if rooted else \
        {"offset": 0, "length": 0}
    return [rules["program"], {**FINAL, "encoding": "base64", "withContext": True,
                               "dataSlice": piece,
                               "filters": _tips_filter(cards, epoch, rooted)}]


def values_of(kind: str, epoch: int, parts: list[dict[str, Any]], raws: list[bytes],
              cards: Cards) -> dict[str, Any]:
    """What a reading says, from its requests and raw answers alone. `epoch` is the epoch
    the reading's line names, and it is checked against the answers, never believed."""
    if len(parts) != len(raws):
        raise ReadingError(f"{kind}: a part has no answer")
    results = [result_of(part["request"]["method"], raw) for part, raw in zip(parts, raws)]
    readings = cards.readings

    if kind == "supply":
        if len(parts) != 2:
            raise ReadingError("supply: a reading is an epoch and a supply")
        _asks(parts[0], "getEpochInfo", "supply")
        params = _asks(parts[1], "getSupply", "supply")
        if not params or params[0].get("commitment") != "finalized":
            raise ReadingError("supply: the request is not for a finalized slot")
        info = _info(results[0], cards)
        try:
            slot = int(results[1]["context"]["slot"])
            total = int(results[1]["value"]["total"])
        except (KeyError, TypeError, ValueError):
            raise ReadingError("supply: the answer holds no total") from None
        if total <= 0:
            raise ReadingError("supply: the total is not above zero")
        in_epoch, index = place(info, slot)
        if in_epoch != epoch:
            raise ReadingError(f"supply: the reading is of epoch {in_epoch}, not {epoch}")
        return {"slot": slot, "slot_index": index, "total": total}

    if kind == "clock":
        if len(parts) != 1:
            raise ReadingError("clock: a reading is one account")
        _asked_account(parts[0], readings["clock"]["account"], "clock")
        slot, data = _account(results[0], "clock", 40)
        at_slot, started, in_epoch, _, now = struct.unpack_from("<QqQQq", data, 0)
        if in_epoch != epoch:
            raise ReadingError(f"clock: the reading is of epoch {in_epoch}, not {epoch}")
        if started <= 0 or now < started:
            raise ReadingError("clock: the epoch's start is not a time before now")
        return {"slot": at_slot, "epoch_start_timestamp": started, "unix_timestamp": now}

    if kind == "epoch_rewards":
        if len(parts) != 2:
            raise ReadingError("epoch_rewards: a reading is an epoch and an account")
        _asks(parts[0], "getEpochInfo", "epoch_rewards")
        _asked_account(parts[1], readings["epoch_rewards"]["account"], "epoch_rewards")
        info = _info(results[0], cards)
        slot, data = _account(results[1], "epoch_rewards", 81)
        taken_in, index = place(info, slot)
        if taken_in != epoch + 1:
            raise ReadingError(
                f"epoch_rewards: read in epoch {taken_in}, which pays epoch {taken_in - 1}, "
                f"not {epoch}")
        if index < readings["epoch_rewards"]["from_slot_index"]:
            raise ReadingError("epoch_rewards: read before the epoch's rewards were set")
        starting, partitions = struct.unpack_from("<QQ", data, 0)
        total, distributed = struct.unpack_from("<QQ", data, 64)
        if total <= 0 or distributed > total:
            raise ReadingError("epoch_rewards: the total is not above zero and what was paid")
        return {"slot": slot, "slot_index": index, "total_rewards": total,
                "distributed_rewards": distributed, "active": bool(data[80]),
                "num_partitions": partitions, "distribution_starting_block_height": starting}

    if kind == "stake_history":
        if len(parts) != 1:
            raise ReadingError("stake_history: a reading is one account")
        _asked_account(parts[0], readings["stake_history"]["account"], "stake_history")
        slot, data = _account(results[0], "stake_history", 8 + 32)
        (count,) = struct.unpack_from("<Q", data, 0)
        held = min(count, (len(data) - 8) // 32)
        entries = []
        for number in range(held):
            of_epoch, effective, activating, deactivating = struct.unpack_from(
                "<QQQQ", data, 8 + 32 * number)
            entries.append({"epoch": of_epoch, "effective": effective,
                            "activating": activating, "deactivating": deactivating})
        if not entries or entries[0]["epoch"] != epoch:
            raise ReadingError(f"stake_history: its newest entry is not epoch {epoch}")
        return {"slot": slot, "entries": entries}

    if kind == "tips":
        if len(parts) != 2:
            raise ReadingError("tips: a reading is the accounts with a root and those without")
        for part, rooted in zip(parts, (True, False)):
            if _asks(part, "getProgramAccounts", "tips") != _tips_request(cards, epoch, rooted):
                raise ReadingError(f"tips: the request is not the card's for epoch {epoch}")
        try:
            slot = int(results[0]["context"]["slot"])
            rooted_accounts = results[0]["value"]
            waiting = results[1]["value"]
            claims = [struct.unpack("<Q", base64.b64decode(account["account"]["data"][0],
                                                           validate=True))[0]
                      for account in rooted_accounts]
            held = sum(int(account["account"]["lamports"]) for account in waiting)
        except (KeyError, TypeError, ValueError, IndexError, struct.error):
            raise ReadingError("tips: the answer is not a list of tip accounts") from None
        keys = [account["pubkey"] for account in rooted_accounts]
        if len(set(keys)) != len(keys):
            raise ReadingError("tips: an account is listed twice")
        return {"slot": slot, "with_root": len(claims), "without_root": len(waiting),
                "sum_lamports": sum(claims), "held_without_root_lamports": held,
                "final": bool(claims) and not waiting}

    raise ReadingError(f"`{kind}` is not a kind of reading")


def _record(store: Store, kind: str, epoch: int, answers: list[Answer], cards: Cards,
            now: float) -> dict[str, Any]:
    parts = [{"request": answer.request, "sha256": answer.sha256} for answer in answers]
    values = values_of(kind, epoch, parts, [answer.raw for answer in answers], cards)
    for answer in answers:
        store.keep(answer)
    reading = {"kind": kind, "epoch": epoch, "parts": parts, "values": values,
               "taken": int(now)}
    store.add(reading)
    return reading


def take(rpc: Rpc, store: Store, cards: Cards,
         clock: Callable[[], float] = time.time) -> list[str]:
    """One run of the reader. Returns what it did, a line for each reading, for the journal.

    It stops before any reading if the RPC is not Solana mainnet."""
    genesis = rpc.ask("getGenesisHash", []).result
    if genesis != cards.chain["genesis"]:
        raise RpcError("the RPC is not the chain the cards name: nothing was read")
    done: list[str] = []
    kept = store.readings()
    readings = cards.readings

    info_answer = rpc.ask("getEpochInfo", [FINAL])
    info = _info(info_answer.result, cards)
    epoch, index = info["epoch"], info["slotIndex"]

    supply = rpc.ask("getSupply", [{**FINAL, "excludeNonCirculatingAccountsList": True}])
    supply_epoch, _ = place(info, supply.slot)
    reading = _record(store, "supply", supply_epoch, [info_answer, supply], cards, clock())
    done.append(f"supply: epoch {supply_epoch}, slot index {reading['values']['slot_index']}")

    clock_answer = rpc.ask("getAccountInfo", [readings["clock"]["account"],
                                              {**FINAL, "encoding": "base64"}])
    _, data = _account(clock_answer.result, "clock", 40)
    clock_epoch = struct.unpack_from("<Q", data, 16)[0]
    _record(store, "clock", clock_epoch, [clock_answer], cards, clock())
    done.append(f"clock: epoch {clock_epoch}")

    ended = epoch - 1
    have_rewards = any(r["kind"] == "epoch_rewards" and r["epoch"] == ended for r in kept)
    if not have_rewards and index >= readings["epoch_rewards"]["from_slot_index"]:
        rewards = rpc.ask("getAccountInfo", [readings["epoch_rewards"]["account"],
                                             {**FINAL, "encoding": "base64"}])
        history = rpc.ask("getAccountInfo", [
            readings["stake_history"]["account"],
            {**FINAL, "encoding": "base64",
             "dataSlice": {"offset": 0, "length": 8 + 32 * STAKE_HISTORY_ENTRIES}}])
        # both are taken in this epoch, or neither is kept: a run that straddles the
        # epoch's end is left for the next run
        if place(info, rewards.slot)[0] == epoch and place(info, history.slot)[0] == epoch:
            _record(store, "epoch_rewards", ended, [info_answer, rewards], cards, clock())
            _record(store, "stake_history", ended, [history], cards, clock())
            done.append(f"epoch_rewards and stake_history: epoch {ended}")

    tips = readings["tips"]
    final = {r["epoch"] for r in kept if r["kind"] == "tips" and r["values"].get("final")}
    for back in range(1, tips["back_epochs"] + 1):
        of_epoch = epoch - back
        if of_epoch < 0 or of_epoch in final:
            continue
        if back == 1 and index < tips["from_slot_index"]:
            continue
        rooted = rpc.ask("getProgramAccounts", _tips_request(cards, of_epoch, True))
        waiting = rpc.ask("getProgramAccounts", _tips_request(cards, of_epoch, False))
        reading = _record(store, "tips", of_epoch, [rooted, waiting], cards, clock())
        state = "final" if reading["values"]["final"] else "not final yet"
        done.append(f"tips: epoch {of_epoch}, {reading['values']['with_root']} accounts, {state}")
    return done
