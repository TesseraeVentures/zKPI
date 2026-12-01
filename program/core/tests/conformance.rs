//! The program's fill against `wat/impact.py`, case by case, and its rules.
//!
//! `python -m wat snapshot` writes `fill_cases.json`: trades of several sizes,
//! sides and house inventories with the price the Python code gives. The
//! contract (docs/maker_stack_spec.md, section 3) asks for every price within
//! two millionths of the unit and `filled` and `refused` exactly.

use std::collections::HashMap;

use serde::Deserialize;
use whether_fill::{half_spread, inventory_slope, Quoting};
use whether_program_core::{
    check_sequence, exposure_added, Entry, Error, Market, Order, Settings, Side, CURVE_ONE,
    LOT_ONE, PRICE_ONE, RATIO_ONE, STALE_REFUSE_MULTIPLE,
};

#[derive(Deserialize)]
struct Tenor {
    tenor: String,
    fair: f64,
    daily_move: f64,
}

#[derive(Deserialize)]
struct Listed {
    market: String,
    floor: Option<f64>,
    tenors: Vec<Tenor>,
}

#[derive(Deserialize)]
struct Prices {
    quoting: Quoting,
    markets: Vec<Listed>,
}

#[derive(Deserialize)]
struct Case {
    market: String,
    tenor: String,
    inventory: f64,
    size: f64,
    filled: f64,
    refused: f64,
    price: Option<f64>,
}

fn scaled(value: f64, one: i64) -> i64 {
    (value * one as f64).round() as i64
}

fn settings(quoting: &Quoting, floor: Option<f64>) -> Settings {
    Settings {
        convex_inventory: scaled(quoting.convex_inventory, LOT_ONE),
        slot_cap: scaled(quoting.slot_cap, LOT_ONE),
        surge: scaled(quoting.surge, RATIO_ONE),
        max_inventory: scaled(quoting.max_inventory, LOT_ONE),
        floor: floor.map(|f| scaled(f, PRICE_ONE)),
        cap: None,
    }
}

fn entry(fair: f64, daily_move: f64, quoting: &Quoting) -> Entry {
    Entry {
        fair: scaled(fair, PRICE_ONE),
        half_spread: scaled(half_spread(daily_move, quoting), CURVE_ONE),
        slope: scaled(inventory_slope(daily_move, quoting), CURVE_ONE),
        release_slot: 0,
        release_window_slots: 0,
        stale_after_slots: 0,
    }
}

fn order(side: Side, lots: i64) -> Order {
    Order {
        side,
        lots,
        limit_price: None,
        expected_sequence: None,
        position: 0,
    }
}

/// A market at 100 with a half spread of 0.25 and a slope of 0.05 a lot.
fn market() -> Market {
    let mut market = Market::new(Settings {
        convex_inventory: 10 * LOT_ONE,
        slot_cap: 8 * LOT_ONE,
        surge: 3 * RATIO_ONE,
        max_inventory: 20 * LOT_ONE,
        floor: None,
        cap: None,
    })
    .unwrap();
    let entry = Entry {
        fair: 100 * PRICE_ONE,
        half_spread: CURVE_ONE / 4,
        slope: CURVE_ONE / 20,
        release_slot: 0,
        release_window_slots: 0,
        stale_after_slots: 0,
    };
    market.apply_update(1, 1_000, &entry).unwrap();
    market
}

