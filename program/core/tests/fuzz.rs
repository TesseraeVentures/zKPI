//! Random cases of the fill rule and the collateral rules, each held to what must always be
//! true whatever the numbers: the program runs exactly these functions, so a case that breaks
//! one here would break the chain's books.
//!
//! - **The fill.** Every fill fills and refuses exactly the lots asked for; its price is at or
//!   above its market's floor where it has one, within the largest price either way, and within the
//!   trader's limit; the maker's inventory moves
//!   by the lots filled the other way, and past its limit only by reducing; a quote is the
//!   trade it previews; and a trade that is refused changes nothing.
//! - **The round trip.** Trades that bring the maker's inventory back to where it started
//!   never pay the trader, on a market with a floor or without one, however they are split.
//! - **The cap.** The same round trips never pay on a market inside a collar, where a fill may
//!   meet the floor, the cap or both. A cap is a floor in a mirror, to the last digit. A
//!   collar the curve stays inside changes no price.
//! - **The money.** Every open, add, close, margin change and liquidation balances: what went
//!   into a position's margin and out of it is what moved (`Flows::balances`); a margin is never
//!   below zero; a position keeps one side; and a position a liquidation leaves open is still
//!   one the rules can price.
//!
//! The cases are drawn from a seeded generator, so a failure names its seed and is made again
//! with `FUZZ_SEED`. `FUZZ_CASES` sets how many cases each part runs (20,000 by default; the
//! checks before a commit run the default).

use whether_program_core::collateral::{
    add_margin, decrease, increase, liquidatable, liquidate, remove_margin, Flows, Position, Terms,
};
use whether_program_core::{
    Entry, Market, Order, Settings, Side, CURVE_ONE, LOT_ONE, MAX_PRICE, PRICE_ONE, RATIO_ONE,
};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn range(&mut self, low: i64, high: i64) -> i64 {
        low + (self.next() % ((high - low + 1) as u64)) as i64
    }
    fn chance(&mut self, in_hundred: u64) -> bool {
        self.next() % 100 < in_hundred
    }
}

fn cases() -> u64 {
    std::env::var("FUZZ_CASES")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(20_000)
}

fn seed() -> u64 {
    std::env::var("FUZZ_SEED")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(0x5EED_2026_1126)
}

fn market(rng: &mut Rng) -> Option<Market> {
    let settings = Settings {
        convex_inventory: rng.range(1, 200) * LOT_ONE,
        slot_cap: rng.range(1, 60) * LOT_ONE,
        surge: rng.range(0, 3 * RATIO_ONE),
        max_inventory: rng.range(1, 400) * LOT_ONE,
        floor: rng.chance(30).then_some(0),
        cap: None,
    };
    let mut market = Market::new(settings).ok()?;
    let entry = Entry {
        fair: rng.range(1, 2_000) * PRICE_ONE + rng.range(0, PRICE_ONE - 1),
        half_spread: rng.range(0, 5 * CURVE_ONE),
        slope: rng.range(0, CURVE_ONE),
        release_slot: rng.range(0, 2_000) as u64,
        release_window_slots: if rng.chance(30) {
            rng.range(1, 900) as u64
        } else {
            0
        },
        stale_after_slots: if rng.chance(30) {
            rng.range(1, 5_000) as u64
        } else {
            0
        },
    };
    market
        .apply_update(1, rng.range(0, 1_000) as u64, &entry)
        .ok()?;
    Some(market)
}

