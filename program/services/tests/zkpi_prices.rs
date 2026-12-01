//! The zKPI price file is one the platform's publisher and the house's maker can read.
//!
//! `tests/fixtures/zkpi/fair_values.json` is the file `python -m zkpi fair` wrote on 28
//! November 2026 for epoch 1098, from Solana mainnet's own readings and Trillium's history.
//! It is read here by the same code that reads the weather price file, so the platform's
//! reference fair value is the index to the last digit.

use maker_state::Key;
use serde_json::{json, Value};
use whether_perps_collateral::state::Published;
use whether_perps_services::numbers::{Numbers, Prices, USDC};

const FILE: &[u8] = include_bytes!("../../../tests/fixtures/zkpi/fair_values.json");

fn row<'a>(prices: &'a Prices, market: &str) -> &'a whether_perps_services::numbers::Quoted {
    let key = Key::new(market, "7E");
    prices
        .rows
        .iter()
        .find(|row| row.key == key)
        .unwrap_or_else(|| panic!("{market} is not in the file"))
}

#[test]
fn the_issue_is_the_epoch_counted_in_days() {
    let prices = Prices::parse(FILE).unwrap();
    // an index steps once an epoch, and the services apply funding once when the issue
    // moves on, so the file writes the epoch as the date that many days after 1970
    assert_eq!(prices.issue, "1973-01-03");
    assert_eq!(prices.issue_day, 1098);
}

#[test]
fn each_perp_is_one_row_with_its_index_its_collar_and_its_moves() {
    let prices = Prices::parse(FILE).unwrap();
    assert_eq!(prices.rows.len(), 3);

    let burn = row(&prices, "SOL-REV-PERP");
    assert_eq!(burn.days, 7);
    assert_eq!(burn.fair, 427_336_257);
    assert_eq!((burn.floor, burn.cap), (Some(0), Some(2_400_000_000)));
    assert_eq!(burn.margin_move, 11_022_502);
    assert_eq!(burn.roll, 0);

    let tips = row(&prices, "JITO-MEV-PERP");
    assert_eq!(tips.fair, 1_478_442_565);
    assert_eq!((tips.floor, tips.cap), (Some(0), Some(11_000_000_000)));
    assert_eq!(tips.margin_move, 56_902_942);

    // the staking return moves little, so its margin move is the set share of the index,
    // and it is the one market where the roll that can be seen coming is published
    let stake = row(&prices, "SOL-APY-PERP");
    assert_eq!(stake.fair, 5_044_975);
    assert_eq!((stake.floor, stake.cap), (Some(4_100_000), Some(7_200_000)));
    assert_eq!(stake.margin_move, 50_449);
    assert_eq!(stake.roll, 1_417);
}

#[test]
fn the_quoting_settings_are_ones_the_maker_accepts() {
    let prices = Prices::parse(FILE).unwrap();
    assert!(prices.quoting.max_inventory > 0.0);
    assert!(prices.quoting.slot_cap > 0.0);
}

#[test]
fn a_cap_is_a_price_or_the_file_is_refused_and_a_row_with_none_has_none() {
    let with = |cap: serde_json::Value| {
        let mut raw: serde_json::Value = serde_json::from_slice(FILE).unwrap();
        raw["rows"][0]["cap"] = cap;
        Prices::parse(&serde_json::to_vec(&raw).unwrap())
    };
    // a weather row has no `cap`, and is read as it always was
    let none = with(serde_json::Value::Null).unwrap();
    assert_eq!(none.rows.iter().filter(|row| row.cap.is_none()).count(), 1);
    assert_eq!(with(serde_json::json!(7.2)).unwrap().rows.len(), 3);
    for bad in [
        serde_json::json!("high"),
        serde_json::json!(1e13),
        serde_json::json!(true),
    ] {
        let refused = with(bad).unwrap_err();
        assert!(refused.contains("`cap` is not a price"), "{refused}");
    }
}

