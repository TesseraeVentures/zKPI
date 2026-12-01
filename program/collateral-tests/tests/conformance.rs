//! The collateral rules' cases, through the program's own instructions on the SVM.
//!
//! `python -m wat collateral` writes `tests/fixtures/collateral_cases.json`: inputs and results
//! for every rule of `docs/collateral_and_makers_spec.md`, section 4. The core crate is held to
//! them as plain functions. Here each case that an instruction can carry out is staged in the
//! program's accounts and token accounts, the instruction is sent, and what the chain then holds
//! is compared with the case: the position, and where every unit of money went.
//!
//! A case names a price directly, and an instruction fills against a maker's curve. So the
//! maker's curve is staged with no spread and no slope at the case's price, which is then the
//! price of the fill exactly.
//!
//! Build the program first (`./build-sbf.sh`). Nothing here touches a cluster.

mod common;

use common::*;
use serde_json::Value;
use solana_address::Address;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::instruction::MakerSettings;
use whether_perps_collateral::state::Published;
use whether_perps_collateral::PerpsError;
use whether_perps_collateral_tests::collateral_cases;
use whether_program_core::collateral::{Flows, Position, Terms};
use whether_program_core::{Side, MAX_LOTS, PRICE_ONE};

const CASES: Id = (1, 30);
/// More than any case moves.
const PLENTY: i64 = 1_000_000_000_000_000;

fn int(v: &Value, key: &str) -> i64 {
    v[key]
        .as_i64()
        .unwrap_or_else(|| panic!("{key} is not a whole number in {v}"))
}

fn terms_of(v: &Value) -> Terms {
    let v = &v["terms"];
    Terms {
        point_value: int(v, "point_value"),
        initial_per_lot: int(v, "initial_per_lot"),
        maintenance_per_lot: int(v, "maintenance_per_lot"),
        penalty_per_lot: int(v, "penalty_per_lot"),
        min_close_share: int(v, "min_close_share"),
        min_left: int(v, "min_left"),
    }
}

fn position_of(v: &Value) -> Option<Position> {
    (!v.is_null()).then(|| Position {
        lots: int(v, "lots"),
        entry: int(v, "entry"),
        margin: int(v, "margin"),
        funding_entry: int(v, "funding_entry"),
    })
}

fn flows_of(v: &Value) -> Flows {
    let v = &v["flows"];
    Flows {
        from_trader: int(v, "from_trader"),
        to_trader: int(v, "to_trader"),
        to_pool: int(v, "to_pool"),
        to_keeper: int(v, "to_keeper"),
        to_insurance: int(v, "to_insurance"),
        from_insurance: int(v, "from_insurance"),
        maker_bears: int(v, "maker_bears"),
        unpaid: int(v, "unpaid"),
    }
}

fn refusal(name: &str) -> PerpsError {
    match name {
        "Undercollateralised" => PerpsError::Undercollateralised,
        "Healthy" => PerpsError::Healthy,
        "NotWinner" => PerpsError::NotWinner,
        "NotDue" => PerpsError::NotDue,
        other => panic!("no instruction carries the refusal {other}"),
    }
}

fn cases(kind: &str) -> Vec<Value> {
    let found: Vec<Value> = collateral_cases()
        .into_iter()
        .filter(|case| case["kind"] == kind)
        .collect();
    assert!(!found.is_empty(), "no {kind} cases");
    found
}

/// The program initialized, one market listed with the widest bounds, and the house admitted
/// with a market open in it at the fill rule's largest sizes.
fn world() -> World {
    let mut w = World::new();
    let (authority, platform, house) = (
        w.authority.insecure_clone(),
        w.platform.insecure_clone(),
        w.house.insecure_clone(),
    );
    w.initialize(&authority).expect("initialize");
    w.list_with(&platform, CASES, USDC, None, (MAX_LOTS, MAX_LOTS))
        .expect("list");
    w.publish_terms(&platform, CASES, &terms(100 * PRICE_ONE), &[])
        .expect("terms");
    open(&mut w, &house);
    w
}

