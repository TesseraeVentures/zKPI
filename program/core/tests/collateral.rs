//! The collateral rules against `wat/collateral.py`, case by case, and with the maker's curve.
//!
//! `python -m wat collateral` writes `tests/fixtures/collateral_cases.json`: inputs and results
//! for every rule of `docs/collateral_and_makers_spec.md`, section 4, in whole numbers. The Rust
//! code must give exactly the same result for every case, a refusal included.

use serde_json::{json, Value};
use whether_program_core::collateral::{
    ahead, ahead_change, ahead_moved, locked, pool_value, tier_takes, unlock_after, vault_deposit,
    vault_open, vault_withdraw, Withdrawal, VALUE_ONE,
};
use whether_program_core::collateral::{
    apply_funding, basis, basis_change, decrease, equity, exit_on_market, fill, fresh, increase,
    liquidatable, liquidate, mark, mark_move, mark_over_roll, owed, per_lot, reduce, remove_margin,
    requirement, revenue_share, size_to_close, skew, take_at_mark, Cover, Error, Flows, Position,
    Terms,
};
use whether_program_core::{Entry, Market, Order, Settings, Side, LOT_ONE, MAX_PRICE};

fn int(v: &Value, key: &str) -> i64 {
    v[key]
        .as_i64()
        .unwrap_or_else(|| panic!("{key} is not a whole number in {v}"))
}

fn terms(v: &Value) -> Terms {
    Terms {
        point_value: int(v, "point_value"),
        initial_per_lot: int(v, "initial_per_lot"),
        maintenance_per_lot: int(v, "maintenance_per_lot"),
        penalty_per_lot: int(v, "penalty_per_lot"),
        min_close_share: int(v, "min_close_share"),
        min_left: int(v, "min_left"),
    }
}

fn position(v: &Value) -> Option<Position> {
    (!v.is_null()).then(|| Position {
        lots: int(v, "lots"),
        entry: int(v, "entry"),
        margin: int(v, "margin"),
        funding_entry: int(v, "funding_entry"),
    })
}

fn position_json(p: Option<&Position>) -> Value {
    match p {
        None => Value::Null,
        Some(p) => json!({
            "lots": p.lots, "entry": p.entry, "margin": p.margin, "funding_entry": p.funding_entry,
        }),
    }
}

fn flows_json(f: &Flows) -> Value {
    json!({
        "from_trader": f.from_trader, "to_trader": f.to_trader, "to_pool": f.to_pool,
        "to_keeper": f.to_keeper, "to_insurance": f.to_insurance,
        "from_insurance": f.from_insurance, "maker_bears": f.maker_bears, "unpaid": f.unpaid,
    })
}

/// A number too wide for JSON's whole numbers, which the cases write as text.
fn wide(v: &Value, key: &str) -> i128 {
    v[key]
        .as_str()
        .and_then(|text| text.parse().ok())
        .unwrap_or_else(|| panic!("{key} is not a number written as text in {v}"))
}

fn refused(e: Error) -> Value {
    json!({ "error": format!("{e:?}") })
}

fn margin_of(p: Option<&Position>) -> i64 {
    p.map_or(0, |p| p.margin)
}