#[test]
fn every_case_is_within_two_millionths_of_the_python_price() {
    let prices: Prices =
        serde_json::from_str(include_str!("../../../tests/fixtures/fills/prices.json")).unwrap();
    let cases: Vec<Case> = serde_json::from_str(include_str!(
        "../../../tests/fixtures/fills/fill_cases.json"
    ))
    .unwrap();
    let by_name: HashMap<&str, &Listed> = prices
        .markets
        .iter()
        .map(|m| (m.market.as_str(), m))
        .collect();
    assert!(cases.len() >= 500);
    let (mut worst, mut refused_outright, mut priced) = (0i64, 0, 0);
    for case in &cases {
        let listed = by_name[case.market.as_str()];
        let tenor = listed
            .tenors
            .iter()
            .find(|t| t.tenor == case.tenor)
            .unwrap();
        let label = format!(
            "{} {} at {} size {}",
            case.market, case.tenor, case.inventory, case.size
        );
        let mut market = Market::new(settings(&prices.quoting, listed.floor)).unwrap();
        // the fair value as the program holds it, to the millionth
        let fair = scaled(tenor.fair, PRICE_ONE);
        market
            .apply_update(1, 10, &entry(tenor.fair, tenor.daily_move, &prices.quoting))
            .unwrap();
        market.inventory = scaled(case.inventory, LOT_ONE);
        let side = if case.size > 0.0 {
            Side::Buy
        } else {
            Side::Sell
        };
        let got = market.trade(11, &order(side, scaled(case.size.abs(), LOT_ONE)));
        match (got, case.price) {
            (Ok(filled), Some(price)) => {
                assert_eq!(
                    filled.lots,
                    scaled(case.filled.abs(), LOT_ONE),
                    "filled: {label}"
                );
                assert_eq!(
                    filled.refused,
                    scaled(case.refused, LOT_ONE),
                    "refused: {label}"
                );
                // the Python price moved by the same rounding of fair the program holds
                let expected = price + (fair as f64 / PRICE_ONE as f64 - tenor.fair);
                let floored = listed.floor.is_some_and(|f| price <= f) && case.size < 0.0;
                let expected = if floored { price } else { expected };
                let gap = (filled.price - scaled(expected, PRICE_ONE)).abs();
                assert!(
                    gap <= 2,
                    "price {} against {expected}: {label}",
                    filled.price
                );
                worst = worst.max(gap);
                priced += 1;
            }
            (Err(Error::Refused), None) => {
                assert_eq!(case.filled, 0.0, "{label}");
                refused_outright += 1;
            }
            (got, expected) => panic!("{got:?} against {expected:?}: {label}"),
        }
    }
    assert!(priced > 400 && refused_outright > 0);
    assert!(worst <= 2, "worst gap {worst} millionths");
}

#[test]
fn rounding_is_against_the_trader() {
    let mut market = market();
    market.half_spread = 250_000_500; // 0.2500005
    let buy = market.quote(1_000, &order(Side::Buy, 1)).unwrap();
    let sell = market.quote(1_000, &order(Side::Sell, 1)).unwrap();
    assert!(buy.price > 100 * PRICE_ONE + 250_000);
    assert!(sell.price < 100 * PRICE_ONE - 250_000);
    assert_eq!(buy.price - 100 * PRICE_ONE, 100 * PRICE_ONE - sell.price);
}

#[test]
fn the_slot_accumulators_build_within_a_slot_and_reset_with_it() {
    let mut market = market();
    let first = market.trade(1_000, &order(Side::Buy, 3 * LOT_ONE)).unwrap();
    assert_eq!(
        (market.slot, market.slot_flow, market.slot_exposure),
        (1_000, 3_000, 3_000)
    );
    assert_eq!(market.inventory, -3_000);
    // more the same way in the same slot pays the surge on top of the curve
    let mut calm = market;
    let crowded = market.trade(1_000, &order(Side::Buy, LOT_ONE)).unwrap();
    let fresh = calm.trade(1_001, &order(Side::Buy, LOT_ONE)).unwrap();
    assert!(crowded.price > fresh.price && fresh.price > first.price);
    assert_eq!((market.slot_flow, market.slot_exposure), (4_000, 4_000));
    assert_eq!(
        (calm.slot, calm.slot_flow, calm.slot_exposure),
        (1_001, 1_000, 1_000)
    );
    // the cap: eight lots of new exposure in one slot, the rest refused
    let rest = market
        .trade(1_000, &order(Side::Buy, 10 * LOT_ONE))
        .unwrap();
    assert_eq!((rest.lots, rest.refused), (4_000, 6_000));
    assert_eq!(
        market.trade(1_000, &order(Side::Buy, 1)),
        Err(Error::Refused)
    );
    // a trade the other way cuts the house's position and is not held by the cap
    let back = market
        .trade(1_000, &order(Side::Sell, 2 * LOT_ONE))
        .unwrap();
    assert_eq!(
        (back.lots, market.slot_exposure, market.slot_flow),
        (2_000, 8_000, 6_000)
    );
    // a new slot opens the cap again
    assert_eq!(
        market
            .trade(1_002, &order(Side::Buy, 9 * LOT_ONE))
            .unwrap()
            .lots,
        8_000
    );
}

