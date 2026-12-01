//! The simulator with the collateral rules: every unit of money is somewhere, the two books
//! agree, the session still replays, and a jump in the price does what the rules say it does.

use std::rc::Rc;

use maker_log::Event;
use maker_log::serde_json::Value;
use maker_reconcile::{Maker, Settings, check_replay};
use maker_run::chain::{slot_at, takes_bundles};
use maker_sim::collateral::{CollateralReport, CollateralSettings, USDC};
use maker_sim::{Report, SimSettings, simulate, synthetic_capture};
use maker_state::testing::{MemoryFiles, Session, price_file, row};

const T0: u64 = 1_794_268_800_000_000_000; // 2026-11-10 00:00:00 UTC
const SECOND: u64 = 1_000_000_000;
const HOUR: u64 = 3_600 * SECOND;

/// Two markets with a daily move of a half and of four tenths, and no roll.
fn rows(dallas: f64, phoenix: f64) -> Vec<Value> {
    vec![
        row("dallas_tavg", "1W", 7, dallas, 0.5, 0.0),
        row("phoenix_tavg", "1M", 30, phoenix, 0.4, 0.0),
    ]
}

/// A day and a half with a tick every 20 s: a price file at the start, and at nine in the
/// morning, between two scheduled releases, one in which Dallas has moved by `moves` daily
/// moves. The issue date is the same in both.
fn jump(moves: f64) -> (Vec<Event>, Rc<MemoryFiles>) {
    jump_at(9, moves)
}

fn jump_at(hour: u64, moves: f64) -> (Vec<Event>, Rc<MemoryFiles>) {
    scripted(&[
        (0, "2026-11-10", rows(20.0, 30.0)),
        (hour, "2026-11-10", rows(20.0 + moves * 0.5, 30.0)),
    ])
}

/// A capture with the price files given, each at its hour, over a day and a half.
fn scripted(files_at: &[(u64, &str, Vec<Value>)]) -> (Vec<Event>, Rc<MemoryFiles>) {
    let files = Rc::new(MemoryFiles::new());
    let mut session = Session::new();
    let mut next = 0;
    let (mut ts, mut tick) = (T0, 0u64);
    while ts <= T0 + 36 * HOUR {
        session.tick(ts);
        if tick % 5 == 0 {
            let slot = slot_at(ts);
            session.slot(ts, slot, takes_bundles(slot));
        }
        if let Some((hour, issue, rows)) = files_at.get(next)
            && ts >= T0 + hour * HOUR
        {
            session.price_file(ts, &files, issue, price_file(issue, rows.clone()));
            next += 1;
        }
        ts += 20 * SECOND;
        tick += 1;
    }
    (session.events, files)
}

/// Many uninformed traders and no informed ones, with the collateral rules as given.
fn busy(collateral: CollateralSettings) -> SimSettings {
    SimSettings {
        uninformed_per_day: Some(150.0),
        informed_lead_secs: 0,
        collateral: Some(collateral),
        ..SimSettings::default()
    }
}

fn run(
    capture: &(Vec<Event>, Rc<MemoryFiles>),
    collateral: CollateralSettings,
) -> (Report, CollateralReport, Vec<Event>) {
    run_with(capture, busy(collateral))
}

/// A fifth of the traders: few enough that those liquidated together do not crowd the curve.
fn quiet(
    capture: &(Vec<Event>, Rc<MemoryFiles>),
    collateral: CollateralSettings,
) -> CollateralReport {
    let settings = SimSettings {
        uninformed_per_day: Some(30.0),
        ..busy(collateral)
    };
    run_with(capture, settings).1
}

fn run_with(
    capture: &(Vec<Event>, Rc<MemoryFiles>),
    settings: SimSettings,
) -> (Report, CollateralReport, Vec<Event>) {
    let outcome = simulate(&capture.0, capture.1.clone(), settings).unwrap();
    let report = outcome
        .report
        .collateral
        .clone()
        .expect("the rules were on");
    assert!(report.balanced, "every unit of money is somewhere");
    (outcome.report, report, outcome.log)
}