/// One case, run by the Rust rules, as the Python reference writes its result.
fn run(kind: &str, given: &Value) -> Value {
    let result: Result<Value, Error> = (|| match kind {
        "per_lot" => Ok(json!({ "value": per_lot(
            int(given, "multiple"), int(given, "daily_move"), int(given, "point_value"))? })),
        "mark" => {
            let mut fairs: Vec<i64> = given["maker_fairs"]
                .as_array()
                .expect("maker fairs")
                .iter()
                .map(|fair| fair.as_i64().expect("a fair value"))
                .collect();
            let value = mark(
                int(given, "reference"),
                &mut fairs,
                given["previous"].as_i64(),
                int(given, "max_move"),
            )?;
            Ok(json!({ "value": value }))
        }
        "equity" => {
            let (p, t) = (
                position(&given["position"]).expect("a position"),
                terms(&given["terms"]),
            );
            let (m, f) = (int(given, "mark"), int(given, "funding_now"));
            Ok(json!({
                "equity": equity(&p, m, f, &t)?,
                "liquidatable": liquidatable(&p, m, f, &t)?,
            }))
        }
        "increase" => {
            let (before, t) = (position(&given["position"]), terms(&given["terms"]));
            let (after, flows) = increase(
                before.as_ref(),
                int(given, "lots"),
                int(given, "price"),
                int(given, "mark"),
                int(given, "funding_now"),
                &t,
            )?;
            assert!(
                flows.balances(margin_of(before.as_ref()), after.margin),
                "{given}"
            );
            Ok(json!({ "position": position_json(Some(&after)), "flows": flows_json(&flows) }))
        }
        "decrease" => {
            let (before, t) = (
                position(&given["position"]).expect("a position"),
                terms(&given["terms"]),
            );
            let (after, flows) = decrease(
                &before,
                int(given, "closed"),
                int(given, "price"),
                int(given, "funding_now"),
                &t,
                int(given, "fund"),
            )?;
            assert!(
                flows.balances(before.margin, margin_of(after.as_ref())),
                "{given}"
            );
            Ok(json!({ "position": position_json(after.as_ref()), "flows": flows_json(&flows) }))
        }
        "remove_margin" => {
            let (before, t) = (
                position(&given["position"]).expect("a position"),
                terms(&given["terms"]),
            );
            let (after, flows) = remove_margin(
                &before,
                int(given, "amount"),
                int(given, "mark"),
                int(given, "funding_now"),
                &t,
            )?;
            assert!(flows.balances(before.margin, after.margin), "{given}");
            Ok(json!({ "position": position_json(Some(&after)), "flows": flows_json(&flows) }))
        }
        "liquidate" => {
            let (before, t) = (
                position(&given["position"]).expect("a position"),
                terms(&given["terms"]),
            );
            let (after, flows, closed) = liquidate(
                &before,
                int(given, "mark"),
                int(given, "exit_price"),
                int(given, "funding_now"),
                &t,
                int(given, "fund"),
            )?;
            assert!(
                flows.balances(before.margin, margin_of(after.as_ref())),
                "{given}"
            );
            assert_eq!(
                closed,
                size_to_close(&before, int(given, "mark"), int(given, "funding_now"), &t)?
            );
            Ok(json!({
                "position": position_json(after.as_ref()),
                "flows": flows_json(&flows),
                "closed": closed,
            }))
        }
        "cover" => {
            let t = terms(&given["terms"]);
            let basis_total: i128 = given["basis"]
                .as_str()
                .expect("basis")
                .parse()
                .expect("a number");
            let (inventory, net, m) = (
                int(given, "inventory"),
                int(given, "net_lots"),
                int(given, "mark"),
            );
            let mut cover = Cover::default();
            cover.add(inventory, net, basis_total, m, &t)?;
            Ok(json!({
                "owed": owed(net, basis_total, m, t.point_value)?,
                "required": cover.required,
                "floor": cover.floor,
            }))
        }
        "reduce" => {
            let (before, t) = (
                position(&given["position"]).expect("a position"),
                terms(&given["terms"]),
            );
            let flows = reduce(
                &before,
                int(given, "mark"),
                int(given, "funding_now"),
                &t,
                int(given, "pool"),
                int(given, "fund"),
                int(given, "owed_total"),
            )?;
            assert!(flows.balances(before.margin, 0), "{given}");
            Ok(json!({ "flows": flows_json(&flows) }))
        }
        "funding" => {
            let (net, scale, cap) = (
                int(given, "net_lots"),
                int(given, "scale"),
                int(given, "cap"),
            );
            let (index, day) = apply_funding(
                int(given, "index"),
                int(given, "last_day") as u64,
                int(given, "day") as u64,
                int(given, "roll"),
                net,
                scale,
                cap,
            )?;
            Ok(json!({ "skew": skew(net, scale, cap)?, "index": index, "day": day }))
        }
        "revenue_share" => Ok(json!({ "value": revenue_share(
            int(given, "revenue"), int(given, "fund"), int(given, "target"), int(given, "share"),
            int(given, "share_above"))? })),
        "ahead" => Ok(json!({ "value": ahead(
            position(&given["position"]).as_ref(),
            int(given, "mark"),
            int(given, "funding_now"),
            int(given, "point_value"),
        )?
        .to_string() })),
        "ahead_moved" => Ok(json!({ "value": ahead_moved(
            int(given, "net_lots"),
            int(given, "mark_before"),
            int(given, "mark_after"),
            int(given, "funding_before"),
            int(given, "funding_after"),
            int(given, "point_value"),
        )?
        .to_string() })),
        "pool_value" => {
            let (pool, total) = (int(given, "pool"), wide(given, "ahead"));
            Ok(json!({
                "buying": pool_value(pool, total, true)?,
                "selling": pool_value(pool, total, false)?,
            }))
        }
        "vault_open" => Ok(json!({
            "shares": vault_open(int(given, "pool"), wide(given, "ahead"))?,
        })),
        "vault_deposit" => Ok(json!({ "shares": vault_deposit(
            int(given, "amount"),
            int(given, "pool"),
            wide(given, "ahead"),
            int(given, "total_shares"),
            int(given, "tier_held"),
            int(given, "tier_cap"),
        )? })),
        "vault_withdraw" => {
            let out = vault_withdraw(
                int(given, "shares"),
                int(given, "held_shares"),
                int(given, "cost"),
                int(given, "pool"),
                wide(given, "ahead"),
                int(given, "total_shares"),
                int(given, "depositor_share"),
                int(given, "required"),
            )?;
            assert_eq!(out.paid, out.to_depositor + out.to_treasury, "{given}");
            Ok(json!({
                "paid": out.paid, "cost": out.cost, "to_depositor": out.to_depositor,
                "to_treasury": out.to_treasury,
            }))
        }
        "vault_lock" => {
            let (unlock, now) = (int(given, "unlock"), int(given, "now"));
            Ok(json!({
                "unlock": unlock_after(unlock, now, int(given, "lockup"))?,
                "locked": locked(unlock, now, given["admitted"].as_bool().expect("admitted")),
            }))
        }
        "mark_over_roll" => Ok(json!({ "value": mark_over_roll(
            given["previous"].as_i64(), int(given, "roll")) })),
        other => panic!("no rule for a case of kind {other}"),
    })();
    result.unwrap_or_else(refused)
}

