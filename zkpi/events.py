"""The event log the house maker runs on, and replay.

Everything the maker sees and everything it decides is one line in an
append-only file: a forecast run arriving, a settlement day being published, a
fill, a tick of the clock, and each action the maker takes, written before it is
carried out. The maker's logic is a state machine that reads events and returns
actions. It never reads the system clock, the network or a random source
directly, so running it again over the same file gives the same actions.

That is what makes the maker testable. A bug seen live is reproduced by
replaying the file, and a change to the logic is checked by replaying old files
and comparing the actions.

The file is JSON Lines. Each line is one event:

    {"seq": 12, "ts": 1794300000000000000, "type": "clock.tick", "source": "timer", "body": {...}}

- `seq` counts up by one from zero with no gaps.
- `ts` is when the event happened, in nanoseconds since 1970 UTC, as an integer.
  It never goes backwards.
- `type` is one of `EVENT_TYPES`. `source` says what produced it.
- `body` is a JSON object. Its fields per type are set out in
  `docs/maker_stack_spec.md`.

Lines are written in a canonical form (sorted keys, no spaces), so the same
event always gives the same bytes. A body holds no floating point number at any
depth: a count is an integer and a price or size is a decimal string. Two
languages print a float differently, and the maker's machines are written in
Rust while the model that feeds them is in Python, so both must write the same
bytes for the same event.
"""

from __future__ import annotations

import fcntl
import hashlib
import json
import os
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Iterable, Iterator, Protocol

EVENT_TYPES = frozenset({
    # the world
    "clock.tick",            # the timer: lets the machine act when nothing else happens
    "forecast.run",          # a forecast model run became available
    "obs.hour",              # an hour of observed weather arrived
    "record.day",            # a settlement record published a day
    "price.file",            # the pricing step wrote a new curve
    # the chain
    "chain.slot",            # a new slot, with who leads it
    "chain.fill",            # a trade against the house
    "chain.update_landed",   # the house's price update is on chain
    "chain.update_failed",   # it did not land, with the reason
    "paper.fill",            # a simulated trade from the demo
    # what the maker decided, logged before it is carried out
    "action.publish_update",
    "action.hedge",
    "action.pause_market",
    "action.resume_market",
})
ACTION_PREFIX = "action."


class LogError(ValueError):
    """The log breaks one of its own rules."""


@dataclass(frozen=True)
class Event:
    seq: int
    ts: int
    type: str
    source: str
    body: dict[str, Any]

    def line(self) -> str:
        return canonical({"seq": self.seq, "ts": self.ts, "type": self.type,
                          "source": self.source, "body": self.body})


@dataclass(frozen=True)
class Action:
    """Something the machine wants done. `type` starts with `action.`."""
    type: str
    body: dict[str, Any]


class Machine(Protocol):
    def update(self, event: Event) -> list[Action]:
        """Take one event, change state, and return the actions to carry out."""


def canonical(value: Any) -> str:
    """One fixed text for a JSON value: sorted keys, no spaces, no NaN."""
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False,
                      allow_nan=False)


def _no_floats(value: Any, where: str) -> None:
    if isinstance(value, float):
        raise LogError(f"{where}: a float in the body. Write a count as an integer and a "
                       "price or size as a decimal string.")
    if isinstance(value, dict):
        for key, item in value.items():
            if not isinstance(key, str):
                raise LogError(f"{where}: a key that is not text")
            _no_floats(item, where)
    elif isinstance(value, (list, tuple)):
        for item in value:
            _no_floats(item, where)


def _check(seq: int, ts: int, kind: str, source: str, body: Any) -> None:
    if kind not in EVENT_TYPES:
        raise LogError(f"unknown event type: {kind}")
    if not isinstance(body, dict):
        raise LogError(f"{kind}: the body must be an object")
    _no_floats(body, kind)
    if isinstance(ts, bool) or not isinstance(ts, int) or ts < 0:
        raise LogError(f"{kind}: ts must be a whole number of nanoseconds")
    if not source:
        raise LogError(f"{kind}: the source is empty")
    if seq < 0:
        raise LogError("seq cannot be negative")


