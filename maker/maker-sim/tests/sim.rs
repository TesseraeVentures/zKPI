//! The simulator: seeded, repeatable, and its session replays like a live one.

use maker_log::serde_json::Value;
use maker_pricing::GuardWindow;
use maker_reconcile::{Maker, Settings, check_replay};
use maker_sim::{
    Arrivals, Report, Rng, RunGroup, SimSettings, Synthetic, simulate, synthetic,
    synthetic_arrivals, synthetic_capture, synthetic_capture_delayed, with_quoting,
};
use maker_state::testing::{price_file, row};

const T0: u64 = 1_794_268_800_000_000_000; // 2026-11-10 00:00:00 UTC

fn base() -> Vec<u8> {
    price_file(
        "2026-11-10",
        vec![
            row("dallas_tavg", "1D", 1, 19.445166, 0.806, -5.8396),
            row("dallas_tavg", "1M", 30, 13.587994, 0.2835, -0.25516),
            row("ercot_west_wind3", "1W", 7, 371.25, 21.5, 3.5),
            row("phoenix_tavg", "1W", 7, 21.2, 0.41, -0.6),
        ],
    )
}

/// Four days, a tick every 20 s, a new price file every six hours.
fn run(
    settings: SimSettings,
) -> (
    Report,
    Vec<maker_log::Event>,
    std::rc::Rc<maker_state::testing::MemoryFiles>,
) {
    let (capture, files) = synthetic_capture(&base(), T0, 4, 20, 6 * 3_600, 7).unwrap();
    let outcome = simulate(&capture, files.clone(), settings).unwrap();
    (outcome.report, outcome.log, files)
}

/// Many uninformed traders, so a few days say something.
fn busy() -> SimSettings {
    SimSettings {
        uninformed_per_day: Some(40.0),
        ..SimSettings::default()
    }
}

#[test]
fn the_same_seed_and_capture_give_the_same_result() {
    let (first, first_log, _) = run(busy());
    let (again, again_log, _) = run(busy());
    assert_eq!(first, again);
    assert_eq!(first_log, again_log);
    assert_eq!(first.to_json().to_string(), again.to_json().to_string());
    assert_eq!(first.markdown(), again.markdown());
    let (other, _, _) = run(SimSettings { seed: 2, ..busy() });
    assert!(!other.decisions.is_empty());
    assert_ne!(
        other.to_json()["house_profit"],
        first.to_json()["house_profit"]
    );
    assert_ne!(other.state, first.state);
}

#[test]
fn the_report_gives_house_profit_by_market_and_the_books_balance() {
    let (report, _, _) = run(busy());
    assert_eq!(report.price_files, 16);
    assert_eq!(report.updates_landed, 16);
    assert!(
        report.ticks > 17_000 && report.uninformed_fills > 100,
        "{report:?}"
    );
    let names: Vec<&str> = report.markets.iter().map(|m| m.market.as_str()).collect();
    assert_eq!(names, ["dallas_tavg", "ercot_west_wind3", "phoenix_tavg"]);
    for market in &report.markets {
        // what the house made is what the traders lost, to the rounding of a float
        let traders = market.from_uninformed + market.from_informed;
        assert!((market.house_profit - traders).abs() < 1e-6, "{market:?}");
        assert!(market.fills > 0 && market.peak_inventory <= 20_000);
    }
    assert_eq!(report.markets[0].by_tenor.len(), 2);
    let json = report.to_json();
    assert_eq!(
        (
            json["simulated"].as_bool(),
            json["settings"]["seed"].as_u64()
        ),
        (Some(true), Some(1))
    );
    assert_eq!(json["markets"].as_array().unwrap().len(), 3);
    let text = report.markdown();
    assert!(text.contains("| dallas_tavg |") && text.contains("| all |"));
    assert!(text.contains("not reconciled with real flow"));
}

