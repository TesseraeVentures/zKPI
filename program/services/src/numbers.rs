//! The platform's numbers (`docs/collateral_and_makers_spec.md`, section 8), and a price file
//! read as the platform reads it: what it turns into each market's terms.
//!
//! Every amount the program is given comes from the rules in `program/core`: a margin, a
//! penalty and the fee per lot by `per_lot`, the mark's largest move by `mark_move`. Nothing
//! is computed here that the simulator does not compute the same way.
//!
//! A margin is a multiple of the move a row gives for margins: its `margin_move`, the daily
//! move with a floor under it, or its `daily_move` where a row has no other.

use std::collections::BTreeMap;

use maker_log::sha256_hex;
use maker_state::{Key, PriceFile};
use serde_json::Value;
use whether_fill::Quoting;
use whether_perps_collateral::state::Published;
use whether_program_core::collateral::{self as rules, Terms};
use whether_program_core::MAX_PRICE;

use crate::Res;

/// One unit of money, in the mint's smallest unit.
pub const USDC: i64 = 1_000_000;

/// The numbers a platform sets. A multiple is of one daily move, in thousandths.
#[derive(Debug, Clone, PartialEq)]
pub struct Numbers {
    /// What one daily move of one lot is worth when a market is listed, in raw money. It sets
    /// the market's point value, which then never changes.
    pub move_value: i64,
    /// The initial and the maintenance margin for each tenor named, and for the rest.
    pub margins: BTreeMap<String, (i64, i64)>,
    pub margin: (i64, i64),
    pub penalty: i64,
    /// The least share of a position one liquidation closes, in thousandths.
    pub min_close_share: i64,
    /// The least size a liquidation leaves open, in thousandths of a lot.
    pub min_left: i64,
    /// The mark's largest move in one update, for each tenor named and for the rest.
    pub mark_max_moves: BTreeMap<String, i64>,
    pub mark_max_move: i64,
    pub fee: i64,
    /// The fee as a share of a lot's notional, in millionths, where the platform sets it so:
    /// the same share of every market's notional, whatever its move. Then `fee` is nothing.
    pub fee_of_notional: Option<i64>,
    /// The skew charge of funding: the net open interest at which it reaches its cap, in
    /// thousandths of a lot, and the cap as a multiple.
    pub skew_scale: i64,
    pub skew_cap: i64,
    /// The most inventory, and the most new exposure in a slot, a maker may set for itself,
    /// in thousandths of a lot.
    pub bounds: (i64, i64),
    /// The insurance fund's numbers, if the platform sets them: without them the fund stays
    /// as the program was initialized.
    pub fund: Option<Fund>,
}

/// What the platform sets of the insurance fund (`docs/collateral_and_makers_spec.md`, section
/// 18.2). Each is in thousandths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fund {
    /// The fund's share of the taker fee below its target.
    pub share: i64,
    /// Its share at the target and above it, which may be nothing.
    pub share_above: i64,
    /// The target, as a multiple of the maintenance margin of all open interest.
    pub target: i64,
}

impl Fund {
    /// The fund's target in raw money, for open interest whose maintenance margin is
    /// `open_maintenance`.
    pub fn target_for(&self, open_maintenance: i64) -> Res<i64> {
        i64::try_from(open_maintenance as i128 * self.target as i128 / 1_000)
            .map_err(|_| "the fund's target is out of range".into())
    }
}

fn thousandths(value: &Value, name: &str) -> Res<i64> {
    let number = value
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .ok_or(format!("`{name}` is not a number, zero or more"))?;
    Ok((number * 1_000.0).round() as i64)
}

fn pair(value: &Value, name: &str) -> Res<(i64, i64)> {
    let both = value
        .as_array()
        .filter(|list| list.len() == 2)
        .ok_or(format!("`{name}` is not [initial, maintenance]"))?;
    let (initial, maintenance) = (thousandths(&both[0], name)?, thousandths(&both[1], name)?);
    if maintenance <= 0 || initial < maintenance {
        return Err(format!(
            "`{name}`: the initial margin is at least the maintenance margin, which is more \
             than zero"
        ));
    }
    Ok((initial, maintenance))
}

