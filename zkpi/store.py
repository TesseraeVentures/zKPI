"""Where the reader keeps what it read: every raw answer under its hash, and one line for
each reading.

A reading is a list of parts. A part is one request and the hash of the raw answer to it.
What a reading says (its values) is worked out from its parts alone, so anyone holding the
folder can work every value out again. `zkpi.read.values_of` does that, both when the
reading is taken and when it is replayed.
"""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
from typing import Any

from zkpi.rpc import Answer


class StoreError(RuntimeError):
    """The folder of readings is damaged or was changed by hand."""


class Store:
    def __init__(self, root: Path | str):
        self.root = Path(root)
        self._raw = self.root / "raw"
        self._lines = self.root / "readings.jsonl"

    def keep(self, answer: Answer) -> dict[str, Any]:
        """Write a raw answer under its hash and give the part that names it."""
        self._raw.mkdir(parents=True, exist_ok=True)
        path = self._raw / f"{answer.sha256}.json"
        if not path.exists():
            partial = path.with_name(f"{path.name}.{os.getpid()}.part")
            partial.write_bytes(answer.raw)
            os.replace(partial, path)
        return {"request": answer.request, "sha256": answer.sha256}

    def raw(self, sha256: str) -> bytes:
        """A kept answer, checked against its name."""
        path = self._raw / f"{sha256}.json"
        try:
            data = path.read_bytes()
        except OSError:
            raise StoreError(f"the raw answer {sha256} is not in the store") from None
        if hashlib.sha256(data).hexdigest() != sha256:
            raise StoreError(f"the raw answer {sha256} no longer has that hash")
        return data

    def add(self, reading: dict[str, Any]) -> None:
        self.root.mkdir(parents=True, exist_ok=True)
        line = json.dumps(reading, sort_keys=True, separators=(",", ":"))
        with open(self._lines, "a", encoding="utf-8") as handle:
            handle.write(line + "\n")
            handle.flush()
            os.fsync(handle.fileno())

    def readings(self) -> list[dict[str, Any]]:
        if not self._lines.exists():
            return []
        readings = []
        with open(self._lines, encoding="utf-8") as handle:
            for number, line in enumerate(handle, 1):
                if not line.strip():
                    continue
                try:
                    readings.append(json.loads(line))
                except ValueError:
                    raise StoreError(f"line {number} of the readings is not JSON") from None
        return readings
