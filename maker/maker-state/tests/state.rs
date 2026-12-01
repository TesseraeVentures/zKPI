//! The state machine: what each event does to the maker's picture.

use std::collections::BTreeMap;
use std::path::Path;

use maker_log::decimal::Price;
use maker_log::{Body, body, read_log};
use maker_state::testing::{MemoryFiles, Session, price_file, row};
use maker_state::{DAY_NS, DEFAULT_SLOT_NS, Entry, Key, PriceFile, State};

const T0: u64 = 1_794_300_000_000_000_000;
const SECOND: u64 = 1_000_000_000;

fn rows() -> Vec<maker_log::serde_json::Value> {
    vec![
        row("dallas_tavg", "1D", 1, 19.445166, 0.806, -5.8396),
        row("dallas_tavg", "1M", 30, 13.587994, 0.2835, -0.25516),
        row("ercot_west_wind3", "1W", 7, 371.25, 21.5, 3.5),
    ]
}

fn entry(fair: i64) -> Entry {
    Entry {
        fair: Price(fair),
        half_spread: 70_000_000,
        slope: 40_000_000,
        release_slot: 5_000,
        release_window_slots: 4_500,
        stale_after_slots: 72_000,
    }
}

/// A state with one price file in and a first update landed.
fn priced() -> (State, MemoryFiles, Session) {
    let (mut state, files, mut session) = (State::new(), MemoryFiles::new(), Session::new());
    state.apply(&session.slot(T0, 1_000, true), &files);
    state.apply(
        &session.price_file(T0, &files, "2026-11-10", price_file("2026-11-10", rows())),
        &files,
    );
    (state, files, session)
}

fn apply(state: &mut State, files: &MemoryFiles, event: maker_log::Event) {
    state.apply(&event, files);
}

#[test]
fn every_event_type_in_the_fixture_log_is_handled() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/events/good.jsonl");
    let events = read_log(&fixture).unwrap();
    let files = MemoryFiles::new();
    let mut state = State::new();
    for event in &events {
        state.apply(event, &files);
    }
    assert_eq!(state.counts.len(), maker_log::EVENT_TYPES.len());
    assert_eq!(state.counts.values().sum::<u64>(), events.len() as u64);
    assert_eq!((state.bad_events, &state.last_bad_event), (0, &None));
    // the fixture's price file is a made-up hash: it is refused and nothing is priced
    assert!(state.price_file.is_none());
    assert!(
        state
            .price_file_error
            .as_ref()
            .unwrap()
            .contains("no such file")
    );
    assert_eq!(
        (state.sequence, state.slot, state.bundles),
        (1, 301_000_001, true)
    );
    assert!(state.pending.is_none());
    // one update failed, the market was paused, then resumed, which clears its count
    assert_eq!((state.updates_failed, state.failures.len()), (1, 0));
    assert!(state.paused.is_empty());
    assert_eq!(state.inventory(&Key::new("dallas_tavg", "1M")), -2_000);
    assert_eq!(state.inventory(&Key::new("ercot_west_wind3", "1W")), 1_000);
    assert_eq!(
        state.hedged[&("CME".to_string(), "Wind Power U.S. Texas ERCOT".to_string())],
        -3_000
    );
    assert_eq!(state.feed.runs["ecmwf_ifs025"], "2026-11-10T00:00:00Z");
    assert_eq!(state.feed.hours["dallas"], "2026-11-10T14:00:00Z");
    assert_eq!(
        state.feed.days[&("fast".to_string(), "dallas".to_string())],
        "2026-11-09"
    );

    // the same log gives the same state, and one event fewer a different one
    let mut again = State::new();
    events.iter().for_each(|event| again.apply(event, &files));
    assert_eq!(again.digest(), state.digest());
    let mut shorter = State::new();
    events[..events.len() - 1]
        .iter()
        .for_each(|event| shorter.apply(event, &files));
    assert_ne!(shorter.digest(), state.digest());
}