#[test]
fn every_case_of_the_python_reference_gives_the_same_result() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/fixtures/collateral_cases.json"
    ))
    .expect("collateral_cases.json");
    assert!(cases.len() > 400, "only {} cases", cases.len());
    let mut kinds = std::collections::BTreeMap::new();
    for case in &cases {
        let kind = case["kind"].as_str().expect("a kind");
        assert_eq!(
            run(kind, &case["in"]),
            case["out"],
            "{kind}: {}",
            case["in"]
        );
        *kinds.entry(kind).or_insert(0) += 1;
    }
    for kind in [
        "per_lot",
        "mark",
        "equity",
        "increase",
        "decrease",
        "remove_margin",
        "liquidate",
        "cover",
        "reduce",
        "funding",
        "revenue_share",
        "mark_over_roll",
        "ahead",
        "ahead_moved",
        "pool_value",
        "vault_open",
        "vault_deposit",
        "vault_withdraw",
        "vault_lock",
    ] {
        assert!(kinds.contains_key(kind), "no case of kind {kind}");
    }
}

// ─── the rules the specification states, on numbers small enough to check by hand ───────────

/// 5 USDC a lot to open, 2.5 to stay, 0.5 to be liquidated; one USDC a unit a lot.
fn plain() -> Terms {
    Terms {
        point_value: 1_000_000,
        initial_per_lot: 5_000_000,
        maintenance_per_lot: 2_500_000,
        penalty_per_lot: 500_000,
        min_close_share: 200,
        min_left: 100,
    }
}

/// Long three lots from 18.5, holding their 15 USDC.
fn long3() -> Position {
    Position {
        lots: 3 * LOT_ONE,
        entry: 18_500_000,
        margin: 15_000_000,
        funding_entry: 0,
    }
}

#[test]
fn margin_is_a_multiple_of_the_daily_move() {
    // four daily moves of 0.322137 at one USDC a unit: 1.288548 USDC a lot
    assert_eq!(per_lot(4_000, 322_137, 1_000_000), Ok(1_288_548));
    assert_eq!(per_lot(2_000, 322_137, 1_000_000), Ok(644_274));
    // rounded up, so a market that barely moves still asks for one raw USDC
    assert_eq!(per_lot(2_000, 140, 1_000_000), Ok(280));
    assert_eq!(per_lot(1, 1, 1), Ok(1));
    assert_eq!(per_lot(4_000, 322_137, 0), Err(Error::BadTerms));
    assert_eq!(requirement(5_000_000, -3_000), Ok(15_000_000));
    assert_eq!(requirement(1, 1), Ok(1));
}

#[test]
fn a_position_is_liquidated_below_maintenance_and_only_as_far_as_it_must_be() {
    let (p, t) = (long3(), plain());
    // three lots must hold 7.5 USDC. At 16.0 they hold exactly that: not below it.
    assert_eq!(equity(&p, 16_000_000, 0, &t), Ok(7_500_000));
    assert_eq!(size_to_close(&p, 16_000_000, 0, &t), Err(Error::Healthy));
    // a millionth lower, 1.667 lots close: (15 - 7.499997) / (5 - 0.5), rounded up
    assert_eq!(size_to_close(&p, 15_999_999, 0, &t), Ok(1_667));
    let (rest, flows, closed) = liquidate(&p, 15_999_999, 15_999_999, 0, &t, 0).unwrap();
    let rest = rest.expect("the rest stays open");
    assert_eq!((closed, rest.lots, rest.entry), (1_667, 1_333, p.entry));
    // filled at the mark, the rest is back at its initial margin or above it
    assert!(
        equity(&rest, 15_999_999, 0, &t).unwrap()
            >= requirement(t.initial_per_lot, rest.lots).unwrap()
    );
    // the penalty is on the part closed only, split between the keeper and the fund
    assert_eq!(
        flows.to_keeper + flows.to_insurance,
        requirement(t.penalty_per_lot, 1_667).unwrap()
    );
    assert_eq!(flows.to_trader, 0, "a partial liquidation returns nothing");
    assert!(flows.balances(p.margin, rest.margin));
    // and the rest can be liquidated again only once it is below maintenance again
    assert_eq!(size_to_close(&rest, 15_999_999, 0, &t), Err(Error::Healthy));
}

