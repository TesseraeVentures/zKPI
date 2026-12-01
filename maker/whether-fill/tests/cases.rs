//! The fill rule against trades priced by `wat/impact.py`.
//!
//! `python -m wat snapshot` writes both files this reads: the price snapshot
//! and `fill_cases.json`, trades of several sizes, sides and house inventories
//! with the answer the Python code gives.

use std::collections::HashMap;

use serde::Deserialize;
use whether_fill::{
    Limits, Quoting, average_reservation, average_reservation_above, average_reservation_held,
    exposure_added, fill, fill_on_curve, fill_widened, fill_with_collar, fill_with_floor,
    floor_crossing, half_spread, half_spread_widened, inventory_slope, reservation,
};

#[derive(Deserialize)]
struct Tenor {
    tenor: String,
    fair: f64,
    daily_move: f64,
}

#[derive(Deserialize)]
struct Market {
    market: String,
    floor: Option<f64>,
    tenors: Vec<Tenor>,
}

#[derive(Deserialize)]
struct Prices {
    quoting: Quoting,
    markets: Vec<Market>,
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

fn prices() -> Prices {
    serde_json::from_str(include_str!("../../../tests/fixtures/fills/prices.json")).unwrap()
}

fn cases() -> Vec<Case> {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/fills/fill_cases.json"
    ))
    .unwrap()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * (1.0 + a.abs().max(b.abs()))
}

