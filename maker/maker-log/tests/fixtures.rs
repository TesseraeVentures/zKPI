//! The fixture logs both implementations of the event log must agree on
//! (`tests/fixtures/events/` at the repository root, written by `wat/events.py`).

use std::fs;
use std::path::{Path, PathBuf};

use maker_log::decimal::{self, Lots, Price};
use maker_log::serde_json::{Value, json};
use maker_log::{
    Action, Body, Event, LogError, LogWriter, Machine, body, canonical, digest, log_files,
    logged_actions, read_log, replay, sha256_hex,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/events")
        .join(name)
}

fn expected() -> Value {
    maker_log::serde_json::from_slice(&fs::read(fixture("expected.json")).unwrap()).unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("maker-log-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn refused(name: &str) -> String {
    read_log(&fixture(name)).expect_err(name).to_string()
}

#[test]
fn the_good_log_reads_and_writes_back_unchanged() {
    let events = read_log(&fixture("good.jsonl")).unwrap();
    assert_eq!(
        events.len() as u64,
        expected()["good_events"].as_u64().unwrap()
    );
    let bytes = fs::read(fixture("good.jsonl")).unwrap();
    let again: String = events.iter().map(|e| e.line() + "\n").collect();
    assert_eq!(again.as_bytes(), bytes.as_slice());

    // and through a writer, event by event, into a new file
    let path = scratch("rewrite").join("log.jsonl");
    let mut writer = LogWriter::open(&path, true).unwrap();
    for event in &events {
        let written = writer
            .append(event.ts, &event.kind, &event.source, event.body.clone())
            .unwrap();
        assert_eq!(&written, event);
    }
    assert_eq!(fs::read(&path).unwrap(), bytes);
    // text beyond ASCII is kept as it is
    assert!(
        events
            .last()
            .unwrap()
            .text("reason")
            .unwrap()
            .contains('\u{2212}')
    );
}

#[test]
fn a_torn_last_line_is_left_out() {
    let events = read_log(&fixture("torn_tail.jsonl")).unwrap();
    assert_eq!(
        events.len() as u64,
        expected()["torn_tail_events"].as_u64().unwrap()
    );
    assert_eq!(events.last().unwrap().seq, 11);
}

#[test]
fn each_damaged_log_is_refused_for_its_own_reason() {
    assert!(refused("bad_gap.jsonl").contains("expected 4"));
    assert!(refused("bad_time_backwards.jsonl").contains("time goes backwards"));
    assert!(refused("bad_unknown_type.jsonl").contains("unknown event type"));
    assert!(refused("bad_float.jsonl").contains("float"));
    assert!(refused("bad_not_json.jsonl").contains("not an event"));
}

#[test]
fn the_digest_of_the_decisions_is_the_reference_value() {
    let expected = expected();
    let decided: Vec<(u64, Action)> = expected["decided"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let body = row[2].as_object().unwrap().clone();
            (
                row[0].as_u64().unwrap(),
                Action {
                    kind: row[1].as_str().unwrap().into(),
                    body,
                },
            )
        })
        .collect();
    assert_eq!(digest(&decided), expected["digest"].as_str().unwrap());
    assert_ne!(digest(&decided[..2]), expected["digest"].as_str().unwrap());
    // expected.json is itself in canonical form
    let text = fs::read_to_string(fixture("expected.json")).unwrap();
    assert_eq!(canonical(&expected) + "\n", text);
}

#[test]
fn a_writer_continues_a_log_and_cuts_off_a_torn_tail() {
    let path = scratch("continue").join("log.jsonl");
    fs::copy(fixture("torn_tail.jsonl"), &path).unwrap();
    let mut writer = LogWriter::open(&path, false).unwrap();
    assert_eq!(writer.next_seq(), 12);
    let last_ts = writer.last_ts();
    let event = writer
        .append(last_ts, "clock.tick", "timer", Body::new())
        .unwrap();
    assert_eq!(event.seq, 12);
    let events = read_log(&path).unwrap();
    assert_eq!(events.len(), 13);
    assert!(
        fs::read(&path)
            .unwrap()
            .ends_with(b"\"type\":\"clock.tick\"}\n")
    );

    // time may stand still and may not go back
    let back = writer.append(last_ts - 1, "clock.tick", "timer", Body::new());
    assert!(
        back.unwrap_err()
            .to_string()
            .contains("before the last event")
    );
    assert_eq!(read_log(&path).unwrap().len(), 13);

    // a damaged log is not continued
    let damaged = scratch("damaged").join("log.jsonl");
    fs::copy(fixture("bad_gap.jsonl"), &damaged).unwrap();
    assert!(LogWriter::open(&damaged, false).is_err());
}

#[test]
fn a_writer_refuses_what_a_reader_would() {
    let path = scratch("refuse").join("deep/er/log.jsonl");
    let mut writer = LogWriter::open(&path, false).unwrap();
    let unknown = writer.append(1, "made.up", "timer", Body::new());
    assert!(
        unknown
            .unwrap_err()
            .to_string()
            .contains("unknown event type")
    );
    let float = writer.append(1, "chain.fill", "chain", body! {"price": 13.7});
    assert!(float.unwrap_err().to_string().contains("float"));
    let nested = writer.append(
        1,
        "chain.fill",
        "chain",
        body! {"a": json!({"b": [1, 2.5]})},
    );
    assert!(nested.unwrap_err().to_string().contains("float"));
    let empty = writer.append(1, "clock.tick", "", Body::new());
    assert!(empty.unwrap_err().to_string().contains("source is empty"));
    assert_eq!(writer.next_seq(), 0);
    assert_eq!(fs::read(&path).unwrap(), b"");
}