#[test]
fn a_swarm_pays_what_one_trade_of_its_size_pays_without_the_surge() {
    let mut split = market();
    split.settings.surge = 0;
    split.settings.slot_cap = 1_000 * LOT_ONE;
    let mut whole = split;
    let big = whole.trade(5, &order(Side::Buy, 12 * LOT_ONE)).unwrap();
    let mut paid: i128 = 0;
    for slot in 0..12 {
        paid += split
            .trade(5 + slot, &order(Side::Buy, LOT_ONE))
            .unwrap()
            .price as i128;
    }
    assert_eq!(split.inventory, whole.inventory);
    // within the rounding of twelve fills, each against the trader
    assert!((paid - 12 * big.price as i128).abs() <= 12);
}

#[test]
fn the_inventory_limit_stops_the_house_adding_and_never_stops_it_reducing() {
    let mut market = market();
    market.inventory = -19_500;
    let last = market.trade(7, &order(Side::Buy, 5 * LOT_ONE)).unwrap();
    assert_eq!(
        (last.lots, last.refused, market.inventory),
        (500, 4_500, -20_000)
    );
    assert_eq!(
        market.trade(8, &order(Side::Buy, LOT_ONE)),
        Err(Error::Refused)
    );
    assert_eq!(market.touch(8).unwrap().1, None);
    let out = market.trade(8, &order(Side::Sell, 30 * LOT_ONE)).unwrap();
    // twenty lots back to flat, then the slot cap's eight the other way
    assert_eq!(
        (out.lots, out.refused, market.inventory),
        (28_000, 2_000, 8_000)
    );
}

#[test]
fn the_sequence_rules_hold() {
    assert_eq!(check_sequence(0, 1), Ok(()));
    assert_eq!(check_sequence(4, 5), Ok(()));
    for wrong in [0, 4, 6, 7] {
        assert_eq!(check_sequence(4, wrong), Err(Error::BadSequence));
    }
    assert_eq!(check_sequence(u64::MAX, 0), Err(Error::BadSequence));

    let mut market = market();
    let unpublished = Market::new(market.settings).unwrap();
    assert_eq!(
        unpublished.quote(5, &order(Side::Buy, LOT_ONE)),
        Err(Error::NotPublished)
    );
    assert_eq!(unpublished.touch(5), Err(Error::NotPublished));

    let mut wants = order(Side::Buy, LOT_ONE);
    wants.expected_sequence = Some(2);
    assert_eq!(market.trade(1_000, &wants), Err(Error::WrongSequence));
    assert_eq!(market.inventory, 0);
    let next = Entry {
        fair: 101 * PRICE_ONE,
        ..entry(0.0, 1.0, &quoting())
    };
    assert_eq!(
        market.apply_update(1, 1_001, &next),
        Err(Error::BadSequence)
    );
    market.apply_update(2, 1_001, &next).unwrap();
    let filled = market.trade(1_001, &wants).unwrap();
    assert_eq!(
        (filled.sequence, market.updated_slot, market.fair),
        (2, 1_001, 101 * PRICE_ONE)
    );
    // an update never touches the house's position or the open interest
    assert_eq!((market.inventory, market.open_long), (-1_000, 1_000));
}

fn quoting() -> Quoting {
    Quoting {
        risk_aversion: 0.1,
        fill_decay: 6.0,
        arrival: 1.0,
        min_half_spread_moves: 0.25,
        max_inventory: 20.0,
        convex_inventory: 10.0,
        slot_cap: 8.0,
        surge: 3.0,
    }
}