impl Numbers {
    /// The numbers from their file: margins, the penalty, the fee, the mark's limit and the
    /// skew cap in daily moves a lot; shares between 0 and 1; sizes in lots; money in units.
    /// The fee is `fee`, in daily moves a lot, or `fee_of_notional`, a share of a lot's
    /// notional such as 0.0008 for eight hundredths of a percent: one of the two.
    /// The mark's limit is one multiple, or a table by tenor with a `default`. `fund` is
    /// optional: the fund's share of the fee below its target and from it up, and its target
    /// as a multiple of the maintenance margin of all open interest.
    pub fn from_json(value: &Value) -> Res<Self> {
        let need = |name: &str| -> Res<&Value> {
            value
                .get(name)
                .filter(|found| !found.is_null())
                .ok_or(format!("the numbers have no `{name}`"))
        };
        let margins = need("margins")?
            .as_object()
            .ok_or("`margins` is not a table of tenors")?;
        let mut by_tenor = BTreeMap::new();
        for (tenor, both) in margins {
            if tenor != "default" {
                by_tenor.insert(tenor.clone(), pair(both, tenor)?);
            }
        }
        let default = margins.get("default").ok_or("`margins` has no `default`")?;
        // the mark's limit: one multiple for every tenor, or a table of them like the margins
        let limit = need("mark_max_move")?;
        let mut limits = BTreeMap::new();
        let limit_default = match limit.as_object() {
            None => thousandths(limit, "mark_max_move")?,
            Some(table) => {
                for (tenor, multiple) in table {
                    if tenor != "default" {
                        limits.insert(tenor.clone(), thousandths(multiple, "mark_max_move")?);
                    }
                }
                thousandths(
                    table
                        .get("default")
                        .ok_or("`mark_max_move` has no `default`")?,
                    "mark_max_move",
                )?
            }
        };
        let fund = match value.get("fund").filter(|found| !found.is_null()) {
            None => None,
            Some(fund) => {
                let part = |name: &str| -> Res<i64> {
                    thousandths(
                        fund.get(name)
                            .filter(|found| !found.is_null())
                            .ok_or(format!("`fund` has no `{name}`"))?,
                        name,
                    )
                };
                let fund = Fund {
                    share: part("share")?,
                    share_above: part("share_above")?,
                    target: part("target")?,
                };
                if fund.share > 1_000 || fund.share_above > 1_000 {
                    return Err("the fund's `share` and `share_above` are from 0 to 1".into());
                }
                Some(fund)
            }
        };
        // the fee one way or the other, and not both: a share of the move, or of the notional
        let of_notional = value
            .get("fee_of_notional")
            .filter(|found| !found.is_null());
        let (fee, fee_of_notional) = match (of_notional, value.get("fee")) {
            (Some(_), Some(other)) if !other.is_null() => {
                return Err("the numbers have `fee` and `fee_of_notional`: one of the two".into());
            }
            (Some(share), _) => {
                let share = share
                    .as_f64()
                    .filter(|n| n.is_finite() && (0.0..=0.1).contains(n))
                    .ok_or("`fee_of_notional` is a share from 0 to 0.1")?;
                (0, Some((share * 1e6).round() as i64))
            }
            (None, _) => (thousandths(need("fee")?, "fee")?, None),
        };
        let numbers = Numbers {
            move_value: (need("move_value")?
                .as_f64()
                .filter(|n| n.is_finite() && *n > 0.0)
                .ok_or("`move_value` is not an amount of money, more than zero")?
                * USDC as f64)
                .round() as i64,
            margins: by_tenor,
            margin: pair(default, "default")?,
            penalty: thousandths(need("penalty")?, "penalty")?,
            min_close_share: thousandths(need("min_close_share")?, "min_close_share")?,
            min_left: thousandths(need("min_left")?, "min_left")?,
            mark_max_moves: limits,
            mark_max_move: limit_default,
            fee,
            fee_of_notional,
            skew_scale: thousandths(need("skew_scale")?, "skew_scale")?,
            skew_cap: thousandths(need("skew_cap")?, "skew_cap")?,
            bounds: (
                thousandths(need("bound_max_inventory")?, "bound_max_inventory")?,
                thousandths(need("bound_slot_cap")?, "bound_slot_cap")?,
            ),
            fund,
        };
        if !(1..=1_000).contains(&numbers.min_close_share) {
            return Err("`min_close_share` is a share above 0 and at most 1".into());
        }
        if numbers.skew_scale <= 0 || numbers.bounds.0 <= 0 || numbers.bounds.1 <= 0 {
            return Err("`skew_scale` and the two bounds are more than zero".into());
        }
        let least = numbers
            .margins
            .values()
            .chain([&numbers.margin])
            .map(|(initial, _)| *initial)
            .min()
            .unwrap_or(0);
        if numbers.penalty >= least || numbers.fee > least {
            return Err(
                "the penalty is less than every initial margin, and the fee no more than one"
                    .into(),
            );
        }
        Ok(numbers)
    }