#[test]
fn canonical_form_sorts_keys_and_keeps_text_as_it_is() {
    let value =
        json!({"b": 1, "a": {"z": [true, null, "é − ok"], "y": "quote \" slash \\ tab \t"}});
    assert_eq!(
        canonical(&value),
        "{\"a\":{\"y\":\"quote \\\" slash \\\\ tab \\t\",\"z\":[true,null,\"é − ok\"]},\"b\":1}"
    );
    assert_eq!(
        canonical(&json!({"k": "\u{1}\u{1f}\u{7f}"})),
        "{\"k\":\"\\u0001\\u001f\u{7f}\"}"
    );
    let event = Event {
        seq: 3,
        ts: 9,
        kind: "clock.tick".into(),
        source: "timer".into(),
        body: body! {"zeta": 1, "alpha": "x"},
    };
    assert_eq!(
        event.line(),
        "{\"body\":{\"alpha\":\"x\",\"zeta\":1},\"seq\":3,\"source\":\"timer\",\"ts\":9,\"type\":\"clock.tick\"}"
    );
}

struct PauseOnFailure {
    failures: u64,
}

impl Machine for PauseOnFailure {
    fn update(&mut self, event: &Event) -> Vec<Action> {
        if event.kind != "chain.update_failed" {
            return Vec::new();
        }
        self.failures += 1;
        vec![Action {
            kind: "action.pause_market".into(),
            body: body! {"market": event.text("market").unwrap(), "reason": "an update failed"},
        }]
    }
}

struct Rogue;

impl Machine for Rogue {
    fn update(&mut self, _: &Event) -> Vec<Action> {
        vec![Action {
            kind: "action.made_up".into(),
            body: Body::new(),
        }]
    }
}

#[test]
fn replay_pairs_each_action_with_the_event_that_caused_it() {
    let events = read_log(&fixture("good.jsonl")).unwrap();
    let mut machine = PauseOnFailure { failures: 0 };
    let decided = replay(&events, &mut machine).unwrap();
    assert_eq!(decided.len(), 1);
    assert_eq!(decided[0].0, 9);
    assert_eq!(decided[0].1.body["market"], "dallas_tavg");
    let mut again = PauseOnFailure { failures: 0 };
    assert_eq!(
        digest(&replay(&events, &mut again).unwrap()),
        digest(&decided)
    );

    let error: LogError = replay(&events, &mut Rogue).unwrap_err();
    assert!(error.to_string().contains("unknown action"));

    let logged = logged_actions(&events);
    let kinds: Vec<(u64, &str)> = logged
        .iter()
        .map(|(seq, a)| (*seq, a.kind.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            (2, "action.publish_update"),
            (9, "action.pause_market"),
            (9, "action.resume_market"),
            (12, "action.hedge")
        ]
    );
}

#[test]
fn a_folder_of_logs_is_read_in_name_order() {
    let dir = scratch("folder");
    for name in ["2026-11-11.jsonl", "2026-11-10.jsonl", "notes.txt"] {
        fs::write(dir.join(name), b"").unwrap();
    }
    let names: Vec<String> = log_files(&dir)
        .unwrap()
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["2026-11-10.jsonl", "2026-11-11.jsonl"]);
    assert_eq!(log_files(&dir.join("2026-11-10.jsonl")).unwrap().len(), 1);
}

#[test]
fn decimals_are_exact_both_ways() {
    assert_eq!(Price::parse("13.712345").unwrap(), Price(13_712_345));
    assert_eq!(Price::parse("-0.5").unwrap(), Price(-500_000));
    assert_eq!(Price::parse("371").unwrap().to_string(), "371.000000");
    assert_eq!(Price(-1).to_string(), "-0.000001");
    assert_eq!(Lots::parse("2.000").unwrap(), Lots(2_000));
    assert_eq!(Lots(-500).to_string(), "-0.500");
    assert_eq!(decimal::format(42, 0), "42");
    for text in [
        "",
        "-",
        ".5",
        "5.",
        "1e3",
        "+1",
        "1.2345678",
        "1,5",
        " 1",
        "0x10",
        "--1",
    ] {
        assert!(Price::parse(text).is_err(), "{text}");
    }
    assert!(Lots::parse("1.0001").is_err());
    assert!(Price::parse("99999999999999999999").is_err());
    assert_eq!(Price::from_f64(13.7123454999).unwrap(), Price(13_712_345));
    assert_eq!(Price::from_f64(-0.0000005).unwrap(), Price(-1));
    assert_eq!(Price::from_f64(f64::NAN), None);
    assert_eq!(Price::from_f64(1e300), None);
    assert_eq!(Lots::from_f64(2.5).unwrap().to_f64(), 2.5);
    // every fixture price and size is already in this form
    for event in read_log(&fixture("good.jsonl")).unwrap() {
        if let (Ok(price), Ok(lots)) = (event.text("price"), event.text("lots")) {
            assert_eq!(Price::parse(price).unwrap().to_string(), price);
            assert_eq!(Lots::parse(lots).unwrap().to_string(), lots);
        }
    }
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}