#[test]
fn every_fill_keeps_its_books() {
    let mut rng = Rng(seed());
    let (mut filled_count, mut refused_count) = (0u64, 0u64);
    for case in 0..cases() {
        let Some(mut m) = market(&mut rng) else {
            continue;
        };
        let mut slot = m.updated_slot;
        let mut position = rng.range(-50, 50) * LOT_ONE;
        for _ in 0..8 {
            slot += rng.range(0, 3_000) as u64;
            let side = if rng.chance(50) {
                Side::Buy
            } else {
                Side::Sell
            };
            let lots = rng.range(1, 80) * LOT_ONE / if rng.chance(20) { 7 } else { 1 };
            let limit = rng.chance(30).then(|| {
                let away = rng.range(-3 * PRICE_ONE, 3 * PRICE_ONE);
                (m.fair + away).clamp(1, MAX_PRICE)
            });
            let order = Order {
                side,
                lots,
                limit_price: limit,
                expected_sequence: rng.chance(10).then_some(m.sequence),
                position,
            };
            let before = m;
            let quoted = m.quote(slot, &order);
            match m.trade(slot, &order) {
                Ok(fill) => {
                    filled_count += 1;
                    let at = format!(
                        "seed {} case {case}: {order:?} on {before:?} gave {fill:?}",
                        seed()
                    );
                    assert_eq!(quoted.as_ref(), Ok(&fill), "a quote is the trade: {at}");
                    assert!(fill.lots > 0, "{at}");
                    assert_eq!(fill.lots + fill.refused, lots, "{at}");
                    // a temperature has no floor and may price below zero; nothing prices past
                    // the largest price either way
                    assert!(fill.price.abs() <= MAX_PRICE, "{at}");
                    match (side, limit) {
                        (Side::Buy, Some(most)) => assert!(fill.price <= most, "{at}"),
                        (Side::Sell, Some(least)) => assert!(fill.price >= least, "{at}"),
                        _ => {}
                    }
                    assert_eq!(
                        m.inventory,
                        before.inventory - side.sign() * fill.lots,
                        "{at}"
                    );
                    if m.inventory.abs() > before.inventory.abs() {
                        assert!(m.inventory.abs() <= m.settings.max_inventory, "{at}");
                    }
                    // the curve is held at the floor, so no fill is below it, a buy or a sale
                    if let Some(floor) = m.settings.floor {
                        assert!(fill.price >= floor, "{at}");
                    }
                    position += side.sign() * fill.lots;
                    assert_eq!(fill.position, position, "{at}");
                }
                Err(error) => {
                    refused_count += 1;
                    assert_eq!(quoted, Err(error), "seed {} case {case}", seed());
                    assert_eq!(
                        m,
                        before,
                        "a refused trade changes nothing: seed {} case {case}",
                        seed()
                    );
                }
            }
        }
    }
    // the cases reach both outcomes, or they test little
    assert!(
        filled_count > 0 && refused_count > 0,
        "{filled_count} filled, {refused_count} refused"
    );
}

/// A market near its floor, or far from it, or with none: the round trip that once paid was
/// on a market whose fair value sat at its floor (`docs/formal_verification.md`, section 2.1).
fn market_near_its_floor(rng: &mut Rng) -> Option<Market> {
    let mut m = market(rng)?;
    if rng.chance(70) {
        m.settings.floor = Some(0);
        // a fair value from nothing to a few half spreads or slopes above the floor
        m.fair = rng.range(0, 3 * PRICE_ONE) / if rng.chance(50) { 100 } else { 1 };
    }
    Some(m)
}

/// What a round trip did: what the trader paid, in thousandths of a lot times millionths,
/// the lots traded, and whether a fill was priced at the market's floor or at its cap.
struct Trip {
    paid: i128,
    traded: i128,
    at_floor: bool,
    at_cap: bool,
}

/// Trades that take a market's inventory out and bring it home again: a few either way, in
/// pieces, and then whatever it takes to come back. Every fill is held to the market's floor
/// and cap on the way. Nothing when the inventory did not come home or nothing traded.
fn round_trip(m: &mut Market, rng: &mut Rng, case: u64) -> Option<Trip> {
    let limit = m.settings.max_inventory;
    m.inventory = rng.range(-limit, limit);
    let (home, floor, cap) = (m.inventory, m.settings.floor, m.settings.cap);
    let mut slot = m.updated_slot;
    let mut trip = Trip {
        paid: 0,
        traded: 0,
        at_floor: false,
        at_cap: false,
    };
    let mut trade = |m: &mut Market, slot: u64, side: Side, lots: i64| {
        let order = Order {
            side,
            lots,
            limit_price: None,
            expected_sequence: None,
            position: 0,
        };
        if let Ok(fill) = m.trade(slot, &order) {
            trip.paid += side.sign() as i128 * fill.lots as i128 * fill.price as i128;
            trip.traded += fill.lots as i128;
            if let Some(floor) = floor {
                assert!(fill.price >= floor, "seed {} case {case}: {fill:?}", seed());
                trip.at_floor |= fill.price == floor;
            }
            if let Some(cap) = cap {
                assert!(fill.price <= cap, "seed {} case {case}: {fill:?}", seed());
                trip.at_cap |= fill.price == cap;
            }
        }
    };
    // out: a few trades either way, in pieces
    for _ in 0..rng.range(1, 5) {
        slot += rng.range(1, 3) as u64;
        let side = if rng.chance(50) {
            Side::Buy
        } else {
            Side::Sell
        };
        let lots = rng.range(1, 40 * LOT_ONE);
        trade(m, slot, side, lots);
    }
    // and home: whatever it takes to bring the inventory back, a slot at a time
    for _ in 0..200 {
        let away = m.inventory - home;
        if away == 0 {
            break;
        }
        slot += 1;
        let side = if away > 0 { Side::Buy } else { Side::Sell };
        let lots = away.abs().min(whether_program_core::MAX_LOTS);
        trade(m, slot, side, lots);
    }
    (m.inventory == home && trip.traded != 0).then_some(trip)
}

