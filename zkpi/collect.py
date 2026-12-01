"""What a protocol collects, counted exactly from the chain.

A figure that settles a market is not an estimate. So a measure here is not a sample and not
a difference between two balances: it is the sum over every transaction of the account a
protocol collects into. A transaction states the balance of each account before and after it,
so what one moved is known to the last unit, anyone who reads the same transactions gets the
same sum, and the past can be read back the same way.

`configs/zkpi/cards.yaml` names each measure: the accounts whose transactions are all read
(`listed`), the accounts whose change is added up (`counted`), whether a gain or a loss counts,
in native SOL and in which tokens, and which transactions qualify.

The reader keeps one line for each transaction that counted, and beside them how far it has
read: through which slot, and back to which slot. An epoch has an observation only when every
listed account has been read across the whole of it. Nothing is guessed for a gap.

It asks the RPC for an account's signatures and for a transaction. It holds no key and sends
nothing.
"""

from __future__ import annotations

import json
import os
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from zkpi.cards import CardError, Cards
from zkpi.rpc import Rpc, RpcError

FINAL = "finalized"
PAGE = 1000
# the newest transaction version the reader can read: a newer one stops it, and nothing is
# counted from what it cannot read
VERSION = 1
DIRECTIONS = ("in", "out")


class CollectError(RuntimeError):
    """The transactions cannot be read, or what is kept does not hang together."""


@dataclass(frozen=True)
class Measure:
    id: str
    title: str
    unit: str
    decimals: int
    listed: tuple[str, ...]
    counted: frozenset[str]
    direction: str
    native: bool
    mints: frozenset[str]
    invokes: str | None
    signed_by: frozenset[str]


def measures(cards: Cards) -> dict[str, Measure]:
    """The measures the cards file names, checked."""
    section = cards.collected
    if not section:
        return {}
    names = section.get("mints") or {}
    if not isinstance(names, dict) or not isinstance(section.get("measures"), dict):
        raise CardError("collected: it needs `mints` and `measures`")
    made = {}
    for key, raw in section["measures"].items():
        where = f"collected.{key}"
        if not isinstance(raw, dict):
            raise CardError(f"{where}: not a mapping")
        for name in ("title", "unit", "why"):
            if not isinstance(raw.get(name), str) or not raw[name].strip():
                raise CardError(f"{where}: no {name}")
        decimals = raw.get("decimals")
        if isinstance(decimals, bool) or not isinstance(decimals, int) or not 0 <= decimals <= 12:
            raise CardError(f"{where}: decimals is a whole number from 0 to 12")
        lists = {}
        for name in ("listed", "counted", "signed_by", "mints"):
            value = raw.get(name, [])
            if not isinstance(value, list) or not all(isinstance(item, str) for item in value):
                raise CardError(f"{where}: {name} is a list of names")
            if len(set(value)) != len(value):
                raise CardError(f"{where}: {name} names something twice")
            lists[name] = value
        if not lists["listed"] or not lists["counted"]:
            raise CardError(f"{where}: it needs an account to read and an account to count")
        if raw.get("direction") not in DIRECTIONS:
            raise CardError(f"{where}: direction is in or out")
        if not isinstance(raw.get("native"), bool):
            raise CardError(f"{where}: native is true or false")
        unknown = [name for name in lists["mints"] if name not in names]
        if unknown:
            raise CardError(f"{where}: no mint is called {unknown[0]}")
        if not raw["native"] and not lists["mints"]:
            raise CardError(f"{where}: it counts neither SOL nor a token")
        invokes = raw.get("invokes")
        if invokes is not None and not isinstance(invokes, str):
            raise CardError(f"{where}: invokes is a program's address")
        made[key] = Measure(
            id=key, title=raw["title"].strip(), unit=raw["unit"], decimals=decimals,
            listed=tuple(lists["listed"]), counted=frozenset(lists["counted"]),
            direction=raw["direction"], native=raw["native"],
            mints=frozenset(str(names[name]) for name in lists["mints"]), invokes=invokes,
            signed_by=frozenset(lists["signed_by"]))
    return made


# ─── what one transaction moved ──────────────────────────────────────────────