#[test]
fn a_price_file_is_read_by_the_hash_its_event_names() {
    let (mut state, files, mut session) = priced();
    let file = state.price_file.clone().unwrap();
    assert_eq!(
        (file.issue.as_str(), file.rows.len(), state.price_files),
        ("2026-11-10", 3, 1)
    );
    assert_eq!(file.markets(), ["dallas_tavg", "ercot_west_wind3"]);
    assert_eq!(file.tenors("dallas_tavg"), ["1D", "1M"]);
    let wind = &file.rows[&Key::new("ercot_west_wind3", "1W")];
    assert_eq!(
        (wind.fair, wind.floor, wind.window_days),
        (Price(371_250_000), Some(Price(0)), 7)
    );
    assert_eq!(file.rows[&Key::new("dallas_tavg", "1D")].floor, None);
    assert_eq!(
        state.internal(&Key::new("dallas_tavg", "1M")),
        Some(Price(13_587_994))
    );
    assert_eq!(file.quoting.slot_cap, 8.0);

    // a file that is not the bytes the event named: refused, the last good one stays
    let bytes = price_file("2026-11-11", rows());
    let event = session.price_file(T0 + SECOND, &files, "2026-11-11", bytes);
    files.put(
        event.text("path").unwrap(),
        b"{\"issue\":\"tampered\"}".to_vec(),
    );
    state.apply(&event, &files);
    assert!(state.price_file_error.as_ref().unwrap().contains("SHA-256"));
    assert_eq!(state.price_file.as_ref().unwrap().issue, "2026-11-10");

    // a good one clears the error
    let mut newer = rows();
    newer[0] = row("dallas_tavg", "1D", 1, 20.0, 0.8, -5.0);
    let event = session.price_file(
        T0 + 2 * SECOND,
        &files,
        "2026-11-11",
        price_file("2026-11-11", newer),
    );
    state.apply(&event, &files);
    assert_eq!(
        (state.price_file_error.clone(), state.price_files),
        (None, 2)
    );
    assert_eq!(
        state.internal(&Key::new("dallas_tavg", "1D")),
        Some(Price(20_000_000))
    );
}

#[test]
fn a_price_file_without_settings_or_rows_is_refused() {
    let parse = |text: &str| {
        let bytes = text.as_bytes().to_vec();
        PriceFile::parse(&bytes, &maker_log::sha256_hex(&bytes), "f.json", 0, 0)
    };
    assert!(
        parse("{\"issue\":\"2026-11-10\",\"rows\":[]}")
            .unwrap_err()
            .contains("quoting")
    );
    let good = String::from_utf8(price_file("2026-11-10", rows())).unwrap();
    assert!(parse(&good).is_ok());
    assert!(
        parse(&good.replace("\"slot_cap\":8.0", "\"slot_cap\":0.0"))
            .unwrap_err()
            .contains("out of range")
    );
    assert!(
        parse(&good.replace("\"issue\":\"2026-11-10\",", ""))
            .unwrap_err()
            .contains("pricing day")
    );
    let unquotable = String::from_utf8(price_file(
        "2026-11-10",
        vec![row("a", "1D", 1, 1.0, 0.0, 0.0)],
    ))
    .unwrap();
    assert!(
        parse(&unquotable)
            .unwrap_err()
            .contains("no row can be quoted")
    );
    let twice = String::from_utf8(price_file(
        "2026-11-10",
        vec![rows()[0].clone(), rows()[0].clone()],
    ))
    .unwrap();
    assert!(parse(&twice).unwrap_err().contains("priced twice"));
    assert!(parse("not json").is_err());
}