/// Each fill's mean is rounded to the nearest billionth before its price is rounded to a
/// millionth against the trader, so a trip is allowed a billionth a lot traded.
fn never_paid(trip: &Trip, case: u64) {
    let slack = trip.traded / 500 + 1;
    assert!(
        trip.paid >= -slack,
        "seed {} case {case}: a round trip paid the trader {} on {} lots",
        seed(),
        -trip.paid,
        trip.traded
    );
}

#[test]
fn a_round_trip_never_pays_the_trader() {
    let mut rng = Rng(seed() ^ 0x00F1_000D);
    let (mut trips, mut at_the_floor) = (0u64, 0u64);
    for case in 0..cases() {
        let Some(mut m) = market_near_its_floor(&mut rng) else {
            continue;
        };
        let Some(trip) = round_trip(&mut m, &mut rng, case) else {
            continue;
        };
        trips += 1;
        at_the_floor += u64::from(trip.at_floor);
        never_paid(&trip, case);
    }
    assert!(
        trips > cases() / 4 && at_the_floor > 0,
        "{trips} trips, {at_the_floor} at the floor"
    );
}

// ─── a market with a cap (docs/zkpi_program.md, part A) ──────────────────────────────────

/// A market inside a collar: a cap, a floor below it most of the time, and a fair value at
/// one end of the collar, near one, or anywhere in it. The collar is from a hundredth of a
/// unit to a few units wide, so one fill often meets an end of it, and sometimes both.
fn market_in_a_collar(rng: &mut Rng) -> Option<Market> {
    let mut m = market(rng)?;
    let width = rng.range(1, 6 * PRICE_ONE) / if rng.chance(50) { 100 } else { 1 };
    let cap = m.fair + width;
    let floor = m.fair - rng.range(0, width.min(m.fair));
    m.settings.floor = rng.chance(80).then_some(floor);
    m.settings.cap = Some(cap);
    m.fair = match rng.range(0, 3) {
        0 => cap,
        1 => floor,
        2 => rng.range(floor, cap),
        _ => m.fair,
    };
    m.settings.validate().ok()?;
    Some(m)
}

#[test]
fn a_round_trip_never_pays_the_trader_inside_a_collar() {
    let mut rng = Rng(seed() ^ 0x00CA_B000);
    let (mut trips, mut at_the_floor, mut at_the_cap) = (0u64, 0u64, 0u64);
    for case in 0..cases() {
        let Some(mut m) = market_in_a_collar(&mut rng) else {
            continue;
        };
        let Some(trip) = round_trip(&mut m, &mut rng, case) else {
            continue;
        };
        trips += 1;
        at_the_floor += u64::from(trip.at_floor);
        at_the_cap += u64::from(trip.at_cap);
        never_paid(&trip, case);
    }
    assert!(
        trips > cases() / 4 && at_the_floor > cases() / 100 && at_the_cap > cases() / 100,
        "{trips} trips, {at_the_floor} at the floor, {at_the_cap} at the cap"
    );
}

