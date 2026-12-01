//! Collateral in the simulator: package 2 of `docs/collateral_and_makers_spec.md`.
//!
//! With this on, every simulated position posts margin and is held to the rules of section 4
//! of that specification, by the same functions the Solana program calls
//! (`whether_program_core::collateral`). Nothing here computes an amount of its own.
//!
//! - **The platform** lists each market and tenor the first time a price file names it, with a
//!   point value that makes one daily move of one lot worth a set amount of money. With each
//!   price file it publishes the margins, the penalty and the taker fee per lot, each a multiple
//!   of that market's daily move, and its reference fair value.
//! - **The mark** is the median of that reference and the house's published fair value, moved
//!   no further than its limit in one update. A keeper brings a mark the limit held up to date
//!   again after a set time.
//! - **Funding** is added to each market's index when the price file's issue date changes,
//!   which is when the window the market prices moves on a day: the platform's terms for the
//!   new issue date bring it, as the program has it. It can instead be added at the first
//!   tick of a UTC day, as the rule was until 21 November 2026, to see what that cost.
//! - **A keeper** liquidates every position below maintenance as soon as the mark or the
//!   funding index has moved, and closes winners against the house when its pool is below its
//!   floor.
//! - **The house's pool**, the insurance fund, the treasury and the keeper's account are
//!   balances here. Every unit moved is counted, and the report says whether they still add
//!   up to what the session began with.
//!
//! A trader posts the initial margin times a cushion, holds for a random time and closes. A
//! trader does not add margin to a position that is losing. That is the assumption that makes
//! liquidations as frequent as they can be for a given flow.

use std::collections::{BTreeMap, BTreeSet};

use maker_log::serde_json::{Value, json};
use maker_state::{DAY_NS, Key, PriceFile};
use whether_program_core::collateral::{self as rules, Cover, Flows, Position, Terms};
use whether_program_core::{Filled, LOT_ONE, Market, Order, Side, exposure_added};

/// One unit of money, in the mint's smallest unit.
pub const USDC: i64 = 1_000_000;
const SECOND_NS: u64 = 1_000_000_000;

/// The numbers of section 8, and what the simulator assumes of traders.
#[derive(Debug, Clone, PartialEq)]
pub struct CollateralSettings {
    /// The initial and the maintenance margin per lot, in thousandths of a daily move.
    pub k_init: i64,
    pub k_maint: i64,
    /// The liquidation penalty per lot, in thousandths of a daily move.
    pub penalty: i64,
    /// The least share of a position one liquidation closes, in thousandths.
    pub min_close_share: i64,
    /// The least size a liquidation leaves open, in thousandths of a lot.
    pub min_left: i64,
    /// The most the mark moves in one update, in thousandths of a daily move.
    pub mark_max_move: i64,
    /// How long a keeper waits before moving a mark again that the limit held.
    pub mark_every_secs: u64,
    /// The taker fee per lot, in thousandths of a daily move.
    pub fee: i64,
    /// The insurance fund's share of the fee below its target, in thousandths, the target in
    /// raw money, and the share it takes at the target and above it, which may be nothing.
    pub fund_share: i64,
    pub fund_target: i64,
    pub fund_share_above: i64,
    /// What the fund and the house's pool hold when the session begins, in raw money.
    pub fund_start: i64,
    pub pool_start: i64,
    /// What one daily move of one lot is worth when a market is listed, in raw money. It sets
    /// each market's point value, which then never changes.
    pub move_value: i64,
    /// How long an uninformed trader holds a position, on average, in days.
    pub hold_days: f64,
    /// The margin an uninformed trader posts, as a multiple of the initial margin.
    pub cushion: f64,
    /// Funding is applied when the price file's issue date changes, as the rule has it. Off,
    /// it is applied at the first tick of a UTC day, as the rule was until 21 November 2026.
    pub funding_with_roll: bool,
    /// When funding is applied at a roll, the mark first moves by the roll funding charged,
    /// and its limit is on what is left, as the rule has it since 24 November 2026. Off, the
    /// mark's limit is on the whole step, as the rule was.
    pub mark_with_roll: bool,
    /// A what-if, and not the approved rule: the part a liquidation closes leaves at the mark
    /// and its maker takes it, whatever the curve would have charged.
    pub exit_at_mark: bool,
}

impl Default for CollateralSettings {
    /// The numbers the specification proposes, a fee of nothing, and a pool that never binds.
    fn default() -> Self {
        CollateralSettings {
            k_init: 4_000,
            k_maint: 2_000,
            penalty: 500,
            min_close_share: 200,
            min_left: 100,
            mark_max_move: 3_000,
            mark_every_secs: 60,
            fee: 0,
            fund_share: 200,
            fund_target: 0,
            fund_share_above: 0,
            fund_start: 0,
            pool_start: 1_000_000 * USDC,
            move_value: 10 * USDC,
            hold_days: 2.0,
            cushion: 1.0,
            funding_with_roll: true,
            mark_with_roll: true,
            exit_at_mark: false,
        }
    }
}

impl CollateralSettings {
    /// The names a command line or a grid may set, each in the unit a person would write: a
    /// multiple of the daily move for the margins, the penalty, the fee and the mark's limit;
    /// a share between 0 and 1; lots; money in whole units; days; seconds; 0 or 1 for a switch.
    pub const NAMES: [&'static str; 19] = [
        "k_init",
        "k_maint",
        "penalty",
        "min_close_share",
        "min_left",
        "mark_max_move",
        "mark_every_secs",
        "fee",
        "fund_share",
        "fund_target",
        "fund_share_above",
        "fund_start",
        "pool_start",
        "move_value",
        "hold_days",
        "cushion",
        "funding_with_roll",
        "mark_with_roll",
        "exit_at_mark",
    ];

    pub fn set(&mut self, name: &str, value: f64) -> Result<(), String> {
        if !value.is_finite() || value < 0.0 {
            return Err(format!("`{name}` must be a number, zero or more"));
        }
        let thousandths = (value * 1_000.0).round() as i64;
        let money = (value * USDC as f64).round() as i64;
        match name {
            "k_init" => self.k_init = thousandths,
            "k_maint" => self.k_maint = thousandths,
            "penalty" => self.penalty = thousandths,
            "min_close_share" => self.min_close_share = thousandths,
            "min_left" => self.min_left = thousandths,
            "mark_max_move" => self.mark_max_move = thousandths,
            "mark_every_secs" => self.mark_every_secs = value.round() as u64,
            "fee" => self.fee = thousandths,
            "fund_share" => self.fund_share = thousandths,
            "fund_target" => self.fund_target = money,
            "fund_share_above" => self.fund_share_above = thousandths,
            "fund_start" => self.fund_start = money,
            "pool_start" => self.pool_start = money,
            "move_value" => self.move_value = money,
            "hold_days" => self.hold_days = value,
            "cushion" => self.cushion = value,
            "funding_with_roll" => self.funding_with_roll = value != 0.0,
            "mark_with_roll" => self.mark_with_roll = value != 0.0,
            "exit_at_mark" => self.exit_at_mark = value != 0.0,
            _ => return Err(format!("`{name}` is not a collateral setting")),
        }
        Ok(())
    }