    /// The initial and the maintenance margin of a tenor, as multiples.
    pub fn margin_of(&self, tenor: &str) -> (i64, i64) {
        self.margins.get(tenor).copied().unwrap_or(self.margin)
    }

    /// The most a tenor's mark moves in one update, as a multiple.
    pub fn mark_move_of(&self, tenor: &str) -> i64 {
        self.mark_max_moves
            .get(tenor)
            .copied()
            .unwrap_or(self.mark_max_move)
    }

    /// The point value a market is listed with: the raw money one lot pays per one unit of
    /// price, so that one of the row's moves is worth `move_value`.
    pub fn point_value(&self, row: &Quoted) -> Res<i64> {
        if row.margin_move <= 0 {
            return Err("its daily move is nothing: it cannot be listed on this file".into());
        }
        let value = (self.move_value as f64 * 1e6 / row.margin_move as f64).round();
        if !(1.0..9.0e17).contains(&value) {
            return Err("its point value is out of range".into());
        }
        Ok(value as i64)
    }

    /// The terms the platform publishes for a row, at the point value the market was listed
    /// with, for the issue day of the price file.
    pub fn published(&self, row: &Quoted, point_value: i64, issue_day: i64) -> Res<Published> {
        let refused = |what: &str| format!("{what} cannot be made from this row");
        let (initial, maintenance) = self.margin_of(&row.key.tenor);
        let per_lot = |multiple: i64, what: &str| {
            rules::per_lot(multiple, row.margin_move, point_value).map_err(|_| refused(what))
        };
        let published = Published {
            initial_per_lot: per_lot(initial, "an initial margin")?,
            maintenance_per_lot: per_lot(maintenance, "a maintenance margin")?,
            penalty_per_lot: per_lot(self.penalty, "a penalty")?,
            min_close_share: self.min_close_share,
            min_left: self.min_left,
            mark_max_move: rules::mark_move(self.mark_move_of(&row.key.tenor), row.margin_move)
                .map_err(|_| refused("the mark's largest move"))?,
            roll_per_day: row.roll,
            skew_scale: self.skew_scale,
            skew_cap: rules::mark_move(self.skew_cap, row.margin_move)
                .map_err(|_| refused("the skew's cap"))?,
            reference_fair: row.fair,
            fee_per_lot: match self.fee_of_notional {
                None => per_lot(self.fee, "a fee")?,
                Some(share) => {
                    notional_fee(row.fair, point_value, share).ok_or_else(|| refused("a fee"))?
                }
            },
            issue_day,
        };
        // what the program itself will hold the terms to
        Terms {
            point_value,
            initial_per_lot: published.initial_per_lot,
            maintenance_per_lot: published.maintenance_per_lot,
            penalty_per_lot: published.penalty_per_lot,
            min_close_share: published.min_close_share,
            min_left: published.min_left,
        }
        .validate()
        .map_err(|_| refused("valid terms"))?;
        if published.fee_per_lot > published.initial_per_lot
            || published.reference_fair.abs() > MAX_PRICE
        {
            return Err(refused("valid terms"));
        }
        Ok(published)
    }
}