/// The market in a mirror: every price and the inventory turned over, so its cap is a floor
/// and its floor a cap.
fn mirrored(m: &Market) -> Market {
    Market {
        settings: Settings {
            floor: m.settings.cap.map(|cap| -cap),
            cap: m.settings.floor.map(|floor| -floor),
            ..m.settings
        },
        fair: -m.fair,
        inventory: -m.inventory,
        slot_flow: -m.slot_flow,
        open_long: m.open_short,
        open_short: m.open_long,
        ..*m
    }
}

/// The cap is the floor in a mirror, to the last digit: a buy on a market is the sale of the
/// same lots on the mirrored market at the price turned over, and what follows it too.
#[test]
fn a_cap_is_a_floor_in_a_mirror() {
    let mut rng = Rng(seed() ^ 0x0031_2203);
    let (mut filled_count, mut refused_count, mut at_an_end) = (0u64, 0u64, 0u64);
    for case in 0..cases() {
        let Some(mut m) = (if rng.chance(50) {
            market_in_a_collar(&mut rng)
        } else {
            market_near_its_floor(&mut rng)
        }) else {
            continue;
        };
        let limit = m.settings.max_inventory;
        m.inventory = rng.range(-limit, limit);
        let mut twin = mirrored(&m);
        assert_eq!(mirrored(&twin), m);
        let mut slot = m.updated_slot;
        for _ in 0..6 {
            slot += rng.range(0, 3) as u64;
            let (side, other) = if rng.chance(50) {
                (Side::Buy, Side::Sell)
            } else {
                (Side::Sell, Side::Buy)
            };
            let order = Order {
                side,
                lots: rng.range(1, 40 * LOT_ONE),
                limit_price: None,
                expected_sequence: None,
                position: rng.range(-50, 50) * LOT_ONE,
            };
            let turned = Order {
                side: other,
                position: -order.position,
                ..order
            };
            let at = format!("seed {} case {case}: {order:?} on {m:?}", seed());
            match (m.trade(slot, &order), twin.trade(slot, &turned)) {
                (Ok(fill), Ok(twin_fill)) => {
                    filled_count += 1;
                    assert_eq!(fill.price, -twin_fill.price, "{at}");
                    assert_eq!(
                        (fill.lots, fill.refused, fill.position),
                        (twin_fill.lots, twin_fill.refused, -twin_fill.position),
                        "{at}"
                    );
                    at_an_end += u64::from(
                        Some(fill.price) == m.settings.cap || Some(fill.price) == m.settings.floor,
                    );
                }
                (Err(error), Err(twin_error)) => {
                    refused_count += 1;
                    assert_eq!(error, twin_error, "{at}");
                }
                (one, other) => panic!("{one:?} against {other:?}: {at}"),
            }
            assert_eq!(mirrored(&twin), m, "{at}");
        }
    }
    assert!(
        filled_count > cases() && refused_count > 0 && at_an_end > cases() / 50,
        "{filled_count} filled, {refused_count} refused, {at_an_end} at an end"
    );
}

/// The curve's distance above `bound` at inventory `x`, times `c * 1000`, in billionths: what
/// the program's own `over` works out, written again here.
fn over(m: &Market, bound: i64, x: i64) -> i128 {
    let convex = m.settings.convex_inventory as i128;
    let step = (CURVE_ONE / PRICE_ONE) as i128;
    (m.fair as i128 - bound as i128) * step * convex * LOT_ONE as i128
        - m.slope as i128 * x as i128 * (convex + (x as i128).abs())
}