/// Admits a maker and opens the cases' market for it, with a curve of no spread and no slope.
fn open(w: &mut World, maker: &Keypair) {
    let platform = w.platform.insecure_clone();
    w.admit(&platform, &maker.pubkey(), true).expect("admit");
    let widest = MakerSettings {
        convex_inventory: MAX_LOTS,
        slot_cap: MAX_LOTS,
        surge: 0,
        max_inventory: MAX_LOTS,
    };
    w.open_market(maker, CASES, &widest).expect("open");
    w.publish(maker, 1, &[(CASES, flat(0))]).expect("publish");
}

/// What a case's instruction starts from.
struct Stage {
    terms: Terms,
    mark: i64,
    funding_now: i64,
    /// The price every fill against the house's curve is at.
    price: i64,
    position: Option<Position>,
    /// The house's inventory: the other side of the position where the instruction closes it,
    /// and nothing where it adds to it, so the curve's limits never refuse.
    inventory: i64,
    pool: i64,
    fund: i64,
}

/// What a case's instruction left, against what it started from.
struct Left {
    position: Option<Position>,
    trader: i64,
    pool: i64,
    insurance: i64,
    keeper: i64,
    margin: i64,
}

fn stage(w: &mut World, s: &Stage) {
    let (house, trader, keeper) = (w.house.pubkey(), w.trader.pubkey(), w.keeper.pubkey());
    let now = w.slot();
    w.set_terms(CASES, |t| {
        t.point_value = s.terms.point_value;
        t.published.initial_per_lot = s.terms.initial_per_lot;
        t.published.maintenance_per_lot = s.terms.maintenance_per_lot;
        t.published.penalty_per_lot = s.terms.penalty_per_lot;
        t.published.min_close_share = s.terms.min_close_share;
        t.published.min_left = s.terms.min_left;
        t.mark = Some(s.mark);
        t.funding_index = s.funding_now;
        t.net_open = 0;
    });
    let held = s.position.map_or(0, |p| p.lots);
    w.set_market(&house, CASES, |mm| {
        mm.state.fair = s.price;
        mm.state.half_spread = 0;
        mm.state.slope = 0;
        mm.state.updated_slot = now;
        mm.state.inventory = s.inventory;
        mm.state.slot = 0;
        mm.state.slot_flow = 0;
        mm.state.slot_exposure = 0;
        mm.state.open_long = held.max(0);
        mm.state.open_short = (-held).max(0);
        mm.net_lots = held;
        mm.basis = s.position.map_or(0, |p| p.lots as i128 * p.entry as i128);
        mm.required_part = 0;
        mm.floor_part = 0;
        mm.owed_part = 0;
    });
    w.set_maker(&house, |m| {
        m.required_total = 0;
        m.floor_total = 0;
        m.owed_total = 0;
    });
    w.set_position(&trader, &house, CASES, s.position.as_ref());
    let (margin, pool, insurance) = (w.margin(&house), w.pool(&house), w.insurance());
    w.set_balance(&margin, s.position.map_or(0, |p| p.margin));
    w.set_balance(&pool, s.pool);
    w.set_balance(&insurance, s.fund);
    for key in [trader, keeper] {
        let wallet = w.wallet(&key);
        w.set_balance(&wallet, PLENTY);
    }
}

fn left(w: &mut World, s: &Stage) -> Left {
    let (house, trader, keeper) = (w.house.pubkey(), w.trader.pubkey(), w.keeper.pubkey());
    let (trader_wallet, keeper_wallet) = (w.wallet(&trader), w.wallet(&keeper));
    Left {
        position: w.position_state(&trader, &house, CASES).held(),
        trader: w.balance(&trader_wallet) - PLENTY,
        pool: w.balance(&w.pool(&house)) - s.pool,
        insurance: w.balance(&w.insurance()) - s.fund,
        keeper: w.balance(&keeper_wallet) - PLENTY,
        margin: w.balance(&w.margin(&house)) - s.position.map_or(0, |p| p.margin),
    }
}