/// A fee of `share` millionths of one lot's notional, in raw money, rounded up: a lot is worth
/// its fair value, as a price in millionths, times the market's point value.
fn notional_fee(fair: i64, point_value: i64, share: i64) -> Option<i64> {
    let notional = (fair as i128).abs().checked_mul(point_value as i128)?;
    let scaled = notional.checked_mul(share as i128)?;
    let one = 1_000_000i128 * 1_000_000;
    i64::try_from((scaled + one - 1) / one).ok()
}

/// One row of a price file, as the platform reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quoted {
    pub key: Key,
    /// The days of the tenor's window.
    pub days: u64,
    /// The fair value and the roll, as prices.
    pub fair: i64,
    pub roll: i64,
    pub floor: Option<i64>,
    /// The most the market's index can be, as a price, for a market on an index held inside
    /// a collar. No weather row has one.
    pub cap: Option<i64>,
    /// The move margins are made from, as a price.
    pub margin_move: i64,
}

/// A price file, as the platform reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Prices {
    pub issue: String,
    /// The issue date in days since 1970 UTC.
    pub issue_day: i64,
    pub sha256: String,
    pub quoting: Quoting,
    pub rows: Vec<Quoted>,
}

/// A date `YYYY-MM-DD` as days since 1970.
pub fn day_of(date: &str) -> Res<i64> {
    let wrong = || format!("`{date}` is not a date as YYYY-MM-DD");
    let parts: Vec<&str> = date.split('-').collect();
    let [year, month, day] = parts.as_slice() else {
        return Err(wrong());
    };
    if year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return Err(wrong());
    }
    let number = |text: &str| text.parse::<i64>().map_err(|_| wrong());
    let (year, month, day) = (number(year)?, number(month)?, number(day)?);
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let lengths = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || day < 1
        || day > lengths[(month - 1) as usize]
    {
        return Err(wrong());
    }
    // days to the first of March of this "year" that starts in March, then to the day
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let of_era = shifted.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    Ok(era * 146_097 + days - 719_468)
}