def keys_of(transaction: dict[str, Any]) -> list[str]:
    """Every account of a transaction, in the order its balances are stated in: the message's
    own keys, then the ones it loaded from tables, writable first."""
    try:
        message = transaction["transaction"]["message"]
        loaded = transaction["meta"].get("loadedAddresses") or {}
        keys = (list(message["accountKeys"]) + list(loaded.get("writable") or [])
                + list(loaded.get("readonly") or []))
    except (KeyError, TypeError, AttributeError):
        raise CollectError("a transaction does not state its accounts") from None
    if not all(isinstance(key, str) for key in keys):
        raise CollectError("a transaction's accounts are not addresses")
    return keys


def _token_amounts(entries: Any) -> dict[int, tuple[str, str | None, int]]:
    made = {}
    for entry in entries or []:
        try:
            made[int(entry["accountIndex"])] = (
                str(entry["mint"]), entry.get("owner"), int(entry["uiTokenAmount"]["amount"]))
        except (KeyError, TypeError, ValueError):
            raise CollectError("a transaction's token balances cannot be read") from None
    return made


def amount(transaction: dict[str, Any], measure: Measure) -> int:
    """What one transaction counts for a measure, in the asset's smallest unit. Nothing for a
    transaction that failed, that the measure's filters leave out, or that moved the counted
    accounts the other way."""
    meta = transaction.get("meta")
    if not isinstance(meta, dict):
        raise CollectError("a transaction has no record of what it did")
    if meta.get("err") is not None:
        return 0
    keys = keys_of(transaction)
    message = transaction["transaction"]["message"]
    try:
        signers = set(keys[:int(message["header"]["numRequiredSignatures"])])
        programs = {keys[int(instruction["programIdIndex"])]
                    for instruction in message["instructions"]}
        before, after = meta["preBalances"], meta["postBalances"]
    except (KeyError, TypeError, ValueError, IndexError):
        raise CollectError("a transaction's message cannot be read") from None
    if len(before) != len(keys) or len(after) != len(keys):
        raise CollectError("a transaction states a balance for other accounts than it names")
    if measure.signed_by and not signers & measure.signed_by:
        return 0
    if measure.invokes is not None and measure.invokes not in programs:
        return 0
    sign = 1 if measure.direction == "in" else -1
    total = 0
    if measure.native:
        for at, key in enumerate(keys):
            if key in measure.counted:
                change = sign * (int(after[at]) - int(before[at]))
                if change > 0:
                    total += change
    if measure.mints:
        was, now = _token_amounts(meta.get("preTokenBalances")), _token_amounts(
            meta.get("postTokenBalances"))
        for at in sorted(set(was) | set(now)):
            mint, owner, _ = now.get(at) or was[at]
            if mint not in measure.mints or at >= len(keys):
                continue
            if owner not in measure.counted and keys[at] not in measure.counted:
                continue
            change = sign * (now.get(at, (mint, owner, 0))[2] - was.get(at, (mint, owner, 0))[2])
            if change > 0:
                total += change
    return total


# ─── what is kept ────────────────────────────────────────────────────────────

class Kept:
    """One measure's folder: a line for each transaction that counted, and how far each listed
    account has been read."""

    def __init__(self, root: Path | str, measure: Measure):
        self.measure = measure
        self.root = Path(root) / measure.id
        self._rows = self.root / "counted.jsonl"
        self._marks = self.root / "read.json"

    def rows(self) -> dict[str, dict[str, Any]]:
        """The counted transactions by signature. A transaction that names two listed
        accounts is kept once."""
        made: dict[str, dict[str, Any]] = {}
        if self._rows.exists():
            with open(self._rows, encoding="utf-8") as handle:
                for number, line in enumerate(handle, 1):
                    if not line.strip():
                        continue
                    try:
                        row = json.loads(line)
                        made[str(row["signature"])] = {
                            "signature": str(row["signature"]), "slot": int(row["slot"]),
                            "time": row.get("time"), "amount": int(row["amount"])}
                    except (ValueError, KeyError, TypeError):
                        raise CollectError(
                            f"{self._rows}: line {number} is not a counted transaction") from None
        return made

    def add(self, rows: list[dict[str, Any]]) -> None:
        if not rows:
            return
        self.root.mkdir(parents=True, exist_ok=True)
        with open(self._rows, "a", encoding="utf-8") as handle:
            for row in rows:
                handle.write(json.dumps(row, sort_keys=True, separators=(",", ":")) + "\n")
            handle.flush()
            os.fsync(handle.fileno())

    def marks(self) -> dict[str, dict[str, Any]]:
        """For each listed account: the newest and the oldest signature read, the slot it is
        read through, and the slot it is read back to."""
        if not self._marks.exists():
            return {}
        try:
            made = json.loads(self._marks.read_bytes())
        except ValueError:
            raise CollectError(f"{self._marks} is not JSON") from None
        if not isinstance(made, dict):
            raise CollectError(f"{self._marks} is not a mapping of account to marks")
        return made

    def mark(self, account: str, **changed: Any) -> None:
        marks = self.marks()
        marks[account] = {**marks.get(account, {}), **changed}
        self.root.mkdir(parents=True, exist_ok=True)
        partial = self._marks.with_name(f"{self._marks.name}.{os.getpid()}.part")
        partial.write_bytes((json.dumps(marks, indent=1, sort_keys=True) + "\n").encode())
        os.replace(partial, self._marks)