    /// `NAME=VALUE,NAME=VALUE` over these settings, or `on` for them as they are.
    pub fn with(mut self, text: &str) -> Result<Self, String> {
        if text.trim() != "on" {
            for pair in text.split(',') {
                let (name, value) = pair
                    .split_once('=')
                    .ok_or(format!("`{pair}` is not NAME=VALUE"))?;
                let value: f64 = value
                    .trim()
                    .parse()
                    .map_err(|_| format!("`{pair}`: the value is not a number"))?;
                self.set(name.trim(), value)?;
            }
        }
        self.validate()?;
        Ok(self)
    }

    /// Refuses numbers no market's terms could be made from.
    pub fn validate(&self) -> Result<(), String> {
        if self.k_maint <= 0 || self.k_init < self.k_maint {
            return Err("k_init must be at least k_maint, which is more than zero".into());
        }
        if self.penalty >= self.k_init {
            return Err("the penalty must be less than k_init".into());
        }
        if !(1..=1_000).contains(&self.min_close_share)
            || self.fund_share > 1_000
            || self.fund_share_above > 1_000
        {
            return Err("a share is between 0 and 1, and min_close_share more than 0".into());
        }
        if self.fee > self.k_init {
            return Err("the fee is no more than k_init".into());
        }
        if self.move_value <= 0 || self.hold_days <= 0.0 || self.cushion < 1.0 {
            return Err(
                "move_value and hold_days are more than zero, and cushion at least 1".into(),
            );
        }
        Ok(())
    }

    fn to_json(&self) -> Value {
        let moves = |thousandths: i64| thousandths as f64 / 1_000.0;
        json!({
            "k_init": moves(self.k_init), "k_maint": moves(self.k_maint),
            "penalty": moves(self.penalty), "min_close_share": moves(self.min_close_share),
            "min_left": moves(self.min_left), "mark_max_move": moves(self.mark_max_move),
            "mark_every_secs": self.mark_every_secs, "fee": moves(self.fee),
            "fund_share": moves(self.fund_share), "fund_target": usdc(self.fund_target),
            "fund_share_above": moves(self.fund_share_above),
            "fund_start": usdc(self.fund_start), "pool_start": usdc(self.pool_start),
            "move_value": usdc(self.move_value), "hold_days": self.hold_days,
            "cushion": self.cushion, "funding_with_roll": self.funding_with_roll,
            "mark_with_roll": self.mark_with_roll,
            "exit_at_mark": self.exit_at_mark,
        })
    }
}

fn usdc(raw: i64) -> f64 {
    (raw as f64 / USDC as f64 * 100.0).round() / 100.0
}

/// One tenor's part of the report.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TenorResult {
    /// The days of the tenor's window, which the report is ordered by.
    pub days: u64,
    /// How far the platform's fair value moved from one price file to the next, in the daily
    /// moves the earlier file gave: between files of one issue date, and across a change of
    /// issue date less the roll the earlier file published. The count, the median, the 99th
    /// percentile and the largest of each.
    pub steps: [f64; 4],
    pub rolls: [f64; 4],
    /// Positions opened from nothing, and the lots they opened with, in thousandths.
    pub opened: u64,
    pub lots_opened: i64,
    /// Positions liquidated at least once, and the lots liquidations closed.
    pub liquidated: u64,
    pub lots_liquidated: i64,
    /// Closes, forced or not, that found the margin gone and the position still owing.
    pub margin_gone: u64,
}

/// What the collateral rules did over a session. Money is raw.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CollateralReport {
    pub settings: CollateralSettings,
    pub opened: u64,
    pub lots_opened: i64,
    /// Fills a trader asked for that closed some or all of a position.
    pub closed: u64,
    /// Liquidations carried out, and how many closed the whole of what was left.
    pub liquidations: u64,
    pub whole: u64,
    pub positions_liquidated: u64,
    pub lots_liquidated: i64,
    /// The sum over liquidations of the share of the position each closed.
    pub share_closed: f64,
    /// Liquidations the curve refused, which left at the mark.
    pub at_mark: u64,
    pub margin_gone: u64,
    /// What the insurance fund paid makers for positions whose margin had gone, and what the
    /// house bore when the fund could not.
    pub fund_paid: i64,
    pub maker_bore: i64,
    /// The most a single UTC day cost the fund and the house together.
    pub worst_day: i64,
    pub penalties_keeper: i64,
    pub penalties_fund: i64,
    pub fees: i64,
    pub fees_fund: i64,
    pub fees_treasury: i64,
    /// Times funding was added to the indexes.
    pub fundings: u64,
    /// Mark updates, those the limit held short, and the longest a mark stayed behind.
    pub marks: u64,
    pub marks_held: u64,
    pub longest_lag_secs: u64,
    pub pool_end: i64,
    pub pool_low: i64,
    pub peak_required: i64,
    pub peak_floor: i64,
    pub peak_owed: i64,
    /// Orders refused because the pool could not cover them, or the position its margin.
    pub refused_pool: u64,
    pub refused_margin: u64,
    /// Winning positions closed against the house while its pool was below its floor, and
    /// what they were owed and not paid.
    pub reduced: u64,
    pub unpaid: i64,
    pub fund_end: i64,
    pub fund_low: i64,
    pub treasury_end: i64,
    pub keeper_end: i64,
    pub open_at_end: u64,
    /// What the positions still open would make at the mark, funding included.
    pub unrealised: i64,
    /// What each kind of trader has made: what it was paid less what it paid in, fees
    /// included, with what it still has open valued at the mark.
    pub uninformed_net: i64,
    pub informed_net: i64,
    pub by_tenor: BTreeMap<String, TenorResult>,
    /// Every unit is somewhere: the balances add up to what the session began with, and the
    /// margin held is the sum of the positions' margins.
    pub balanced: bool,
}

impl CollateralReport {
    /// The house's result in money: what its pool gained, less what it would pay the
    /// positions still open.
    pub fn house(&self) -> i64 {
        self.pool_end - self.settings.pool_start - self.unrealised
    }