#[test]
fn a_limit_price_fails_the_trade_and_changes_nothing() {
    let mut market = market();
    let quote = market.quote(1_000, &order(Side::Buy, 2 * LOT_ONE)).unwrap();
    let mut buy = order(Side::Buy, 2 * LOT_ONE);
    buy.limit_price = Some(quote.price - 1);
    assert_eq!(market.trade(1_000, &buy), Err(Error::LimitPrice));
    assert_eq!((market.inventory, market.slot_flow), (0, 0));
    buy.limit_price = Some(quote.price);
    assert_eq!(market.trade(1_000, &buy).unwrap().price, quote.price);
    let mut sell = order(Side::Sell, LOT_ONE);
    sell.limit_price = Some(200 * PRICE_ONE);
    assert_eq!(market.trade(1_001, &sell), Err(Error::LimitPrice));
}

#[test]
fn a_paused_market_fills_only_what_reduces_the_house() {
    let mut market = market();
    market.inventory = 3_000; // the house is long three lots
    market.set_paused(true);
    assert_eq!(
        market.trade(5, &order(Side::Sell, LOT_ONE)),
        Err(Error::Refused)
    );
    let reduce = market.trade(5, &order(Side::Buy, 5 * LOT_ONE)).unwrap();
    assert_eq!(
        (reduce.lots, reduce.refused, market.inventory),
        (3_000, 2_000, 0)
    );
    assert_eq!(market.touch(5).unwrap(), (None, None));
    market.set_paused(false);
    assert_eq!(
        market.trade(6, &order(Side::Buy, LOT_ONE)).unwrap().lots,
        LOT_ONE
    );
}

#[test]
fn the_release_window_widens_until_the_update_for_it_lands() {
    let mut market = market();
    market.release_slot = 2_000;
    market.release_window_slots = 400;
    let half = market.half_spread;
    let spread_at = |m: &Market, slot| {
        let (bid, ask) = m.touch(slot).unwrap();
        (ask.unwrap() - bid.unwrap()) as i128 * 1_000 / 2
    };
    assert_eq!(market.widening(1_999).ratio(), RATIO_ONE);
    assert_eq!(market.widening(2_000).ratio(), 3 * RATIO_ONE);
    assert_eq!(market.widening(2_200).ratio(), 2 * RATIO_ONE);
    assert_eq!(market.widening(2_400).ratio(), RATIO_ONE);
    assert_eq!(spread_at(&market, 2_000), 3 * half as i128);
    assert_eq!(spread_at(&market, 2_200), 2 * half as i128);
    let wide = market.quote(2_000, &order(Side::Buy, LOT_ONE)).unwrap();
    assert_eq!(wide.widening, 3 * RATIO_ONE);
    // the house's update for this release lands: the window is over at once
    let fresh = Entry {
        fair: market.fair,
        half_spread: half,
        slope: market.slope,
        release_slot: 56_000,
        release_window_slots: 400,
        stale_after_slots: 0,
    };
    market.apply_update(2, 2_050, &fresh).unwrap();
    assert_eq!(market.widening(2_051).ratio(), RATIO_ONE);
    let calm = market.quote(2_051, &order(Side::Buy, LOT_ONE)).unwrap();
    assert!(calm.price < wide.price);
}

#[test]
fn a_stale_price_widens_then_refuses_new_exposure() {
    let mut market = market();
    market.stale_after_slots = 1_000;
    market.inventory = 2_000;
    assert_eq!(market.widening(2_000).ratio(), RATIO_ONE);
    assert_eq!(market.widening(2_500).ratio(), 1_500);
    assert_eq!(market.widening(4_000).ratio(), 3 * RATIO_ONE);
    assert!(!market.widening(4_999).refuse_adding);
    let limit = 1_000 + STALE_REFUSE_MULTIPLE * 1_000;
    assert!(market.widening(limit).refuse_adding);
    assert_eq!(
        market.trade(limit, &order(Side::Sell, LOT_ONE)),
        Err(Error::Refused)
    );
    // a hedger can always get out
    let out = market.trade(limit, &order(Side::Buy, 5 * LOT_ONE)).unwrap();
    assert_eq!((out.lots, out.refused), (2_000, 3_000));
    // the larger of the two widenings applies, never their product
    let mut both = self::market();
    both.stale_after_slots = 1_000;
    both.release_slot = 2_900;
    both.release_window_slots = 1_000;
    assert_eq!(both.widening(2_900).ratio(), 3 * RATIO_ONE);
    assert_eq!(both.widening(4_500).ratio(), 3_500);
}