/// The chain holds what the case says: the position, and every flow where it was sent.
fn check(case: &Value, got: &Left, before: Option<&Position>) {
    let want = position_of(&case["out"]["position"]);
    let flows = flows_of(&case["out"]);
    assert_eq!(got.position, want, "the position of {case}");
    assert_eq!(
        got.trader,
        flows.to_trader - flows.from_trader,
        "the trader of {case}"
    );
    assert_eq!(got.pool, flows.to_pool, "the pool of {case}");
    assert_eq!(
        got.insurance,
        flows.to_insurance - flows.from_insurance,
        "the insurance fund of {case}"
    );
    assert_eq!(got.keeper, flows.to_keeper, "the keeper of {case}");
    assert_eq!(
        got.margin,
        want.map_or(0, |p| p.margin) - before.map_or(0, |p| p.margin),
        "the margin vault of {case}"
    );
}

/// The instruction did what the case says, or was refused as the case says.
fn settle(w: &mut World, case: &Value, s: &Stage, sent: Sent) {
    match case["out"]["error"].as_str() {
        Some(name) => assert_eq!(failed(sent), custom(refusal(name)), "{case}"),
        None => {
            if let Err((error, logs)) = &sent {
                panic!("{case} failed: {error:?}\n{}", logs.join("\n"));
            }
            check(case, &left(w, s), s.position.as_ref());
        }
    }
}

#[test]
fn every_increase_case_through_a_trade() {
    let mut w = world();
    let (mut run, mut skipped) = (0, 0);
    for case in cases("increase") {
        let given = &case["in"];
        // a fill the other way from the position is a close and not an increase: `decrease`
        if case["out"]["error"] == "BadSize" {
            skipped += 1;
            continue;
        }
        let lots = int(given, "lots");
        let s = Stage {
            terms: terms_of(given),
            mark: int(given, "mark"),
            funding_now: int(given, "funding_now"),
            price: int(given, "price"),
            position: position_of(&given["position"]),
            inventory: 0,
            pool: PLENTY,
            fund: 0,
        };
        stage(&mut w, &s);
        let side = if lots > 0 { Side::Buy } else { Side::Sell };
        let (trader, house) = (w.trader.insecure_clone(), w.house.pubkey());
        let sent = w.trade_with(&trader, &house, CASES, side, lots.abs(), None, None);
        settle(&mut w, &case, &s, sent);
        run += 1;
    }
    assert_eq!((run, skipped), (44, 1));
}

#[test]
fn every_decrease_case_through_a_trade() {
    let mut w = world();
    let (mut run, mut skipped) = (0, 0);
    for case in cases("decrease") {
        let given = &case["in"];
        // a trade of no size is refused by the fill rule, and one of more than the position
        // closes it and opens the other way: neither is the refusal the case is of
        if case["out"]["error"] == "BadSize" {
            skipped += 1;
            continue;
        }
        let position = position_of(&given["position"]).expect("a position");
        let s = Stage {
            terms: terms_of(given),
            // a close takes no mark: any will do, and the pool's part is computed at it
            mark: position.entry,
            funding_now: int(given, "funding_now"),
            price: int(given, "price"),
            position: Some(position),
            inventory: -position.lots,
            pool: PLENTY,
            fund: int(given, "fund"),
        };
        stage(&mut w, &s);
        let side = if position.lots > 0 {
            Side::Sell
        } else {
            Side::Buy
        };
        let (trader, house) = (w.trader.insecure_clone(), w.house.pubkey());
        let sent = w.trade_with(
            &trader,
            &house,
            CASES,
            side,
            int(given, "closed"),
            None,
            None,
        );
        settle(&mut w, &case, &s, sent);
        run += 1;
    }
    assert_eq!((run, skipped), (44, 2));
}

#[test]
fn every_remove_margin_case() {
    let mut w = world();
    for case in cases("remove_margin") {
        let given = &case["in"];
        let position = position_of(&given["position"]).expect("a position");
        let s = Stage {
            terms: terms_of(given),
            mark: int(given, "mark"),
            funding_now: int(given, "funding_now"),
            price: int(given, "mark"),
            position: Some(position),
            inventory: -position.lots,
            pool: PLENTY,
            fund: 0,
        };
        stage(&mut w, &s);
        let (trader, house) = (w.trader.insecure_clone(), w.house.pubkey());
        let sent = w.remove_margin(&trader, &house, CASES, int(given, "amount"));
        settle(&mut w, &case, &s, sent);
    }
}