    pub fn to_json(&self) -> Value {
        let s = &self.settings;
        let moves = |raw: i64| ((raw as f64 / s.move_value as f64) * 1e3).round() / 1e3;
        let share = |part: u64, of: u64| {
            if of == 0 {
                0.0
            } else {
                ((part as f64 / of as f64) * 1e5).round() / 1e5
            }
        };
        let tenors: BTreeMap<&str, Value> = self
            .by_tenor
            .iter()
            .map(|(tenor, t)| {
                (
                    tenor.as_str(),
                    json!({"days": t.days, "steps": t.steps, "rolls": t.rolls,
                           "opened": t.opened, "liquidated": t.liquidated,
                           "liquidated_share": share(t.liquidated, t.opened),
                           "margin_gone": t.margin_gone,
                           "margin_gone_share": share(t.margin_gone, t.opened),
                           "lots_opened": t.lots_opened as f64 / LOT_ONE as f64,
                           "lots_liquidated": t.lots_liquidated as f64 / LOT_ONE as f64}),
                )
            })
            .collect();
        let mut report = json!({
            "settings": s.to_json(),
            "unit": "money in lots times one daily move at listing (raw money over move_value)",
            "opened": self.opened, "lots_opened": self.lots_opened as f64 / LOT_ONE as f64,
            "closed": self.closed, "open_at_end": self.open_at_end,
            "liquidations": self.liquidations, "whole": self.whole,
            "positions_liquidated": self.positions_liquidated,
            "liquidated_share": share(self.positions_liquidated, self.opened),
            "lots_liquidated": self.lots_liquidated as f64 / LOT_ONE as f64,
            "mean_share_closed": if self.liquidations == 0 { 0.0 } else {
                ((self.share_closed / self.liquidations as f64) * 1e4).round() / 1e4 },
            "at_mark": self.at_mark,
            "margin_gone": self.margin_gone,
            "margin_gone_share": share(self.margin_gone, self.opened),
            "fund_paid": moves(self.fund_paid), "maker_bore": moves(self.maker_bore),
            "worst_day": moves(self.worst_day),
        });
        let rest = json!({
            "penalties_keeper": moves(self.penalties_keeper),
            "penalties_fund": moves(self.penalties_fund),
            "fees": moves(self.fees), "fees_fund": moves(self.fees_fund),
            "fees_treasury": moves(self.fees_treasury),
            "fundings": self.fundings, "marks": self.marks, "marks_held": self.marks_held,
            "longest_lag_secs": self.longest_lag_secs,
            "pool_change": moves(self.pool_end - s.pool_start),
            "pool_low": moves(self.pool_low - s.pool_start),
            "peak_required": moves(self.peak_required), "peak_floor": moves(self.peak_floor),
            "peak_owed": moves(self.peak_owed),
            "refused_pool": self.refused_pool, "refused_margin": self.refused_margin,
            "reduced": self.reduced, "unpaid": moves(self.unpaid),
            "fund_change": moves(self.fund_end - s.fund_start),
            "fund_low": moves(self.fund_low - s.fund_start),
            "treasury": moves(self.treasury_end), "keeper": moves(self.keeper_end),
            "unrealised": moves(self.unrealised), "house": moves(self.house()),
            "uninformed_net": moves(self.uninformed_net),
            "informed_net": moves(self.informed_net),
            "by_tenor": tenors, "balanced": self.balanced,
        });
        if let (Value::Object(report), Value::Object(rest)) = (&mut report, rest) {
            report.extend(rest);
        }
        report
    }

    pub fn markdown(&self) -> String {
        let s = &self.settings;
        let moves = |raw: i64| raw as f64 / s.move_value as f64;
        let percent = |part: u64, of: u64| {
            if of == 0 {
                "0".to_string()
            } else {
                format!("{:.2}%", part as f64 / of as f64 * 100.0)
            }
        };
        let k = |thousandths: i64| thousandths as f64 / 1_000.0;
        let mut lines = vec![
            String::new(),
            "## With collateral".to_string(),
            String::new(),
            format!(
                "Every position posts margin by the rules of `docs/collateral_and_makers_spec.md`, \
                 section 4. Initial margin {} daily moves a lot, maintenance {}, penalty {}, the \
                 mark moves at most {} in one update, taker fee {} a lot. An uninformed trader \
                 posts {} times the initial margin, holds {} days on average and adds nothing to a \
                 losing position. Funding is applied {}. {}Money is in lots times one daily move at \
                 listing.",
                k(s.k_init),
                k(s.k_maint),
                k(s.penalty),
                k(s.mark_max_move),
                k(s.fee),
                s.cushion,
                s.hold_days,
                if s.funding_with_roll && s.mark_with_roll {
                    "when the window rolls, and the mark moves by that roll before its limit"
                } else if s.funding_with_roll {
                    "when the window rolls"
                } else {
                    "at the first tick of each UTC day"
                },
                if s.exit_at_mark {
                    "A what-if, not the approved rule: a liquidation leaves at the mark. "
                } else {
                    ""
                }
            ),
            String::new(),
            "| | |".to_string(),
            "| --- | --- |".to_string(),
            format!("| Positions opened | {} |", self.opened),
            format!(
                "| Liquidated at least once | {} ({}) |",
                self.positions_liquidated,
                percent(self.positions_liquidated, self.opened)
            ),
            format!(
                "| Liquidations, and those that closed all that was left | {} and {} |",
                self.liquidations, self.whole
            ),
            format!(
                "| Share of a position one liquidation closed, on average | {:.0}% |",
                if self.liquidations == 0 {
                    0.0
                } else {
                    self.share_closed / self.liquidations as f64 * 100.0
                }
            ),
            format!(
                "| Closes that found the margin gone | {} ({}) |",
                self.margin_gone,
                percent(self.margin_gone, self.opened)
            ),
            format!(
                "| Paid by the insurance fund, and borne by the house | {:.2} and {:.2} |",
                moves(self.fund_paid),
                moves(self.maker_bore)
            ),
            format!(
                "| The worst UTC day for the two together | {:.2} |",
                moves(self.worst_day)
            ),
            format!(
                "| Penalties to keepers, and to the fund | {:.2} and {:.2} |",
                moves(self.penalties_keeper),
                moves(self.penalties_fund)
            ),
            format!(
                "| Fees, to the fund, and to the treasury | {:.2}, {:.2} and {:.2} |",
                moves(self.fees),
                moves(self.fees_fund),
                moves(self.fees_treasury)
            ),
            format!(
                "| The most the house's pool had to hold, and of that owed to traders | {:.2} and {:.2} |",
                moves(self.peak_required),
                moves(self.peak_owed)
            ),
            format!(
                "| The house's result, and the pool's lowest point against its start | {:+.2} and {:+.2} |",
                moves(self.house()),
                moves(self.pool_low - s.pool_start)
            ),
            format!(
                "| Uninformed traders' result, and informed traders' | {:+.2} and {:+.2} |",
                moves(self.uninformed_net),
                moves(self.informed_net)
            ),
            format!(
                "| Mark updates, those the limit held, and the longest a mark lagged | {}, {} and {} s |",
                self.marks, self.marks_held, self.longest_lag_secs
            ),
            format!(
                "| Orders refused for the pool, and for margin | {} and {} |",
                self.refused_pool, self.refused_margin
            ),
            format!(
                "| Winners closed against a short pool, and left unpaid | {} and {:.2} |",
                self.reduced,
                moves(self.unpaid)
            ),
            String::new(),
            "How far the platform's fair value moved between one price file and the next, in \
             daily moves, and what the positions of each tenor met. A roll is a change of issue \
             date, less the roll the earlier file published."
                .to_string(),
            String::new(),
            "| Tenor | Steps in a day: median, 99th, largest | At a roll: median, 99th, largest | Opened | Liquidated at least once | Margin gone |".to_string(),
            "| --- | --- | --- | --- | --- | --- |".to_string(),
        ];
        let mut tenors: Vec<(&String, &TenorResult)> = self.by_tenor.iter().collect();
        tenors.sort_by_key(|(tenor, t)| (t.days, tenor.as_str()));
        for (tenor, t) in tenors {
            lines.push(format!(
                "| {} | {:.2}, {:.2}, {:.2} | {:.2}, {:.2}, {:.2} | {} | {} ({}) | {} ({}) |",
                tenor,
                t.steps[1],
                t.steps[2],
                t.steps[3],
                t.rolls[1],
                t.rolls[2],
                t.rolls[3],
                t.opened,
                t.liquidated,
                percent(t.liquidated, t.opened),
                t.margin_gone,
                percent(t.margin_gone, t.opened)
            ));
        }
        lines.push(String::new());
        lines.push(
            if self.balanced {
                "Every unit of money is accounted for."
            } else {
                "THE BALANCES DO NOT ADD UP: this run is not to be used."
            }
            .to_string(),
        );
        lines.join("\n") + "\n"
    }
}