#[test]
fn open_interest_follows_each_traders_position() {
    let mut market = market();
    let mut alice = order(Side::Buy, 3 * LOT_ONE);
    let got = market.trade(1, &alice).unwrap();
    assert_eq!(
        (got.position, market.open_long, market.open_short),
        (3_000, 3_000, 0)
    );
    let mut bob = order(Side::Sell, 2 * LOT_ONE);
    let got = market.trade(2, &bob).unwrap();
    assert_eq!(
        (got.position, market.open_long, market.open_short),
        (-2_000, 3_000, 2_000)
    );
    // alice sells five: flat, then short two
    alice = Order {
        side: Side::Sell,
        lots: 5 * LOT_ONE,
        position: 3_000,
        ..alice
    };
    let got = market.trade(3, &alice).unwrap();
    assert_eq!(
        (got.position, market.open_long, market.open_short),
        (-2_000, 0, 4_000)
    );
    bob = Order {
        side: Side::Buy,
        lots: 2 * LOT_ONE,
        position: -2_000,
        ..bob
    };
    market.trade(4, &bob).unwrap();
    assert_eq!(
        (market.open_long, market.open_short, market.inventory),
        (0, 2_000, 2_000)
    );
    assert_eq!(market.open_long - market.open_short, -market.inventory);
}

#[test]
fn a_sale_is_never_priced_below_the_floor_and_bad_input_is_refused() {
    let mut market = market();
    market.settings.floor = Some(0);
    market.fair = 100_000; // 0.1, with a half spread of 0.25
    assert_eq!(
        market.quote(5, &order(Side::Sell, LOT_ONE)).unwrap().price,
        0
    );
    assert_eq!(market.touch(5).unwrap().0, Some(0));
    assert!(market.quote(5, &order(Side::Buy, LOT_ONE)).unwrap().price > 100_000);

    assert_eq!(market.quote(5, &order(Side::Buy, 0)), Err(Error::BadSize));
    assert_eq!(market.quote(5, &order(Side::Buy, -5)), Err(Error::BadSize));
    assert_eq!(
        market.quote(5, &order(Side::Buy, i64::MAX)),
        Err(Error::BadSize)
    );
    let bad = Settings {
        slot_cap: 0,
        ..market.settings
    };
    assert_eq!(Market::new(bad), Err(Error::BadSettings));
    let bad = Settings {
        surge: -1,
        ..market.settings
    };
    assert_eq!(bad.validate(), Err(Error::BadSettings));
    let entry = Entry {
        half_spread: -1,
        ..entry(1.0, 1.0, &quoting())
    };
    assert_eq!(market.apply_update(2, 6, &entry), Err(Error::BadEntry));
    // The most negative number has no positive, and a size worked out as one let it through
    // each of these three checks in a build without overflow checks. Kani found them
    // (docs/formal_verification.md).
    let far = Order {
        position: i64::MIN,
        ..order(Side::Buy, LOT_ONE)
    };
    assert_eq!(market.quote(5, &far), Err(Error::BadSize));
    let bad = Settings {
        floor: Some(i64::MIN),
        ..market.settings
    };
    assert_eq!(bad.validate(), Err(Error::BadSettings));
    let far = Entry {
        fair: i64::MIN,
        half_spread: 0,
        slope: 0,
        release_slot: 0,
        release_window_slots: 0,
        stale_after_slots: 0,
    };
    assert_eq!(far.validate(), Err(Error::BadEntry));
    // a release window so long that three of it leave 64 bits: the widening once wrapped on it
    let long = Entry {
        fair: 0,
        release_window_slots: u64::MAX / 3 + 1,
        ..far
    };
    assert_eq!(long.validate(), Err(Error::BadEntry));
    let longest = Entry {
        release_window_slots: u64::MAX / 3,
        ..long
    };
    assert_eq!(longest.validate(), Ok(()));
    assert_eq!(exposure_added(0, 3_000), 3_000);
    assert_eq!(exposure_added(5_000, 3_000), 0);
    assert_eq!(exposure_added(2_000, 5_000), 1_000);
}