#[test]
fn every_liquidate_case() {
    let mut w = world();
    for case in cases("liquidate") {
        let given = &case["in"];
        let position = position_of(&given["position"]).expect("a position");
        let s = Stage {
            terms: terms_of(given),
            mark: int(given, "mark"),
            funding_now: int(given, "funding_now"),
            // the curve fills the part closed at the case's exit price
            price: int(given, "exit_price"),
            position: Some(position),
            inventory: -position.lots,
            pool: PLENTY,
            fund: int(given, "fund"),
        };
        stage(&mut w, &s);
        let (keeper, trader, house) = (
            w.keeper.insecure_clone(),
            w.trader.pubkey(),
            w.house.pubkey(),
        );
        let sent = w.liquidate(&keeper, &trader, &house, CASES);
        settle(&mut w, &case, &s, sent);
        if case["out"]["error"].is_null() {
            // the maker took the other side of exactly the size the case closes
            let closed = int(&case["out"], "closed");
            let mm = w.market_state(&house, CASES);
            assert_eq!(
                mm.state.inventory,
                -position.lots + position.lots.signum() * closed,
                "{case}"
            );
            assert_eq!(mm.net_lots, position.lots - position.lots.signum() * closed);
        }
    }
}

#[test]
fn every_reduce_case() {
    let mut w = world();
    for case in cases("reduce") {
        let given = &case["in"];
        let position = position_of(&given["position"]).expect("a position");
        let s = Stage {
            terms: terms_of(given),
            mark: int(given, "mark"),
            funding_now: int(given, "funding_now"),
            price: int(given, "mark"),
            position: Some(position),
            inventory: -position.lots,
            pool: int(given, "pool"),
            fund: int(given, "fund"),
        };
        stage(&mut w, &s);
        // a maker whose pool is below its floor, owing in all what the case says
        let (keeper, trader, house) = (
            w.keeper.insecure_clone(),
            w.trader.pubkey(),
            w.house.pubkey(),
        );
        w.set_maker(&house, |m| {
            m.required_total = s.pool + 1;
            m.floor_total = s.pool + 1;
            m.owed_total = int(given, "owed_total");
        });
        let sent = w.reduce(&keeper, &trader, &house, CASES);
        match case["out"]["error"].as_str() {
            Some(name) => assert_eq!(failed(sent), custom(refusal(name)), "{case}"),
            None => {
                if let Err((error, logs)) = &sent {
                    panic!("{case} failed: {error:?}\n{}", logs.join("\n"));
                }
                let got = left(&mut w, &s);
                let flows = flows_of(&case["out"]);
                assert_eq!(got.position, None, "{case}");
                assert_eq!(got.trader, flows.to_trader, "the trader of {case}");
                assert_eq!(got.pool, flows.to_pool, "the pool of {case}");
                assert_eq!(got.insurance, -flows.from_insurance, "the fund of {case}");
                assert_eq!(got.margin, -position.margin, "the margin vault of {case}");
                // the maker took the position at the mark
                let mm = w.market_state(&house, CASES);
                assert_eq!((mm.state.inventory, mm.net_lots, mm.basis), (0, 0, 0));
            }
        }
    }
}

#[test]
fn every_funding_case() {
    let mut w = world();
    let (platform, house) = (w.platform.insecure_clone(), w.house.pubkey());
    for case in cases("funding") {
        let given = &case["in"];
        let (last, day) = (int(given, "last_day"), int(given, "day"));
        w.set_terms(CASES, |t| {
            t.funding_index = int(given, "index");
            t.funding_day = last as u64;
            t.net_open = int(given, "net_lots");
            t.published.roll_per_day = int(given, "roll");
            t.published.skew_scale = int(given, "scale");
            t.published.skew_cap = int(given, "cap");
        });
        // funding goes with the roll: the platform's next terms carry the case's day as their
        // issue day, and are otherwise the terms in force
        let published = Published {
            issue_day: day,
            ..w.terms_state(CASES).published
        };
        let sent = w.publish_terms(&platform, CASES, &published, &[house]);
        match case["out"]["error"].as_str() {
            // the same issue day again is terms published twice in a day: it adds no funding,
            // where the rule alone, asked for a day it has had, refuses
            Some("NotDue") if day == last => {
                sent.unwrap_or_else(|(error, _)| panic!("{case} failed: {error:?}"));
                let t = w.terms_state(CASES);
                assert_eq!(t.funding_index, int(given, "index"), "{case}");
                assert_eq!(t.funding_day, last as u64, "{case}");
            }
            Some(name) => assert_eq!(failed(sent), custom(refusal(name)), "{case}"),
            None => {
                sent.unwrap_or_else(|(error, _)| panic!("{case} failed: {error:?}"));
                let t = w.terms_state(CASES);
                assert_eq!(t.funding_index, int(&case["out"], "index"), "{case}");
                assert_eq!(t.funding_day, int(&case["out"], "day") as u64, "{case}");
            }
        }
    }
}