/// Why the rules refused an order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The fill rule: the curve, its caps, a pause, or a market with no mark yet.
    Curve,
    /// The position could not post or keep the margin the rules ask.
    Margin,
    /// The house's pool could not pay it, or would not hold what it must after it.
    Pool,
}

/// A fill the rules made without the trader asking: a liquidation, or a winner closed against
/// a short pool. The simulator logs it as any other fill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forced {
    pub key: Key,
    pub trader: String,
    pub side: Side,
    pub lots: i64,
    pub price: i64,
    pub sequence: u64,
}

/// One market at one tenor, as the platform and the program hold it.
#[derive(Debug, Clone, Copy)]
struct Listed {
    terms: Terms,
    fee_per_lot: i64,
    max_move: i64,
    reference: i64,
    roll: i64,
    /// The daily move the platform last published, as a price.
    daily: i64,
    mark: Option<i64>,
    mark_ts: u64,
    /// The last update was held by the limit, and since when the mark has been behind.
    held: bool,
    behind_since: Option<u64>,
    funding_index: i64,
    funding_day: u64,
    net_lots: i64,
    basis: i128,
    required: i64,
    floor: i64,
    owed: i64,
}

#[derive(Debug, Clone, Copy)]
struct Held {
    position: Position,
    liquidated: bool,
}

/// Where the money is. `traders` is what traders have been paid less what they paid in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Money {
    pool: i64,
    insurance: i64,
    treasury: i64,
    keeper: i64,
    margins: i64,
    traders: i64,
}

impl Money {
    fn apply(&mut self, flows: &Flows, margin_before: i64, margin_after: i64) {
        debug_assert!(flows.balances(margin_before, margin_after));
        self.traders += flows.to_trader - flows.from_trader;
        self.pool += flows.to_pool;
        self.keeper += flows.to_keeper;
        self.insurance += flows.to_insurance - flows.from_insurance;
        self.margins += margin_after - margin_before;
    }

    fn total(&self) -> i128 {
        [
            self.pool,
            self.insurance,
            self.treasury,
            self.keeper,
            self.margins,
            self.traders,
        ]
        .iter()
        .map(|part| *part as i128)
        .sum()
    }
}

fn informed(trader: &str) -> bool {
    trader.starts_with("informed")
}

/// The books of the collateral rules for one simulated session.
#[derive(Debug)]
pub struct Ledger {
    pub settings: CollateralSettings,
    listed: BTreeMap<Key, Listed>,
    held: BTreeMap<Key, BTreeMap<String, Held>>,
    /// When each holder means to close, in order.
    due: BTreeMap<(u64, u64), (String, Key)>,
    counter: u64,
    /// Markets whose mark, funding or terms moved since their positions were last checked.
    dirty: BTreeSet<Key>,
    /// Markets whose mark may be behind what it should be.
    behind: BTreeSet<Key>,
    money: Money,
    required: i64,
    floor: i64,
    owed: i64,
    issue: String,
    day: u64,
    cost_by_day: BTreeMap<u64, i64>,
    /// Each tenor's window in days, and how far its fair values stepped: within an issue
    /// date, and across one.
    tenor_days: BTreeMap<String, u64>,
    steps: BTreeMap<String, (Vec<f64>, Vec<f64>)>,
    report: CollateralReport,
}

/// The count, the median, the 99th percentile and the largest of some sizes.
fn spread_of(sizes: &[f64]) -> [f64; 4] {
    if sizes.is_empty() {
        return [0.0; 4];
    }
    let mut sorted = sizes.to_vec();
    sorted.sort_by(f64::total_cmp);
    let at = |share: f64| sorted[((sorted.len() - 1) as f64 * share).round() as usize];
    let round = |value: f64| (value * 1e3).round() / 1e3;
    [
        sorted.len() as f64,
        round(at(0.5)),
        round(at(0.99)),
        round(at(1.0)),
    ]
}

impl Ledger {
    pub fn new(settings: CollateralSettings) -> Result<Self, String> {
        settings.validate()?;
        let money = Money {
            pool: settings.pool_start,
            insurance: settings.fund_start,
            ..Money::default()
        };
        Ok(Ledger {
            report: CollateralReport {
                settings: settings.clone(),
                pool_low: settings.pool_start,
                fund_low: settings.fund_start,
                ..CollateralReport::default()
            },
            settings,
            listed: BTreeMap::new(),
            held: BTreeMap::new(),
            due: BTreeMap::new(),
            counter: 0,
            dirty: BTreeSet::new(),
            behind: BTreeSet::new(),
            money,
            required: 0,
            floor: 0,
            owed: 0,
            issue: String::new(),
            day: 0,
            cost_by_day: BTreeMap::new(),
            tenor_days: BTreeMap::new(),
            steps: BTreeMap::new(),
        })
    }

    /// The taker fee of a market, in daily moves a lot: what it adds to a price's distance
    /// from fair value in a trader's eyes.
    pub fn fee_moves(&self) -> f64 {
        self.settings.fee as f64 / 1_000.0
    }

    /// The platform's part of a new price file: list what is new, add a day's funding if the
    /// window has rolled and funding goes with the roll, and publish each market's terms.
    pub fn publish(&mut self, file: &PriceFile, ts: u64) {
        let rolled = !self.issue.is_empty() && self.issue != file.issue;
        if rolled && self.settings.funding_with_roll {
            self.fund(None);
        }
        self.issue.clone_from(&file.issue);
        let s = self.settings.clone();
        for (key, row) in &file.rows {
            let daily = (row.daily_move * 1e6).round() as i64;
            if daily <= 0 {
                continue;
            }
            let day = ts / DAY_NS;
            self.tenor_days
                .entry(key.tenor.clone())
                .or_insert(row.window_days);
            if let Some(before) = self.listed.get(key).filter(|before| before.daily > 0) {
                let sizes = self.steps.entry(key.tenor.clone()).or_default();
                let moved = row.fair.0 - before.reference;
                if rolled {
                    sizes
                        .1
                        .push((moved - before.roll).abs() as f64 / before.daily as f64);
                } else {
                    sizes.0.push(moved.abs() as f64 / before.daily as f64);
                }
            }
            let listed = self.listed.entry(key.clone()).or_insert_with(|| Listed {
                terms: Terms {
                    // one daily move of one lot is worth `move_value` when the market is listed
                    point_value: ((s.move_value as f64 / row.daily_move).round() as i64).max(1),
                    initial_per_lot: 0,
                    maintenance_per_lot: 0,
                    penalty_per_lot: 0,
                    min_close_share: s.min_close_share,
                    min_left: s.min_left,
                },
                fee_per_lot: 0,
                max_move: 0,
                reference: row.fair.0,
                roll: 0,
                daily,
                mark: None,
                mark_ts: 0,
                held: false,
                behind_since: None,
                funding_index: 0,
                funding_day: day,
                net_lots: 0,
                basis: 0,
                required: 0,
                floor: 0,
                owed: 0,
            });
            let point_value = listed.terms.point_value;
            let per_lot = |multiple: i64| rules::per_lot(multiple, daily, point_value);
            let (Ok(initial), Ok(maintenance), Ok(penalty), Ok(fee), Ok(max_move)) = (
                per_lot(s.k_init),
                per_lot(s.k_maint),
                per_lot(s.penalty),
                per_lot(s.fee),
                rules::mark_move(s.mark_max_move, daily),
            ) else {
                continue;
            };
            let terms = Terms {
                initial_per_lot: initial,
                maintenance_per_lot: maintenance,
                penalty_per_lot: penalty,
                ..listed.terms
            };
            if terms.validate().is_err() {
                continue; // the terms it had stay in force
            }
            listed.terms = terms;
            listed.fee_per_lot = fee;
            listed.max_move = max_move;
            listed.reference = row.fair.0;
            listed.roll = row.roll_per_day.0;
            listed.daily = daily;
            self.behind.insert(key.clone());
            self.dirty.insert(key.clone());
        }
    }

