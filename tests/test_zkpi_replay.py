"""A published value can be worked out again from what was kept, and a change shows."""

import json

from zkpi import index, replay
from zkpi.cli import main
from zkpi.store import Store
from tests.zkpi_support import FIXTURES, RECORDED, copy_of, one_epoch_back


def published(tmp_path):
    cards = one_epoch_back()
    store = copy_of(Store(RECORDED), tmp_path / "readings")
    past = FIXTURES / "trillium"
    return cards, store, past, index.dump(replay.rebuild(store, past, cards))


def test_the_recorded_readings_replay(tmp_path):
    cards, store, past, data = published(tmp_path)
    assert replay.check_readings(store, cards) == []
    assert replay.differences(store, past, cards, data) == []
    doc = json.loads(data)
    tips = doc["indices"]["JITO-MEV-PERP"]["rows"][-1]
    # epoch 1098's tips are the chain's own reading, which stands over the history's
    assert tips == {"epoch": 1098, "observation": "1318.040408", "average": "1318.040408",
                    "index": "1318.040408", "source": "chain",
                    "inputs": [p["sha256"] for r in store.readings() if r["kind"] == "tips"
                               for p in r["parts"]]}
    assert doc["indices"]["SOL-REV-PERP"]["rows"][-1]["source"] == "trillium"


def test_a_raw_answer_that_was_changed_is_found(tmp_path):
    cards, store, past, data = published(tmp_path)
    reading = next(r for r in store.readings() if r["kind"] == "supply")
    path = store.root / "raw" / f"{reading['parts'][1]['sha256']}.json"
    path.write_bytes(path.read_bytes().replace(b"638346272047845485", b"638346272047845486"))
    wrong = replay.differences(store, past, cards, data)
    assert any("no longer has that hash" in line for line in wrong)


def test_a_raw_answer_that_is_gone_is_found(tmp_path):
    cards, store, past, data = published(tmp_path)
    reading = next(r for r in store.readings() if r["kind"] == "clock")
    (store.root / "raw" / f"{reading['parts'][0]['sha256']}.json").unlink()
    assert any("is not in the store" in line for line in replay.check_readings(store, cards))


def test_a_readings_values_edited_by_hand_are_found(tmp_path):
    cards, store, past, data = published(tmp_path)
    lines = (store.root / "readings.jsonl").read_text().splitlines()
    edited = []
    for line in lines:
        reading = json.loads(line)
        if reading["kind"] == "tips":
            reading["values"]["sum_lamports"] += 10 ** 9
        edited.append(json.dumps(reading))
    (store.root / "readings.jsonl").write_text("\n".join(edited) + "\n")
    wrong = replay.check_readings(store, cards)
    assert len(wrong) == 1 and "tips, epoch 1098" in wrong[0]
    assert "not what its raw answers say" in wrong[0]


def test_a_published_value_that_was_changed_is_found(tmp_path):
    cards, store, past, data = published(tmp_path)
    doc = json.loads(data)
    doc["indices"]["JITO-MEV-PERP"]["rows"][-1]["index"] = "1400"
    wrong = replay.differences(store, past, cards, index.dump(doc))
    assert wrong == ["JITO-MEV-PERP epoch 1098: published '1400', replayed '1318.040408'"]


def test_a_value_published_under_other_code_or_another_card_is_found(tmp_path):
    cards, store, past, data = published(tmp_path)
    doc = json.loads(data)
    doc["code_sha256"] = "0" * 64
    doc["indices"]["SOL-REV-PERP"]["card_sha256"] = "1" * 64
    wrong = replay.differences(store, past, cards, index.dump(doc))
    assert any(line.startswith("code_sha256: published") for line in wrong)
    assert any(line.startswith("SOL-REV-PERP card_sha256") for line in wrong)


def test_a_published_file_that_is_not_json_is_said_so(tmp_path):
    cards, store, past, _ = published(tmp_path)
    assert replay.differences(store, past, cards, b"{") == ["the published file is not JSON"]


def test_the_commands_write_and_replay(tmp_path, capsys):
    store = copy_of(Store(RECORDED), tmp_path / "data" / "readings")
    history = tmp_path / "data" / "history" / "trillium"
    history.mkdir(parents=True)
    (history / "1098.json").write_bytes((FIXTURES / "trillium" / "1098.json").read_bytes())
    common = ["--data", str(tmp_path / "data"), "--reports", str(tmp_path / "reports")]
    assert main(common + ["replay"]) == 1          # nothing published yet
    assert main(common + ["index"]) == 0
    out = capsys.readouterr().out
    assert "JITO-MEV-PERP: epoch 1098, index 1318.040408 SOL an epoch" in out
    assert main(common + ["replay"]) == 0
    assert "every published value replays" in capsys.readouterr().out
    target = tmp_path / "reports" / "index.json"
    target.write_bytes(target.read_bytes().replace(b'"1318.040408"', b'"1318.040409"', 1))
    assert main(common + ["replay"]) == 1
    assert "epoch 1098" in capsys.readouterr().err
    assert store.readings()
