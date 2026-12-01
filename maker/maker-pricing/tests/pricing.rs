//! The pricing machine against `wat/quoting.py`, and its release fields.

use maker_log::decimal::Price;
use maker_log::serde_json::{self, Value};
use maker_pricing::{
    CURVE_ONE, GUARD_NONE, GuardWindow, Schedule, curve, entry, gap, guard, guard_due, guard_over,
    moved, next_release, run_time, wanted, window_open,
};
use maker_state::testing::{MemoryFiles, Session, price_file, row};
use maker_state::{DAY_NS, Entry, Key, State};
use whether_fill::Quoting;

const T0: u64 = 1_794_300_000_000_000_000; // 2026-11-10 08:40:00 UTC
const SECOND: u64 = 1_000_000_000;
const MINUTE: u64 = 60 * SECOND;

fn quoting() -> Quoting {
    serde_json::from_value(maker_state::testing::quoting()).unwrap()
}

fn priced() -> (State, MemoryFiles, Session) {
    let (mut state, files, mut session) = (State::new(), MemoryFiles::new(), Session::new());
    state.apply(&session.slot(T0, 1_000, true), &files);
    let rows = vec![
        row(
            "dallas_tavg",
            "1D",
            1,
            19.445166,
            0.8060035832441987,
            -5.8396,
        ),
        row(
            "dallas_tavg",
            "1M",
            30,
            13.587994,
            0.2835033136979594,
            -0.25516,
        ),
        row("ercot_west_wind3", "1W", 7, 371.25, 21.5, 3.5),
    ];
    state.apply(
        &session.price_file(T0, &files, "2026-11-10", price_file("2026-11-10", rows)),
        &files,
    );
    (state, files, session)
}

#[test]
fn the_two_curve_numbers_are_the_python_quoting_rules() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("pricing_cases.json")).unwrap();
    assert!(cases.len() >= 300, "the case file is thin: {}", cases.len());
    let quoting = quoting();
    for case in &cases {
        let label = format!("{} {}", case["market"], case["tenor"]);
        let (half, slope) = curve(case["daily_move"].as_f64().unwrap(), &quoting).unwrap();
        for (got, field) in [(half, "half_spread"), (slope, "slope")] {
            let python = case[field].as_f64().unwrap() * CURVE_ONE;
            // a billionth of the unit, or the last places of a 64-bit float for a large one
            assert!(
                (got as f64 - python).abs() <= 0.5 + python * 1e-12,
                "{field} {label}: {got} against {python}"
            );
        }
        assert!(0 < slope && slope < half, "{label}");
    }
}

#[test]
fn a_curve_the_program_cannot_hold_is_not_made() {
    let quoting = quoting();
    assert!(curve(0.8, &quoting).is_some());
    assert_eq!(curve(f64::NAN, &quoting), None);
    assert_eq!(curve(f64::INFINITY, &quoting), None);
    assert_eq!(curve(1e12, &quoting), None);
    assert_eq!(curve(-1.0, &quoting), None);
}

#[test]
fn the_next_release_is_the_first_scheduled_minute_after_now() {
    let schedule = Schedule::default(); // 00:00, 06:00, 12:00, 18:00 UTC
    let day = T0 / DAY_NS * DAY_NS;
    assert_eq!(next_release(T0, &schedule), Some(day + 720 * MINUTE));
    assert_eq!(
        next_release(day + 720 * MINUTE, &schedule),
        Some(day + 1_080 * MINUTE)
    );
    assert_eq!(
        next_release(day + 1_080 * MINUTE + 1, &schedule),
        Some(day + DAY_NS)
    );
    let untidy = Schedule {
        release_minutes_utc: vec![1_080, 30, 30, 1_500],
        ..Schedule::default()
    };
    assert_eq!(next_release(day, &untidy), Some(day + 30 * MINUTE));
    assert_eq!(
        next_release(day + 31 * MINUTE, &untidy),
        Some(day + 60 * MINUTE)
    ); // 1500 is 01:00
    let none = Schedule {
        release_minutes_utc: vec![],
        ..Schedule::default()
    };
    assert_eq!(next_release(T0, &none), None);
}