#[test]
fn fills_keep_the_house_and_every_trader_to_the_same_books() {
    let (mut state, files, mut session) = priced();
    let key = Key::new("dallas_tavg", "1M");
    let fill = |s: &mut Session, side, lots, price, trader| {
        s.paper_fill(
            T0 + SECOND,
            "dallas_tavg",
            "1M",
            side,
            lots,
            price,
            trader,
            1,
        )
    };
    apply(
        &mut state,
        &files,
        fill(&mut session, "buy", "1.000", "13.700000", "alice"),
    );
    apply(
        &mut state,
        &files,
        fill(&mut session, "buy", "3.000", "13.900000", "alice"),
    );
    let alice = &state.positions["alice"][&key];
    assert_eq!((alice.lots, alice.fills), (4_000, 2));
    assert_eq!(alice.entry, Some(Price(13_850_000))); // (13.7 + 3 * 13.9) / 4
    assert_eq!(alice.cash, -(1_000i128 * 13_700_000 + 3_000 * 13_900_000));

    apply(
        &mut state,
        &files,
        fill(&mut session, "sell", "2.000", "13.500000", "bob"),
    );
    let book = &state.books[&key];
    assert_eq!(
        (book.inventory, book.open_long, book.open_short),
        (-2_000, 4_000, 2_000)
    );
    assert_eq!(
        (book.fills, book.volume, book.last_price),
        (3, 6_000, Some(Price(13_500_000)))
    );

    // alice sells six: out of her four, then short two at the price of that fill
    apply(
        &mut state,
        &files,
        fill(&mut session, "sell", "6.000", "13.400000", "alice"),
    );
    let alice = &state.positions["alice"][&key];
    assert_eq!((alice.lots, alice.entry), (-2_000, Some(Price(13_400_000))));
    let book = &state.books[&key];
    assert_eq!(
        (book.inventory, book.open_long, book.open_short),
        (4_000, 0, 4_000)
    );
    // a reducing fill leaves the entry price alone, and flat has none
    apply(
        &mut state,
        &files,
        fill(&mut session, "buy", "1.000", "13.450000", "alice"),
    );
    assert_eq!(
        state.positions["alice"][&key].entry,
        Some(Price(13_400_000))
    );
    apply(
        &mut state,
        &files,
        fill(&mut session, "buy", "1.000", "13.450000", "alice"),
    );
    assert_eq!(
        (
            state.position("alice", &key),
            state.positions["alice"][&key].entry
        ),
        (0, None)
    );

    // the house holds the other side of everyone, and nobody's gain is made from nothing
    let traders: i64 = state.positions.values().map(|held| held[&key].lots).sum();
    assert_eq!(state.inventory(&key), -traders);
    let profits: i128 = ["alice", "bob"]
        .iter()
        .map(|t| state.trader_pnl(t, &key).unwrap())
        .sum();
    assert_eq!(profits + state.house_pnl(&key).unwrap(), 0);
    assert_eq!(state.position("nobody", &key), 0);
    assert_eq!(state.bad_events, 0);
}

#[test]
fn funding_charges_the_roll_once_for_each_day_boundary() {
    let (mut state, files, mut session) = priced();
    let key = Key::new("dallas_tavg", "1M"); // roll -0.255160 a day: longs receive
    let fill = session.paper_fill(
        T0 + SECOND,
        "dallas_tavg",
        "1M",
        "buy",
        "2.000",
        "13.700000",
        "alice",
        1,
    );
    apply(&mut state, &files, fill);
    let wind = session.paper_fill(
        T0 + SECOND,
        "ercot_west_wind3",
        "1W",
        "sell",
        "1.000",
        "371.000000",
        "bob",
        1,
    );
    apply(&mut state, &files, wind);
    apply(&mut state, &files, session.tick(T0 + 2 * SECOND));
    assert_eq!(state.positions["alice"][&key].funding, 0);

    let midnight = (T0 / DAY_NS + 1) * DAY_NS;
    apply(&mut state, &files, session.tick(midnight - 1));
    assert_eq!(state.positions["alice"][&key].funding, 0);
    apply(&mut state, &files, session.tick(midnight));
    assert_eq!(state.positions["alice"][&key].funding, 2_000 * -255_160);
    assert_eq!(state.books[&key].funding, 2_000 * -255_160);
    // bob is short a market that rolls up 3.5 a day: he receives it, the house pays
    let wind = Key::new("ercot_west_wind3", "1W");
    assert_eq!(state.positions["bob"][&wind].funding, -1_000 * 3_500_000);
    assert_eq!(state.books[&wind].funding, -1_000 * 3_500_000);
    apply(&mut state, &files, session.tick(midnight + SECOND));
    assert_eq!(state.positions["alice"][&key].funding, 2_000 * -255_160);

    // three days with nothing logged: three boundaries, charged when the clock is next seen
    apply(&mut state, &files, session.tick(midnight + 3 * DAY_NS + 5));
    assert_eq!(state.positions["alice"][&key].funding, 4 * 2_000 * -255_160);
    let profits = state.trader_pnl("alice", &key).unwrap() + state.house_pnl(&key).unwrap();
    assert_eq!(profits, 0);
    // the day's starting profit is noted at each boundary
    assert_eq!(state.house_day_pnl(&key), Some(0));
}