/// The numbers of the zKPI instance: margins of 20 and 5 moves, and a fee as given.
fn numbers(fee: (&str, f64)) -> Value {
    let mut numbers = json!({
        "move_value": 10,
        "margins": {"default": [20, 5]},
        "penalty": 0.5, "min_close_share": 0.2, "min_left": 0.1,
        "mark_max_move": 20,
        "skew_scale": 100, "skew_cap": 0,
        "bound_max_inventory": 1000, "bound_slot_cap": 500,
    });
    numbers[fee.0] = json!(fee.1);
    numbers
}

#[test]
fn a_fee_set_as_a_share_of_notional_is_that_share_in_every_market() {
    let prices = Prices::parse(FILE).unwrap();
    // eight hundredths of a percent of a lot's notional, the plan's fee for the perps
    let by_notional = Numbers::from_json(&numbers(("fee_of_notional", 0.0008))).unwrap();
    assert_eq!(
        (by_notional.fee, by_notional.fee_of_notional),
        (0, Some(800))
    );
    // and the fee the weather instance sets, a fiftieth of a move a lot
    let by_move = Numbers::from_json(&numbers(("fee", 0.02))).unwrap();
    let mut shares = Vec::new();
    for row in &prices.rows {
        let point_value = by_notional.point_value(row).unwrap();
        let terms = by_notional
            .published(row, point_value, prices.issue_day)
            .unwrap();
        // a lot's notional is its fair value times the point value: the fee is 800 millionths
        // of it, rounded up to the mint's smallest unit
        let exact = row.fair as i128 * point_value as i128 * 800;
        let one = 1_000_000i128 * 1_000_000;
        let fee = terms.fee_per_lot as i128;
        assert!(
            fee * one >= exact && (fee - 1) * one < exact,
            "{:?}",
            row.key
        );
        // The margins are 20 and 5 moves of 10.00 a lot, as with the other fee, to within what
        // a point value in whole raw units leaves.
        let near = |amount: i64, units: i64| (amount - units * USDC).abs() < 1_000;
        assert!(near(terms.initial_per_lot, 200) && near(terms.maintenance_per_lot, 50));
        let other = by_move
            .published(row, point_value, prices.issue_day)
            .unwrap();
        assert!(
            (other.fee_per_lot - USDC / 5).abs() < 10,
            "{}",
            other.fee_per_lot
        );
        assert_eq!(
            Published {
                fee_per_lot: 0,
                ..other
            },
            Published {
                fee_per_lot: 0,
                ..terms
            }
        );
        // that fee's share of notional, in millionths
        shares.push(other.fee_per_lot as i128 * one / (exact / 800));
    }
    // A fee of one share of a move is a different share of notional in each market, by more
    // than twice here, which is why one number could not give all three the same.
    let (least, most) = (shares.iter().min().unwrap(), shares.iter().max().unwrap());
    assert!(most > &(2 * least), "{shares:?}");

    // one fee or the other, and a share that is one
    for bad in [
        json!({"fee": 0.02, "fee_of_notional": 0.0008}),
        json!({"fee_of_notional": 0.2}),
        json!({"fee_of_notional": -0.1}),
        json!({"fee_of_notional": "eight"}),
    ] {
        let mut given = numbers(("fee", 0.02));
        given.as_object_mut().unwrap().remove("fee");
        for (name, value) in bad.as_object().unwrap() {
            given[name] = value.clone();
        }
        assert!(Numbers::from_json(&given).is_err(), "{bad}");
    }
    // a fee of nothing is a fee
    let free = Numbers::from_json(&numbers(("fee_of_notional", 0.0))).unwrap();
    let row = &prices.rows[0];
    let point_value = free.point_value(row).unwrap();
    assert_eq!(
        free.published(row, point_value, prices.issue_day)
            .unwrap()
            .fee_per_lot,
        0
    );
}