#[test]
fn a_liquidation_closes_the_whole_when_too_little_would_be_left() {
    let t = plain();
    // at 13.9 the equity is 1.2 USDC: more than the whole position would have to close
    assert_eq!(size_to_close(&long3(), 13_900_000, 0, &t), Ok(3_000));
    // 0.15 lots: a part would leave less than a tenth of a lot
    let small = Position {
        lots: 150,
        margin: 750_000,
        ..long3()
    };
    assert_eq!(size_to_close(&small, 15_990_000, 0, &t), Ok(150));
    // the least share: a position barely below maintenance still closes a fifth
    let wide = Terms {
        min_close_share: 800,
        ..t
    };
    assert_eq!(size_to_close(&long3(), 15_999_999, 0, &wide), Ok(2_400));
    // what is left of a whole liquidation goes back to the trader
    let (rest, flows, _) = liquidate(&small, 15_990_000, 15_990_000, 0, &t, 0).unwrap();
    assert_eq!(rest, None);
    assert_eq!(flows.to_trader, 298_500);
}

#[test]
fn a_wiped_position_is_paid_for_by_the_fund_and_then_by_the_maker() {
    let (p, t) = (long3(), plain());
    // closed at 12.9 the three lots lost 16.8 USDC against a margin of 15: 1.8 short
    for (fund, from_fund, maker) in [
        (0, 0, 1_800_000),
        (1_000_000, 1_000_000, 800_000),
        (9_000_000, 1_800_000, 0),
    ] {
        let (rest, flows, closed) = liquidate(&p, 13_000_000, 12_900_000, 0, &t, fund).unwrap();
        assert_eq!((rest, closed), (None, 3_000));
        assert_eq!(
            (flows.from_insurance, flows.maker_bears),
            (from_fund, maker)
        );
        assert_eq!(flows.to_pool, 15_000_000 + from_fund);
        assert_eq!(
            (flows.to_trader, flows.to_keeper, flows.to_insurance),
            (0, 0, 0)
        );
    }
}

#[test]
fn a_position_opens_adds_and_closes_with_its_margin() {
    let t = plain();
    let (opened, flows) = increase(None, 3_000, 18_691_622, 18_500_000, 0, &t).unwrap();
    assert_eq!((opened.margin, flows.from_trader), (15_000_000, 15_000_000));
    // adding a lot and a half posts 7.5 more, and the entry is the average, rounded up for a long
    let (more, flows) = increase(Some(&opened), 1_500, 19_000_001, 18_900_000, 0, &t).unwrap();
    assert_eq!(
        (more.lots, more.margin, flows.from_trader),
        (4_500, 22_500_000, 7_500_000)
    );
    assert_eq!(
        more.entry,
        (3_000 * 18_691_622i64 + 1_500 * 19_000_001 + 4_499) / 4_500
    );
    // the other side is a close, not an addition
    assert_eq!(
        increase(Some(&opened), -1_000, 19_000_000, 19_000_000, 0, &t),
        Err(Error::BadSize)
    );
    // closing a lot at a profit returns its third of the margin and what it made
    let (rest, flows) = decrease(&long3(), 1_000, 19_700_000, 0, &t, 0).unwrap();
    assert_eq!(flows.to_trader, 5_000_000 + 1_200_000);
    assert_eq!(flows.to_pool, -1_200_000);
    assert_eq!(rest.unwrap().margin, 10_000_000);
    // funding owed comes off: the index rose 0.12 since entry, so three long lots owe 0.36
    let (rest, flows) = decrease(&long3(), 3_000, 19_700_000, 120_000, &t, 0).unwrap();
    assert_eq!(
        (rest, flows.to_trader),
        (None, 15_000_000 + 3_600_000 - 360_000)
    );
    // margin comes out only down to the initial margin, and not past a loss
    let padded = Position {
        margin: 20_000_000,
        ..long3()
    };
    assert_eq!(
        remove_margin(&padded, 5_000_000, 18_500_000, 0, &t)
            .unwrap()
            .0
            .margin,
        15_000_000
    );
    assert_eq!(
        remove_margin(&padded, 5_000_001, 18_500_000, 0, &t),
        Err(Error::Undercollateralised)
    );
    assert_eq!(
        remove_margin(&padded, 5_000_000, 18_499_999, 0, &t),
        Err(Error::Undercollateralised)
    );
}