/// The round trip `docs/formal_verification.md` found, on cooling degree days in Amsterdam in
/// winter as the price file had them: fair value 0, daily move 0.090, the live quoting
/// settings. Eight lots sold to the house at the floor and bought back once gained 0.0609 a
/// lot. With the curve held at the floor they cost the half spread.
#[test]
fn the_curve_is_held_at_the_floor_and_a_round_trip_never_pays() {
    let mut market = market();
    market.settings.floor = Some(0);
    let daily_move = 0.090;
    market.fair = 0;
    market.half_spread = (0.25 * daily_move * CURVE_ONE as f64) as i64;
    market.slope = (0.1511 * daily_move * CURVE_ONE as f64) as i64;
    assert_eq!(market.touch(5).unwrap(), (Some(0), Some(22_500)));

    let sold = market.trade(5, &order(Side::Sell, 8 * LOT_ONE)).unwrap();
    assert_eq!((sold.lots, sold.price), (8 * LOT_ONE, 0));
    // the house is long 8 lots: its offer was -0.1733, and is now the floor and the half spread
    assert_eq!(market.touch(6).unwrap(), (Some(0), Some(22_500)));
    let back = market.trade(6, &order(Side::Buy, 8 * LOT_ONE)).unwrap();
    assert_eq!((back.lots, back.price), (8 * LOT_ONE, 22_500));
    assert_eq!(market.inventory, 0);

    // a fair value a little above the floor: the curve meets the floor part of the way, and
    // a sale in pieces bought back whole still costs the trader
    market.fair = 150_000;
    let mut got = 0i128;
    for piece in 0..16 {
        let sale = market
            .trade(7 + piece, &order(Side::Sell, LOT_ONE / 2))
            .unwrap();
        assert!(sale.price >= 0);
        got += sale.price as i128 * sale.lots as i128;
    }
    assert_eq!(market.inventory, 8 * LOT_ONE);
    let whole = market.trade(40, &order(Side::Buy, 8 * LOT_ONE)).unwrap();
    assert!(whole.price as i128 * whole.lots as i128 > got);

    // with no floor the curve is as it was: the offer is below zero, as a temperature's may be
    market.settings.floor = None;
    market.fair = 0;
    market.inventory = 8 * LOT_ONE;
    assert!(market.touch(41).unwrap().1.unwrap() < -170_000);
    assert!(
        market
            .quote(41, &order(Side::Buy, 8 * LOT_ONE))
            .unwrap()
            .price
            < -60_000
    );
}

#[test]
fn the_largest_sizes_and_curves_stay_inside_the_arithmetic() {
    let huge = Settings {
        convex_inventory: 1,
        slot_cap: whether_program_core::MAX_LOTS,
        surge: 1_000 * RATIO_ONE,
        max_inventory: whether_program_core::MAX_LOTS,
        floor: None,
        cap: None,
    };
    let mut market = Market::new(huge).unwrap();
    let entry = Entry {
        fair: whether_program_core::MAX_PRICE,
        half_spread: whether_program_core::MAX_CURVE,
        slope: whether_program_core::MAX_CURVE,
        release_slot: 0,
        release_window_slots: 0,
        stale_after_slots: 0,
    };
    market.apply_update(1, 1, &entry).unwrap();
    market.inventory = whether_program_core::MAX_LOTS;
    // either a price or a clean refusal, never a wrapped number or a panic
    for side in [Side::Buy, Side::Sell] {
        match market.quote(2, &order(side, whether_program_core::MAX_LOTS)) {
            Ok(_) | Err(Error::Overflow) | Err(Error::Refused) => {}
            other => panic!("{other:?}"),
        }
    }
}

// ─── a market with a cap (docs/zkpi_program.md, part A) ──────────────────────────────────

#[derive(Deserialize)]
struct Collared {
    market: String,
    fair: f64,
    daily_move: f64,
    floor: Option<f64>,
    cap: f64,
}

#[derive(Deserialize)]
struct CollarCase {
    market: String,
    inventory: f64,
    size: f64,
    filled: f64,
    refused: f64,
    price: Option<f64>,
}

#[derive(Deserialize)]
struct CollarCases {
    quoting: Quoting,
    markets: Vec<Collared>,
    cases: Vec<CollarCase>,
}