/// A collar changes a fill only where the curve meets it. On a stretch where the curve stays
/// inside the collar, a market with a floor and a cap prices a fill exactly as the same
/// market with neither does, held to the collar once the half spread is on or off.
#[test]
fn a_collar_the_curve_stays_inside_changes_nothing() {
    let mut rng = Rng(seed() ^ 0x0C01_1A12);
    let (mut same, mut held) = (0u64, 0u64);
    for case in 0..cases() {
        let Some(mut bare) = market(&mut rng) else {
            continue;
        };
        bare.settings.floor = None;
        let limit = bare.settings.max_inventory;
        bare.inventory = rng.range(-limit, limit);
        let slot = bare.updated_slot + rng.range(0, 3) as u64;
        let order = Order {
            side: if rng.chance(50) {
                Side::Buy
            } else {
                Side::Sell
            },
            lots: rng.range(1, 40 * LOT_ONE),
            limit_price: None,
            expected_sequence: None,
            position: 0,
        };
        let Ok(plain) = bare.quote(slot, &order) else {
            continue;
        };
        // the stretch the fill moves the house along, and a collar the curve stays inside
        // on it: a cap at or above the curve at the low end and the fair value, a floor at or
        // below the curve at the high end and the fair value
        let end = bare.inventory - order.side.sign() * plain.lots;
        let (low, high) = (bare.inventory.min(end), bare.inventory.max(end));
        let scale = (CURVE_ONE / PRICE_ONE) as i128
            * bare.settings.convex_inventory as i128
            * LOT_ONE as i128;
        // the curve at an end of the stretch, less the fair value, in millionths rounded down
        let beside = |x: i64| over(&bare, bare.fair, x).div_euclid(scale) as i64;
        let wider = |rng: &mut Rng| rng.range(0, 2) * rng.range(0, PRICE_ONE);
        let cap = bare.fair + (beside(low) + 1).max(0) + wider(&mut rng);
        let floor = bare.fair + beside(high).min(0) - wider(&mut rng);
        let mut collared = bare;
        collared.settings.floor = Some(floor);
        collared.settings.cap = Some(cap);
        if collared.settings.validate().is_err() {
            continue;
        }
        assert!(over(&collared, cap, low) <= 0 && over(&collared, floor, high) >= 0);
        let at = format!("seed {} case {case}: {order:?} on {collared:?}", seed());
        let got = collared.quote(slot, &order).expect(&at);
        assert_eq!(got.price, plain.price.clamp(floor, cap), "{at}");
        assert_eq!((got.lots, got.refused), (plain.lots, plain.refused), "{at}");
        same += u64::from(got.price == plain.price);
        held += u64::from(got.price != plain.price);
    }
    assert!(
        same > cases() / 4 && held > 0,
        "{same} the same, {held} held to the collar"
    );
}

fn terms(rng: &mut Rng) -> Terms {
    let maintenance = rng.range(1, 50) * 100_000;
    Terms {
        point_value: rng.range(1, 50) * 1_000_000,
        initial_per_lot: maintenance * rng.range(1, 4),
        maintenance_per_lot: maintenance,
        penalty_per_lot: rng.range(0, maintenance - 1),
        min_close_share: rng.range(1, 1_000),
        min_left: rng.range(0, 5) * LOT_ONE,
    }
}

fn check(flows: &Flows, before: i64, after: Option<&Position>, what: &str) {
    let after_margin = after.map_or(0, |held| held.margin);
    assert!(
        flows.balances(before, after_margin),
        "{what}: {flows:?}, margin {before} to {after_margin}"
    );
    if let Some(held) = after {
        assert!(held.margin >= 0, "{what}: {held:?}");
        assert!(
            held.lots != 0,
            "{what}: an open position holds lots: {held:?}"
        );
    }
    for value in [
        flows.from_trader,
        flows.to_trader,
        flows.to_keeper,
        flows.to_insurance,
        flows.from_insurance,
        flows.maker_bears,
        flows.unpaid,
    ] {
        assert!(
            value >= 0,
            "{what}: a flow one way is not negative: {flows:?}"
        );
    }
}