#[test]
fn the_mark_is_a_median_no_one_maker_sets() {
    // the house alone: its own fair value
    assert_eq!(mark(18_500_000, &mut [18_500_000], None, 0), Ok(18_500_000));
    assert_eq!(mark(18_500_000, &mut [], None, 0), Ok(18_500_000));
    // one maker far from the others moves nothing
    assert_eq!(
        mark(18_500_000, &mut [30_000_000, 18_700_000], None, 0),
        Ok(18_700_000)
    );
    // an even count: the mean of the middle two, rounded down, below zero too
    assert_eq!(mark(18_500_000, &mut [18_700_001], None, 0), Ok(18_600_000));
    assert_eq!(mark(-3, &mut [-4], None, 0), Ok(-4));
    // three daily moves of 0.806004 is the most it moves in one update, either way
    let most = mark_move(3_000, 806_004).unwrap();
    assert_eq!(most, 2_418_012);
    assert_eq!(
        mark(
            25_000_000,
            &mut [26_000_000, 27_000_000],
            Some(18_500_000),
            most
        ),
        Ok(20_918_012)
    );
    assert_eq!(
        mark(
            10_000_000,
            &mut [9_000_000, 8_000_000],
            Some(18_500_000),
            most
        ),
        Ok(16_081_988)
    );
    assert_eq!(
        mark(18_600_000, &mut [], Some(18_500_000), most),
        Ok(18_600_000)
    );
}

#[test]
fn a_makers_pool_must_cover_its_inventory_and_what_it_owes() {
    let t = plain();
    // the house is short three lots to traders who are long from 18.5
    let basis_total = basis(&long3());
    assert_eq!(basis_change(None, Some(&long3())), basis_total);
    let mut flat = Cover::default();
    flat.add(-3_000, 3_000, basis_total, 18_500_000, &t)
        .unwrap();
    assert_eq!((flat.required, flat.floor), (15_000_000, 7_500_000));
    // the mark at 19.7: the traders are 3.6 USDC ahead, and the pool must hold that too
    assert_eq!(
        owed(3_000, basis_total, 19_700_000, t.point_value),
        Ok(3_600_000)
    );
    let mut cover = Cover::default();
    cover
        .add(-3_000, 3_000, basis_total, 19_700_000, &t)
        .unwrap();
    assert_eq!((cover.required, cover.floor), (18_600_000, 11_100_000));
    // traders who are behind are owed nothing, and a second market adds to the first
    cover
        .add(4_000, -4_000, -4_000 * 18_500_000, 17_000_000, &t)
        .unwrap();
    assert_eq!(
        (cover.required, cover.floor),
        (
            18_600_000 + 20_000_000 + 6_000_000,
            11_100_000 + 10_000_000 + 6_000_000
        )
    );
    // exactly at the requirement the maker may still add; exactly at the floor it is not reduced
    assert!(flat.may_add_exposure(15_000_000) && !flat.may_add_exposure(14_999_999));
    assert!(!flat.reduce_only(7_500_000) && flat.reduce_only(7_499_999));
    assert!(flat.may_withdraw(20_000_000, 5_000_000) && !flat.may_withdraw(20_000_000, 5_000_001));
    assert!(!flat.may_withdraw(20_000_000, 0));
}

#[test]
fn a_maker_that_falls_short_pays_its_winners_the_same_share() {
    let (p, t) = (long3(), plain());
    // the position is 3.6 USDC ahead, and the maker owes 3.6 in all
    let paid = reduce(&p, 19_700_000, 0, &t, 9_000_000, 0, 3_600_000).unwrap();
    assert_eq!(
        (paid.to_trader, paid.to_pool, paid.unpaid),
        (18_600_000, -3_600_000, 0)
    );
    // the pool holds one and the fund the rest: paid in full, the fund making up the difference
    let helped = reduce(&p, 19_700_000, 0, &t, 1_000_000, 5_000_000, 3_600_000).unwrap();
    assert_eq!(
        (helped.to_pool, helped.from_insurance, helped.unpaid),
        (-1_000_000, 2_600_000, 0)
    );
    // the pool holds one and the fund nothing: a share of 1 in 3.6
    let short = reduce(&p, 19_700_000, 0, &t, 1_000_000, 0, 3_600_000).unwrap();
    assert_eq!((short.to_trader, short.unpaid), (16_000_000, 2_600_000));
    // the margin always comes back, and a position that is not ahead is not closed this way
    let nothing = reduce(&p, 19_700_000, 0, &t, 0, 0, 3_600_000).unwrap();
    assert_eq!((nothing.to_trader, nothing.unpaid), (15_000_000, 3_600_000));
    assert_eq!(
        reduce(&p, 18_500_000, 0, &t, 9_000_000, 0, 0),
        Err(Error::NotWinner)
    );
}