    /// The house's update has landed: every mark may have a new value to take.
    pub fn landed(&mut self) {
        self.behind.extend(self.listed.keys().cloned());
    }

    /// The clock. Funding goes with the roll and no clock adds it. Where a run asks for the
    /// rule as it was, a keeper adds the day's funding at the first tick of a UTC day.
    pub fn clock(&mut self, ts: u64) {
        let day = ts / DAY_NS;
        if self.day != 0 && day > self.day && !self.settings.funding_with_roll {
            self.fund(Some(day));
        }
        self.day = day;
    }

    /// Add a day's rate to every market's funding index: the roll the platform last published.
    /// The skew charge is left at nothing, since no parameter of it is set. With no day
    /// given this is the roll itself, and the mark is carried over it by the same roll.
    fn fund(&mut self, day: Option<u64>) {
        let carry = day.is_none() && self.settings.mark_with_roll;
        for (key, listed) in self.listed.iter_mut() {
            let next = day.unwrap_or(listed.funding_day + 1);
            if let Ok((index, applied)) = rules::apply_funding(
                listed.funding_index,
                listed.funding_day,
                next,
                listed.roll,
                listed.net_lots,
                LOT_ONE,
                0,
            ) {
                listed.funding_index = index;
                listed.funding_day = applied;
                if carry {
                    listed.mark = rules::mark_over_roll(listed.mark, listed.roll);
                }
                self.dirty.insert(key.clone());
            }
        }
        self.report.fundings += 1;
    }

    /// A keeper's `update_mark` for every market whose mark may be behind.
    pub fn marks(&mut self, ts: u64, markets: &BTreeMap<Key, Market>, slot: u64) {
        if self.behind.is_empty() {
            return;
        }
        let every = self.settings.mark_every_secs * SECOND_NS;
        for key in std::mem::take(&mut self.behind) {
            let market = markets.get(&key);
            let Some(listed) = self.listed.get_mut(&key) else {
                continue;
            };
            let mut fairs = [0i64; 1];
            let count = match market {
                Some(market) if rules::fresh(market, slot) => {
                    fairs[0] = market.fair;
                    1
                }
                _ => 0,
            };
            let Ok(target) = rules::mark(listed.reference, &mut fairs[..count], None, 0) else {
                continue;
            };
            if listed.mark == Some(target) {
                continue;
            }
            // a mark the limit held is moved again only after the keeper's wait
            if listed.held && ts < listed.mark_ts + every {
                self.behind.insert(key);
                continue;
            }
            let Ok(next) = rules::mark(
                listed.reference,
                &mut fairs[..count],
                listed.mark,
                listed.max_move,
            ) else {
                continue;
            };
            listed.mark = Some(next);
            listed.mark_ts = ts;
            listed.held = next != target;
            self.report.marks += 1;
            if listed.held {
                self.report.marks_held += 1;
                listed.behind_since.get_or_insert(ts);
                self.behind.insert(key.clone());
            } else if let Some(since) = listed.behind_since.take() {
                self.report.longest_lag_secs =
                    self.report.longest_lag_secs.max((ts - since) / SECOND_NS);
            }
            let inventory = market.map_or(0, |market| market.inventory);
            self.refresh(&key, inventory);
            self.dirty.insert(key);
        }
    }

    /// One market's part of what the house's pool must hold, computed again at its mark,
    /// terms and positions, and the totals moved by the change.
    fn refresh(&mut self, key: &Key, inventory: i64) {
        let Some(listed) = self.listed.get_mut(key) else {
            return;
        };
        let parts = match listed.mark {
            None => Some((0, 0, 0)),
            Some(mark) => {
                let mut cover = Cover::default();
                let added = cover.add(
                    inventory,
                    listed.net_lots,
                    listed.basis,
                    mark,
                    &listed.terms,
                );
                let owed = rules::owed(
                    listed.net_lots,
                    listed.basis,
                    mark,
                    listed.terms.point_value,
                );
                match (added, owed) {
                    (Ok(()), Ok(owed)) => Some((cover.required, cover.floor, owed)),
                    _ => None, // out of range: the parts it had stay
                }
            }
        };
        let Some((required, floor, owed)) = parts else {
            return;
        };
        self.required += required - listed.required;
        self.floor += floor - listed.floor;
        self.owed += owed - listed.owed;
        (listed.required, listed.floor, listed.owed) = (required, floor, owed);
        self.report.peak_required = self.report.peak_required.max(self.required);
        self.report.peak_floor = self.report.peak_floor.max(self.floor);
        self.report.peak_owed = self.report.peak_owed.max(self.owed);
    }

    fn lows(&mut self) {
        self.report.pool_low = self.report.pool_low.min(self.money.pool);
        self.report.fund_low = self.report.fund_low.min(self.money.insurance);
    }

    /// What a position that still owed cost the fund and the house.
    fn shortfall(&mut self, key: &Key, flows: &Flows) {
        if flows.from_insurance == 0 && flows.maker_bears == 0 {
            return;
        }
        self.report.margin_gone += 1;
        self.report.fund_paid += flows.from_insurance;
        self.report.maker_bore += flows.maker_bears;
        self.report
            .by_tenor
            .entry(key.tenor.clone())
            .or_default()
            .margin_gone += 1;
        *self.cost_by_day.entry(self.day).or_insert(0) += flows.from_insurance + flows.maker_bears;
    }