fn numbers(text: &str) -> CollateralSettings {
    CollateralSettings::default().with(text).unwrap()
}

#[test]
fn without_the_rules_the_simulator_is_as_it_was() {
    let (capture, files) = synthetic_capture(
        &price_file("2026-11-10", rows(20.0, 30.0)),
        T0,
        2,
        20,
        6 * 3_600,
        7,
    )
    .unwrap();
    let plain = SimSettings {
        uninformed_per_day: Some(40.0),
        informed_lead_secs: 0,
        ..SimSettings::default()
    };
    let outcome = simulate(&capture, files, plain).unwrap();
    assert!(outcome.report.collateral.is_none());
    assert!(outcome.report.to_json().get("collateral").is_none());
    assert!(!outcome.report.markdown().contains("collateral"));
    // the fifty names it has always traded under, and no holder closing on a clock
    assert!(
        outcome
            .log
            .iter()
            .filter(|event| event.kind == "paper.fill")
            .all(|event| event.text("trader").unwrap().starts_with("uninformed"))
    );
}

#[test]
fn the_same_seed_gives_the_same_books_and_the_session_replays() {
    let capture = jump(2.5);
    let (report, collateral, log) = run(&capture, numbers("on"));
    let (again, _, again_log) = run(&capture, numbers("on"));
    assert_eq!(report, again);
    assert_eq!(log, again_log);
    assert_eq!(report.to_json().to_string(), again.to_json().to_string());
    assert!(collateral.opened > 20, "{}", collateral.opened);

    // every fill, forced or asked for, is in the log as a paper fill: so the maker that
    // replays it ends where the simulated one did, and holds what the rules' own books hold
    let mut fresh = Maker::new(Settings::default(), capture.1.clone());
    let verdict = check_replay(&log, &mut fresh).unwrap();
    assert!(verdict.matches() && verdict.unlogged.is_empty() && verdict.unexpected.is_empty());
    assert_eq!(fresh.state.digest(), report.state);
    let open = fresh
        .state
        .positions
        .values()
        .flat_map(|held| held.values())
        .filter(|position| position.lots != 0)
        .count() as u64;
    assert_eq!(open, collateral.open_at_end);
    // the house made in money what its own book says it made in daily moves, less what
    // positions with no margin left still owed it, to within what rounding each fill against
    // the trader adds up to
    assert!(collateral.liquidations > 0);
    let moves =
        (collateral.house() + collateral.maker_bore) as f64 / collateral.settings.move_value as f64;
    assert!(
        (moves - report.house_profit()).abs() < 0.05,
        "{moves} against {}",
        report.house_profit()
    );
}