#[test]
fn funding_adds_the_roll_and_the_skew_once_a_day() {
    // no lean: the roll alone
    assert_eq!(
        apply_funding(0, 19_000, 19_001, -5_839_636, 0, 20_000, 400_000),
        Ok((-5_839_636, 19_001))
    );
    // half the scale long: a quarter of the cap, and longs pay
    assert_eq!(skew(10_000, 20_000, 400_000), Ok(100_000));
    assert_eq!(skew(-10_000, 20_000, 400_000), Ok(-100_000));
    // past the scale: the cap and no more
    assert_eq!(skew(-45_000, 20_000, 400_000), Ok(-400_000));
    assert_eq!(
        apply_funding(1_250_000, 19_000, 19_003, 322_137, 10_000, 20_000, 400_000),
        Ok((1_672_137, 19_003))
    );
    assert_eq!(
        apply_funding(0, 19_001, 19_001, 0, 0, 20_000, 400_000),
        Err(Error::NotDue)
    );
    assert_eq!(skew(1, 0, 1), Err(Error::BadTerms));
}

#[test]
fn the_fund_takes_its_share_of_revenue_up_to_its_target() {
    assert_eq!(revenue_share(1_000_000, 0, 50_000_000, 200, 0), Ok(200_000));
    assert_eq!(
        revenue_share(1_000_000, 49_900_000, 50_000_000, 200, 0),
        Ok(100_000)
    );
    assert_eq!(
        revenue_share(1_000_000, 50_000_000, 50_000_000, 200, 0),
        Ok(0)
    );
    assert_eq!(
        revenue_share(1_000_000, 0, 50_000_000, 1_001, 0),
        Err(Error::BadTerms)
    );
}

#[test]
fn at_its_target_and_above_it_the_fund_takes_its_other_share() {
    // a tenth below the target, a fiftieth at it and above it
    assert_eq!(
        revenue_share(1_000_000, 0, 50_000_000, 100, 20),
        Ok(100_000)
    );
    assert_eq!(
        revenue_share(1_000_000, 50_000_000, 50_000_000, 100, 20),
        Ok(20_000)
    );
    assert_eq!(
        revenue_share(1_000_000, 60_000_000, 50_000_000, 100, 20),
        Ok(20_000)
    );
    // just below the target: the room that is left, and never less than the fiftieth
    assert_eq!(
        revenue_share(1_000_000, 49_950_000, 50_000_000, 100, 20),
        Ok(50_000)
    );
    assert_eq!(
        revenue_share(1_000_000, 49_990_000, 50_000_000, 100, 20),
        Ok(20_000)
    );
    // a target that follows open interest is nothing while nothing is open
    assert_eq!(revenue_share(1_000_000, 0, 0, 100, 0), Ok(0));
    assert_eq!(revenue_share(1_000_000, 0, 0, 100, 1_000), Ok(1_000_000));
    assert_eq!(
        revenue_share(1_000_000, 0, 50_000_000, 100, 1_001),
        Err(Error::BadTerms)
    );
}

#[test]
fn at_a_roll_the_mark_moves_by_the_roll_and_its_limit_is_on_the_rest() {
    // five daily moves of 0.806004
    let most = mark_move(5_000, 806_004).unwrap();
    assert_eq!(most, 4_030_020);
    // tomorrow is 12 degrees colder, the platform said so, and funding has charged it
    let (before, roll) = (18_500_000, -12_000_000);
    let carried = mark_over_roll(Some(before), roll);
    assert_eq!(carried, Some(6_500_000));
    // the new fair value is 0.3 from where the roll put the mark: no limit holds it
    assert_eq!(mark(6_800_000, &mut [], carried, most), Ok(6_800_000));
    // without it the mark is held short of a move the long has already paid for
    assert_eq!(
        mark(6_800_000, &mut [], Some(before), most),
        Ok(before - most)
    );
    // what the roll did not say is still held to the limit
    assert_eq!(mark(900_000, &mut [], carried, most), Ok(6_500_000 - most));
    assert_eq!(mark_over_roll(None, roll), None);
    assert_eq!(mark_over_roll(Some(MAX_PRICE - 1), 5), Some(MAX_PRICE));
    assert_eq!(mark_over_roll(Some(-MAX_PRICE + 1), -5), Some(-MAX_PRICE));
    assert_eq!(mark_over_roll(Some(i64::MAX), i64::MAX), Some(MAX_PRICE));
}