# ─── reading ─────────────────────────────────────────────────────────────────

def _signatures(rpc: Rpc, account: str, before: str | None, until: str | None
                ) -> list[dict[str, Any]]:
    options: dict[str, Any] = {"commitment": FINAL, "limit": PAGE}
    if before is not None:
        options["before"] = before
    if until is not None:
        options["until"] = until
    rows = rpc.ask("getSignaturesForAddress", [account, options]).result
    if not isinstance(rows, list):
        raise CollectError("getSignaturesForAddress: the answer is not a list")
    for row in rows:
        if (not isinstance(row, dict) or not isinstance(row.get("signature"), str)
                or isinstance(row.get("slot"), bool) or not isinstance(row.get("slot"), int)):
            raise CollectError("getSignaturesForAddress: a row names no signature or no slot")
    if any(rows[at]["slot"] < rows[at + 1]["slot"] for at in range(len(rows) - 1)):
        raise CollectError("getSignaturesForAddress: the rows are not newest first")
    return rows


def _counted(rpc: Rpc, row: dict[str, Any], measure: Measure) -> dict[str, Any] | None:
    """A signature's line, if its transaction counts. A transaction that failed is not
    asked for: the list already says so, and a failed transaction moved nothing but its fee."""
    if row.get("err") is not None:
        return None
    transaction = rpc.ask("getTransaction", [row["signature"], {
        "commitment": FINAL, "encoding": "json", "maxSupportedTransactionVersion": VERSION}]).result
    if transaction is None:
        raise CollectError(f"the RPC no longer keeps transaction {row['signature']}")
    if not isinstance(transaction, dict) or transaction.get("slot") != row["slot"]:
        raise CollectError(f"transaction {row['signature']} is not of the slot its list gave")
    moved = amount(transaction, measure)
    if moved <= 0:
        return None
    return {"signature": row["signature"], "slot": row["slot"],
            "time": transaction.get("blockTime"), "amount": moved}


def _keep(rpc: Rpc, kept: Kept, rows: list[dict[str, Any]]) -> int:
    """Read the transactions of `rows` that are not kept yet, and keep the ones that count.
    They are written every few dozen, so a run that stops loses little of what it read."""
    have = kept.rows()
    made: list[dict[str, Any]] = []
    counted = 0
    for row in rows:
        if row["signature"] in have:
            continue
        line = _counted(rpc, row, kept.measure)
        if line is not None:
            made.append(line)
        if len(made) >= 50:
            kept.add(made)
            counted += len(made)
            made = []
    kept.add(made)
    return counted + len(made)


def forward(rpc: Rpc, kept: Kept, account: str, final_slot: int, floor_slot: int) -> int:
    """Read `account`'s transactions newer than the newest one kept, up to `final_slot`, which
    the caller asked the RPC for before this. On a first run it reads back to `floor_slot`.
    Returns how many transactions counted."""
    until = kept.marks().get(account, {}).get("newest")
    pages: list[dict[str, Any]] = []
    before = None
    reached = False
    while True:
        rows = _signatures(rpc, account, before, until)
        fresh = [row for row in rows if row["slot"] <= final_slot]
        if until is None:
            reached = any(row["slot"] < floor_slot for row in fresh)
            fresh = [row for row in fresh if row["slot"] >= floor_slot]
        pages += fresh
        if len(rows) < PAGE or reached:
            break
        before = rows[-1]["signature"]
    counted = _keep(rpc, kept, list(reversed(pages)))            # oldest first
    changed: dict[str, Any] = {"through_slot": final_slot}
    if pages:
        changed["newest"] = pages[0]["signature"]
    if until is None:
        # A first run: read back to the floor. Where the list ends above the floor, the
        # account is read back to the slot after its oldest transaction and no further:
        # a list that ends may be the account's beginning or the end of what this RPC
        # keeps, and an epoch is never called read on a guess.
        changed["back_to_slot"] = (floor_slot if reached else
                                   pages[-1]["slot"] + 1 if pages else final_slot + 1)
        if pages:
            changed["oldest"] = pages[-1]["signature"]
    kept.mark(account, **changed)
    return counted