class LogWriter:
    """Appends events to a log file, continuing an existing file where it ends.

    One writer per file. `sync=True` flushes each event to the disk before
    returning, which is what the live maker wants for actions."""

    def __init__(self, path: Path, sync: bool = False):
        self.path = Path(path)
        self.sync = sync
        self.next_seq = 0
        self.last_ts = 0
        if self.path.exists():
            for event in read_log(self.path):
                self.next_seq, self.last_ts = event.seq + 1, event.ts
            _drop_torn_tail(self.path)
        else:
            self.path.parent.mkdir(parents=True, exist_ok=True)
        self._handle = open(self.path, "a", encoding="utf-8")

    def append(self, ts: int, kind: str, source: str, body: dict[str, Any]) -> Event:
        _check(self.next_seq, ts, kind, source, body)
        if ts < self.last_ts:
            raise LogError(f"{kind}: ts {ts} is before the last event's {self.last_ts}")
        event = Event(self.next_seq, ts, kind, source, body)
        self._handle.write(event.line() + "\n")
        self._handle.flush()
        if self.sync:
            os.fsync(self._handle.fileno())
        self.next_seq, self.last_ts = event.seq + 1, ts
        return event

    def close(self) -> None:
        self._handle.close()

    def __enter__(self) -> "LogWriter":
        return self

    def __exit__(self, *_: Any) -> None:
        self.close()


LOCK_FILE = ".log.lock"


@contextmanager
def exclusive_writer(path: Path) -> Iterator[LogWriter]:
    """A writer for a log that more than one process appends to.

    A log has one writer at a time. The pricing step and the watcher of forecast
    runs both append to the same folder, from separate processes, so each opens
    the log only while it holds the folder's lock: the next `seq` is read and the
    event written with nobody else in between. Every event is flushed to the disk.
    A reader needs no lock: a half-written last line is left out by `read_log`."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path.parent / LOCK_FILE, "a", encoding="utf-8") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        try:
            with LogWriter(path, sync=True) as writer:
                yield writer
        finally:
            fcntl.flock(lock, fcntl.LOCK_UN)


def _drop_torn_tail(path: Path) -> None:
    """Cut off a last line with no line ending: a write that a crash interrupted."""
    data = path.read_bytes()
    if data and not data.endswith(b"\n"):
        keep = data.rfind(b"\n") + 1
        with open(path, "r+b") as handle:
            handle.truncate(keep)


def read_log(path: Path) -> Iterator[Event]:
    """Every event in the file, in order, checked against the log's rules.

    A last line with no line ending is a write that a crash interrupted, and is
    left out. Any other broken line is an error: the log is not to be trusted
    past it."""
    expected, last_ts = 0, 0
    with open(path, "rb") as handle:
        for number, raw in enumerate(handle, start=1):
            if not raw.endswith(b"\n"):
                return
            try:
                item = json.loads(raw)
                seq, ts, kind = item["seq"], item["ts"], item["type"]
                source, body = item["source"], item["body"]
            except (ValueError, KeyError, TypeError) as error:
                raise LogError(f"{path} line {number}: not an event ({error})") from error
            _check(seq, ts, kind, source, body)
            if seq != expected:
                raise LogError(f"{path} line {number}: seq {seq}, expected {expected}")
            if ts < last_ts:
                raise LogError(f"{path} line {number}: time goes backwards")
            expected, last_ts = seq + 1, ts
            yield Event(seq, ts, kind, source, body)


def replay(events: Iterable[Event], machine: Machine) -> list[tuple[int, Action]]:
    """Run a machine over events and collect what it decides.

    Actions already in the log are passed to the machine like any other event,
    so it can track what it has asked for, and are not carried out again. The
    result pairs each action with the `seq` of the event that caused it."""
    decided: list[tuple[int, Action]] = []
    for event in events:
        for action in machine.update(event):
            if not action.type.startswith(ACTION_PREFIX) or action.type not in EVENT_TYPES:
                raise LogError(f"a machine returned an unknown action: {action.type}")
            decided.append((event.seq, action))
    return decided


def digest(decided: Iterable[tuple[int, Action]]) -> str:
    """A fingerprint of a run's decisions. Two runs agree exactly when these match."""
    h = hashlib.sha256()
    for seq, action in decided:
        h.update(canonical([seq, action.type, action.body]).encode("utf-8"))
        h.update(b"\n")
    return h.hexdigest()


def logged_actions(events: Iterable[Event]) -> list[Action]:
    """The actions a live run wrote to its log, in order."""
    return [Action(e.type, e.body) for e in events if e.type.startswith(ACTION_PREFIX)]