#[test]
fn every_change_to_a_position_balances_its_money() {
    let mut rng = Rng(seed() ^ 0xC0FFEE);
    let mut steps = 0u64;
    for case in 0..cases() {
        let rules = terms(&mut rng);
        if rules.validate().is_err() {
            continue;
        }
        let mut price = rng.range(1, 500) * PRICE_ONE;
        let mut funding = rng.range(-5, 5) * PRICE_ONE;
        let side = if rng.chance(50) { 1 } else { -1 };
        let lots = side * rng.range(1, 30) * LOT_ONE;
        let Ok((mut held, flows)) = increase(None, lots, price, price, funding, &rules) else {
            continue;
        };
        check(
            &flows,
            0,
            Some(&held),
            &format!("seed {} case {case} open", seed()),
        );
        assert_eq!(flows.from_trader, held.margin);
        for step in 0..12 {
            steps += 1;
            price = (price + rng.range(-20, 20) * PRICE_ONE / 4).clamp(1, MAX_PRICE / 2);
            funding += rng.range(-2, 2) * PRICE_ONE / 10;
            let what = format!("seed {} case {case} step {step} on {held:?}", seed());
            let before = held.margin;
            let next = match rng.range(0, 4) {
                0 => increase(
                    Some(&held),
                    held.lots.signum() * rng.range(1, 10) * LOT_ONE,
                    price,
                    price,
                    funding,
                    &rules,
                )
                .map(|(after, flows)| (Some(after), flows)),
                1 => {
                    let closed = rng.range(1, held.lots.abs());
                    decrease(
                        &held,
                        closed,
                        price,
                        funding,
                        &rules,
                        rng.range(0, 1_000) * 1_000_000,
                    )
                }
                2 => add_margin(&held, rng.range(1, 100) * 1_000_000)
                    .map(|(after, flows)| (Some(after), flows)),
                3 => remove_margin(&held, rng.range(1, 100) * 1_000_000, price, funding, &rules)
                    .map(|(after, flows)| (Some(after), flows)),
                _ => match liquidatable(&held, price, funding, &rules) {
                    Ok(true) => liquidate(
                        &held,
                        price,
                        price,
                        funding,
                        &rules,
                        rng.range(0, 100) * 1_000_000,
                    )
                    .map(|(after, flows, closed)| {
                        assert!(
                            closed > 0 && closed <= held.lots.abs(),
                            "{what}: closed {closed}"
                        );
                        (after, flows)
                    }),
                    _ => continue,
                },
            };
            let Ok((after, flows)) = next else {
                continue;
            };
            check(&flows, before, after.as_ref(), &what);
            if let Some(after) = after {
                assert_eq!(after.lots.signum(), held.lots.signum(), "{what}: one side");
                held = after;
            } else {
                break;
            }
        }
    }
    assert!(steps > 0);
}

#[test]
fn a_tranche_deal_never_moves_value_from_the_holders_who_stay() {
    use whether_program_core::tranches::{split, units_bought, units_paid};
    let mut rng = Rng(seed() ^ 0x7A4C);
    for case in 0..cases() {
        let fund = rng.range(-1_000_000, 50_000_000_000);
        let claim = rng.range(0, 40_000_000_000);
        let junior_units = if rng.chance(20) {
            0
        } else {
            rng.range(1, 1_000_000)
        };
        let parts = split(fund, claim, junior_units).unwrap();
        assert_eq!(
            parts.senior + parts.junior,
            fund.max(0),
            "seed {} case {case}",
            seed()
        );
        assert!(parts.junior >= 0 && (junior_units == 0 || parts.senior <= claim));
        assert!(
            junior_units > 0 || parts.junior == 0,
            "no value waits in a tranche no one holds"
        );
        // a deal in a tranche: per unit, the holders who stay hold at least what they held
        let units = if rng.chance(10) {
            0
        } else {
            rng.range(1, 10_000_000_000)
        };
        // a tranche with no units is worth nothing by the split
        let worth = if units == 0 {
            0
        } else {
            rng.range(0, 10_000_000_000)
        };
        let paid = rng.range(1, 1_000_000_000);
        if let Ok(bought) = units_bought(paid, worth, units) {
            let (after_worth, after_units) =
                (worth as i128 + paid as i128, units as i128 + bought as i128);
            if units > 0 {
                assert!(
                    after_worth * units as i128 >= worth as i128 * after_units,
                    "seed {} case {case}: a buyer diluted the others",
                    seed()
                );
            }
            // and a buyer who sells straight back takes out no more than they paid in
            let back = units_paid(bought, after_worth as i64, after_units as i64).unwrap();
            assert!(
                back <= paid,
                "seed {} case {case}: {back} back for {paid}",
                seed()
            );
        }
        if units > 0 {
            let sold = rng.range(1, units);
            let out = units_paid(sold, worth, units).unwrap();
            let (left_worth, left_units) =
                (worth as i128 - out as i128, units as i128 - sold as i128);
            if left_units > 0 {
                assert!(
                    left_worth * units as i128 >= worth as i128 * left_units,
                    "seed {} case {case}: a seller took from the others",
                    seed()
                );
            }
        }
    }
}