#[test]
fn an_update_is_pending_until_it_lands_or_fails() {
    let (mut state, files, mut session) = priced();
    let ask = |s: &mut Session, ts, sequence: u64, markets: maker_log::serde_json::Value| {
        s.push(
            ts,
            "action.publish_update",
            "maker",
            body! {"sequence": sequence, "issue": "2026-11-10",
            "markets": markets, "bundle": true, "tip_lamports": 10_000},
        )
    };
    let dallas = Key::new("dallas_tavg", "1M");
    let wind = Key::new("ercot_west_wind3", "1W");
    let both: BTreeMap<Key, Entry> = [
        (dallas.clone(), entry(13_587_994)),
        (wind.clone(), entry(371_250_000)),
    ]
    .into();

    apply(
        &mut state,
        &files,
        ask(&mut session, T0 + SECOND, 1, "all".into()),
    );
    state.attach_entries(1, both.clone());
    let pending = state.pending.clone().unwrap();
    assert_eq!(
        (pending.sequence, pending.attempts, pending.markets.clone()),
        (1, 1, None)
    );
    assert_eq!((pending.file_seq, pending.entries.len()), (Some(1), 2));
    assert!(state.published.is_empty());
    // entries for another sequence are not this update's
    state.attach_entries(7, BTreeMap::new());
    assert_eq!(state.pending.as_ref().unwrap().entries.len(), 2);

    // sent again with no answer: the same update, counted
    apply(
        &mut state,
        &files,
        ask(&mut session, T0 + 61 * SECOND, 1, "all".into()),
    );
    assert_eq!(state.pending.as_ref().unwrap().attempts, 2);
    state.attach_entries(1, both.clone());

    let landed = session.push(
        T0 + 62 * SECOND,
        "chain.update_landed",
        "chain",
        body! {"sequence": 1, "slot": 1_155},
    );
    apply(&mut state, &files, landed);
    assert!(state.pending.is_none());
    assert_eq!(
        (state.sequence, state.updates_landed, state.landed_ts),
        (1, 1, T0 + 62 * SECOND)
    );
    assert_eq!(state.published[&dallas].entry, entry(13_587_994));
    assert_eq!(
        (state.published[&wind].sequence, state.published[&wind].slot),
        (1, 1_155)
    );
    assert_eq!(
        (state.published_file_seq, state.published_file_ts),
        (Some(1), T0)
    );

    // a pending update that fails is no longer pending, and what is published stays
    let only = serde_json_list(&["dallas_tavg"]);
    apply(
        &mut state,
        &files,
        ask(&mut session, T0 + 70 * SECOND, 2, only),
    );
    state.attach_entries(2, [(dallas.clone(), entry(14_000_000))].into());
    assert_eq!(
        state.pending.as_ref().unwrap().markets,
        Some(vec!["dallas_tavg".to_string()])
    );
    let failed = session.push(
        T0 + 71 * SECOND,
        "chain.update_failed",
        "chain",
        body! {"sequence": 2, "market": "dallas_tavg", "reason": "bundle not landed"},
    );
    apply(&mut state, &files, failed);
    assert!(state.pending.is_none());
    assert_eq!(
        (
            state.sequence,
            state.updates_failed,
            state.failures["dallas_tavg"]
        ),
        (1, 1, 1)
    );
    assert_eq!(state.published[&dallas].entry.fair, Price(13_587_994));
    assert_eq!(state.last_failure.as_ref().unwrap().2, "bundle not landed");

    // an update that leaves a market out lands: that market keeps its count
    apply(
        &mut state,
        &files,
        ask(
            &mut session,
            T0 + 80 * SECOND,
            2,
            serde_json_list(&["ercot_west_wind3"]),
        ),
    );
    state.attach_entries(2, [(wind.clone(), entry(372_000_000))].into());
    let landed = session.push(
        T0 + 81 * SECOND,
        "chain.update_landed",
        "chain",
        body! {"sequence": 2, "slot": 1_200},
    );
    apply(&mut state, &files, landed);
    assert_eq!(
        (state.sequence, state.failures.get("dallas_tavg")),
        (2, Some(&1))
    );
    assert_eq!(
        (
            state.published[&wind].sequence,
            state.published[&dallas].sequence
        ),
        (2, 1)
    );
    // and one that carries it clears the count
    apply(
        &mut state,
        &files,
        ask(&mut session, T0 + 90 * SECOND, 3, "all".into()),
    );
    state.attach_entries(3, both);
    let landed = session.push(
        T0 + 91 * SECOND,
        "chain.update_landed",
        "chain",
        body! {"sequence": 3, "slot": 1_230},
    );
    apply(&mut state, &files, landed);
    assert!(state.failures.is_empty());
    assert_eq!(state.bad_events, 0);
}