// ─── with the maker's curve ─────────────────────────────────────────────────────────────────

fn market() -> Market {
    let settings = Settings {
        convex_inventory: 50 * LOT_ONE,
        slot_cap: 20 * LOT_ONE,
        surge: 500,
        max_inventory: 100 * LOT_ONE,
        floor: None,
        cap: None,
    };
    let mut market = Market::new(settings).unwrap();
    let entry = Entry {
        fair: 18_500_000,
        half_spread: 150_000_000,
        slope: 20_000_000,
        release_slot: 1_000_000,
        release_window_slots: 600,
        stale_after_slots: 100,
    };
    market.apply_update(1, 10, &entry).unwrap();
    market
}

fn buy(lots: i64, position: i64) -> Order {
    Order {
        side: Side::Buy,
        lots,
        limit_price: None,
        expected_sequence: None,
        position,
    }
}

#[test]
fn a_liquidation_exits_on_the_curve_and_at_the_mark_when_the_curve_refuses() {
    // a trader is long three lots, so the house is short three
    let mut m = market();
    m.trade(11, &buy(3_000, 0)).unwrap();
    assert_eq!((m.inventory, m.open_long), (-3_000, 3_000));
    // the curve takes the sale back, below the fair value by its spread
    let mut on_curve = m;
    let price = exit_on_market(&mut on_curve, 12, 3_000, 1_667, 18_400_000).unwrap();
    assert!(
        price < 18_500_000 && price != 18_400_000,
        "the curve's own price: {price}"
    );
    assert_eq!((on_curve.inventory, on_curve.open_long), (-1_333, 1_333));

    // paused, and the house long instead: taking a sale would add to it, so the curve refuses
    let mut refusing = market();
    refusing.inventory = 5_000;
    refusing.open_long = 3_000;
    refusing.paused = true;
    let price = exit_on_market(&mut refusing, 12, 3_000, 1_667, 18_400_000).unwrap();
    assert_eq!(price, 18_400_000, "at the mark");
    assert_eq!(
        (refusing.inventory, refusing.open_long),
        (6_667, 1_333),
        "the maker took it"
    );
    assert_eq!(
        refusing.slot_flow, 0,
        "and it was not flow the curve priced"
    );

    // a short's liquidation buys, and more than the position holds is not a liquidation
    let mut short = market();
    take_at_mark(&mut short, -2_000, 0).unwrap();
    assert_eq!((short.inventory, short.open_short), (2_000, 2_000));
    let price = exit_on_market(&mut short, 12, -2_000, 2_000, 18_600_000).unwrap();
    assert!(price > 18_500_000);
    assert_eq!((short.inventory, short.open_short), (0, 0));
    assert_eq!(
        exit_on_market(&mut short, 12, -2_000, 2_001, 18_600_000),
        Err(Error::BadSize)
    );
}

#[test]
fn a_maker_below_its_floor_only_reduces() {
    let mut m = market();
    m.trade(11, &buy(3_000, 0)).unwrap();
    // adding to the house's short is refused, and the market's own pause is left as it was
    assert_eq!(
        fill(&mut m, 12, &buy(1_000, 0), true),
        Err(whether_program_core::Error::Refused)
    );
    assert!(!m.paused);
    // a sale that brings the house back toward flat still fills
    let sell = Order {
        side: Side::Sell,
        lots: 1_000,
        limit_price: None,
        expected_sequence: None,
        position: 3_000,
    };
    assert_eq!(fill(&mut m, 12, &sell, true).unwrap().lots, 1_000);
    assert_eq!(m.inventory, -2_000);
    // and with its pool in order it trades as ever
    assert_eq!(fill(&mut m, 13, &buy(1_000, 0), false).unwrap().lots, 1_000);
}

#[test]
fn a_makers_fair_value_counts_toward_the_mark_only_while_it_is_fresh() {
    let m = market();
    assert!(fresh(&m, 10) && fresh(&m, 110));
    assert!(!fresh(&m, 111), "older than its refresh interval");
    assert!(
        !fresh(&Market::new(m.settings).unwrap(), 10),
        "nothing published"
    );
}

// ─── a maker's pool opened to depositors ─────────────────────────────────────

const USDC: i64 = 1_000_000;