#[test]
fn an_entry_carries_the_models_fair_value_and_the_release_in_slots() {
    let (state, _files, _session) = priced();
    let file = state.price_file.clone().unwrap();
    let schedule = Schedule::default();
    let key = Key::new("dallas_tavg", "1D");
    let got = entry(&file, &key, &state, &schedule).unwrap();
    let (half, slope) = curve(0.8060035832441987, &file.quoting).unwrap();
    assert_eq!(
        (got.fair, got.half_spread, got.slope),
        (Price(19_445_166), half, slope)
    );
    // 12:00 UTC is 12,000 seconds on: 30,000 slots of 400 ms after slot 1,000
    assert_eq!(got.release_slot, 1_000 + 30_000);
    assert_eq!(got.release_window_slots, 1_800 * 5 / 2);
    assert_eq!(got.stale_after_slots, 8 * 3_600 * 5 / 2);
    assert_eq!(
        entry(&file, &Key::new("dallas_tavg", "5Y"), &state, &schedule),
        None
    );

    // with no release schedule the window is off, and staleness still holds
    let off = Schedule {
        release_window_secs: 0,
        ..Schedule::default()
    };
    let got = entry(&file, &key, &state, &off).unwrap();
    assert_eq!((got.release_slot, got.release_window_slots), (0, 0));
    assert!(got.stale_after_slots > 0);
}

#[test]
fn the_wanted_curve_has_every_row_or_only_the_markets_named() {
    let (state, _files, _session) = priced();
    let schedule = Schedule::default();
    let all = wanted(&state, &schedule, None);
    assert_eq!(all.len(), 3);
    let wind = ["ercot_west_wind3".to_string()];
    let some = wanted(&state, &schedule, Some(&wind));
    assert_eq!(
        some.keys().map(|k| k.tenor.as_str()).collect::<Vec<_>>(),
        ["1W"]
    );
    assert!(wanted(&State::new(), &schedule, None).is_empty());
    assert!(wanted(&state, &schedule, Some(&[])).is_empty());
}

#[test]
fn moved_measures_the_internal_value_against_the_published_one_in_half_spreads() {
    let (mut state, _files, _session) = priced();
    let key = Key::new("dallas_tavg", "1M");
    assert!(moved(&state, 0, None)); // priced and not published at all
    assert_eq!(gap(&state, &key), None);
    let schedule = Schedule::default();
    for (key, entry) in wanted(&state, &schedule, None) {
        state.published.insert(
            key,
            maker_state::Published {
                entry,
                sequence: 1,
                slot: 1_001,
            },
        );
    }
    assert!(!moved(&state, 0, None));
    assert_eq!(gap(&state, &key).unwrap().0, 0);

    // the chain holds a fair value 0.05 away, against a half spread near 0.0709
    let half = state.published[&key].entry.half_spread;
    let shifted = Entry {
        fair: Price(13_587_994 + 50_000),
        ..state.published[&key].entry
    };
    state.published.get_mut(&key).unwrap().entry = shifted;
    assert_eq!(gap(&state, &key), Some((50_000, half)));
    assert!(moved(&state, 0, None));
    assert!(moved(&state, 500, None)); // more than half a half spread
    assert!(!moved(&state, 1_000, None)); // less than a whole one
    let wind = ["ercot_west_wind3".to_string()];
    assert!(!moved(&state, 0, Some(&wind)));
}

fn guarded() -> Schedule {
    Schedule {
        guard_secs: 900,
        guard_widen_milli: 3_000,
        ..Schedule::default()
    }
}

/// Publish what the house wants now, as the chain would hold it once landed.
fn publish(state: &mut State, schedule: &Schedule) {
    for (key, entry) in wanted(state, schedule, None) {
        state.published.insert(
            key,
            maker_state::Published {
                entry,
                sequence: 1,
                slot: 1_001,
            },
        );
    }
    state.published_file_seq = state.price_file.as_ref().map(|file| file.seq);
}

