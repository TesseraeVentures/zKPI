"""Working every published value out again from what was kept.

A replay trusts only the raw answers and their hashes. It decodes each reading again,
builds the observations and the indices again, and says every place where the result is not
what was published. No difference means the published file is exactly what the kept inputs
and this code give.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

from zkpi import history, index, observe
from zkpi.cards import Cards
from zkpi.read import ReadingError, values_of
from zkpi.rpc import RpcError
from zkpi.store import Store, StoreError


def check_readings(store: Store, cards: Cards) -> list[str]:
    """Every reading whose kept values are not what its raw answers say."""
    wrong = []
    for number, reading in enumerate(store.readings(), 1):
        name = f"reading {number} ({reading.get('kind')}, epoch {reading.get('epoch')})"
        try:
            raws = [store.raw(part["sha256"]) for part in reading["parts"]]
            values = values_of(reading["kind"], reading["epoch"], reading["parts"], raws, cards)
        except (StoreError, ReadingError, RpcError, KeyError, TypeError) as error:
            wrong.append(f"{name}: {error}")
            continue
        if values != reading.get("values"):
            wrong.append(f"{name}: its values are not what its raw answers say")
    return wrong


def rebuild(store: Store, history_folder: Path | str | None, cards: Cards,
            collected_folder: Path | str | None = None) -> dict[str, Any]:
    """The published document, from the store, the kept history and what each protocol
    was counted to have collected."""
    past = history.observations(history_folder) if history_folder else {}
    chain = {**observe.from_readings(store.readings(), cards),
             **observe.collected(collected_folder, cards)}
    return index.document(observe.merged(chain, past), cards)


def differences(store: Store, history_folder: Path | str | None, cards: Cards,
                published: bytes, collected_folder: Path | str | None = None) -> list[str]:
    """Every way the published file is not what a replay gives. Empty when it replays."""
    wrong = check_readings(store, cards)
    try:
        was = json.loads(published)
    except ValueError:
        return wrong + ["the published file is not JSON"]
    now = rebuild(store, history_folder, cards, collected_folder)
    if index.dump(now) == published:
        return wrong
    for key in sorted(set(was) | set(now)):
        if key == "indices":
            continue
        if was.get(key) != now.get(key):
            wrong.append(f"{key}: published {was.get(key)!r}, replayed {now.get(key)!r}")
    for card_id in sorted(set(was.get("indices", {})) | set(now["indices"])):
        old = was.get("indices", {}).get(card_id)
        new = now["indices"].get(card_id)
        if old is None or new is None:
            wrong.append(f"{card_id}: in only one of the two")
            continue
        for key in sorted(set(old) | set(new)):
            if key != "rows" and old.get(key) != new.get(key):
                wrong.append(f"{card_id} {key}: published {old.get(key)!r}, "
                             f"replayed {new.get(key)!r}")
        old_rows = {row["epoch"]: row for row in old.get("rows", [])}
        new_rows = {row["epoch"]: row for row in new.get("rows", [])}
        for epoch in sorted(set(old_rows) | set(new_rows)):
            if old_rows.get(epoch) != new_rows.get(epoch):
                wrong.append(f"{card_id} epoch {epoch}: published "
                             f"{(old_rows.get(epoch) or {}).get('index')!r}, replayed "
                             f"{(new_rows.get(epoch) or {}).get('index')!r}")
    if not wrong:
        wrong.append("the published file's bytes differ from the replay's")
    return wrong