    /// A trade, as the program's `trade` settles it: the fill against the curve, the part that
    /// closes and the part that opens, the pool's cover after it, and the taker fee. `position`
    /// is the trader's size before it. Nothing changes when it is refused.
    #[allow(clippy::too_many_arguments)]
    pub fn trade(
        &mut self,
        key: &Key,
        trader: &str,
        side: Side,
        lots: i64,
        position: i64,
        market: &mut Market,
        slot: u64,
    ) -> Result<Filled, Refusal> {
        let Some(mut listed) = self.listed.get(key).copied() else {
            return Err(Refusal::Curve);
        };
        let Some(mark) = listed.mark else {
            return Err(Refusal::Curve);
        };
        let before = self
            .held
            .get(key)
            .and_then(|all| all.get(trader))
            .map(|held| held.position);
        if before.map_or(0, |held| held.lots) != position {
            return Err(Refusal::Margin); // the two books disagree: never trade on that
        }
        let untouched = *market;
        let reduce_only = self.money.pool < self.required;
        let order = Order {
            side,
            lots,
            limit_price: None,
            expected_sequence: None,
            position,
        };
        let filled = match rules::fill(market, slot, &order, reduce_only) {
            Ok(filled) => filled,
            Err(_) => {
                if reduce_only && untouched.quote(slot, &order).is_ok() {
                    self.report.refused_pool += 1;
                    return Err(Refusal::Pool);
                }
                return Err(Refusal::Curve);
            }
        };
        let signed = side.sign() * filled.lots;
        let mut money = self.money;
        let mut short: Option<Flows> = None;
        let cushion = if informed(trader) {
            1.0
        } else {
            self.settings.cushion
        };
        let settled = (|| -> Result<Option<Position>, Refusal> {
            let mut current = before;
            let mut opening = filled.lots;
            if let Some(open) = current.filter(|open| (open.lots > 0) != (signed > 0)) {
                let closed = opening.min(open.lots.abs());
                let (rest, flows) = rules::decrease(
                    &open,
                    closed,
                    filled.price,
                    listed.funding_index,
                    &listed.terms,
                    money.insurance,
                )
                .map_err(|_| Refusal::Margin)?;
                if flows.to_pool < 0 && money.pool < -flows.to_pool {
                    return Err(Refusal::Pool);
                }
                money.apply(&flows, open.margin, rest.map_or(0, |left| left.margin));
                short = Some(flows);
                current = rest;
                opening -= closed;
            }
            if opening > 0 {
                let (mut after, flows) = rules::increase(
                    current.as_ref(),
                    side.sign() * opening,
                    filled.price,
                    mark,
                    listed.funding_index,
                    &listed.terms,
                )
                .map_err(|_| Refusal::Margin)?;
                if flows.to_pool < 0 && money.pool < -flows.to_pool {
                    return Err(Refusal::Pool);
                }
                money.apply(&flows, current.map_or(0, |held| held.margin), after.margin);
                let extra = ((cushion - 1.0) * flows.from_trader as f64).round() as i64;
                if extra > 0 {
                    let (more, flows) =
                        rules::add_margin(&after, extra).map_err(|_| Refusal::Margin)?;
                    money.apply(&flows, after.margin, more.margin);
                    after = more;
                }
                current = Some(after);
            }
            Ok(current)
        })();
        let current = match settled {
            Ok(current) => current,
            Err(refusal) => {
                *market = untouched;
                match refusal {
                    Refusal::Pool => self.report.refused_pool += 1,
                    _ => self.report.refused_margin += 1,
                }
                return Err(refusal);
            }
        };

        // the pool must still hold what it must after a fill that added to its exposure
        listed.basis += rules::basis_change(before.as_ref(), current.as_ref());
        listed.net_lots += signed;
        let (was, floor_was, owed_was) = (listed.required, listed.floor, listed.owed);
        let mut cover = Cover::default();
        let owed = rules::owed(
            listed.net_lots,
            listed.basis,
            mark,
            listed.terms.point_value,
        );
        let added = cover.add(
            market.inventory,
            listed.net_lots,
            listed.basis,
            mark,
            &listed.terms,
        );
        let (Ok(()), Ok(owed)) = (added, owed) else {
            *market = untouched;
            self.report.refused_margin += 1;
            return Err(Refusal::Margin);
        };
        let required = self.required + cover.required - was;
        if exposure_added(untouched.inventory, signed) > 0 && money.pool < required {
            *market = untouched;
            self.report.refused_pool += 1;
            return Err(Refusal::Pool);
        }

        // the taker fee, on every lot filled
        let fee = rules::requirement(listed.fee_per_lot, filled.lots).unwrap_or(0);
        let to_fund = rules::revenue_share(
            fee,
            money.insurance,
            self.settings.fund_target,
            self.settings.fund_share,
            self.settings.fund_share_above,
        )
        .unwrap_or(0);
        money.traders -= fee;
        money.insurance += to_fund;
        money.treasury += fee - to_fund;

        // all of it stands
        let net = money.traders - self.money.traders;
        if informed(trader) {
            self.report.informed_net += net;
        } else {
            self.report.uninformed_net += net;
        }
        self.money = money;
        self.required = required;
        self.floor += cover.floor - floor_was;
        self.owed += owed - owed_was;
        (listed.required, listed.floor, listed.owed) = (cover.required, cover.floor, owed);
        self.listed.insert(key.clone(), listed);
        self.report.peak_required = self.report.peak_required.max(self.required);
        self.report.peak_floor = self.report.peak_floor.max(self.floor);
        self.report.peak_owed = self.report.peak_owed.max(self.owed);
        self.report.fees += fee;
        self.report.fees_fund += to_fund;
        self.report.fees_treasury += fee - to_fund;
        if let Some(flows) = short {
            self.report.closed += 1;
            self.shortfall(key, &flows);
        }
        let opened_from_nothing = before.is_none() && current.is_some();
        let flipped =
            matches!((before, current), (Some(b), Some(c)) if (b.lots > 0) != (c.lots > 0));
        if opened_from_nothing || flipped {
            let size = current.map_or(0, |held| held.lots.abs());
            self.report.opened += 1;
            self.report.lots_opened += size;
            let tenor = self.report.by_tenor.entry(key.tenor.clone()).or_default();
            tenor.opened += 1;
            tenor.lots_opened += size;
        }
        let book = self.held.entry(key.clone()).or_default();
        match current {
            Some(position) => {
                let liquidated = !flipped && book.get(trader).is_some_and(|held| held.liquidated);
                book.insert(
                    trader.to_string(),
                    Held {
                        position,
                        liquidated,
                    },
                );
            }
            None => {
                book.remove(trader);
            }
        }
        self.lows();
        Ok(filled)
    }

    /// A keeper liquidates every position below maintenance in the markets that have moved.
    pub fn liquidate(&mut self, markets: &mut BTreeMap<Key, Market>, slot: u64) -> Vec<Forced> {
        let mut out = Vec::new();
        for key in std::mem::take(&mut self.dirty) {
            let (Some(market), Some(listed)) =
                (markets.get_mut(&key), self.listed.get(&key).copied())
            else {
                continue;
            };
            let Some(mark) = listed.mark else {
                continue;
            };
            let below: Vec<String> = self.held.get(&key).map_or_else(Vec::new, |all| {
                all.iter()
                    .filter(|(_, held)| {
                        rules::liquidatable(
                            &held.position,
                            mark,
                            listed.funding_index,
                            &listed.terms,
                        )
                        .unwrap_or(false)
                    })
                    .map(|(trader, _)| trader.clone())
                    .collect()
            });
            for trader in below {
                if let Some(fill) = self.liquidate_one(&key, &trader, mark, market, slot) {
                    out.push(fill);
                }
            }
        }
        out
    }