fn serde_json_list(names: &[&str]) -> maker_log::serde_json::Value {
    maker_log::serde_json::Value::from(names.iter().map(|n| n.to_string()).collect::<Vec<_>>())
}

#[test]
fn pauses_carry_their_cause_and_the_update_in_force() {
    let (mut state, files, mut session) = priced();
    let pause = session.push(
        T0 + SECOND,
        "action.pause_market",
        "maker",
        body! {"market": "dallas_tavg", "reason": "failed: 2 updates in a row did not land (x)"},
    );
    apply(&mut state, &files, pause);
    let paused = &state.paused["dallas_tavg"];
    assert_eq!(
        (paused.cause(), paused.sequence, paused.day),
        ("failed", 0, T0 / DAY_NS)
    );
    let resume = session.push(
        T0 + 2 * SECOND,
        "action.resume_market",
        "maker",
        body! {"market": "dallas_tavg"},
    );
    apply(&mut state, &files, resume);
    assert!(state.paused.is_empty());
}

#[test]
fn the_pace_of_slots_is_timed_from_the_log() {
    let (files, mut session, mut state) = (MemoryFiles::new(), Session::new(), State::new());
    assert_eq!(state.slot_ns(), DEFAULT_SLOT_NS);
    apply(&mut state, &files, session.slot(T0, 1_000, true));
    assert_eq!(state.slot_ns(), DEFAULT_SLOT_NS); // one slot says nothing about pace
    assert_eq!(state.slot_at(T0 + 4 * SECOND), 1_010);
    // a hundred slots in forty-five seconds: 450 ms a slot
    apply(
        &mut state,
        &files,
        session.slot(T0 + 45 * SECOND, 1_100, false),
    );
    assert_eq!((state.slot_ns(), state.bundles), (450_000_000, false));
    assert_eq!(state.slot_at(T0 + 54 * SECOND), 1_120);
    assert_eq!(state.slot_at(T0 + 36 * SECOND), 1_080);
    // a chain that starts over is timed afresh
    apply(&mut state, &files, session.slot(T0 + 50 * SECOND, 5, true));
    assert_eq!(state.slot_ns(), DEFAULT_SLOT_NS);
}