#[test]
fn a_move_past_maintenance_liquidates_and_one_past_the_margin_is_paid_for() {
    // nothing moves: no one is liquidated
    let (_, calm, _) = run(&jump(0.0), numbers("on"));
    assert_eq!((calm.liquidations, calm.margin_gone), (0, 0));
    assert!(calm.closed > 0, "holders trade out when their time comes");

    // two and a half daily moves against four of margin and two of maintenance: the losing
    // side is liquidated in part, pays its penalty, and no margin runs out
    let part = quiet(&jump(2.5), numbers("on"));
    assert!(part.liquidations > 0);
    assert_eq!(part.margin_gone, 0);
    assert_eq!((part.fund_paid, part.maker_bore), (0, 0));
    assert_eq!(part.whole, 0, "each is closed in part");
    assert!(part.share_closed / (part.liquidations as f64) > 0.2);
    assert!(part.penalties_fund > 0);
    assert!((part.penalties_keeper - part.penalties_fund).abs() <= part.liquidations as i64);
    assert_eq!(part.fund_end, part.penalties_fund);
    assert_eq!(part.keeper_end, part.penalties_keeper);
    let tenor = &part.by_tenor["1W"];
    assert_eq!(tenor.liquidated, part.positions_liquidated);
    assert_eq!(part.by_tenor["1M"].liquidated, 0, "Phoenix did not move");
    assert_eq!((tenor.days, part.by_tenor["1M"].days), (7, 30));
    // the step is in the report as the price files gave it: two and a half daily moves, once
    assert_eq!(tenor.steps, [1.0, 2.5, 2.5, 2.5]);

    // six daily moves: the margin is gone, and with no fund the house bears what is owed
    let six = quiet(&jump(6.0), numbers("mark_max_move=10"));
    assert!(six.margin_gone > 0);
    assert!(six.maker_bore > 0);
    assert_eq!(
        six.fund_paid, 0,
        "the fund had nothing when the first of them came"
    );
    assert_eq!(six.worst_day, six.maker_bore);
    assert_eq!(six.by_tenor["1W"].margin_gone, six.margin_gone);
    // with a fund that holds enough, the fund pays all of it and the house none
    let funded = quiet(&jump(6.0), numbers("mark_max_move=10,fund_start=5000"));
    assert_eq!(funded.margin_gone, six.margin_gone);
    assert_eq!(funded.maker_bore, 0);
    assert_eq!(funded.fund_paid, six.maker_bore);
    assert_eq!(funded.fund_low, 5_000 * USDC - funded.fund_paid);

    // more margin, fewer liquidations: eight and four ride out the smaller move untouched
    let wide = quiet(&jump(2.5), numbers("k_init=8,k_maint=4"));
    assert_eq!(wide.liquidations, 0);
    // and so does a trader who posts twice the margin asked for
    let cushioned = quiet(&jump(2.5), numbers("cushion=2"));
    assert_eq!(cushioned.liquidations, 0);
}

#[test]
fn a_wave_of_liquidations_pays_the_curves_surge() {
    // many positions liquidated in one slot fill against one curve, which charges each more
    // than the last, as it would a swarm: the last of them lose their margin to it on a move
    // that left the first with plenty
    let (_, wave, _) = run(&jump(2.5), numbers("on"));
    assert!(wave.liquidations > 10, "{}", wave.liquidations);
    assert!(wave.margin_gone > 0);
    // the what-if: closed at the mark, the same positions keep what the move left them
    let (_, at_mark, _) = run(&jump(2.5), numbers("exit_at_mark=1"));
    assert!(at_mark.liquidations > 5, "{}", at_mark.liquidations);
    // each is liquidated once, in part: none is pushed below maintenance again by its exit
    assert_eq!(at_mark.liquidations, at_mark.positions_liquidated);
    assert!(wave.liquidations > wave.positions_liquidated);
    assert_eq!(at_mark.margin_gone, 0);
    assert_eq!(at_mark.at_mark, at_mark.liquidations);
}

#[test]
fn the_marks_limit_holds_a_large_move_until_a_keeper_moves_it_again() {
    let (_, held, _) = run(&jump(7.0), numbers("mark_max_move=3,mark_every_secs=120"));
    // seven moves at three a time is three updates, two of them held short
    assert_eq!(held.marks_held, 2);
    assert!(
        (240..=280).contains(&held.longest_lag_secs),
        "{}",
        held.longest_lag_secs
    );
    let (_, free, _) = run(&jump(7.0), numbers("mark_max_move=10"));
    assert_eq!((free.marks_held, free.longest_lag_secs), (0, 0));
}