    fn liquidate_one(
        &mut self,
        key: &Key,
        trader: &str,
        mark: i64,
        market: &mut Market,
        slot: u64,
    ) -> Option<Forced> {
        let mut listed = self.listed.get(key).copied()?;
        let held = *self.held.get(key)?.get(trader)?;
        let open = held.position;
        let size = rules::size_to_close(&open, mark, listed.funding_index, &listed.terms).ok()?;
        let untouched = *market;
        // a house that may only reduce is priced as a paused one, so the part closed that
        // would add to its exposure leaves at the mark
        let paused = market.paused;
        if self.money.pool < self.required {
            market.paused = true;
        }
        let exit = if self.settings.exit_at_mark {
            rules::take_at_mark(market, -open.lots.signum() * size, open.lots).map(|()| mark)
        } else {
            rules::exit_on_market(market, slot, open.lots, size, mark)
        };
        market.paused = paused;
        let settled = exit.ok().and_then(|exit| {
            rules::liquidate(
                &open,
                mark,
                exit,
                listed.funding_index,
                &listed.terms,
                self.money.insurance,
            )
            .ok()
            .map(|(rest, flows, closed)| (rest, flows, closed, exit))
        });
        let Some((rest, flows, closed, exit)) = settled
            .filter(|(_, flows, _, _)| flows.to_pool >= 0 || self.money.pool >= -flows.to_pool)
        else {
            *market = untouched;
            return None;
        };
        self.money
            .apply(&flows, open.margin, rest.map_or(0, |left| left.margin));
        let net = flows.to_trader - flows.from_trader;
        if informed(trader) {
            self.report.informed_net += net;
        } else {
            self.report.uninformed_net += net;
        }
        listed.basis += rules::basis_change(Some(&open), rest.as_ref());
        listed.net_lots -= open.lots.signum() * closed;
        self.listed.insert(key.clone(), listed);
        self.refresh(key, market.inventory);

        self.report.liquidations += 1;
        self.report.lots_liquidated += closed;
        self.report.share_closed += closed as f64 / open.lots.abs() as f64;
        self.report.penalties_keeper += flows.to_keeper;
        self.report.penalties_fund += flows.to_insurance;
        if exit == mark {
            self.report.at_mark += 1;
        }
        let tenor = self.report.by_tenor.entry(key.tenor.clone()).or_default();
        tenor.lots_liquidated += closed;
        if !held.liquidated {
            tenor.liquidated += 1;
            self.report.positions_liquidated += 1;
        }
        self.shortfall(key, &flows);
        let book = self.held.entry(key.clone()).or_default();
        match rest {
            Some(position) => {
                book.insert(
                    trader.to_string(),
                    Held {
                        position,
                        liquidated: true,
                    },
                );
                // what is left is looked at again at the next tick
                self.dirty.insert(key.clone());
            }
            None => {
                self.report.whole += 1;
                book.remove(trader);
            }
        }
        self.lows();
        Some(Forced {
            key: key.clone(),
            trader: trader.to_string(),
            side: if open.lots > 0 { Side::Sell } else { Side::Buy },
            lots: closed,
            price: exit,
            sequence: market.sequence,
        })
    }