#[test]
fn an_event_with_a_broken_body_is_counted_and_changes_nothing_else() {
    let (mut state, files, mut session) = priced();
    let before = state.books.clone();
    let broken: Vec<(&str, &str, Body)> = vec![
        ("paper.fill", "demo", body! {"market": "dallas_tavg"}),
        (
            "paper.fill",
            "demo",
            body! {"market": "dallas_tavg", "tenor": "1M", "side": "hold",
            "lots": "1.000", "price": "1.000000", "trader": "t", "sequence": 1},
        ),
        (
            "paper.fill",
            "demo",
            body! {"market": "dallas_tavg", "tenor": "1M", "side": "buy",
            "lots": "0.000", "price": "1.000000", "trader": "t", "sequence": 1},
        ),
        (
            "chain.slot",
            "chain",
            body! {"slot": "soon", "bundles": true},
        ),
        ("chain.update_landed", "chain", body! {"sequence": 1}),
        (
            "action.publish_update",
            "maker",
            body! {"sequence": 1, "issue": "x", "markets": 5,
            "bundle": true, "tip_lamports": 0},
        ),
        (
            "action.hedge",
            "maker",
            body! {"venue": "CME", "contract": "c", "side": "sell", "size": "three"},
        ),
        ("price.file", "pricing", body! {"issue": "x"}),
    ];
    for (index, (kind, source, body)) in broken.into_iter().enumerate() {
        let event = session.push(T0 + SECOND, kind, source, body);
        state.apply(&event, &files);
        assert_eq!(state.bad_events, index as u64 + 1, "{kind}");
    }
    assert_eq!(state.books, before);
    assert!(state.pending.is_none() && state.hedged.is_empty());
    assert!(state.last_bad_event.is_some());
}

#[test]
fn a_forecast_run_is_unpriced_until_a_file_made_after_it_arrived_is_in() {
    let (mut state, files, mut session) = priced();
    assert_eq!(state.feed.unpriced_run_since, None);
    let run = |session: &mut Session, ts: u64, model: &str| {
        session.push(
            ts,
            "forecast.run",
            "feed",
            body! {"model": model, "run": "2026-11-10T12:00:00Z", "path": "runs/x.json", "sha256": "00"},
        )
    };
    let arrived = T0 + 600 * SECOND;
    apply(
        &mut state,
        &files,
        run(&mut session, arrived, "ecmwf_ifs025"),
    );
    assert_eq!(state.feed.unpriced_run_since, Some(arrived));
    // a second run while the first is unpriced does not move the mark
    apply(
        &mut state,
        &files,
        run(&mut session, arrived + 60 * SECOND, "ncep_gfs013"),
    );
    assert_eq!(state.feed.unpriced_run_since, Some(arrived));
    assert_eq!(state.feed.runs.len(), 2);
    assert_eq!(state.to_json()["feed"]["unpriced_run_since"], arrived);

    let file = |fetched: Option<u64>, fair: f64| -> Vec<u8> {
        let mut value: maker_log::serde_json::Value =
            maker_log::serde_json::from_slice(&price_file("2026-11-10", rows())).unwrap();
        value["rows"][0]["fair"] = fair.into();
        if let Some(at) = fetched {
            value["live_fetched_ts"] = at.into();
        }
        maker_log::serde_json::to_vec(&value).unwrap()
    };
    // a file whose forecasts were fetched before the run arrived does not have it
    let stale = session.price_file(
        arrived + 120 * SECOND,
        &files,
        "2026-11-10",
        file(Some(arrived - SECOND), 19.5),
    );
    apply(&mut state, &files, stale);
    assert_eq!(
        state.price_file.as_ref().unwrap().fetched_ts,
        Some(arrived - SECOND)
    );
    assert_eq!(state.feed.unpriced_run_since, Some(arrived));
    assert_eq!(state.feed.unpriced_since, None);
    // one fetched after it does
    let fresh = session.price_file(
        arrived + 400 * SECOND,
        &files,
        "2026-11-10",
        file(Some(arrived + 130 * SECOND), 19.6),
    );
    apply(&mut state, &files, fresh);
    assert_eq!(state.feed.unpriced_run_since, None);

    // a file that does not say when it fetched is taken to have every run before it
    apply(
        &mut state,
        &files,
        run(&mut session, arrived + 500 * SECOND, "dwd_icon"),
    );
    assert!(state.feed.unpriced_run_since.is_some());
    let silent = session.price_file(
        arrived + 600 * SECOND,
        &files,
        "2026-11-10",
        file(None, 19.7),
    );
    apply(&mut state, &files, silent);
    assert_eq!(state.price_file.as_ref().unwrap().fetched_ts, None);
    assert_eq!(state.feed.unpriced_run_since, None);
}