#[test]
fn uninformed_flow_pays_the_house_and_informed_flow_costs_it() {
    // nobody informed: the house earns the spread from traders who know nothing
    let calm = SimSettings {
        informed_lead_secs: 0,
        ..busy()
    };
    let (uninformed, _, _) = run(calm);
    assert_eq!(uninformed.informed_fills, 0);
    assert!(
        uninformed.house_profit() > 0.0,
        "{}",
        uninformed.house_profit()
    );

    // every market traded by someone who has the next price file ten minutes early
    let sharp = SimSettings {
        informed_lead_secs: 600,
        informed_share: 1.0,
        ..busy()
    };
    let (informed, _, _) = run(sharp);
    assert!(informed.informed_fills > 0);
    let from_informed: f64 = informed.markets.iter().map(|m| m.from_informed).sum();
    assert!(from_informed < 0.0, "the informed made {}", -from_informed);
    assert!(informed.house_profit() < uninformed.house_profit());

    // with no market chosen at a release, knowing early is worth nothing
    let none = SimSettings {
        informed_lead_secs: 600,
        informed_share: 0.0,
        ..busy()
    };
    let (unused, _, _) = run(none);
    assert_eq!(unused.informed_fills, 0);
}

#[test]
fn the_curve_bounds_what_an_informed_trader_takes_however_much_they_ask_for() {
    let patient = SimSettings {
        informed_lead_secs: 1_800,
        informed_share: 1.0,
        ..busy()
    };
    let greedy = SimSettings {
        informed_clip: 50_000,
        ..patient.clone()
    };
    let (one_lot, _, _) = run(patient);
    let (fifty, _, _) = run(greedy);
    let took = |report: &Report| -report.markets.iter().map(|m| m.from_informed).sum::<f64>();
    // asking for fifty lots a tick gets there sooner and no further: each lot costs more
    // than the last, so the trade stops paying long before the house's limits
    assert!(fifty.informed_fills > 0 && took(&fifty) > 0.0);
    assert!(
        took(&fifty) < 1.5 * took(&one_lot),
        "{} against {}",
        took(&fifty),
        took(&one_lot)
    );
    for market in fifty.markets.iter().chain(&one_lot.markets) {
        assert!(market.peak_inventory < 20_000, "{market:?}");
    }
}

#[test]
fn a_simulated_session_replays_like_a_live_one() {
    let settings = SimSettings {
        update_failure_rate: 0.3,
        ..busy()
    };
    let (report, log, files) = run(settings.clone());
    assert!(report.updates_failed > 0 && report.updates_landed > 0);
    let mut fresh = Maker::new(Settings::default(), files);
    let verdict = check_replay(&log, &mut fresh).unwrap();
    assert!(verdict.matches() && verdict.unlogged.is_empty() && verdict.unexpected.is_empty());
    assert_eq!(verdict.decided, report.decisions);
    assert_eq!(fresh.state.digest(), report.state);
    // every fill in it is a paper fill from the simulator, with an opaque trader
    let fills: Vec<&maker_log::Event> = log.iter().filter(|e| e.kind == "paper.fill").collect();
    assert_eq!(
        fills.len() as u64,
        report.uninformed_fills + report.informed_fills
    );
    assert!(fills.iter().all(|e| e.source == "sim"));
}

#[test]
fn a_capture_is_only_the_world_and_a_live_capture_can_be_simulated_too() {
    // the simulated session is itself a capture: its fills and actions are dropped
    // and the world in it gives the same result again
    let (first, log, files) = run(busy());
    let again = simulate(&log, files, busy()).unwrap();
    assert_eq!(again.report, first);
}

#[test]
fn the_generator_is_fixed_for_all_time() {
    let mut rng = Rng::new(42);
    let draws: Vec<u64> = (0..3).map(|_| rng.next_u64()).collect();
    assert_eq!(
        draws,
        [
            1546998764402558742,
            6990951692964543102,
            12544586762248559009
        ]
    );
    let mut rng = Rng::new(42);
    let uniform = rng.uniform();
    assert!((0.0..1.0).contains(&uniform));
    let mean: f64 = (0..20_000).map(|_| rng.normal()).sum::<f64>() / 20_000.0;
    assert!(mean.abs() < 0.03, "{mean}");
    let poisson: u64 = (0..20_000).map(|_| rng.poisson(0.3)).sum();
    assert!((poisson as f64 / 20_000.0 - 0.3).abs() < 0.02);
    assert_eq!(rng.poisson(0.0), 0);
    assert!((0..1_000).all(|_| rng.below(7) < 7));
}