#[test]
fn a_pool_is_worth_what_it_holds_less_what_its_traders_are_up() {
    let (t, p) = (plain(), long3());
    // three lots long from 18.5 with the mark at 19.7: up 3.6, which is the pool's to pay
    let up = ahead(Some(&p), 19_700_000, 0, t.point_value).unwrap();
    assert_eq!(up, 3_600_000 * VALUE_ONE);
    assert_eq!(
        pool_value(50_000 * USDC, up, true),
        Ok(50_000 * USDC - 3_600_000)
    );
    assert_eq!(ahead(None, 19_700_000, 0, t.point_value), Ok(0));
    // a part of a raw USDC rounds against the one who acts
    assert_eq!(pool_value(100, 1, true), Ok(100));
    assert_eq!(pool_value(100, 1, false), Ok(99));
    assert_eq!(pool_value(100, -1, true), Ok(101));
    assert_eq!(pool_value(100, -1, false), Ok(100));
    // a trade moves the total by the position after it less the one before
    let closed = ahead_change(Some(&p), None, 19_700_000, 0, t.point_value).unwrap();
    assert_eq!(closed, -up);
}

#[test]
fn a_roll_that_funding_cancels_does_not_move_the_total() {
    let t = plain();
    let roll = 2_418_012;
    // the mark's move alone would step the pool's value by the net position times the roll
    assert_eq!(
        ahead_moved(3_000, 18_500_000, 18_500_000 + roll, 0, 0, t.point_value),
        Ok(3_000 * roll as i128 * t.point_value as i128)
    );
    // with the day's funding beside it, nothing moves
    assert_eq!(
        ahead_moved(3_000, 18_500_000, 18_500_000 + roll, 0, roll, t.point_value),
        Ok(0)
    );
}

#[test]
fn a_deposit_buys_shares_at_the_pools_value_and_a_withdrawal_splits_the_gain() {
    let cap = 25_000_000 * USDC;
    let total = 50_000 * USDC;
    assert_eq!(vault_open(50_000 * USDC, 0), Ok(total));
    assert_eq!(vault_open(0, 0), Err(Error::VaultEmpty));
    assert_eq!(
        vault_deposit(1_000 * USDC, 50_000 * USDC, 0, total, 0, cap),
        Ok(1_000 * USDC)
    );
    // the pool is worth a tenth more: the same money buys fewer shares, rounded down
    assert_eq!(
        vault_deposit(1_000 * USDC, 55_000 * USDC, 0, total, 0, cap),
        Ok(909_090_909)
    );
    assert_eq!(
        vault_deposit(
            1_000 * USDC,
            50_000 * USDC,
            0,
            total,
            cap - 1_000 * USDC + 1,
            cap
        ),
        Err(Error::TierFull)
    );
    assert_eq!(
        vault_deposit(1, 50_000 * USDC + 1, 0, total, 0, cap),
        Err(Error::TooSmall)
    );
    assert_eq!(
        vault_deposit(1_000 * USDC, 0, 0, total, 0, cap),
        Err(Error::VaultEmpty)
    );
    assert!(tier_takes(0, 0, cap, cap) && !tier_takes(0, 1, cap, cap));

    let bought = 1_000 * USDC;
    let total = 51_000 * USDC;
    // a tenth gained: 100, of which the depositor keeps 85 and the protocol takes 15
    assert_eq!(
        vault_withdraw(bought, bought, bought, 56_100 * USDC, 0, total, 850, 0),
        Ok(Withdrawal {
            paid: 1_100 * USDC,
            cost: bought,
            to_depositor: 1_085 * USDC,
            to_treasury: 15 * USDC,
        })
    );
    // a tenth lost: the loss is the depositor's whole
    assert_eq!(
        vault_withdraw(bought, bought, bought, 45_900 * USDC, 0, total, 850, 0),
        Ok(Withdrawal {
            paid: 900 * USDC,
            cost: bought,
            to_depositor: 900 * USDC,
            to_treasury: 0,
        })
    );
    // only while the pool still holds what it must
    assert!(vault_withdraw(
        bought,
        bought,
        bought,
        56_100 * USDC,
        0,
        total,
        850,
        55_000 * USDC
    )
    .is_ok());
    assert_eq!(
        vault_withdraw(
            bought,
            bought,
            bought,
            56_100 * USDC,
            0,
            total,
            850,
            55_000 * USDC + 1
        ),
        Err(Error::PoolShort)
    );
}

#[test]
fn a_lockup_runs_from_the_last_purchase_and_ends_with_the_makers_admission() {
    let (now, half_year) = (1_795_000_000, 182 * 86_400);
    assert_eq!(unlock_after(0, now, half_year), Ok(now + half_year));
    assert_eq!(
        unlock_after(now + 2 * half_year, now, half_year),
        Ok(now + 2 * half_year)
    );
    assert!(locked(now + 1, now, true) && !locked(now, now, true));
    assert!(!locked(now + half_year, now, false));
    assert_eq!(unlock_after(0, now, -1), Err(Error::BadTerms));
}