/// `python -m zkpi cases` writes these from a zKPI price file: each perp at its index, at and
/// beside each end of its collar, in a collar narrow enough for one trade to meet both ends,
/// with a cap and no floor, and above its cap.
#[test]
fn every_case_with_a_cap_is_within_two_millionths_of_the_python_price() {
    let file: CollarCases =
        serde_json::from_str(include_str!("../../../tests/fixtures/zkpi/fill_cases.json")).unwrap();
    let by_name: HashMap<&str, &Collared> = file
        .markets
        .iter()
        .map(|m| (m.market.as_str(), m))
        .collect();
    assert!(file.cases.len() >= 1_000);
    let (mut worst, mut priced, mut refused_outright, mut outside) = (0i64, 0, 0, 0);
    let (mut at_cap, mut at_floor) = (0, 0);
    for case in &file.cases {
        let listed = by_name[case.market.as_str()];
        let label = format!("{} at {} size {}", case.market, case.inventory, case.size);
        let settings = Settings {
            cap: Some(scaled(listed.cap, PRICE_ONE)),
            ..settings(&file.quoting, listed.floor)
        };
        let mut market = Market::new(settings).unwrap();
        let entry = entry(listed.fair, listed.daily_move, &file.quoting);
        let side = if case.size > 0.0 {
            Side::Buy
        } else {
            Side::Sell
        };
        let order = order(side, scaled(case.size.abs(), LOT_ONE));
        if !settings.holds(entry.fair) {
            // a fair value outside the collar is not taken, and a market that held one all
            // the same fills nothing
            assert_eq!(market.apply_update(1, 10, &entry), Err(Error::BadEntry));
            (market.fair, market.sequence) = (entry.fair, 1);
            assert_eq!(market.quote(11, &order), Err(Error::BadEntry), "{label}");
            assert_eq!(market.touch(11), Err(Error::BadEntry), "{label}");
            assert_eq!((case.filled, case.price), (0.0, None), "{label}");
            outside += 1;
            continue;
        }
        market.apply_update(1, 10, &entry).unwrap();
        market.inventory = scaled(case.inventory, LOT_ONE);
        match (market.trade(11, &order), case.price) {
            (Ok(filled), Some(price)) => {
                assert_eq!(
                    filled.lots,
                    scaled(case.filled.abs(), LOT_ONE),
                    "filled: {label}"
                );
                assert_eq!(
                    filled.refused,
                    scaled(case.refused, LOT_ONE),
                    "refused: {label}"
                );
                let gap = (filled.price - scaled(price, PRICE_ONE)).abs();
                assert!(gap <= 2, "price {} against {price}: {label}", filled.price);
                worst = worst.max(gap);
                priced += 1;
                // no fill is outside the collar, and what Python prices at an end is at it
                let cap = settings.cap.unwrap();
                assert!(filled.price <= cap, "{label}");
                if price == listed.cap {
                    assert_eq!(filled.price, cap, "{label}");
                    at_cap += 1;
                }
                if let (Some(floor), Some(least)) = (settings.floor, listed.floor) {
                    assert!(filled.price >= floor, "{label}");
                    if price == least {
                        assert_eq!(filled.price, floor, "{label}");
                        at_floor += 1;
                    }
                }
            }
            (Err(Error::Refused), None) => {
                assert_eq!(case.filled, 0.0, "{label}");
                refused_outright += 1;
            }
            (got, expected) => panic!("{got:?} against {expected:?}: {label}"),
        }
    }
    assert!(priced > 800 && refused_outright > 0 && outside > 0);
    assert!(at_cap > 100 && at_floor > 100);
    assert!(worst <= 2, "worst gap {worst} millionths");
}