    /// Section 4.7: while the house's pool is below its floor, a keeper closes its winners at
    /// the mark, the largest first, until it is not.
    pub fn reduce(&mut self, markets: &mut BTreeMap<Key, Market>) -> Vec<Forced> {
        let mut out = Vec::new();
        if self.money.pool >= self.floor {
            return out;
        }
        let mut winners: Vec<(i64, Key, String)> = Vec::new();
        for (key, all) in &self.held {
            let Some(listed) = self.listed.get(key) else {
                continue;
            };
            let Some(mark) = listed.mark else {
                continue;
            };
            for (trader, held) in all {
                let p = &held.position;
                let gain = rules::pnl(
                    p.lots,
                    p.entry,
                    p.funding_entry,
                    mark,
                    listed.funding_index,
                    listed.terms.point_value,
                )
                .unwrap_or(0);
                if gain > 0 {
                    winners.push((gain, key.clone(), trader.clone()));
                }
            }
        }
        winners.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| (&a.1, &a.2).cmp(&(&b.1, &b.2))));
        for (_, key, trader) in winners {
            if self.money.pool >= self.floor {
                break;
            }
            let (Some(market), Some(mut listed)) =
                (markets.get_mut(&key), self.listed.get(&key).copied())
            else {
                continue;
            };
            let (Some(mark), Some(held)) = (
                listed.mark,
                self.held
                    .get(&key)
                    .and_then(|all| all.get(&trader))
                    .copied(),
            ) else {
                continue;
            };
            let open = held.position;
            let Ok(flows) = rules::reduce(
                &open,
                mark,
                listed.funding_index,
                &listed.terms,
                self.money.pool,
                self.money.insurance,
                self.owed,
            ) else {
                continue;
            };
            if rules::take_at_mark(market, -open.lots, open.lots).is_err() {
                continue;
            }
            self.money.apply(&flows, open.margin, 0);
            let net = flows.to_trader - flows.from_trader;
            if informed(&trader) {
                self.report.informed_net += net;
            } else {
                self.report.uninformed_net += net;
            }
            listed.basis += rules::basis_change(Some(&open), None);
            listed.net_lots -= open.lots;
            self.listed.insert(key.clone(), listed);
            self.refresh(&key, market.inventory);
            self.report.reduced += 1;
            self.report.unpaid += flows.unpaid;
            if let Some(all) = self.held.get_mut(&key) {
                all.remove(&trader);
            }
            self.lows();
            out.push(Forced {
                key,
                trader,
                side: if open.lots > 0 { Side::Sell } else { Side::Buy },
                lots: open.lots.abs(),
                price: mark,
                sequence: market.sequence,
            });
        }
        out
    }

    /// A trader who has just opened means to close after `wait` nanoseconds.
    pub fn hold(&mut self, ts: u64, wait: u64, trader: &str, key: &Key) {
        self.counter += 1;
        self.due.insert(
            (ts.saturating_add(wait), self.counter),
            (trader.to_string(), key.clone()),
        );
    }

    /// The holders whose time has come.
    pub fn leaving(&mut self, ts: u64) -> Vec<(String, Key)> {
        let later = self.due.split_off(&(ts.saturating_add(1), 0));
        std::mem::replace(&mut self.due, later)
            .into_values()
            .collect()
    }

    /// The session's result under the rules, with what is still open valued at the mark.
    pub fn report(&self) -> CollateralReport {
        let mut report = self.report.clone();
        let (mut open, mut unrealised, mut margins) = (0u64, 0i128, 0i128);
        for (key, all) in &self.held {
            let Some(listed) = self.listed.get(key) else {
                continue;
            };
            for (trader, held) in all {
                let p = &held.position;
                open += 1;
                margins += p.margin as i128;
                let made = listed.mark.map_or(0, |mark| {
                    rules::pnl(
                        p.lots,
                        p.entry,
                        p.funding_entry,
                        mark,
                        listed.funding_index,
                        listed.terms.point_value,
                    )
                    .unwrap_or(0)
                });
                unrealised += made as i128;
                // the margin is still the trader's, and so is what the position has made
                if informed(trader) {
                    report.informed_net += p.margin + made;
                } else {
                    report.uninformed_net += p.margin + made;
                }
            }
        }
        report.open_at_end = open;
        report.unrealised = unrealised as i64;
        report.pool_end = self.money.pool;
        report.fund_end = self.money.insurance;
        report.treasury_end = self.money.treasury;
        report.keeper_end = self.money.keeper;
        report.worst_day = self.cost_by_day.values().copied().max().unwrap_or(0);
        for (tenor, days) in &self.tenor_days {
            let result = report.by_tenor.entry(tenor.clone()).or_default();
            result.days = *days;
            if let Some((steps, rolls)) = self.steps.get(tenor) {
                result.steps = spread_of(steps);
                result.rolls = spread_of(rolls);
            }
        }
        report.balanced = self.money.total()
            == self.settings.pool_start as i128 + self.settings.fund_start as i128
            && margins == self.money.margins as i128;
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use maker_log::sha256_hex;
    use maker_state::testing::{price_file, row};
    use whether_program_core::{Entry, Settings};

    const T0: u64 = 1_794_268_800_000_000_000;

    fn file(fair: f64) -> PriceFile {
        let bytes = price_file(
            "2026-11-10",
            vec![row("dallas_tavg", "1W", 7, fair, 0.5, 0.0)],
        );
        PriceFile::parse(&bytes, &sha256_hex(&bytes), "prices/test.json", 0, T0).unwrap()
    }

    /// A curve with no spread and no slope at `fair`, as the house's update `sequence`.
    fn curve(market: &mut Market, sequence: u64, fair: f64) {
        market
            .apply_update(
                sequence,
                1,
                &Entry {
                    fair: (fair * 1e6) as i64,
                    half_spread: 0,
                    slope: 0,
                    release_slot: 0,
                    release_window_slots: 0,
                    stale_after_slots: 0,
                },
            )
            .unwrap();
    }

    /// One market listed at 20 with a house quoting it flat, and the ledger marked there.
    fn listed(settings: CollateralSettings) -> (Ledger, BTreeMap<Key, Market>, Key) {
        let key = Key::new("dallas_tavg", "1W");
        let mut market = Market::new(Settings {
            convex_inventory: 10 * LOT_ONE,
            slot_cap: 8 * LOT_ONE,
            surge: 3_000,
            max_inventory: 20 * LOT_ONE,
            floor: None,
            cap: None,
        })
        .unwrap();
        curve(&mut market, 1, 20.0);
        let markets = BTreeMap::from([(key.clone(), market)]);
        let mut ledger = Ledger::new(settings).unwrap();
        ledger.publish(&file(20.0), T0);
        ledger.marks(T0, &markets, 1);
        (ledger, markets, key)
    }

    fn buy(ledger: &mut Ledger, markets: &mut BTreeMap<Key, Market>, key: &Key, trader: &str) {
        let market = markets.get_mut(key).unwrap();
        ledger
            .trade(key, trader, Side::Buy, LOT_ONE, 0, market, 1)
            .unwrap();
    }

    /// The price rises by `moves` daily moves: the platform's file and the house's update.
    fn rise(ledger: &mut Ledger, markets: &mut BTreeMap<Key, Market>, key: &Key, moves: f64) {
        let fair = 20.0 + moves * 0.5;
        let market = markets.get_mut(key).unwrap();
        let next = market.sequence + 1;
        curve(market, next, fair);
        ledger.publish(&file(fair), T0 + SECOND_NS);
        ledger.landed();
        ledger.marks(T0 + SECOND_NS, markets, 2);
    }

    #[test]
    fn a_position_posts_its_margin_and_the_pool_holds_the_houses() {
        let (mut ledger, mut markets, key) = listed(CollateralSettings::default());
        buy(&mut ledger, &mut markets, &key, "a");
        // one lot at four daily moves of ten units each: forty from the trader, and forty the
        // house's pool must hold against its own lot
        assert_eq!(ledger.money.margins, 40 * USDC);
        assert_eq!(ledger.money.traders, -40 * USDC);
        assert_eq!((ledger.required, ledger.floor), (40 * USDC, 20 * USDC));
        assert_eq!(ledger.owed, 0);
        let report = ledger.report();
        assert!(report.balanced);
        assert_eq!((report.opened, report.open_at_end), (1, 1));
        // the margin is still the trader's: they have made and lost nothing
        assert_eq!(report.uninformed_net, 0);
        // the books of the two sides must agree on what a trader holds
        let market = markets.get_mut(&key).unwrap();
        assert_eq!(
            ledger.trade(&key, "a", Side::Buy, LOT_ONE, 0, market, 1),
            Err(Refusal::Margin)
        );
        assert_eq!(
            markets[&key].inventory, -LOT_ONE,
            "a refusal changes nothing"
        );
    }

    #[test]
    fn winners_are_closed_against_a_pool_below_its_floor_and_paid_what_there_is() {
        let settings = CollateralSettings {
            pool_start: 100 * USDC,
            mark_max_move: 100_000,
            ..CollateralSettings::default()
        };
        // two longs, and the house's pool covers the eighty it must hold
        let (mut ledger, mut markets, key) = listed(settings.clone());
        buy(&mut ledger, &mut markets, &key, "a");
        buy(&mut ledger, &mut markets, &key, "b");
        assert!(
            ledger.reduce(&mut markets).is_empty(),
            "the pool is covered"
        );

        // the price rises three daily moves: each long is owed thirty, and the floor is forty
        // of margin on the house's two lots plus the sixty owed
        rise(&mut ledger, &mut markets, &key, 3.0);
        assert_eq!((ledger.owed, ledger.floor), (60 * USDC, 100 * USDC));
        assert!(
            ledger.reduce(&mut markets).is_empty(),
            "at its floor, not below"
        );

        // a little more and it is below: winners are closed at the mark until it is not
        rise(&mut ledger, &mut markets, &key, 3.2);
        assert!(ledger.money.pool < ledger.floor);
        let forced = ledger.reduce(&mut markets);
        assert_eq!(forced.len(), 1, "one was enough");
        let fill = &forced[0];
        assert_eq!((fill.side, fill.lots), (Side::Sell, LOT_ONE));
        assert_eq!(fill.price, 21_600_000, "at the mark");
        // paid in full: its margin back and the thirty-two it had made, from the pool
        assert_eq!(ledger.money.pool, 68 * USDC);
        assert_eq!(markets[&key].inventory, -LOT_ONE);
        let report = ledger.report();
        assert_eq!(
            (report.reduced, report.unpaid, report.open_at_end),
            (1, 0, 1)
        );
        assert!(report.balanced);
        assert!(ledger.money.pool >= ledger.floor);

        // a pool that cannot pay what it owes in all pays each winner the same share of it
        let poor = CollateralSettings {
            pool_start: 80 * USDC,
            ..settings
        };
        let (mut ledger, mut markets, key) = listed(poor);
        buy(&mut ledger, &mut markets, &key, "a");
        buy(&mut ledger, &mut markets, &key, "b");
        rise(&mut ledger, &mut markets, &key, 10.0);
        // each is owed a hundred, and the pool holds eighty for the two of them
        assert_eq!(ledger.owed, 200 * USDC);
        let forced = ledger.reduce(&mut markets);
        assert_eq!(forced.len(), 2);
        let report = ledger.report();
        assert_eq!(report.reduced, 2);
        // each is paid two fifths of its hundred: forty, and the pool is empty
        assert_eq!(report.unpaid, 2 * 60 * USDC);
        assert_eq!(ledger.money.pool, 0);
        assert!(report.balanced);
        assert_eq!(report.open_at_end, 0);
        assert_eq!(markets[&key].inventory, 0);
    }

    #[test]
    fn holders_leave_in_the_order_their_time_comes() {
        let (mut ledger, _, key) = listed(CollateralSettings::default());
        ledger.hold(T0, 30, "late", &key);
        ledger.hold(T0, 10, "early", &key);
        ledger.hold(T0, 10, "early too", &key);
        assert!(ledger.leaving(T0 + 9).is_empty());
        let first: Vec<String> = ledger
            .leaving(T0 + 10)
            .into_iter()
            .map(|(trader, _)| trader)
            .collect();
        assert_eq!(first, ["early", "early too"]);
        assert_eq!(ledger.leaving(T0 + 100).len(), 1);
        assert!(ledger.leaving(u64::MAX).is_empty());
    }

    #[test]
    fn the_spread_of_some_sizes_is_their_count_median_tail_and_largest() {
        assert_eq!(spread_of(&[]), [0.0; 4]);
        assert_eq!(spread_of(&[2.0]), [1.0, 2.0, 2.0, 2.0]);
        let sizes: Vec<f64> = (1..=101).map(f64::from).collect();
        assert_eq!(spread_of(&sizes), [101.0, 51.0, 100.0, 101.0]);
    }
}