#[test]
fn the_guard_widens_the_half_spread_only_in_the_minutes_before_a_release() {
    // T0 is 08:40 UTC and the next release is 12:00: the guard starts at 11:45
    let schedule = guarded();
    let release = T0 + 200 * MINUTE;
    let at = |ts: u64| {
        let mut state = State::new();
        state.ts = ts;
        state
    };
    assert_eq!(guard(&at(T0), &schedule), GUARD_NONE);
    assert_eq!(guard(&at(release - 15 * MINUTE - 1), &schedule), GUARD_NONE);
    assert_eq!(guard(&at(release - 15 * MINUTE), &schedule), 3_000);
    assert_eq!(guard(&at(release - 1), &schedule), 3_000);
    assert_eq!(guard(&at(release), &schedule), GUARD_NONE); // the release itself is the program's
    // off unless both numbers say otherwise
    assert_eq!(guard(&at(release - 1), &Schedule::default()), GUARD_NONE);
    let no_width = Schedule {
        guard_widen_milli: GUARD_NONE,
        ..guarded()
    };
    assert_eq!(guard(&at(release - 1), &no_width), GUARD_NONE);
    let no_releases = Schedule {
        release_minutes_utc: vec![],
        ..guarded()
    };
    assert_eq!(guard(&at(release - 1), &no_releases), GUARD_NONE);

    let (mut state, files, mut session) = priced();
    let file = state.price_file.clone().unwrap();
    let key = Key::new("dallas_tavg", "1D");
    let plain = entry(&file, &key, &state, &schedule).unwrap();
    state.apply(&session.tick(release - 10 * MINUTE), &files);
    let wide = entry(&file, &key, &state, &schedule).unwrap();
    assert_eq!(
        (wide.fair, wide.half_spread, wide.slope),
        (plain.fair, plain.half_spread * 3, plain.slope)
    );
    assert_eq!(wide.release_slot, plain.release_slot); // the release it guards
    // a half spread no program could hold is no entry at all
    let absurd = Schedule {
        guard_widen_milli: u64::MAX,
        ..guarded()
    };
    assert_eq!(entry(&file, &key, &state, &absurd), None);
}

#[test]
fn a_price_published_again_takes_only_what_is_left_of_its_life() {
    let schedule = guarded();
    let (mut state, files, mut session) = priced();
    let file = state.price_file.clone().unwrap();
    let key = Key::new("dallas_tavg", "1M");
    let first = entry(&file, &key, &state, &schedule).unwrap();
    assert_eq!(first.stale_after_slots, 8 * 3_600 * 5 / 2);
    publish(&mut state, &schedule);

    // three hours on, the same file would go out with five hours left
    state.apply(&session.tick(T0 + 180 * MINUTE), &files);
    let again = entry(&file, &key, &state, &schedule).unwrap();
    assert_eq!(again.stale_after_slots, 5 * 3_600 * 5 / 2);
    // past its life it is one slot from stale, never the zero that means "no limit"
    state.apply(&session.tick(T0 + 9 * 60 * MINUTE), &files);
    assert_eq!(
        entry(&file, &key, &state, &schedule)
            .unwrap()
            .stale_after_slots,
        1
    );
    let no_limit = Schedule {
        stale_after_secs: 0,
        ..guarded()
    };
    assert_eq!(
        entry(&file, &key, &state, &no_limit)
            .unwrap()
            .stale_after_slots,
        0
    );
}

#[test]
fn the_guard_is_due_once_and_never_for_a_price_past_its_life() {
    let schedule = guarded();
    let (mut state, files, mut session) = priced();
    publish(&mut state, &schedule);
    let release = T0 + 200 * MINUTE;
    assert!(!guard_due(&state, &schedule, None)); // not yet in the guard time

    state.apply(&session.tick(release - 10 * MINUTE), &files);
    assert!(guard_due(&state, &schedule, None));
    assert!(!guard_due(&state, &Schedule::default(), None));
    let wind = ["ercot_west_wind3".to_string()];
    assert!(guard_due(&state, &schedule, Some(&wind)));
    assert!(!guard_due(&state, &schedule, Some(&[])));
    assert!(!guard_due(&State::new(), &schedule, None));

    // once the wide curve is what the chain holds, there is nothing more to send
    publish(&mut state, &schedule);
    assert!(!guard_due(&state, &schedule, None));

    // 18:00 UTC comes with no new file: the price is over eight hours old by then
    let (mut state, files, mut session) = priced();
    publish(&mut state, &schedule);
    state.apply(
        &session.tick(release + 6 * 60 * MINUTE - 5 * MINUTE),
        &files,
    );
    assert_eq!(guard(&state, &schedule), 3_000);
    assert!(!guard_due(&state, &schedule, None));
}