#[test]
fn a_synthetic_capture_is_labelled_by_what_it_holds() {
    let (capture, files) = synthetic_capture(&base(), T0, 1, 60, 3_600, 3).unwrap();
    let files_named: Vec<&maker_log::Event> =
        capture.iter().filter(|e| e.kind == "price.file").collect();
    assert_eq!(files_named.len(), 24);
    use maker_state::Files;
    let first: Value = maker_log::serde_json::from_slice(
        &files.read(files_named[0].text("path").unwrap()).unwrap(),
    )
    .unwrap();
    let last: Value = maker_log::serde_json::from_slice(
        &files.read(files_named[23].text("path").unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(first["rows"][0]["fair"], 19.445166);
    assert_ne!(last["rows"][0]["fair"], first["rows"][0]["fair"]);
    // wind never goes below its floor, however the walk goes
    assert!(last["rows"][2]["fair"].as_f64().unwrap() >= 0.0);
    assert!(
        capture
            .windows(2)
            .all(|pair| pair[1].ts >= pair[0].ts && pair[1].seq == pair[0].seq + 1)
    );
    assert!(synthetic_capture(b"not json", T0, 1, 60, 3_600, 3).is_err());
}

#[test]
fn the_uninformed_can_be_held_still_while_the_house_changes_its_settings() {
    let fills = |settings: SimSettings| run(settings).0.uninformed_fills;
    let own = fills(busy());
    // no taste for distance: every arrival trades. A sharp one: hardly any do
    let any_price = fills(SimSettings {
        uninformed_decay: Some(0.0),
        ..busy()
    });
    let fussy = fills(SimSettings {
        uninformed_decay: Some(60.0),
        ..busy()
    });
    assert!(any_price > own && own > fussy, "{any_price} {own} {fussy}");

    // a house that doubles its floor on the spread, against the same traders, sells less
    let wide = with_quoting(&base(), &[("min_half_spread_moves".to_string(), 1.5)]).unwrap();
    let pinned = SimSettings {
        uninformed_decay: Some(6.0),
        ..busy()
    };
    let (capture, files) = synthetic_capture(&wide, T0, 4, 20, 6 * 3_600, 7).unwrap();
    let wide_fills = simulate(&capture, files, pinned.clone())
        .unwrap()
        .report
        .uninformed_fills;
    assert!(wide_fills < fills(pinned), "{wide_fills}");
}

#[test]
fn quoting_settings_are_replaced_by_name_and_nothing_else_is_touched() {
    let changed = with_quoting(
        &base(),
        &[
            ("min_half_spread_moves".to_string(), 0.5),
            ("surge".to_string(), 4.0),
        ],
    )
    .unwrap();
    let (before, after): (Value, Value) = (
        maker_log::serde_json::from_slice(&base()).unwrap(),
        maker_log::serde_json::from_slice(&changed).unwrap(),
    );
    assert_eq!(after["quoting"]["min_half_spread_moves"], 0.5);
    assert_eq!(after["quoting"]["surge"], 4.0);
    assert_eq!(
        after["quoting"]["fill_decay"],
        before["quoting"]["fill_decay"]
    );
    assert_eq!(after["rows"], before["rows"]);
    assert!(with_quoting(&base(), &[]).is_ok());
    assert!(with_quoting(&base(), &[("half_spread".to_string(), 1.0)]).is_err());
    assert!(with_quoting(&base(), &[("surge".to_string(), f64::NAN)]).is_err());
    assert!(with_quoting(b"{}", &[("surge".to_string(), 1.0)]).is_err());
}

#[test]
fn a_late_house_gets_its_price_files_after_the_scheduled_release() {
    let times = |delay: u64| -> Vec<u64> {
        synthetic_capture_delayed(&base(), T0, 1, 60, 6 * 3_600, delay, 3)
            .unwrap()
            .0
            .iter()
            .filter(|e| e.kind == "price.file")
            .map(|e| (e.ts - T0) / 1_000_000_000)
            .collect()
    };
    assert_eq!(times(0), [60, 21_660, 43_260, 64_860]);
    // twenty minutes late from the second file on, and six hours apart as before
    assert_eq!(times(1_200), [60, 22_860, 44_460, 66_060]);
    let (plain, _) = synthetic_capture(&base(), T0, 1, 60, 6 * 3_600, 3).unwrap();
    let (same, _) = synthetic_capture_delayed(&base(), T0, 1, 60, 6 * 3_600, 0, 3).unwrap();
    assert_eq!(plain, same);
}

#[test]
fn a_guard_before_each_release_costs_the_early_trader_most_of_what_it_took() {
    // traders five minutes early on every market, against a house with and without a guard
    let early = SimSettings {
        informed_share: 1.0,
        informed_clip: 5_000,
        ..busy()
    };
    let mut guarded = early.clone();
    guarded.maker.schedule.guard_secs = 900;
    guarded.maker.schedule.guard_widen_milli = 4_000;
    let taken = |report: &Report| -> f64 { report.markets.iter().map(|m| m.from_informed).sum() };
    let (open, _, _) = run(early);
    let (shut, log, files) = run(guarded.clone());
    assert!(
        taken(&open) < -1.0,
        "the early traders took {}",
        taken(&open)
    );
    assert!(
        taken(&shut) > taken(&open) / 2.0,
        "with the guard they took {}, without it {}",
        taken(&shut),
        taken(&open)
    );
    // one more update before each of the releases the capture holds
    assert!(shut.updates_landed > open.updates_landed);
    // and the guarded session replays like any other, under its own settings
    let mut fresh = Maker::new(guarded.maker.clone(), files);
    let verdict = check_replay(&log, &mut fresh).unwrap();
    assert!(verdict.matches(), "{verdict:?}");
}

#[test]
fn a_trader_who_asks_for_an_edge_deals_less_and_keeps_more_of_each_deal() {
    let early = |edge: f64| SimSettings {
        informed_share: 1.0,
        informed_min_edge: edge,
        ..busy()
    };
    let (any, _, _) = run(early(0.0));
    let (picky, _, _) = run(early(1.0));
    let (never, _, _) = run(early(1_000.0));
    assert!(any.informed_fills > picky.informed_fills && picky.informed_fills > 0);
    assert_eq!(never.informed_fills, 0);
    let per_fill = |report: &Report| -> f64 {
        report.markets.iter().map(|m| m.from_informed).sum::<f64>() / report.informed_fills as f64
    };
    // the house loses more on each fill to the one who waits for a round trip that pays
    assert!(
        per_fill(&picky) < per_fill(&any),
        "{} {}",
        per_fill(&picky),
        per_fill(&any)
    );
    assert!(picky.markdown().contains("by 1 half spread(s)."));
    assert!(!any.markdown().contains("half spread(s)"));
    assert_eq!(picky.to_json()["settings"]["informed_min_edge"], 1.0);
}

/// The house an hour late, with a feed that says a forecast is out `notice`
/// seconds after it is, and traders who read it the moment it is public and
/// take a lot a tick.
fn late_house(notice: Option<u64>, widen_milli: u64) -> Report {
    let plan = Synthetic {
        start: T0,
        days: 4,
        tick_secs: 20,
        every_secs: 6 * 3_600,
        delay_secs: 3_600,
        notice_secs: notice,
        seed: 7,
    };
    let (capture, files) = synthetic(&base(), &plan).unwrap();
    let mut settings = SimSettings {
        informed_share: 1.0,
        informed_lead_secs: 3_600,
        informed_min_edge: 1.0,
        ..busy()
    };
    settings.maker.schedule.release_minutes_utc = vec![]; // no schedule: only the feed
    settings.maker.schedule.guard_widen_milli = widen_milli;
    simulate(&capture, files, settings).unwrap().report
}

#[test]
fn a_notice_from_the_feed_saves_only_what_it_beats_the_early_trader_to() {
    let taken = |report: &Report| -> f64 { report.markets.iter().map(|m| m.from_informed).sum() };
    let blind = late_house(None, 4_000);
    let at_once = late_house(Some(0), 4_000);
    let two_minutes = late_house(Some(120), 4_000);
    let ignored = late_house(Some(0), 1_000);
    assert!(taken(&blind) < -1.0, "{}", taken(&blind));
    // told in the same tick, the house is wide before the second lot: most is saved
    assert!(
        taken(&at_once) > taken(&blind) / 2.0,
        "at once {}, blind {}",
        taken(&at_once),
        taken(&blind)
    );
    // told two minutes on, the early trader has already taken nearly all there was
    assert!(taken(&two_minutes) < taken(&at_once));
    assert!(taken(&two_minutes) < taken(&blind) * 0.8);
    assert!(taken(&two_minutes) >= taken(&blind));
    // the notice does nothing by itself: it is the guard that acts on it
    assert_eq!(taken(&ignored), taken(&blind));
    assert!(at_once.updates_landed > blind.updates_landed);

    let plan = Synthetic {
        start: T0,
        days: 1,
        tick_secs: 60,
        every_secs: 6 * 3_600,
        delay_secs: 1_200,
        notice_secs: Some(300),
        seed: 3,
    };
    let (capture, _) = synthetic(&base(), &plan).unwrap();
    let at = |kind: &str| -> Vec<u64> {
        capture
            .iter()
            .filter(|e| e.kind == kind)
            .map(|e| (e.ts - T0) / 1_000_000_000)
            .collect()
    };
    // public at 6 h, 12 h and 18 h past the first file: the notice 5 minutes on, the file 20
    assert_eq!(at("forecast.run"), [21_960, 43_560, 65_160]);
    assert_eq!(at("price.file"), [60, 22_860, 44_460, 66_060]);
    assert!(
        synthetic(
            &base(),
            &Synthetic {
                notice_secs: Some(1_201),
                ..plan
            }
        )
        .is_err()
    );
}

fn group(model: &str, run_hour: u32, waits_secs: &[u64]) -> RunGroup {
    RunGroup {
        model: model.into(),
        run_hour,
        waits_secs: waits_secs.to_vec(),
        moves: Default::default(),
    }
}

#[test]
fn a_capture_of_arrivals_has_each_run_public_then_noticed_then_priced() {
    // two models' 06:00 runs, public 3 h 20 min and 3 h 21 min after they start, noticed
    // four minutes on, and a reprice of four minutes, one at a time
    let plan = Arrivals {
        start: T0,
        days: 1,
        tick_secs: 60,
        groups: vec![
            group("dwd_icon", 6, &[12_000]),
            group("ncep_gfs013", 6, &[12_060]),
        ],
        notice_secs: vec![240],
        reprice_secs: 240,
        seed: 3,
    };
    let capture = synthetic_arrivals(&base(), &plan).unwrap();
    let seconds = |ts: u64| (ts - T0) / 1_000_000_000;
    let at = |kind: &str| -> Vec<u64> {
        capture
            .events
            .iter()
            .filter(|e| e.kind == kind)
            .map(|e| seconds(e.ts))
            .collect()
    };
    assert_eq!(capture.runs, 2);
    assert_eq!(at("forecast.run"), [33_840, 33_900]);
    assert_eq!(at("price.file"), [60, 34_080, 34_320]);
    let public: Vec<(u64, u64)> = capture
        .public_at
        .iter()
        .map(|(file, public)| (seconds(*file), seconds(*public)))
        .collect();
    assert_eq!(public, [(34_080, 33_600), (34_320, 33_660)]);
    let runs: Vec<(&str, &str)> = capture
        .events
        .iter()
        .filter(|e| e.kind == "forecast.run")
        .map(|e| (e.text("model").unwrap(), e.text("run").unwrap()))
        .collect();
    assert_eq!(
        runs,
        [
            ("dwd_icon", "2026-11-10T06:00:00Z"),
            ("ncep_gfs013", "2026-11-10T06:00:00Z")
        ]
    );
    // each file says its forecasts were fetched when its reprice began: the first at its
    // run's notice, the second when the first reprice was done
    let fetched: Vec<u64> = capture
        .events
        .iter()
        .filter(|e| e.kind == "price.file")
        .map(|e| {
            let bytes = maker_state::Files::read(&*capture.files, e.text("path").unwrap()).unwrap();
            let file: Value = maker_log::serde_json::from_slice(&bytes).unwrap();
            seconds(file["live_fetched_ts"].as_u64().unwrap())
        })
        .collect();
    assert_eq!(fetched, [0, 33_840, 34_080]);

    // the same plan gives the same capture, and another seed another walk
    let again = synthetic_arrivals(&base(), &plan).unwrap();
    assert_eq!(capture.events, again.events);
    let other = synthetic_arrivals(
        &base(),
        &Arrivals {
            seed: 4,
            ..plan.clone()
        },
    )
    .unwrap();
    assert_ne!(capture.events, other.events);
    assert_eq!(capture.public_at, other.public_at); // with one wait to draw, the times are the same

    // a run moves a tenor by the size its group gives, and the others by an even share
    let fair = |capture: &maker_sim::ArrivalCapture, tenor: &str| -> Vec<f64> {
        capture
            .events
            .iter()
            .filter(|e| e.kind == "price.file")
            .map(|e| {
                let bytes =
                    maker_state::Files::read(&*capture.files, e.text("path").unwrap()).unwrap();
                let file: Value = maker_log::serde_json::from_slice(&bytes).unwrap();
                file["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["anchor"] == tenor)
                    .unwrap()["fair"]
                    .as_f64()
                    .unwrap()
            })
            .collect()
    };
    let mut still = plan.clone();
    still.groups[0].moves = [("1D".to_string(), 0.0)].into_iter().collect();
    still.groups[1].moves = [("1D".to_string(), 0.0), ("1M".to_string(), 0.0)]
        .into_iter()
        .collect();
    let held = synthetic_arrivals(&base(), &still).unwrap();
    let (day, month) = (fair(&held, "1D"), fair(&held, "1M"));
    assert!(day[0] == day[1] && day[1] == day[2], "{day:?}");
    assert!(month[0] != month[1] && month[1] == month[2], "{month:?}");
    // the other tenors and the times are as they were
    assert_eq!(fair(&held, "1W")[..2], fair(&capture, "1W")[..2]);
    assert_eq!(held.public_at, capture.public_at);

    for bad in [
        Arrivals {
            groups: vec![],
            ..plan.clone()
        },
        Arrivals {
            notice_secs: vec![],
            ..plan.clone()
        },
        Arrivals {
            groups: vec![group("dwd_icon", 6, &[])],
            ..plan.clone()
        },
        Arrivals {
            groups: vec![group("dwd_icon", 24, &[12_000])],
            ..plan.clone()
        },
    ] {
        assert!(synthetic_arrivals(&base(), &bad).is_err(), "{bad:?}");
    }
}

/// Three days of three models' four runs, each public within an hour of its usual time.
fn arrivals(settings: SimSettings) -> (Report, Vec<maker_log::Event>, SimSettings) {
    let groups: Vec<RunGroup> = ["dwd_icon", "ecmwf_ifs025", "ncep_gfs013"]
        .iter()
        .enumerate()
        .flat_map(|(index, model)| {
            [0u32, 6, 12, 18].map(|hour| {
                let usual = 12_000 + 7_200 * index as u64;
                group(model, hour, &[usual, usual + 1_500, usual + 3_300])
            })
        })
        .collect();
    let plan = Arrivals {
        start: T0,
        days: 3,
        tick_secs: 20,
        groups,
        notice_secs: vec![20, 140, 280],
        reprice_secs: 240,
        seed: 7,
    };
    let capture = synthetic_arrivals(&base(), &plan).unwrap();
    assert!(capture.runs >= 30, "{}", capture.runs);
    let settings = SimSettings {
        public_at: capture.public_at.clone(),
        ..settings
    };
    let outcome = simulate(&capture.events, capture.files.clone(), settings.clone()).unwrap();
    let mut fresh = Maker::new(settings.maker.clone(), capture.files);
    assert!(check_replay(&outcome.log, &mut fresh).unwrap().matches());
    (outcome.report, outcome.log, settings)
}

#[test]
fn a_window_for_each_run_costs_the_reader_of_a_run_most_of_what_they_took() {
    // a trader who reads every run the moment it is public and deals when the round trip pays
    let reader = SimSettings {
        informed_share: 1.0,
        informed_lead_secs: 0,
        informed_min_edge: 1.0,
        informed_clip: 5_000,
        ..busy()
    };
    let taken = |report: &Report| -> f64 { report.markets.iter().map(|m| m.from_informed).sum() };
    let (open, _, _) = arrivals(reader.clone());
    assert!(taken(&open) < -0.5, "{}", taken(&open));
    assert!(open.informed_fills > 0);
    assert_eq!(open.guard_wide_secs, 0);
    assert!(!open.markdown().contains("guard's wider spread"));

    // told by the feed: wide only once the notice is in, after the trader began
    let mut told = reader.clone();
    told.maker.schedule.guard_widen_milli = 4_000;
    let (told, _, _) = arrivals(told);
    assert!(told.guard_wide_secs > 0);
    assert!(taken(&told) < -0.5, "{}", taken(&told));

    // a window for each run, from five minutes before its earliest wait to five after its latest
    let mut windowed = reader.clone();
    windowed.maker.schedule.guard_widen_milli = 4_000;
    windowed.maker.schedule.guard_windows = ["dwd_icon", "ecmwf_ifs025", "ncep_gfs013"]
        .iter()
        .enumerate()
        .flat_map(|(index, model)| {
            [0u32, 6, 12, 18].map(|run_hour| GuardWindow {
                model: model.to_string(),
                run_hour,
                opens_after_mins: 195 + 120 * index as u32,
                closes_after_mins: 260 + 120 * index as u32,
            })
        })
        .collect();
    let (shut, log, _) = arrivals(windowed.clone());
    assert!(
        taken(&shut) > taken(&open) / 4.0 && taken(&shut) > taken(&told) / 4.0,
        "with a window for each run they took {}, told {}, with no guard {}",
        taken(&shut),
        taken(&told),
        taken(&open)
    );
    // the windows are wide for longer than the notice alone, and say so
    assert!(shut.guard_wide_secs > told.guard_wide_secs);
    assert!(shut.guard_wide_secs < 3 * 86_400 / 2);
    assert_eq!(shut.to_json()["guard_wide_secs"], shut.guard_wide_secs);
    assert!(
        shut.markdown()
            .contains("guard's wider spread was on chain for")
    );
    assert!(log.iter().any(|e| e.kind == "forecast.run"));

    // a trader ahead of the public time by more than the window's margin is not covered
    let (ahead, _, _) = arrivals(SimSettings {
        informed_lead_secs: 1_800,
        ..windowed
    });
    assert!(
        taken(&ahead) < taken(&shut),
        "{} {}",
        taken(&ahead),
        taken(&shut)
    );

    // with no trader named informed, the public times change nothing
    let (quiet, _, _) = arrivals(SimSettings {
        informed_share: 0.0,
        ..reader
    });
    assert_eq!(quiet.informed_fills, 0);
}