impl Prices {
    /// A price file from its bytes. The standard fields are read as the maker reads them, so
    /// the platform's reference fair value is the house's fair value to the last digit.
    pub fn parse(bytes: &[u8]) -> Res<Self> {
        let sha256 = sha256_hex(bytes);
        let file = PriceFile::parse(bytes, &sha256, "prices", 0, 0)?;
        let raw: Value = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        let mut floored: BTreeMap<Key, f64> = BTreeMap::new();
        let mut capped: BTreeMap<Key, i64> = BTreeMap::new();
        for row in raw["rows"].as_array().map_or(&[][..], Vec::as_slice) {
            let (Some(market), Some(tenor)) = (row["target"].as_str(), row["anchor"].as_str())
            else {
                continue;
            };
            if let Some(value) = row["margin_move"].as_f64() {
                floored.insert(Key::new(market, tenor), value);
            }
            // a row's cap, if it has one: a field of the zKPI price file alone
            match &row["cap"] {
                Value::Null => {}
                value => {
                    let cap = value
                        .as_f64()
                        .filter(|cap| cap.is_finite() && cap.abs() <= MAX_PRICE as f64 / 1e6)
                        .ok_or(format!("{market} {tenor}: `cap` is not a price"))?;
                    capped.insert(Key::new(market, tenor), (cap * 1e6).round() as i64);
                }
            }
        }
        let rows = file
            .rows
            .iter()
            .map(|(key, row)| {
                let basis = floored
                    .get(key)
                    .copied()
                    .filter(|value| value.is_finite() && *value >= row.daily_move)
                    .unwrap_or(row.daily_move);
                Quoted {
                    key: key.clone(),
                    days: row.window_days,
                    fair: row.fair.0,
                    roll: row.roll_per_day.0,
                    floor: row.floor.map(|price| price.0),
                    cap: capped.get(key).copied(),
                    margin_move: (basis * 1e6).round() as i64,
                }
            })
            .collect();
        Ok(Prices {
            issue_day: day_of(&file.issue)?,
            issue: file.issue.clone(),
            sha256,
            quoting: file.quoting.clone(),
            rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use maker_state::testing::{price_file, row};
    use serde_json::json;

    pub fn numbers() -> Value {
        json!({
            "move_value": 10,
            "margins": {"1D": [24, 12], "1W": [12, 6], "default": [8, 4]},
            "penalty": 0.5, "min_close_share": 0.2, "min_left": 0.1,
            "mark_max_move": 20, "fee": 0.02,
            "skew_scale": 100, "skew_cap": 0,
            "bound_max_inventory": 1000, "bound_slot_cap": 500,
        })
    }

    #[test]
    fn the_example_file_is_numbers_the_platform_can_use() {
        let text = include_str!("../numbers.example.json");
        let read = Numbers::from_json(&serde_json::from_str(text).unwrap()).unwrap();
        // the margins section 13 of the specification proposes, tenor by tenor
        assert_eq!(read.margin_of("1D"), (24_000, 12_000));
        assert_eq!(read.margin_of("3D"), (16_000, 8_000));
        assert_eq!(read.margin_of("1W"), (12_000, 6_000));
        assert_eq!(read.margin_of("2W"), (8_000, 4_000));
        // and the fee Ben accepted: two hundredths of a daily move a lot
        assert_eq!(read.fee, 20);
        // the skew term of funding as he turned it on on 25 November 2026: the leaning side
        // pays at most five hundredths of a daily move a day, reached at 20 lots net
        assert_eq!((read.skew_scale, read.skew_cap), (20_000, 50));
        // the mark's limit as he decided it on 24 November 2026: five standard deviations of
        // the market's own distribution, which is five times the root of its days in daily
        // moves, and never more than 20
        for (tenor, days, limit) in [
            ("1D", 1.0f64, 5_000),
            ("3D", 3.0, 8_700),
            ("1W", 7.0, 13_200),
            ("2W", 14.0, 18_700),
        ] {
            assert_eq!(read.mark_move_of(tenor), limit);
            assert!(
                (5.0 * days.sqrt() * 1_000.0 - limit as f64).abs() < 50.0,
                "{tenor}"
            );
        }
        assert_eq!(read.mark_move_of("1M"), 20_000);
        assert_eq!(read.mark_move_of("5Y"), 20_000);
        // and the fund's share of the fee: a tenth below its target, nothing above it. The
        // target is the maintenance margin of all open interest, a starting value he has not
        // set. His "2x" of 24 November 2026 is the fund's growth, not this multiple.
        assert_eq!(
            read.fund,
            Some(Fund {
                share: 100,
                share_above: 0,
                target: 1_000
            })
        );
    }

    #[test]
    fn a_date_is_days_since_1970() {
        for (date, days) in [
            ("1970-01-01", 0),
            ("1970-03-01", 59),
            ("2000-02-29", 11_016),
            ("2024-10-04", 20_000),
            ("2026-11-21", 20_778),
            ("2026-12-31", 20_818),
            ("2027-01-01", 20_819),
        ] {
            assert_eq!(day_of(date), Ok(days), "{date}");
        }
        for bad in [
            "2026-02-29",
            "2026-13-01",
            "2026-1-1",
            "26-11-21",
            "today",
            "1969-12-31",
            "",
        ] {
            assert!(day_of(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_numbers_are_read_in_daily_moves_and_bad_ones_are_refused() {
        let read = Numbers::from_json(&numbers()).unwrap();
        assert_eq!(read.move_value, 10 * USDC);
        assert_eq!(read.margin_of("1D"), (24_000, 12_000));
        assert_eq!(read.margin_of("1W"), (12_000, 6_000));
        assert_eq!(read.margin_of("5Y"), (8_000, 4_000));
        assert_eq!(
            (read.penalty, read.fee, read.mark_max_move),
            (500, 20, 20_000)
        );
        // one limit for every tenor, and no word of the fund: it stays as it was initialized
        assert_eq!(read.mark_move_of("1D"), 20_000);
        assert_eq!(read.fund, None);
        assert_eq!((read.min_close_share, read.min_left), (200, 100));
        assert_eq!(read.bounds, (1_000_000, 500_000));
        let change = |name: &str, value: Value| {
            let mut bad = numbers();
            bad[name] = value;
            Numbers::from_json(&bad)
        };
        for (name, value) in [
            ("move_value", json!(0)),
            ("penalty", json!(8)), // all of the least margin
            ("fee", json!(9)),     // more than the least margin
            ("min_close_share", json!(0)),
            ("min_close_share", json!(1.5)),
            ("skew_scale", json!(0)),
            ("fee", json!("two")),
            ("fee", Value::Null),
            ("margins", json!({"1D": [24, 12]})), // no default
            ("margins", json!({"default": [2, 4]})), // below maintenance
            ("margins", json!({"default": [4, 0]})), // no maintenance
            ("margins", json!({"default": [4]})),
            ("mark_max_move", json!({"1D": 5})), // no default
            ("mark_max_move", json!({"1D": -5, "default": 20})),
            ("mark_max_move", json!({"1D": "five", "default": 20})),
            ("fund", json!({"share": 0.1, "share_above": 0})), // no target
            ("fund", json!({"share": 1.5, "share_above": 0, "target": 1})),
            (
                "fund",
                json!({"share": 0.1, "share_above": 1.5, "target": 1}),
            ),
            (
                "fund",
                json!({"share": 0.1, "share_above": 0, "target": -1}),
            ),
            ("fund", json!("a tenth")),
        ] {
            assert!(change(name, value.clone()).is_err(), "{name} {value}");
        }
    }

    #[test]
    fn the_marks_limit_is_by_tenor_and_the_funds_target_a_multiple_of_what_is_open() {
        let mut given = numbers();
        given["mark_max_move"] = json!({"1D": 5, "1W": 13.2, "default": 20});
        given["fund"] = json!({"share": 0.1, "share_above": 0.02, "target": 0.5});
        let read = Numbers::from_json(&given).unwrap();
        assert_eq!(
            (
                read.mark_move_of("1D"),
                read.mark_move_of("1W"),
                read.mark_move_of("3M")
            ),
            (5_000, 13_200, 20_000)
        );
        // each market's limit is its tenor's multiple of the move its margins are made from
        let bytes = price_file(
            "2026-11-21",
            vec![
                row("dallas_tavg", "1W", 7, 14.5, 0.5, -0.25),
                row("dallas_tavg", "1D", 1, 15.0, 1.0, 0.75),
                row("dallas_tavg", "3M", 91, 15.0, 0.25, 0.0),
            ],
        );
        let prices = Prices::parse(&bytes).unwrap();
        let limit = |tenor: &str| {
            let row = prices.rows.iter().find(|r| r.key.tenor == tenor).unwrap();
            read.published(row, read.point_value(row).unwrap(), prices.issue_day)
                .unwrap()
                .mark_max_move
        };
        assert_eq!(
            (limit("1D"), limit("1W"), limit("3M")),
            (5_000_000, 6_600_000, 5_000_000)
        );
        // the fund: a tenth below its target and a fiftieth from it up, and a target of half
        // the maintenance margin of what is open
        let fund = read.fund.unwrap();
        assert_eq!(
            fund,
            Fund {
                share: 100,
                share_above: 20,
                target: 500
            }
        );
        assert_eq!(fund.target_for(0), Ok(0));
        assert_eq!(fund.target_for(240 * USDC), Ok(120 * USDC));
        assert_eq!(fund.target_for(3), Ok(1), "rounded down");
        // a null is no word of the fund, as leaving it out is
        given["fund"] = Value::Null;
        assert_eq!(Numbers::from_json(&given).unwrap().fund, None);
    }

    #[test]
    fn a_row_becomes_terms_by_the_rules_and_the_floored_move_is_what_margins_are_made_from() {
        let numbers = Numbers::from_json(&numbers()).unwrap();
        let bytes = price_file(
            "2026-11-21",
            vec![
                row("dallas_tavg", "1W", 7, 14.5, 0.5, -0.25),
                row("dallas_tavg", "1D", 1, 15.0, 1.0, 0.75),
            ],
        );
        let prices = Prices::parse(&bytes).unwrap();
        assert_eq!(
            (prices.issue.as_str(), prices.issue_day),
            ("2026-11-21", 20_778)
        );
        let week = prices.rows.iter().find(|r| r.key.tenor == "1W").unwrap();
        assert_eq!((week.days, week.fair, week.roll), (7, 14_500_000, -250_000));
        assert_eq!(
            week.margin_move, 500_000,
            "no margin move in the row: the daily move"
        );

        // one daily move of one lot is worth ten units: a move of a half is a point value of 20
        let point_value = numbers.point_value(week).unwrap();
        assert_eq!(point_value, 20 * USDC);
        let terms = numbers
            .published(week, point_value, prices.issue_day)
            .unwrap();
        assert_eq!(terms.initial_per_lot, 120 * USDC, "twelve daily moves");
        assert_eq!(terms.maintenance_per_lot, 60 * USDC);
        assert_eq!(terms.penalty_per_lot, 5 * USDC);
        assert_eq!(
            terms.fee_per_lot,
            USDC / 5,
            "two hundredths of a daily move"
        );
        assert_eq!(
            terms.mark_max_move, 10_000_000,
            "twenty daily moves, as a price"
        );
        assert_eq!(
            (terms.reference_fair, terms.roll_per_day),
            (14_500_000, -250_000)
        );
        assert_eq!((terms.issue_day, terms.skew_cap), (20_778, 0));
        // the day tenor has its own margins
        let day = prices.rows.iter().find(|r| r.key.tenor == "1D").unwrap();
        let listed = numbers.point_value(day).unwrap();
        assert_eq!(
            numbers
                .published(day, listed, 20_778)
                .unwrap()
                .initial_per_lot,
            240 * USDC
        );

        // a row with a floored move: margins come from it, and the price does not
        let mut raw: Value = serde_json::from_slice(&bytes).unwrap();
        raw["rows"][0]["margin_move"] = json!(2.0);
        let floored = Prices::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
        let week = floored.rows.iter().find(|r| r.key.tenor == "1W").unwrap();
        assert_eq!((week.margin_move, week.fair), (2_000_000, 14_500_000));
        // a floor below the daily move is no floor
        raw["rows"][0]["margin_move"] = json!(0.1);
        let low = Prices::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
        assert_eq!(
            low.rows
                .iter()
                .find(|r| r.key.tenor == "1W")
                .unwrap()
                .margin_move,
            500_000
        );

        // a market listed when its move was far smaller keeps that point value: its margin in
        // money grows with the move
        let grown = numbers.published(week, 20 * USDC, 20_778).unwrap();
        assert_eq!(grown.initial_per_lot, 480 * USDC);
        // a row that moves nothing cannot be listed or given terms
        let still = Quoted {
            margin_move: 0,
            ..week.clone()
        };
        assert!(numbers.point_value(&still).is_err());
        assert!(numbers.published(&still, 20 * USDC, 20_778).is_err());
    }
}