#[test]
fn the_guard_holds_from_a_forecast_runs_arrival_until_it_is_priced() {
    // no guard before a release is set: only the width
    let schedule = Schedule {
        guard_secs: 0,
        guard_widen_milli: 4_000,
        ..Schedule::default()
    };
    let (mut state, files, mut session) = priced();
    publish(&mut state, &schedule);
    assert_eq!(guard(&state, &schedule), GUARD_NONE);
    assert!(!guard_due(&state, &schedule, None));

    let arrived = T0 + 10 * MINUTE;
    let run = session.push(
        arrived,
        "forecast.run",
        "feed",
        maker_log::body! {"model": "ecmwf_ifs025", "run": "2026-11-10T00:00:00Z", "path": "runs/x.json", "sha256": "00"},
    );
    state.apply(&run, &files);
    assert_eq!(guard(&state, &schedule), 4_000);
    assert!(guard_due(&state, &schedule, None));
    assert_eq!(guard(&state, &Schedule::default()), GUARD_NONE); // off by default
    let key = Key::new("dallas_tavg", "1D");
    let file = state.price_file.clone().unwrap();
    let narrow = state.published[&key].entry.half_spread;
    assert_eq!(
        entry(&file, &key, &state, &schedule).unwrap().half_spread,
        narrow * 4
    );

    // it holds for as long as the run is unpriced, hours if need be
    state.apply(&session.tick(arrived + 120 * MINUTE), &files);
    assert_eq!(guard(&state, &schedule), 4_000);
    // and ends with the price file made after the run arrived
    let rows = vec![row("dallas_tavg", "1D", 1, 19.9, 0.8060035832441987, -5.8)];
    let next = session.price_file(
        arrived + 125 * MINUTE,
        &files,
        "2026-11-10",
        price_file("2026-11-10", rows),
    );
    state.apply(&next, &files);
    assert_eq!(guard(&state, &schedule), GUARD_NONE);
}

#[test]
fn a_guard_is_over_when_its_width_is_on_chain_and_nothing_calls_for_it() {
    let schedule = Schedule {
        guard_widen_milli: 4_000,
        ..Schedule::default()
    };
    let (mut state, files, mut session) = priced();
    publish(&mut state, &schedule);
    assert!(!guard_over(&state, &schedule, None)); // the usual width is what is published

    let run = session.push(
        T0 + MINUTE,
        "forecast.run",
        "feed",
        maker_log::body! {"model": "ecmwf_ifs025", "run": "2026-11-10T00:00:00Z", "path": "runs/x.json", "sha256": "00"},
    );
    state.apply(&run, &files);
    publish(&mut state, &schedule); // the guard's width is on chain now
    assert!(!guard_over(&state, &schedule, None)); // and the guard still applies

    // the same prices again, made after the run arrived: the guard is over
    let rows = vec![
        row(
            "dallas_tavg",
            "1D",
            1,
            19.445166,
            0.8060035832441987,
            -5.8396,
        ),
        row(
            "dallas_tavg",
            "1M",
            30,
            13.587994,
            0.2835033136979594,
            -0.25516,
        ),
        row("ercot_west_wind3", "1W", 7, 371.25, 21.5, 3.5),
    ];
    let again = session.price_file(
        T0 + 5 * MINUTE,
        &files,
        "2026-11-10",
        price_file("2026-11-10", rows),
    );
    state.apply(&again, &files);
    assert!(!moved(&state, 0, None)); // no fair value has moved
    assert!(guard_over(&state, &schedule, None));
    let wind = ["ercot_west_wind3".to_string()];
    assert!(guard_over(&state, &schedule, Some(&wind)));
    assert!(!guard_over(&state, &schedule, Some(&[])));
    // a maker with no guard set never sees one as over
    assert!(!guard_over(&state, &Schedule::default(), None));
    publish(&mut state, &schedule);
    assert!(!guard_over(&state, &schedule, None));
}