#[test]
fn the_fee_is_split_between_the_fund_and_the_treasury_and_costs_some_fills() {
    let capture = jump(0.0);
    let (free_report, free, _) = run(&capture, numbers("on"));
    assert_eq!((free.fees, free.treasury_end), (0, 0));

    // a twentieth of a daily move a lot, a fifth of it to the fund until it holds two units
    let (report, charged, _) = run(&capture, numbers("fee=0.05,fund_target=2"));
    assert!(charged.fees > 0);
    assert_eq!(charged.fees, charged.fees_fund + charged.fees_treasury);
    assert_eq!(charged.fees_fund, 2 * USDC, "the fund stops at its target");
    assert_eq!(charged.treasury_end, charged.fees_treasury);
    assert_eq!(charged.fund_end, 2 * USDC);
    // half a unit of money a lot, on every lot that traded
    let lots: i64 = report.markets.iter().map(|market| market.volume).sum();
    assert_eq!(charged.fees, lots / 1_000 * USDC / 2);
    // a fee is distance from fair value in a trader's eyes: fewer of them trade
    assert!(report.uninformed_fills < free_report.uninformed_fills);
    // with no target the fund takes no share of it
    let (_, untargeted, _) = run(&capture, numbers("fee=0.05"));
    assert_eq!(untargeted.fees_fund, 0);
    // with a share from the target up it goes on taking that: more than its two units, and
    // less than the fifth it took below them
    let (_, above, _) = run(
        &capture,
        numbers("fee=0.05,fund_target=2,fund_share_above=0.02"),
    );
    assert_eq!(above.fees, charged.fees);
    assert!(above.fees_fund > 2 * USDC, "{}", above.fees_fund);
    assert!(above.fees_fund < above.fees / 5, "{}", above.fees_fund);
    assert_eq!(above.fund_end, above.fees_fund);
    // and all of it, if the platform says so
    let (_, all, _) = run(
        &capture,
        numbers("fee=0.05,fund_share=0,fund_share_above=1"),
    );
    assert_eq!((all.fees_fund, all.fees_treasury), (all.fees, 0));
}

#[test]
fn at_a_roll_the_mark_moves_by_the_roll_before_its_limit() {
    // Dallas is due to rise six daily moves when its window rolls, says so in its roll, and
    // does. The mark may move three at once.
    let rolling = |fair: f64| {
        vec![
            row("dallas_tavg", "1W", 7, fair, 0.5, 3.0),
            row("phoenix_tavg", "1M", 30, 30.0, 0.4, 0.0),
        ]
    };
    let capture = scripted(&[
        (0, "2026-11-10", rolling(20.0)),
        (24, "2026-11-11", rolling(23.0)),
    ]);
    // the rule: funding charges the six, the mark is carried over by the same six, and the
    // limit has nothing left to hold. No one is touched.
    let (_, carried, _) = run(&capture, numbers("hold_days=5,mark_every_secs=600"));
    assert!(carried.settings.mark_with_roll);
    assert_eq!(carried.fundings, 1);
    assert_eq!((carried.marks_held, carried.liquidations), (0, 0));
    // the rule as it was: the longs have paid six and are valued on three until a keeper
    // moves the mark again, and they are liquidated for nothing in that time
    let (_, held, _) = run(
        &capture,
        numbers("hold_days=5,mark_every_secs=600,mark_with_roll=0"),
    );
    assert_eq!(held.fundings, 1);
    assert_eq!(held.marks_held, 1);
    assert!(held.liquidations > 5, "{}", held.liquidations);
}

#[test]
fn a_pool_that_cannot_cover_a_trade_refuses_it() {
    // one lot of exposure needs forty units in the pool: with thirty nothing ever opens
    let (report, short, _) = run(&jump(0.0), numbers("pool_start=30"));
    assert_eq!((short.opened, report.uninformed_fills), (0, 0));
    assert!(short.refused_pool > 0);
    assert_eq!(short.pool_end, 30 * USDC);
    // with enough for one lot some open and others are refused. Nothing moves, so the pool
    // only gains the spread, and it never has to hold more than it does
    let (_, some, _) = run(&jump(0.0), numbers("pool_start=60"));
    assert!(some.opened > 0 && some.refused_pool > 0);
    assert_eq!(some.pool_low, 60 * USDC);
    assert!(some.peak_required <= some.pool_end);
}