#[test]
fn every_mark_case() {
    let mut w = world();
    // the house and three more makers, each with the cases' market open
    let mut makers = vec![w.house.insecure_clone()];
    for _ in 0..3 {
        let maker = Keypair::new();
        w.svm.airdrop(&maker.pubkey(), 10_000_000_000).unwrap();
        open(&mut w, &maker);
        makers.push(maker);
    }
    for case in cases("mark") {
        let given = &case["in"];
        let fairs: Vec<i64> = given["maker_fairs"]
            .as_array()
            .expect("fairs")
            .iter()
            .map(|v| v.as_i64().expect("a fair"))
            .collect();
        let keys: Vec<Address> = makers[..fairs.len()].iter().map(|m| m.pubkey()).collect();
        let now = w.slot();
        w.set_terms(CASES, |t| {
            t.makers = fairs.len() as u32;
            t.mark = given["previous"].as_i64();
            t.published.reference_fair = int(given, "reference");
            t.published.mark_max_move = int(given, "max_move");
        });
        for (key, fair) in keys.iter().zip(&fairs) {
            w.set_market(key, CASES, |mm| {
                mm.state.fair = *fair;
                mm.state.updated_slot = now;
            });
        }
        w.update_mark(CASES, &keys)
            .unwrap_or_else(|(error, logs)| panic!("{case}: {error:?}\n{}", logs.join("\n")));
        assert_eq!(
            w.terms_state(CASES).mark,
            Some(int(&case["out"], "value")),
            "{case}"
        );
    }
}

#[test]
fn every_cover_case_is_what_the_maker_account_holds() {
    let mut w = world();
    let house = w.house.pubkey();
    for case in cases("cover") {
        let given = &case["in"];
        let rules = terms_of(given);
        let mark = int(given, "mark");
        let now = w.slot();
        // the mark comes out as the case's: the reference and the one maker both at it
        w.set_terms(CASES, |t| {
            t.point_value = rules.point_value;
            t.published.initial_per_lot = rules.initial_per_lot;
            t.published.maintenance_per_lot = rules.maintenance_per_lot;
            t.published.penalty_per_lot = rules.penalty_per_lot;
            t.published.min_close_share = rules.min_close_share;
            t.published.min_left = rules.min_left;
            t.published.reference_fair = mark;
            t.mark = None;
        });
        w.set_market(&house, CASES, |mm| {
            mm.state.fair = mark;
            mm.state.updated_slot = now;
            mm.state.inventory = int(given, "inventory");
            mm.net_lots = int(given, "net_lots");
            mm.basis = given["basis"]
                .as_str()
                .expect("a basis")
                .parse()
                .expect("a whole number");
            mm.required_part = 0;
            mm.floor_part = 0;
            mm.owed_part = 0;
        });
        w.set_maker(&house, |m| {
            m.required_total = 0;
            m.floor_total = 0;
            m.owed_total = 0;
        });
        w.update_mark(CASES, &[house])
            .unwrap_or_else(|(error, logs)| panic!("{case}: {error:?}\n{}", logs.join("\n")));
        let maker = w.maker_state(&house);
        let out = &case["out"];
        assert_eq!(
            (maker.required_total, maker.floor_total, maker.owed_total),
            (int(out, "required"), int(out, "floor"), int(out, "owed")),
            "{case}"
        );
    }
}
