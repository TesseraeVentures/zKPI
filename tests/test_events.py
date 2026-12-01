"""The event log and replay: what is written is what is read, a broken log is
refused, and a machine replayed over the same file decides the same things."""

import json

import pytest

from zkpi.events import (Action, Event, LogError, LogWriter, canonical, digest, logged_actions,
                         read_log, replay)

T0 = 1_794_300_000_000_000_000


class Requoter:
    """A small machine: asks for a price update when a new price file arrives,
    and pauses a market whose update fails twice running. It keeps time only
    from the events it is given."""

    def __init__(self):
        self.sequence = 0
        self.failures = 0
        self.last_file_ts = None

    def update(self, event: Event) -> list[Action]:
        if event.type == "price.file":
            self.sequence += 1
            self.last_file_ts = event.ts
            return [Action("action.publish_update", {"sequence": self.sequence,
                                                     "issue": event.body["issue"]})]
        if event.type == "chain.update_failed":
            self.failures += 1
            if self.failures == 2:
                return [Action("action.pause_market", {"market": event.body["market"]})]
        if event.type == "chain.update_landed":
            self.failures = 0
        return []


def write_session(path, extra=()):
    with LogWriter(path) as log:
        log.append(T0, "clock.tick", "timer", {})
        log.append(T0 + 5, "price.file", "pricing", {"issue": "2026-11-10", "rows": 310})
        log.append(T0 + 6, "action.publish_update", "maker", {"sequence": 1, "issue": "2026-11-10"})
        log.append(T0 + 9, "chain.update_failed", "chain", {"market": "dallas_tavg", "reason": "x"})
        log.append(T0 + 9, "chain.update_failed", "chain", {"market": "dallas_tavg", "reason": "x"})
        for ts, kind, source, body in extra:
            log.append(ts, kind, source, body)


def test_what_is_written_is_what_is_read(tmp_path):
    path = tmp_path / "logs" / "session.jsonl"
    write_session(path)
    events = list(read_log(path))
    assert [e.seq for e in events] == [0, 1, 2, 3, 4]
    assert events[1] == Event(1, T0 + 5, "price.file", "pricing", {"issue": "2026-11-10", "rows": 310})
    lines = path.read_text().splitlines()
    assert lines[1] == events[1].line() == canonical(json.loads(lines[1]))
    assert lines[0] == '{"body":{},"seq":0,"source":"timer","ts":%d,"type":"clock.tick"}' % T0


def test_a_writer_continues_an_existing_log(tmp_path):
    path = tmp_path / "session.jsonl"
    write_session(path)
    with LogWriter(path, sync=True) as log:
        assert log.next_seq == 5
        event = log.append(T0 + 20, "chain.update_landed", "chain", {"sequence": 1, "slot": 7})
        assert event.seq == 5
        with pytest.raises(LogError, match="before the last event"):
            log.append(T0 + 19, "clock.tick", "timer", {})
    assert len(list(read_log(path))) == 6


def test_bad_events_are_refused_at_the_writer(tmp_path):
    with LogWriter(tmp_path / "x.jsonl") as log:
        for bad in ((T0, "made.up", "timer", {}), (T0, "clock.tick", "", {}),
                    (T0, "clock.tick", "timer", []), (1.5, "clock.tick", "timer", {}),
                    (-1, "clock.tick", "timer", {})):
            with pytest.raises(LogError):
                log.append(*bad)
        for body in ({"x": float("nan")}, {"price": 19.5}, {"levels": [{"size": 1.0}]}):
            with pytest.raises(LogError, match="float"):
                log.append(T0, "clock.tick", "timer", body)
        assert log.next_seq == 0


def test_a_torn_last_line_is_dropped_and_written_over(tmp_path):
    path = tmp_path / "session.jsonl"
    write_session(path)
    with open(path, "a") as handle:
        handle.write('{"seq":5,"ts":')              # a crash in the middle of a write
    assert len(list(read_log(path))) == 5
    with LogWriter(path) as log:
        log.append(T0 + 30, "clock.tick", "timer", {})
    assert [e.seq for e in read_log(path)] == [0, 1, 2, 3, 4, 5]


@pytest.mark.parametrize("damage, message", [
    (lambda lines: lines[:2] + lines[3:], "expected 2"),                      # a missing event
    (lambda lines: lines[:1] + ["not json"] + lines[2:], "not an event"),
    (lambda lines: lines[:3] + [lines[3].replace(str(T0 + 9), str(T0 + 1))] + lines[4:],
     "time goes backwards"),
    (lambda lines: [lines[0].replace("clock.tick", "made.up")] + lines[1:], "unknown event type"),
])
def test_a_damaged_log_is_refused(tmp_path, damage, message):
    path = tmp_path / "session.jsonl"
    write_session(path)
    path.write_text("\n".join(damage(path.read_text().splitlines())) + "\n")
    with pytest.raises(LogError, match=message):
        list(read_log(path))


def test_replay_gives_the_same_decisions_every_time(tmp_path):
    path = tmp_path / "session.jsonl"
    write_session(path)
    first = replay(read_log(path), Requoter())
    second = replay(read_log(path), Requoter())
    assert first == second and digest(first) == digest(second)
    assert [(seq, a.type) for seq, a in first] == [(1, "action.publish_update"),
                                                   (4, "action.pause_market")]
    # the replayed decision matches the action the live run logged
    assert logged_actions(read_log(path))[0] == first[0][1]
    # a different session gives a different fingerprint
    other = tmp_path / "other.jsonl"
    write_session(other, extra=[(T0 + 40, "price.file", "pricing", {"issue": "2026-11-11"})])
    assert digest(replay(read_log(other), Requoter())) != digest(first)


def test_a_machine_cannot_return_something_that_is_not_an_action(tmp_path):
    class Wrong:
        def update(self, event):
            return [Action("clock.tick", {})]

    path = tmp_path / "session.jsonl"
    write_session(path)
    with pytest.raises(LogError, match="unknown action"):
        replay(read_log(path), Wrong())
