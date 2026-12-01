"""What the zKPI tests share: the answers recorded from Solana mainnet on 28 November 2026,
and cards with a setting changed.

`fixtures/zkpi/store` is the reader's own store after its first run that day (epoch 1099,
slot index 320,334), with the tips of epoch 1098 only. `fixtures/zkpi/supply_pair` is two
supply answers taken 95 slots apart an hour earlier, with the epoch answer taken beside
them. `fixtures/zkpi/trillium` is Trillium's answer for epoch 1098 (CC BY 4.0, "Fueled By
Trillium | Solana").
"""

from __future__ import annotations

import copy
import json
from pathlib import Path
from typing import Any

import yaml

from zkpi import cards as cards_module
from zkpi.rpc import Rpc
from zkpi.store import Store

FIXTURES = Path(__file__).parent / "fixtures" / "zkpi"
RECORDED = FIXTURES / "store"
GENESIS = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d"


def cards_with(change=None) -> cards_module.Cards:
    """The repository's cards, after `change` has edited the parsed file."""
    with open(cards_module.DEFAULT, encoding="utf-8") as handle:
        document = yaml.safe_load(handle)
    if change is not None:
        change(document)
    return cards_module.parse(document)


def one_epoch_back() -> cards_module.Cards:
    """Cards that ask for the tips of the last ended epoch only, as the fixture holds."""
    def change(document):
        document["readings"]["tips"]["back_epochs"] = 1
    return cards_with(change)


def answer(result: Any) -> bytes:
    return json.dumps({"jsonrpc": "2.0", "id": 1, "result": result}).encode()


class Recorded:
    """A transport that gives back the answers kept in a store, by their requests. A
    request it has no answer for fails the test."""

    def __init__(self, store: Store, genesis: str = GENESIS):
        self.answers: dict[str, bytes] = {
            self._key({"method": "getGenesisHash", "params": []}): answer(genesis)}
        for reading in store.readings():
            for part in reading["parts"]:
                self.answers[self._key(part["request"])] = store.raw(part["sha256"])
        self.asked: list[str] = []

    @staticmethod
    def _key(request: dict[str, Any]) -> str:
        return json.dumps({"method": request["method"], "params": request["params"]},
                          sort_keys=True)

    def post(self, body: bytes) -> bytes:
        request = json.loads(body)
        self.asked.append(request["method"])
        key = self._key(request)
        if key not in self.answers:
            raise AssertionError(f"the reader asked something that was not recorded: {key}")
        return self.answers[key]


class Scripted:
    """A transport that answers each method from a function of its params."""

    def __init__(self, answers: dict[str, Any]):
        self.answers = answers
        self.asked: list[tuple[str, Any]] = []

    def post(self, body: bytes) -> bytes:
        request = json.loads(body)
        self.asked.append((request["method"], request["params"]))
        made = self.answers[request["method"]]
        return answer(made(request["params"]) if callable(made) else made)


def quiet(transport) -> Rpc:
    """An RPC client that does not wait between requests."""
    return Rpc(transport, pause_seconds=0, sleep=lambda seconds: None)


def copy_of(store: Store, to: Path) -> Store:
    """A copy of a store a test may damage."""
    import shutil

    shutil.copytree(store.root, to)
    return Store(to)


def deep(value):
    return copy.deepcopy(value)