#[test]
fn funding_at_midnight_and_the_roll_in_the_price_are_two_moments() {
    // Dallas is due to rise three daily moves when its window rolls, and says so in its roll.
    // The price file of the new issue date comes forty minutes after midnight.
    let rolling = |fair: f64| {
        vec![
            row("dallas_tavg", "1W", 7, fair, 0.5, 1.5),
            row("phoenix_tavg", "1M", 30, 30.0, 0.4, 0.0),
        ]
    };
    let capture = {
        let files = Rc::new(MemoryFiles::new());
        let mut session = Session::new();
        let (mut ts, mut tick) = (T0 + 12 * HOUR, 0u64);
        let mut next = 0;
        let plan = [
            (T0 + 12 * HOUR, "2026-11-10", rolling(20.0)),
            (
                T0 + 24 * HOUR + 40 * 60 * SECOND,
                "2026-11-11",
                rolling(21.5),
            ),
        ];
        while ts <= T0 + 30 * HOUR {
            session.tick(ts);
            if tick % 5 == 0 {
                let slot = slot_at(ts);
                session.slot(ts, slot, takes_bundles(slot));
            }
            if let Some((at, issue, rows)) = plan.get(next)
                && ts >= *at
            {
                session.price_file(ts, &files, issue, price_file(issue, rows.clone()));
                next += 1;
            }
            ts += 20 * SECOND;
            tick += 1;
        }
        (session.events, files)
    };
    // the rule as it was: a keeper who adds the day's funding at midnight charges the longs
    // three daily moves forty minutes before the price pays them back, and they are
    // liquidated for nothing
    let (_, midnight, _) = run(&capture, numbers("hold_days=5,funding_with_roll=0"));
    assert_eq!(midnight.fundings, 1);
    assert!(midnight.liquidations > 5, "{}", midnight.liquidations);
    // the rule: funding added when the window rolls meets the price it cancels, and no one
    // is touched
    let (_, with_roll, _) = run(&capture, numbers("hold_days=5"));
    assert!(with_roll.settings.funding_with_roll);
    assert_eq!(with_roll.fundings, 1);
    assert_eq!(with_roll.liquidations, 0);
    // the roll is taken off the step the report gives: nothing was left of it
    assert_eq!(with_roll.by_tenor["1W"].rolls, [1.0, 0.0, 0.0, 0.0]);
}

#[test]
fn settings_are_read_in_the_units_a_person_writes_and_bad_ones_are_refused() {
    let read = numbers(
        "k_init=6,k_maint=3,penalty=0.75,fee=0.02,fund_share=0.25,fund_target=1000,min_left=0.2,\
         fund_share_above=0.05,mark_with_roll=0",
    );
    assert_eq!((read.fund_share_above, read.mark_with_roll), (50, false));
    assert_eq!(
        (read.k_init, read.k_maint, read.penalty, read.fee),
        (6_000, 3_000, 750, 20)
    );
    assert_eq!(
        (read.fund_share, read.fund_target, read.min_left),
        (250, 1_000 * USDC, 200)
    );
    // the order they are written in does not matter: they are checked together
    assert!(
        CollateralSettings::default()
            .with("k_maint=5,k_init=10")
            .is_ok()
    );
    for bad in [
        "k_init=1",       // below the maintenance margin
        "penalty=4",      // all of the margin
        "fee=5",          // more than the margin
        "cushion=0.5",    // less than the margin asked for
        "hold_days=0",    // no time at all
        "fund_share=1.5", // more than all of it
        "fund_share_above=1.5",
        "k_init",      // no value
        "k_init=four", // not a number
        "leverage=10", // not one of the numbers
        "k_init=-4",   // below zero
    ] {
        assert!(CollateralSettings::default().with(bad).is_err(), "{bad}");
    }
    for name in CollateralSettings::NAMES {
        let mut settings = CollateralSettings::default();
        settings.set(name, 1.0).unwrap();
    }
}
