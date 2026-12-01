"""The fixture logs that any implementation of the event log must agree on.

The maker's machines are written in Rust and the model that feeds them in
Python. Both read and write the same log, so both are checked against the same
files: `tests/fixtures/events/`. This test builds those files from
`wat/events.py` and fails if the files in the repository differ, so the fixtures
cannot drift from the reference."""

import json
from pathlib import Path

import pytest

from zkpi.events import Action, LogError, LogWriter, canonical, digest, read_log

FIXTURES = Path(__file__).parent / "fixtures" / "events"
T0 = 1_794_300_000_000_000_000
SECOND = 1_000_000_000

SESSION = [
    (0, "clock.tick", "timer", {}),
    (1, "forecast.run", "feed", {"model": "ecmwf_ifs025", "run": "2026-11-10T00:00:00Z",
                                 "path": "runs/ecmwf_ifs025/2026111000.csv.gz",
                                 "sha256": "0" * 64}),
    (2, "price.file", "pricing", {"issue": "2026-11-10", "rows": 310,
                                  "path": "reports/fair_values.json", "sha256": "1" * 64}),
    (2, "action.publish_update", "maker", {"sequence": 1, "issue": "2026-11-10",
                                           "markets": "all", "bundle": True,
                                           "tip_lamports": 10000}),
    (3, "chain.slot", "chain", {"slot": 301000001, "bundles": True}),
    (3, "chain.update_landed", "chain", {"sequence": 1, "slot": 301000001}),
    (4, "chain.fill", "chain", {"market": "dallas_tavg", "tenor": "1M", "side": "buy",
                                "lots": "2.000", "price": "13.712345",
                                "trader": "9f2c4e1ab07d3356", "slot": 301000002,
                                "sequence": 1, "priority": False}),
    (5, "paper.fill", "demo", {"market": "ercot_west_wind3", "tenor": "1W", "side": "sell",
                               "lots": "1.000", "price": "371.250000",
                               "trader": "00aa11bb22cc33dd", "sequence": 1}),
    (6, "record.day", "feed", {"record": "fast", "market": "dallas", "date": "2026-11-09",
                               "path": "data/raw/fast_dallas.csv.gz", "sha256": "2" * 64}),
    (7, "chain.update_failed", "chain", {"sequence": 2, "market": "dallas_tavg",
                                         "reason": "bundle not landed: leader skipped"}),
    (7, "action.pause_market", "maker", {"market": "dallas_tavg",
                                         "reason": "two updates failed"}),
    (8, "action.resume_market", "maker", {"market": "dallas_tavg"}),
    (9, "obs.hour", "feed", {"market": "dallas", "hour": "2026-11-10T14:00:00Z",
                             "path": "obs/dallas/2026111014.json", "sha256": "3" * 64}),
    (9, "action.hedge", "maker", {"venue": "CME", "contract": "Wind Power U.S. Texas ERCOT",
                                  "side": "sell", "size": "3", "reason": "inventory −4 lots"}),
]
DECIDED = [(2, Action("action.publish_update", SESSION[3][3])),
           (7, Action("action.pause_market", SESSION[10][3])),
           (9, Action("action.hedge", SESSION[13][3]))]


def build(folder: Path) -> dict[str, bytes]:
    """Every fixture file, by name, as the reference implementation writes it."""
    good = folder / "good.jsonl"
    with LogWriter(good) as log:
        for seconds, kind, source, body in SESSION:
            log.append(T0 + seconds * SECOND, kind, source, body)
    lines = good.read_text(encoding="utf-8").splitlines()

    def text(rows: list[str], end: str = "\n") -> bytes:
        return ("\n".join(rows) + end).encode("utf-8")

    backwards = lines[:5] + [lines[5].replace(str(T0 + 3 * SECOND), str(T0 + SECOND))] + lines[6:]
    return {
        "good.jsonl": good.read_bytes(),
        # a crash in the middle of the last write: read as the first twelve events
        "torn_tail.jsonl": text(lines[:12]) + lines[12][:40].encode("utf-8"),
        "bad_gap.jsonl": text(lines[:4] + lines[5:]),
        "bad_time_backwards.jsonl": text(backwards),
        "bad_unknown_type.jsonl": text([lines[0].replace("clock.tick", "made.up")] + lines[1:]),
        "bad_float.jsonl": text(lines[:6] + [lines[6].replace('"13.712345"', "13.712345")]
                                + lines[7:]),
        "bad_not_json.jsonl": text(lines[:2] + ["not json"] + lines[3:]),
        "expected.json": (canonical({
            "good_events": len(lines),
            "torn_tail_events": 12,
            "decided": [[seq, action.type, action.body] for seq, action in DECIDED],
            "digest": digest(DECIDED),
        }) + "\n").encode("utf-8"),
    }


def test_the_fixtures_in_the_repository_are_the_reference(tmp_path):
    built = build(tmp_path)
    for name, content in built.items():
        path = FIXTURES / name
        assert path.exists(), f"{name} is missing: write it with the reference implementation"
        assert path.read_bytes() == content, f"{name} has drifted from wat/events.py"
    assert {p.name for p in FIXTURES.iterdir()} == set(built)


def test_the_reference_reads_the_fixtures_as_expected():
    expected = json.loads((FIXTURES / "expected.json").read_text(encoding="utf-8"))
    good = list(read_log(FIXTURES / "good.jsonl"))
    assert len(good) == expected["good_events"] == len(SESSION)
    # every event goes back to the same bytes it came from
    assert "\n".join(e.line() for e in good) + "\n" == (FIXTURES / "good.jsonl").read_text("utf-8")
    assert len(list(read_log(FIXTURES / "torn_tail.jsonl"))) == expected["torn_tail_events"]
    decided = [(seq, Action(kind, body)) for seq, kind, body in expected["decided"]]
    assert digest(decided) == expected["digest"]
    assert "−" in good[-1].body["reason"]            # text beyond ASCII is kept as it is


@pytest.mark.parametrize("name, message", [
    ("bad_gap.jsonl", "expected 4"), ("bad_time_backwards.jsonl", "time goes backwards"),
    ("bad_unknown_type.jsonl", "unknown event type"), ("bad_float.jsonl", "float"),
    ("bad_not_json.jsonl", "not an event"),
])
def test_the_reference_refuses_each_damaged_fixture(name, message):
    with pytest.raises(LogError, match=message):
        list(read_log(FIXTURES / name))