/// The fault of 27 November in a mirror. With the index at its cap and the house short, the
/// curve's bid was above the cap: a trader who sold there was short above a price the index
/// can never pass. With the curve held at the cap a round trip costs the half spread.
#[test]
fn the_curve_is_held_at_the_cap_and_a_round_trip_never_pays() {
    let mut market = market();
    let cap = 100 * PRICE_ONE;
    market.settings.floor = Some(0);
    market.settings.cap = Some(cap);
    // the index at its cap: fair value 100, half spread 0.25, slope 0.05 a lot
    assert_eq!(market.touch(5).unwrap(), (Some(cap - 250_000), Some(cap)));

    let bought = market.trade(5, &order(Side::Buy, 8 * LOT_ONE)).unwrap();
    assert_eq!((bought.lots, bought.price), (8 * LOT_ONE, cap));
    // the house is short 8 lots: its bid was 100.47, above the cap, and is now the cap less
    // the half spread
    assert_eq!(market.touch(6).unwrap(), (Some(cap - 250_000), Some(cap)));
    let back = market.trade(6, &order(Side::Sell, 8 * LOT_ONE)).unwrap();
    assert_eq!((back.lots, back.price), (8 * LOT_ONE, cap - 250_000));
    assert_eq!(market.inventory, 0);

    // a fair value a little below the cap: the curve meets the cap part of the way, and a
    // buy in pieces sold back whole still costs the trader
    market.fair = cap - 150_000;
    let mut paid = 0i128;
    for piece in 0..16 {
        let buy = market
            .trade(7 + piece, &order(Side::Buy, LOT_ONE / 2))
            .unwrap();
        assert!(buy.price <= cap);
        paid += buy.price as i128 * buy.lots as i128;
    }
    assert_eq!(market.inventory, -8 * LOT_ONE);
    let whole = market.trade(40, &order(Side::Sell, 8 * LOT_ONE)).unwrap();
    assert!((whole.price as i128 * whole.lots as i128) < paid);

    // with no cap the curve is as it was: the bid is above 100, with the house short
    market.settings.cap = None;
    market.fair = cap;
    market.inventory = -8 * LOT_ONE;
    assert!(market.touch(41).unwrap().0.unwrap() > cap + 400_000);
    assert!(
        market
            .quote(41, &order(Side::Sell, 8 * LOT_ONE))
            .unwrap()
            .price
            > cap + 50_000
    );
}

#[test]
fn a_collar_has_room_and_a_market_with_a_cap_takes_no_fair_value_outside_it() {
    let good = Settings {
        floor: Some(4_100_000),
        cap: Some(7_200_000),
        ..market().settings
    };
    assert_eq!(good.validate(), Ok(()));
    for (floor, cap) in [
        (Some(7_200_000), Some(7_200_000)), // no room
        (Some(7_200_001), Some(7_200_000)), // upside down
        (None, Some(i64::MIN)),             // the most negative number has no positive
        (None, Some(whether_program_core::MAX_PRICE + 1)),
    ] {
        let bad = Settings { floor, cap, ..good };
        assert_eq!(bad.validate(), Err(Error::BadSettings), "{floor:?} {cap:?}");
    }
    // a cap below zero and no floor is a collar too
    let low = Settings {
        floor: None,
        cap: Some(-5),
        ..good
    };
    assert_eq!(low.validate(), Ok(()));
    assert!(low.holds(-5) && low.holds(i64::MIN) && !low.holds(-4));
    assert!(good.holds(4_100_000) && good.holds(7_200_000));
    assert!(!good.holds(4_099_999) && !good.holds(7_200_001));
    // a market with no cap is priced at any fair value, as it always was
    let weather = Settings {
        floor: Some(0),
        cap: None,
        ..good
    };
    assert!(weather.holds(-1) && weather.holds(i64::MAX));

    let mut market = Market::new(good).unwrap();
    let inside = Entry {
        fair: 5_044_975,
        ..entry(5.0, 0.05, &quoting())
    };
    assert_eq!(market.apply_update(1, 5, &inside), Ok(()));
    for fair in [4_099_999, 7_200_001] {
        let outside = Entry { fair, ..inside };
        assert_eq!(market.apply_update(2, 6, &outside), Err(Error::BadEntry));
    }
    // refused, and nothing of the update before it was touched
    assert_eq!((market.fair, market.sequence), (5_044_975, 1));
    for fair in [4_100_000, 7_200_000] {
        let edge = Entry { fair, ..inside };
        market.apply_update(market.sequence + 1, 7, &edge).unwrap();
        let (bid, ask) = market.touch(8).unwrap();
        assert!(bid.unwrap() >= 4_100_000 && ask.unwrap() <= 7_200_000);
    }
}