def back(rpc: Rpc, kept: Kept, account: str, floor_slot: int) -> int:
    """Read `account`'s transactions older than what is kept, back to `floor_slot`. It marks
    its place after each page, so a long read can be stopped and taken up again."""
    marks = kept.marks().get(account, {})
    if "back_to_slot" not in marks:
        raise CollectError(f"{account} has not been read yet: read it forward first")
    counted = 0
    before = marks.get("oldest")
    while marks["back_to_slot"] > floor_slot:
        rows = _signatures(rpc, account, before, None)
        inside = [row for row in rows if floor_slot <= row["slot"] < marks["back_to_slot"]]
        counted += _keep(rpc, kept, inside)
        passed = any(row["slot"] < floor_slot for row in rows)
        if passed or len(rows) < PAGE:
            # The floor is passed, or the list has ended above it. A list that ends may
            # be the account's beginning or the end of what this RPC keeps, so the
            # account is then read back to the slot after its oldest transaction only.
            reached = floor_slot if passed else (
                min(marks["back_to_slot"], inside[-1]["slot"] + 1) if inside
                else marks["back_to_slot"])
            marks = {**marks, "back_to_slot": reached}
            if inside:
                marks["oldest"] = inside[-1]["signature"]
            kept.mark(account, **marks)
            break
        before = rows[-1]["signature"]
        # every transaction of the page's last slot may not be on this page, so the account
        # is read back only to the slot after it
        marks = {**marks, "oldest": before,
                 "back_to_slot": min(marks["back_to_slot"], rows[-1]["slot"] + 1)}
        kept.mark(account, **marks)
    return counted


def final_slot(rpc: Rpc) -> int:
    info = rpc.ask("getEpochInfo", [{"commitment": FINAL}]).result
    try:
        return int(info["absoluteSlot"])
    except (KeyError, TypeError, ValueError):
        raise CollectError("getEpochInfo: the answer names no slot") from None


def take(rpc: Rpc, folder: Path | str, cards: Cards, floor_epoch: int,
         only: str | None = None) -> list[str]:
    """One run: every measure read forward to the chain's final slot, and back to the first
    slot of `floor_epoch` where it is not read that far yet. Returns a line for each measure."""
    if rpc.ask("getGenesisHash", []).result != cards.chain["genesis"]:
        raise RpcError("the RPC is not the chain the cards name: nothing was read")
    floor_slot = floor_epoch * cards.slots_in_epoch
    done = []
    for key, measure in measures(cards).items():
        if only is not None and key != only:
            continue
        kept = Kept(folder, measure)
        counted = 0
        for account in measure.listed:
            counted += forward(rpc, kept, account, final_slot(rpc), floor_slot)
            if kept.marks()[account]["back_to_slot"] > floor_slot:
                counted += back(rpc, kept, account, floor_slot)
        done.append(f"{key}: {counted} more transactions counted, {len(kept.rows())} kept")
    return done


# ─── an epoch's observation ──────────────────────────────────────────────────

def epochs(kept: Kept, slots_in_epoch: int) -> dict[int, dict[str, Any]]:
    """Each wholly read epoch's observation: the sum of its counted transactions in the
    asset's smallest unit, the same in millionths of the unit rounded down, and how many
    transactions made it. An epoch that is not wholly read is not there."""
    marks = kept.marks()
    listed = [marks.get(account) for account in kept.measure.listed]
    if any(mark is None or "through_slot" not in mark or "back_to_slot" not in mark
           for mark in listed):
        return {}
    first = max(-(-mark["back_to_slot"] // slots_in_epoch) for mark in listed)
    last = min((mark["through_slot"] + 1) // slots_in_epoch for mark in listed) - 1
    sums = {epoch: [0, 0] for epoch in range(first, last + 1)}
    for row in kept.rows().values():
        epoch = row["slot"] // slots_in_epoch
        if epoch in sums:
            sums[epoch][0] += row["amount"]
            sums[epoch][1] += 1
    scale = 10 ** kept.measure.decimals
    return {epoch: {"raw": raw, "value": raw * 1_000_000 // scale, "transactions": count}
            for epoch, (raw, count) in sums.items()}