fn settings() -> Quoting {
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
fn every_case_matches_the_python_implementation() {
    let prices = prices();
    let by_name: HashMap<&str, &Market> = prices
        .markets
        .iter()
        .map(|m| (m.market.as_str(), m))
        .collect();
    let cases = cases();
    assert!(cases.len() >= 500, "the case file is thin: {}", cases.len());
    let (mut refused_outright, mut part_filled) = (0, 0);
    for case in &cases {
        let market = by_name[case.market.as_str()];
        let tenor = market
            .tenors
            .iter()
            .find(|t| t.tenor == case.tenor)
            .unwrap();
        let label = format!(
            "{} {} at {} size {}",
            case.market, case.tenor, case.inventory, case.size
        );
        let got = fill_with_floor(
            tenor.fair,
            tenor.daily_move,
            case.inventory,
            case.size,
            &prices.quoting,
            market.floor,
        );
        assert!(close(got.size, case.filled), "filled: {label}");
        assert!(close(got.refused, case.refused), "refused: {label}");
        match (got.price, case.price) {
            (Some(a), Some(b)) => assert!(close(a, b), "price {a} against {b}: {label}"),
            (None, None) => refused_outright += 1,
            (a, b) => panic!("price {a:?} against {b:?}: {label}"),
        }
        if case.refused > 0.0 && case.price.is_some() {
            part_filled += 1;
        }
    }
    assert!(refused_outright > 0 && part_filled > 0);
}

#[test]
fn the_curve_numbers_are_those_of_the_quoting_rule() {
    // wat.quoting with risk_aversion 0.1, fill_decay 6, arrival 1, one daily move of 1:
    // base = ln(1 + 1/60) / 0.1, slope = sqrt(0.1 / 12 * (1 + 1/60) ** 61)
    let quoting = settings();
    let slope = (0.1f64 / 12.0 * (1.0f64 + 1.0 / 60.0).powf(61.0)).sqrt();
    let base = (1.0f64 + 1.0 / 60.0).ln() / 0.1;
    assert!(close(inventory_slope(1.0, &quoting), slope));
    assert!(close(
        half_spread(1.0, &quoting),
        (base + slope / 2.0).max(0.25)
    ));
    // both scale with the daily move, so one set of settings serves every market
    assert!(close(inventory_slope(3.5, &quoting), 3.5 * slope));
    assert!(close(
        half_spread(0.02, &quoting),
        0.02 * half_spread(1.0, &quoting)
    ));
    // widening multiplies before the minimum, and never takes the quote below it
    let wide = half_spread_widened(1.0, &quoting, 3.0);
    assert!(close(wide, ((base + slope / 2.0) * 3.0).max(0.25)));
    let floor_bound = Quoting {
        min_half_spread_moves: 5.0,
        ..settings()
    };
    assert_eq!(half_spread_widened(1.0, &floor_bound, 2.0), 5.0);
}

#[test]
fn splitting_an_order_costs_what_the_whole_order_costs() {
    let open = Quoting {
        slot_cap: 1e12,
        surge: 0.0,
        ..settings()
    };
    let whole = fill(100.0, 1.0, 2.0, 6.0, &open, 0.0, 0.0);
    let mut inventory = 2.0;
    let mut paid = 0.0;
    for _ in 0..6 {
        let part = fill(100.0, 1.0, inventory, 1.0, &open, 0.0, 0.0);
        paid += part.price.unwrap();
        inventory -= part.size;
    }
    assert!(close(paid / 6.0, whole.price.unwrap()));
    assert!(close(inventory, -4.0));
}

#[test]
fn the_limits_fill_in_part_and_refuse_the_rest() {
    let quoting = settings();
    // the slot cap: eight lots of new exposure, however many are asked for
    let capped = fill(100.0, 1.0, 0.0, 25.0, &quoting, 0.0, 0.0);
    assert_eq!((capped.size, capped.refused), (8.0, 17.0));
    // none left in the slot
    let full = fill(100.0, 1.0, 0.0, 1.0, &quoting, 8.0, 8.0);
    assert_eq!((full.size, full.price, full.refused), (0.0, None, 1.0));
    // a trade that cuts the house's position is never refused by the cap
    let reducing = fill(100.0, 1.0, 6.0, 5.0, &quoting, 0.0, 8.0);
    assert_eq!((reducing.size, reducing.refused), (5.0, 0.0));
    // through zero: the reducing lots and then what the cap leaves
    let through = fill(100.0, 1.0, 3.0, 20.0, &quoting, 0.0, 0.0);
    assert_eq!((through.size, through.refused), (11.0, 9.0));
    // the inventory limit: the house is short 19, so it sells one more lot and no more
    let limit = fill(100.0, 1.0, -19.0, 5.0, &quoting, 0.0, 0.0);
    assert_eq!((limit.size, limit.refused), (1.0, 4.0));
    let at_limit = fill(100.0, 1.0, -20.0, 5.0, &quoting, 0.0, 0.0);
    assert_eq!((at_limit.size, at_limit.price), (0.0, None));
    assert_eq!(fill(100.0, 1.0, 0.0, 0.0, &quoting, 0.0, 0.0).refused, 0.0);
}

#[test]
fn a_larger_trade_and_a_crowded_slot_pay_more() {
    let quoting = settings();
    let one = fill(100.0, 1.0, 0.0, 1.0, &quoting, 0.0, 0.0)
        .price
        .unwrap();
    let five = fill(100.0, 1.0, 0.0, 5.0, &quoting, 0.0, 0.0)
        .price
        .unwrap();
    let crowded = fill(100.0, 1.0, 0.0, 1.0, &quoting, 6.0, 6.0)
        .price
        .unwrap();
    let against = fill(100.0, 1.0, 0.0, -1.0, &quoting, 6.0, 6.0)
        .price
        .unwrap();
    assert!(100.0 < one && one < five && one < crowded);
    // flow the other way pays no more surge than a fresh slot
    assert!(close(
        against,
        fill(100.0, 1.0, 0.0, -1.0, &quoting, 0.0, 6.0)
            .price
            .unwrap()
    ));
    // buys and sells are mirror images at zero inventory
    let sold = fill(100.0, 1.0, 0.0, -5.0, &quoting, 0.0, 0.0)
        .price
        .unwrap();
    assert!(close(five - 100.0, 100.0 - sold));
    // a reducing trade pays no surge at all
    let calm = fill(100.0, 1.0, 5.0, 2.0, &quoting, 0.0, 0.0)
        .price
        .unwrap();
    let busy = fill(100.0, 1.0, 5.0, 2.0, &quoting, 7.0, 7.0)
        .price
        .unwrap();
    assert!(close(calm, busy));
}

#[test]
fn the_two_layers_agree_and_widening_only_touches_the_spread() {
    let quoting = settings();
    let (half, slope) = (half_spread(0.8, &quoting), inventory_slope(0.8, &quoting));
    let direct = fill_on_curve(12.0, half, slope, -3.0, 4.0, &quoting.limits(), 1.0, 2.0);
    assert_eq!(direct, fill(12.0, 0.8, -3.0, 4.0, &quoting, 1.0, 2.0));
    let wide = fill_widened(12.0, 0.8, -3.0, 4.0, &quoting, 1.0, 2.0, 2.0);
    assert!(wide.price.unwrap() > direct.price.unwrap());
    assert_eq!((wide.size, wide.refused), (direct.size, direct.refused));
}

#[test]
fn the_reservation_price_shades_against_inventory_and_doubles_at_the_convex_point() {
    assert_eq!(reservation(50.0, 0.5, 0.0, 10.0), 50.0);
    assert!(close(
        50.0 - reservation(50.0, 0.5, 10.0, 10.0),
        2.0 * 0.5 * 10.0
    ));
    assert!(close(
        reservation(50.0, 0.5, -4.0, 10.0) - 50.0,
        0.5 * 4.0 * 1.4
    ));
    assert_eq!(
        average_reservation(50.0, 0.5, 3.0, 3.0, 10.0),
        reservation(50.0, 0.5, 3.0, 10.0)
    );
    assert_eq!(exposure_added(0.0, 3.0), 3.0);
    assert_eq!(exposure_added(5.0, 3.0), 0.0);
    assert_eq!(exposure_added(2.0, 5.0), 1.0);
    assert_eq!(exposure_added(-2.0, -5.0), 1.0);
}

#[test]
fn a_sale_is_never_priced_below_the_floor() {
    let quoting = settings();
    let sold = fill_with_floor(0.05, 1.0, 0.0, -1.0, &quoting, Some(0.0));
    assert_eq!(sold.price, Some(0.0));
    let unfloored = fill_with_floor(0.05, 1.0, 0.0, -1.0, &quoting, None);
    assert!(unfloored.price.unwrap() < 0.0);
    let bought = fill_with_floor(0.05, 1.0, 0.0, 1.0, &quoting, Some(0.0));
    assert!(bought.price.unwrap() > 0.05);
}

/// The round trip `docs/formal_verification.md` found, on cooling degree days in Amsterdam in
/// winter: fair value 0, daily move 0.090. Sold to the house at the floor and bought back, 8
/// lots once gained 0.061 a lot. With the curve held at the floor they cost the half spread.
#[test]
fn the_curve_is_held_at_the_floor_and_a_round_trip_never_pays() {
    let quoting = settings();
    let (fair, daily_move) = (0.0, 0.090);
    let sold = fill_with_floor(fair, daily_move, 0.0, -8.0, &quoting, Some(0.0));
    assert_eq!((sold.size, sold.price), (-8.0, Some(0.0)));
    let back = fill_with_floor(fair, daily_move, 8.0, 8.0, &quoting, Some(0.0));
    let half = half_spread(daily_move, &quoting);
    assert!((back.price.unwrap() - half).abs() < 1e-15);
    let loose = fill_with_floor(fair, daily_move, 8.0, 8.0, &quoting, None);
    assert!(loose.price.unwrap() < -0.06);

    // every round trip from every inventory, either way round, on markets near their floor
    let limits = Limits {
        slot_cap: 1e9,
        ..quoting.limits().with_floor(Some(0.0))
    };
    for step in 0..40_000u32 {
        let pick = |salt: u32, low: f64, high: f64| {
            let mixed = step
                .wrapping_mul(2_654_435_761)
                .wrapping_add(salt.wrapping_mul(40_503));
            low + (high - low) * f64::from(mixed % 100_003) / 100_003.0
        };
        let (fair, daily_move) = (pick(1, 0.0, 3.0), pick(2, 0.01, 1.0));
        let (inventory, size) = (pick(3, -20.0, 20.0), pick(4, 0.001, 8.0));
        let (half, slope) = (
            half_spread(daily_move, &quoting),
            inventory_slope(daily_move, &quoting),
        );
        for first in [-1.0, 1.0] {
            let out = fill_on_curve(
                fair,
                half,
                slope,
                inventory,
                first * size,
                &limits,
                0.0,
                0.0,
            );
            let Some(out_price) = out.price else {
                continue;
            };
            let home = fill_on_curve(
                fair,
                half,
                slope,
                inventory - out.size,
                -out.size,
                &limits,
                0.0,
                0.0,
            );
            assert_eq!(home.size, -out.size);
            let home_price = home.price.unwrap();
            assert!(out_price >= 0.0 && home_price >= 0.0);
            // what the trader paid over the two trades: never less than nothing
            let paid = out_price * out.size + home_price * home.size;
            assert!(paid >= -1e-12, "{fair} {daily_move} {inventory} {size}");
        }
    }
}

#[test]
fn the_floored_mean_is_the_integral_of_the_floored_curve() {
    let c = 10.0;
    for (fair, slope, start, end) in [
        (0.15, 0.03, 0.0, 8.0),
        (0.15, 0.03, 8.0, 0.0),
        (0.15, 0.03, -6.0, 19.0),
        (0.0, 0.0136, 0.0, 8.0),
        (2.0, 0.05, -20.0, 20.0),
        (-0.3, 0.05, -9.0, 4.0),
        (0.4, 0.05, 12.0, 15.0),
    ] {
        let steps = 400_000;
        let mut sum = 0.0;
        for at in 0..steps {
            let x = start + (end - start) * (f64::from(at) + 0.5) / f64::from(steps);
            sum += reservation(fair, slope, x, c).max(0.0);
        }
        let got = average_reservation_above(fair, slope, start, end, c, Some(0.0));
        assert!(
            (got - sum / f64::from(steps)).abs() < 1e-9,
            "{fair} {start} {end}"
        );
    }
    // where the curve stays above the floor, and with no floor, it is the plain mean to the bit
    assert_eq!(
        average_reservation_above(50.0, 0.5, 3.0, -4.0, c, Some(0.0)),
        average_reservation(50.0, 0.5, 3.0, -4.0, c)
    );
    assert_eq!(
        average_reservation_above(0.1, 0.5, 3.0, 9.0, c, None),
        average_reservation(0.1, 0.5, 3.0, 9.0, c)
    );
    // at a point, a flat curve either side of the floor, and a fair value below the floor
    assert_eq!(
        average_reservation_above(0.1, 0.05, 30.0, 30.0, c, Some(0.0)),
        0.0
    );
    assert_eq!(
        average_reservation_above(1.0, 0.0, 0.0, 5.0, c, Some(0.0)),
        1.0
    );
    assert_eq!(
        average_reservation_above(-1.0, 0.0, 0.0, 5.0, c, Some(0.0)),
        0.0
    );
    assert_eq!(floor_crossing(1.0, 0.0, 0.0, c), f64::INFINITY);
    assert_eq!(floor_crossing(-1.0, 0.0, 0.0, c), f64::NEG_INFINITY);
    let meets = floor_crossing(-0.3, 0.05, 0.0, c);
    assert!(meets < 0.0 && reservation(-0.3, 0.05, meets, c).abs() < 1e-12);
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

/// `python -m zkpi cases` writes these from a zKPI price file, priced by `wat/impact.py`.
#[test]
fn every_case_with_a_cap_matches_the_python_implementation() {
    let file: CollarCases =
        serde_json::from_str(include_str!("../../../tests/fixtures/zkpi/fill_cases.json")).unwrap();
    let by_name: HashMap<&str, &Collared> = file
        .markets
        .iter()
        .map(|m| (m.market.as_str(), m))
        .collect();
    assert!(file.cases.len() >= 1_000);
    let (mut nothing, mut at_cap, mut at_floor) = (0, 0, 0);
    for case in &file.cases {
        let market = by_name[case.market.as_str()];
        let label = format!("{} at {} size {}", case.market, case.inventory, case.size);
        let got = fill_with_collar(
            market.fair,
            market.daily_move,
            case.inventory,
            case.size,
            &file.quoting,
            market.floor,
            Some(market.cap),
        );
        assert!(close(got.size, case.filled), "filled: {label}");
        assert!(close(got.refused, case.refused), "refused: {label}");
        match (got.price, case.price) {
            (Some(a), Some(b)) => {
                assert!(close(a, b), "price {a} against {b}: {label}");
                assert!(a <= market.cap && market.floor.is_none_or(|floor| a >= floor));
                at_cap += usize::from(a == market.cap);
                at_floor += usize::from(Some(a) == market.floor);
            }
            (None, None) => nothing += 1,
            (a, b) => panic!("price {a:?} against {b:?}: {label}"),
        }
    }
    assert!(nothing > 0 && at_cap > 100 && at_floor > 100);
}

#[test]
fn the_curve_is_held_at_the_cap_and_a_round_trip_never_pays() {
    let quoting = settings();
    // an index at its cap: a staking return of 7.2% a year, moving 0.05 a step
    let (fair, daily_move, floor, cap) = (7.2, 0.05, Some(4.1), Some(7.2));
    let bought = fill_with_collar(fair, daily_move, 0.0, 8.0, &quoting, floor, cap);
    assert_eq!((bought.size, bought.price), (8.0, Some(7.2)));
    let back = fill_with_collar(fair, daily_move, -8.0, -8.0, &quoting, floor, cap);
    let half = half_spread(daily_move, &quoting);
    assert!((back.price.unwrap() - (7.2 - half)).abs() < 1e-12);
    // with no cap in the curve the house bid above the cap, and the round trip paid
    let loose = fill_with_collar(fair, daily_move, -8.0, -8.0, &quoting, floor, None);
    assert!(loose.price.unwrap() > 7.23);
    // a fair value outside the collar fills nothing
    for outside in [7.3, 4.0] {
        let got = fill_with_collar(outside, daily_move, 0.0, 1.0, &quoting, floor, cap);
        assert_eq!((got.size, got.price, got.refused), (0.0, None, 1.0));
    }

    // every round trip from every inventory, either way round, on markets inside a collar
    for step in 0..40_000u32 {
        let pick = |salt: u32, low: f64, high: f64| {
            let mixed = step
                .wrapping_mul(2_654_435_761)
                .wrapping_add(salt.wrapping_mul(40_503));
            low + (high - low) * f64::from(mixed % 100_003) / 100_003.0
        };
        let daily_move = pick(2, 0.01, 1.0);
        let floor = pick(5, 0.0, 3.0);
        let cap = floor + pick(6, 0.01, 3.0);
        let fair = match step % 3 {
            0 => cap,
            1 => floor,
            _ => pick(1, floor, cap),
        };
        let (inventory, size) = (pick(3, -20.0, 20.0), pick(4, 0.001, 8.0));
        let limits = Limits {
            slot_cap: 1e9,
            ..quoting.limits().with_collar(Some(floor), Some(cap))
        };
        let (half, slope) = (
            half_spread(daily_move, &quoting),
            inventory_slope(daily_move, &quoting),
        );
        for first in [-1.0, 1.0] {
            let out = fill_on_curve(
                fair,
                half,
                slope,
                inventory,
                first * size,
                &limits,
                0.0,
                0.0,
            );
            let Some(out_price) = out.price else {
                continue;
            };
            let home = fill_on_curve(
                fair,
                half,
                slope,
                inventory - out.size,
                -out.size,
                &limits,
                0.0,
                0.0,
            );
            assert_eq!(home.size, -out.size);
            let home_price = home.price.unwrap();
            for price in [out_price, home_price] {
                assert!((floor..=cap).contains(&price));
            }
            // what the trader paid over the two trades: never less than nothing
            let paid = out_price * out.size + home_price * home.size;
            assert!(paid >= -1e-12, "{fair} {daily_move} {inventory} {size}");
        }
    }
}

#[test]
fn the_held_mean_is_the_integral_of_the_held_curve() {
    let c = 10.0;
    for (fair, slope, start, end, floor, cap) in [
        (7.2, 0.03, 0.0, -8.0, Some(4.1), 7.2),
        (7.2, 0.03, -8.0, 0.0, Some(4.1), 7.2),
        (7.1, 0.03, 6.0, -19.0, Some(4.1), 7.2),
        (5.0, 0.05, -20.0, 20.0, Some(4.9), 5.1), // meets both ends of the collar
        (5.0, 0.05, 20.0, -20.0, Some(4.9), 5.1),
        (5.0, 0.05, -3.0, 12.0, Some(4.9), 5.1),
        (5.0, 0.05, -12.0, 3.0, None, 5.1),
        (-0.3, 0.05, -9.0, 4.0, None, 0.0),
        (4.0, 0.05, -1.0, 2.0, Some(0.0), 9.0), // the curve stays inside the collar
    ] {
        let hold = |price: f64| floor.map_or(price, |floor| price.max(floor)).min(cap);
        // the trapezium rule over a fine grid
        let steps = 400_000;
        let width = (end - start) / steps as f64;
        let mut sum = 0.0;
        for i in 0..steps {
            let (a, b) = (start + i as f64 * width, start + (i + 1) as f64 * width);
            sum +=
                (hold(reservation(fair, slope, a, c)) + hold(reservation(fair, slope, b, c))) / 2.0;
        }
        let got = average_reservation_held(fair, slope, start, end, c, floor, Some(cap));
        assert!(
            (got - sum / steps as f64).abs() < 1e-8,
            "{fair} {start} {end}"
        );
        // a cap is a floor with every price and the inventory turned over
        if floor.is_none() {
            let mirror = average_reservation_above(-fair, slope, -start, -end, c, Some(-cap));
            assert_eq!(got, -mirror);
        }
    }
    // with no cap this is the floor's own function, to the bit
    for floor in [None, Some(0.0)] {
        assert_eq!(
            average_reservation_held(0.15, 0.03, -6.0, 19.0, c, floor, None),
            average_reservation_above(0.15, 0.03, -6.0, 19.0, c, floor)
        );
    }
    // at a point
    assert_eq!(
        average_reservation_held(7.0, 0.05, -30.0, -30.0, c, Some(4.1), Some(7.2)),
        7.2
    );
    assert_eq!(
        average_reservation_held(4.2, 0.05, 30.0, 30.0, c, Some(4.1), Some(7.2)),
        4.1
    );
}