#[test]
fn a_runs_nominal_time_is_read_as_the_feed_writes_it() {
    assert_eq!(run_time("2026-11-10T08:40:00Z"), Some(T0));
    assert_eq!(run_time("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(run_time("2024-02-29T00:00:00Z"), Some(19_782 * DAY_NS));
    assert_eq!(run_time("2024-03-01T00:00:00Z"), Some(19_783 * DAY_NS));
    assert_eq!(
        run_time("2026-12-31T23:59:59Z"),
        Some(run_time("2027-01-01T00:00:00Z").unwrap() - SECOND)
    );
    for bad in [
        "",
        "2026-11-10",
        "2026-11-10 08:40:00Z",
        "2026-11-10T08:40:00+00:00",
        "2026-11-10T08:40:00z",
        "2026-02-29T00:00:00Z",
        "2026-13-01T00:00:00Z",
        "2026-11-00T00:00:00Z",
        "2026-11-10T24:00:00Z",
        "2026-11-10T08:60:00Z",
        "1969-12-31T23:59:59Z",
        "2026-11-1ZT08:40:00Z",
    ] {
        assert_eq!(run_time(bad), None, "{bad}");
    }
}

fn windowed(windows: Vec<GuardWindow>) -> Schedule {
    Schedule {
        guard_widen_milli: 4_000,
        guard_windows: windows,
        ..Schedule::default()
    }
}

fn window(model: &str, run_hour: u32, opens: u32, closes: u32) -> GuardWindow {
    GuardWindow {
        model: model.into(),
        run_hour,
        opens_after_mins: opens,
        closes_after_mins: closes,
    }
}

#[test]
fn a_window_holds_the_guard_from_its_opening_until_its_run_has_come() {
    // T0 is 08:40 UTC. ICON's 06:00 run has been seen between 09:25 and 10:15,
    // so the window opens 200 minutes after the run starts and closes at 260.
    let schedule = windowed(vec![window("dwd_icon", 6, 200, 260)]);
    let (opens, closes) = (T0 + 40 * MINUTE, T0 + 100 * MINUTE);
    let at = |ts: u64, seen: Option<&str>| {
        let mut state = State::new();
        state.ts = ts;
        if let Some(run) = seen {
            state.feed.runs.insert("dwd_icon".into(), run.into());
        }
        state
    };
    assert_eq!(guard(&at(T0, None), &schedule), GUARD_NONE);
    assert_eq!(guard(&at(opens - 1, None), &schedule), GUARD_NONE);
    assert_eq!(guard(&at(opens, None), &schedule), 4_000);
    assert_eq!(guard(&at(closes - 1, None), &schedule), 4_000);
    assert_eq!(guard(&at(closes, None), &schedule), GUARD_NONE);
    // the run before it is not the one waited for
    let earlier = at(opens + MINUTE, Some("2026-11-10T00:00:00Z"));
    assert!(window_open(&earlier, &schedule));
    // the run itself closes the window, and so does a later one
    for seen in ["2026-11-10T06:00:00Z", "2026-11-10T12:00:00Z"] {
        let state = at(opens + MINUTE, Some(seen));
        assert!(!window_open(&state, &schedule), "{seen}");
        assert_eq!(guard(&state, &schedule), GUARD_NONE, "{seen}");
    }
    // a run time that cannot be read is no proof the run has come
    assert!(window_open(
        &at(opens + MINUTE, Some("this morning")),
        &schedule
    ));
    // another model's run is not this one
    let mut other = at(opens + MINUTE, None);
    other
        .feed
        .runs
        .insert("ncep_gfs013".into(), "2026-11-10T06:00:00Z".into());
    assert!(window_open(&other, &schedule));
    // the width is what turns every guard on, and no window is no guard
    let no_width = Schedule {
        guard_widen_milli: GUARD_NONE,
        ..schedule.clone()
    };
    assert_eq!(guard(&at(opens, None), &no_width), GUARD_NONE);
    assert_eq!(guard(&at(opens, None), &windowed(vec![])), GUARD_NONE);
    // the same window every day
    assert_eq!(guard(&at(opens + DAY_NS, None), &schedule), 4_000);
    assert_eq!(
        guard(&at(opens + DAY_NS, Some("2026-11-10T06:00:00Z")), &schedule),
        4_000
    );
}

#[test]
fn a_window_may_open_the_day_after_its_run_and_two_may_overlap() {
    // ECMWF's 18:00 run is public about 01:00 the next day: 420 to 460 minutes after it starts
    let schedule = windowed(vec![
        window("ecmwf_ifs025", 18, 420, 460),
        window("ncep_gfs013", 18, 440, 500),
    ]);
    let midnight = T0 / DAY_NS * DAY_NS + DAY_NS; // 2026-11-11 00:00
    let at = |minutes: u64, ecmwf: &str, gfs: &str| {
        let mut state = State::new();
        state.ts = midnight + minutes * MINUTE;
        state.feed.runs.insert("ecmwf_ifs025".into(), ecmwf.into());
        state.feed.runs.insert("ncep_gfs013".into(), gfs.into());
        state
    };
    let (old, new) = ("2026-11-10T12:00:00Z", "2026-11-10T18:00:00Z");
    assert_eq!(guard(&at(59, old, old), &schedule), GUARD_NONE);
    assert_eq!(guard(&at(60, old, old), &schedule), 4_000); // ECMWF's opens at 01:00
    assert_eq!(guard(&at(70, new, old), &schedule), GUARD_NONE); // it came, and the other is not open yet
    assert_eq!(guard(&at(80, new, old), &schedule), 4_000); // the other opens at 01:20
    assert_eq!(guard(&at(110, new, old), &schedule), 4_000); // past ECMWF's close, inside the other
    assert_eq!(guard(&at(110, new, new), &schedule), GUARD_NONE);
    assert_eq!(guard(&at(140, old, old), &schedule), GUARD_NONE); // both have closed unanswered

    // a window that is not one
    for bad in [
        window("", 6, 200, 260),
        window("dwd_icon", 24, 200, 260),
        window("dwd_icon", 6, 260, 260),
        window("dwd_icon", 6, 300, 260),
        window("dwd_icon", 6, 200, 2_881),
    ] {
        assert!(bad.problem().is_some(), "{bad:?}");
    }
    assert_eq!(window("dwd_icon", 23, 0, 2_880).problem(), None);
}

#[test]
fn a_run_that_comes_inside_its_window_keeps_the_guard_until_it_is_priced() {
    let schedule = windowed(vec![window("dwd_icon", 6, 200, 260)]);
    let (mut state, files, mut session) = priced();
    publish(&mut state, &schedule);
    let opens = T0 + 40 * MINUTE;
    state.apply(&session.tick(opens), &files);
    assert_eq!(guard(&state, &schedule), 4_000);
    assert!(guard_due(&state, &schedule, None));
    publish(&mut state, &schedule);
    assert!(!guard_due(&state, &schedule, None)); // the width is on chain: nothing more to send
    assert!(!guard_over(&state, &schedule, None));

    let run = session.push(
        opens + 10 * MINUTE,
        "forecast.run",
        "feed",
        maker_log::body! {"model": "dwd_icon", "run": "2026-11-10T06:00:00Z", "path": "runs/x.json", "sha256": "00"},
    );
    state.apply(&run, &files);
    assert!(!window_open(&state, &schedule));
    assert_eq!(guard(&state, &schedule), 4_000); // the run is in and not yet priced
    let rows = vec![row("dallas_tavg", "1D", 1, 19.9, 0.8060035832441987, -5.8)];
    let next = session.price_file(
        opens + 14 * MINUTE,
        &files,
        "2026-11-10",
        price_file("2026-11-10", rows),
    );
    state.apply(&next, &files);
    assert_eq!(guard(&state, &schedule), GUARD_NONE); // priced, with the window still open
    assert!(guard_over(&state, &schedule, None));
}

#[test]
fn the_flow_adapters_widening_sets_the_curve_on_the_widened_move() {
    let (mut state, files, mut session) = (State::new(), MemoryFiles::new(), Session::new());
    state.apply(&session.slot(T0, 1_000, true), &files);
    let mut wide = row("dallas_tavg", "1D", 1, 19.4, 0.8, 0.0);
    wide["spread_scale"] = Value::from(1.5);
    let plain = row("dallas_tavg", "1W", 7, 19.4, 0.8, 0.0);
    state.apply(
        &session.price_file(
            T0,
            &files,
            "2026-11-10",
            price_file("2026-11-10", vec![wide, plain]),
        ),
        &files,
    );
    let file = state.price_file.clone().unwrap();
    let schedule = Schedule::default();
    let day = entry(&file, &Key::new("dallas_tavg", "1D"), &state, &schedule).unwrap();
    let week = entry(&file, &Key::new("dallas_tavg", "1W"), &state, &schedule).unwrap();
    assert_eq!(file.rows[&Key::new("dallas_tavg", "1W")].spread_scale, 1.0);
    assert_eq!(
        (day.half_spread, day.slope),
        curve(0.8 * 1.5, &file.quoting).unwrap()
    );
    assert_eq!(
        (week.half_spread, week.slope),
        curve(0.8, &file.quoting).unwrap()
    );
    assert!(day.half_spread > week.half_spread);
}

#[test]
fn a_widening_out_of_bounds_is_refused_with_the_file() {
    for scale in [0.5, 5.0] {
        let mut wide = row("dallas_tavg", "1D", 1, 19.4, 0.8, 0.0);
        wide["spread_scale"] = Value::from(scale);
        let bytes = price_file("2026-11-10", vec![wide]);
        let sha = maker_log::sha256_hex(&bytes);
        let refused = maker_state::PriceFile::parse(&bytes, &sha, "p.json", 0, 0).unwrap_err();
        assert!(refused.contains("spread_scale is from 1 to 4"), "{refused}");
    }
}
