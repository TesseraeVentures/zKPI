//! The figures, made from the ledger's records, the fee schedule and the partners. Nothing here
//! reads the chain. The records are played in the order they happened: each trade changes a
//! position and is charged by the schedule, each roll's funding is accrued on the positions
//! open then, and open interest is added up over time.
//!
//! Two kinds of figure come out, and every one says which it is:
//!
//! - **collected**: money the perps program moved on chain. The taker fee, which the program
//!   charges as an amount per lot, and its split between the treasury and the insurance fund.
//!   The halves of each liquidation penalty.
//! - **computed**: what the fee schedule says of the same trades. Gross fees in basis points of
//!   notional, maker rebates, partner revenue share, fee holidays, and the protocol's cut of
//!   funding and of liquidation penalties. None of it is paid or charged on chain. Where it is
//!   someone's, it is owed.
//!
//! Turnover and the net take rate are measured from the records. Neither is a setting.

use std::collections::{BTreeMap, VecDeque};

use serde_json::{json, Value};
use solana_address::Address;
use whether_program_core::collateral::VALUE_ONE;

use super::events::{Event, What};
use super::schedule::{
    at_rate, month_start, nearest, share_of, shown, source_of, stamp, Partners, Schedule, Source,
    DAY, RATE_ONE, SHARE_ONE,
};
use crate::client::Id;
use crate::registry::Registry;

/// A year, for a rate a year: 365 days. The markets trade every day.
pub const YEAR: i64 = 365 * DAY;

/// The three periods every figure is given for: everything the chain holds, the last 24
/// hours, and the schedule's run-rate window.
pub const PERIODS: [&str; 3] = ["to_date", "last_24h", "window"];
const TO_DATE: usize = 0;
const WINDOW: usize = 2;

/// What a ledger is made from.
pub struct Inputs<'a> {
    /// The records, in the order [`in_order`] gives.
    pub events: &'a [Event],
    pub schedule: &'a Schedule,
    pub partners: &'a Partners,
    /// Each market's point value, from its terms on chain.
    pub point_values: &'a BTreeMap<Id, i64>,
    /// What one daily move of one lot is worth in each market now.
    pub moves: &'a BTreeMap<Id, i64>,
    /// Seconds since 1970.
    pub now: i64,
}

/// The records in the order they are played: by slot, funding before trades within a slot,
/// then as the ledger read them.
pub fn in_order(events: &mut [Event]) {
    events.sort_by(|a, b| {
        (a.slot, a.rank(), a.time, &a.signature, a.n).cmp(&(
            b.slot,
            b.rank(),
            b.time,
            &b.signature,
            b.n,
        ))
    });
}

/// Sums over a period. Money is millionths of a test USDC and sizes thousandths of a lot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    pub trades: i64,
    pub volume_lots: i64,
    /// Notional traded, in all and by where it came from.
    pub volume: i64,
    pub volume_by_source: [i64; 4],
    /// Lots traded in a market the price file did not have, which have no notional.
    pub unvalued_lots: i64,
    pub liquidations: i64,
    pub liquidation_volume: i64,
    pub reductions: i64,
    pub reduction_volume: i64,
    // computed, from the schedule
    pub taker_fees: i64,
    pub maker_fees: i64,
    pub rebates: i64,
    pub partner_share: i64,
    pub holidays: i64,
    pub funding_cut: i64,
    pub liquidation_cut: i64,
    /// The daily fee on open interest, at each roll, and how much of it the program charged.
    pub daily_fee: i64,
    pub daily_fee_collected: i64,
    pub agent_fees: i64,
    // collected, on chain
    pub collected: i64,
    pub to_treasury: i64,
    pub to_fund: i64,
    /// Fees collected whose split the chain's record did not give.
    pub split_unknown: i64,
    pub penalties: i64,
    pub to_keepers: i64,
    pub penalties_to_fund: i64,
    // measured
    pub funding_accrued: i64,
    pub funding_from_traders: i64,
    pub funding_to_traders: i64,
    pub fund_paid: i64,
    pub maker_bore: i64,
    pub unpaid: i64,
    pub treasury_withdrawn: i64,
    pub insurance_paid_in: i64,
    // the risk vault: what was deposited and paid out, which is neither volume nor open
    // interest, and the protocol's share of depositors' gains, which is collected revenue
    pub vault_deposits: i64,
    pub vault_deposited: i64,
    pub vault_withdrawals: i64,
    pub vault_withdrawn: i64,
    pub risk_vault_share: i64,
    /// Open interest added up over the period: notional times seconds, in all and by source.
    pub oi_seconds: i128,
    pub oi_seconds_by_source: [i128; 4],
}

impl Tally {
    fn add(&mut self, other: &Tally) {
        macro_rules! sum {
            ($($field:ident),*) => { $( self.$field += other.$field; )* };
        }
        sum!(
            trades,
            volume_lots,
            volume,
            unvalued_lots,
            liquidations,
            liquidation_volume,
            reductions,
            reduction_volume,
            taker_fees,
            maker_fees,
            rebates,
            partner_share,
            holidays,
            funding_cut,
            liquidation_cut,
            daily_fee,
            daily_fee_collected,
            agent_fees,
            collected,
            to_treasury,
            to_fund,
            split_unknown,
            penalties,
            to_keepers,
            penalties_to_fund,
            funding_accrued,
            funding_from_traders,
            funding_to_traders,
            fund_paid,
            maker_bore,
            unpaid,
            treasury_withdrawn,
            insurance_paid_in,
            vault_deposits,
            vault_deposited,
            vault_withdrawals,
            vault_withdrawn,
            risk_vault_share,
            oi_seconds
        );
        for at in 0..4 {
            self.volume_by_source[at] += other.volume_by_source[at];
            self.oi_seconds_by_source[at] += other.oi_seconds_by_source[at];
        }
    }

    /// Gross trading fees at the schedule.
    pub fn gross(&self) -> i64 {
        self.taker_fees + self.maker_fees
    }

    /// Gross fees less every deduction.
    pub fn net_trading(&self) -> i64 {
        self.gross() - self.rebates - self.partner_share - self.holidays
    }

    /// The brief's RWA vault's management fee, accrued on what RWA vaults' accounts held open
    /// over the period. Not the risk vault, which is a maker's pool: see `risk_vault_share`.
    pub fn rwa_vault_fees(&self, schedule: &Schedule) -> i64 {
        nearest(
            self.oi_seconds_by_source[Source::RwaVault as usize] * schedule.rwa_vault_fee.0 as i128,
            YEAR as i128 * RATE_ONE,
        )
    }

    /// Net protocol revenue under the schedule: net trading fees and every other stream.
    pub fn net_revenue(&self, schedule: &Schedule) -> i64 {
        self.net_trading()
            + self.daily_fee
            + self.funding_cut
            + self.liquidation_cut
            + self.agent_fees
            + self.rwa_vault_fees(schedule)
            + self.risk_vault_share
    }

    /// What the treasury received on chain: its part of the trade fee, and the protocol's
    /// share of the risk vault's depositors' gains.
    pub fn collected_revenue(&self) -> i64 {
        self.to_treasury + self.risk_vault_share
    }
}

/// One market and tenor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarketBook {
    pub open_long: i64,
    pub open_short: i64,
    pub open_by_source: [i64; 4],
    /// What one daily move of one lot is worth, as last read.
    pub move_value: Option<i64>,
    pub tallies: [Tally; 3],
    last_time: i64,
}

/// One partner's sums over a month.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Statement {
    pub volume: i64,
    pub gross_fees: i64,
    pub revenue_share: i64,
    pub fees_waived: i64,
    pub collected: i64,
    /// By account: its volume and its gross fees.
    pub accounts: BTreeMap<[u8; 32], (i64, i64)>,
}

/// A position's holder: a trader's address, or the ring's members together on one side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Holder {
    Trader([u8; 32]),
    RingLong,
    RingShort,
}

#[derive(Debug, Clone, Default)]
pub struct Books {
    pub markets: BTreeMap<Id, MarketBook>,
    pub total: [Tally; 3],
    /// Open positions by market, then by holder and maker: signed lots.
    pub positions: BTreeMap<Id, BTreeMap<(Holder, [u8; 32]), i64>>,
    /// Each partner's statements by month (`YYYY-MM`), in the order of the partners file.
    pub statements: Vec<BTreeMap<String, Statement>>,
    /// Each partner's tier now, by its routed volume over the schedule's window.
    pub partner_tiers: Vec<usize>,
    /// When the first record and the last happened.
    pub first: Option<i64>,
    pub last: Option<i64>,
}

/// Volume over the schedule's window of days, for one account.
#[derive(Debug, Default)]
struct Trailing {
    fills: VecDeque<(i64, i64)>,
    sum: i64,
}

impl Trailing {
    /// The volume in the window that ends at `time`.
    fn at(&mut self, time: i64, window: i64) -> i64 {
        while self
            .fills
            .front()
            .is_some_and(|(then, _)| *then <= time - window)
        {
            let (_, volume) = self.fills.pop_front().expect("a first");
            self.sum -= volume;
        }
        self.sum
    }

    fn push(&mut self, time: i64, volume: i64) {
        self.fills.push_back((time, volume));
        self.sum += volume;
    }
}

/// Which of the three periods a time is in.
fn periods_of(time: i64, now: i64, window: i64) -> [bool; 3] {
    [true, time > now - DAY, time > now - window]
}

/// How much of `from..to` lies in each period, in seconds.
fn overlap(from: i64, to: i64, now: i64, window: i64) -> [i64; 3] {
    let to = to.min(now);
    let within = |start: i64| (to - from.max(start)).max(0);
    [within(i64::MIN), within(now - DAY), within(now - window)]
}

impl MarketBook {
    /// Add the open interest held from the last record to `time` to each period's sum.
    fn advance(&mut self, time: i64, inputs: &Inputs) {
        let window = inputs.schedule.run_rate_days * DAY;
        if let Some(move_value) = self.move_value {
            if time > self.last_time && self.open_by_source.iter().any(|lots| *lots != 0) {
                let seconds = overlap(self.last_time, time, inputs.now, window);
                for (at, lots) in self.open_by_source.iter().enumerate() {
                    let notional = inputs.schedule.notional(*lots, move_value) as i128;
                    for (period, seconds) in seconds.iter().enumerate() {
                        let held = notional * *seconds as i128;
                        self.tallies[period].oi_seconds += held;
                        self.tallies[period].oi_seconds_by_source[at] += held;
                    }
                }
            }
        }
        self.last_time = self.last_time.max(time);
    }

    fn open(&self) -> i64 {
        self.open_long + self.open_short
    }
}

/// Change one holder's position by `change` lots, and the market's open interest with it.
fn hold(
    book: &mut MarketBook,
    positions: &mut BTreeMap<(Holder, [u8; 32]), i64>,
    holder: Holder,
    maker: [u8; 32],
    source: Source,
    change: i64,
) {
    let held = positions.entry((holder, maker)).or_insert(0);
    let before = *held;
    let after = before.saturating_add(change);
    *held = after;
    if after == 0 {
        positions.remove(&(holder, maker));
    }
    book.open_long += after.max(0) - before.max(0);
    book.open_short += (-after).max(0) - (-before).max(0);
    book.open_by_source[source as usize] += after.abs() - before.abs();
}

/// The holder a record without a trader's address moves: the ring's members on the side the
/// record names.
fn ring_side(long: bool) -> Holder {
    if long {
        Holder::RingLong
    } else {
        Holder::RingShort
    }
}

/// Play the records and add everything up.
pub fn books(inputs: &Inputs) -> Books {
    let schedule = inputs.schedule;
    let partners = inputs.partners;
    let window = schedule.run_rate_days * DAY;
    let tier_window = schedule.tier_window_days * DAY;
    let mut out = Books {
        statements: vec![BTreeMap::new(); partners.partners.len()],
        ..Books::default()
    };
    let mut traded: BTreeMap<[u8; 32], Trailing> = BTreeMap::new();
    let mut made: BTreeMap<[u8; 32], Trailing> = BTreeMap::new();
    let mut routed: Vec<Trailing> = partners
        .partners
        .iter()
        .map(|_| Trailing::default())
        .collect();

    for event in inputs.events {
        out.first = Some(out.first.map_or(event.time, |first| first.min(event.time)));
        out.last = Some(out.last.map_or(event.time, |last| last.max(event.time)));
        let within = periods_of(event.time, inputs.now, window);
        let mut delta = Tally::default();
        let Some(id) = event.id else {
            match event.what {
                What::TreasuryWithdrawn { amount } => delta.treasury_withdrawn = amount,
                What::InsurancePaid { amount } => delta.insurance_paid_in = amount,
                What::VaultBought { amount, .. } => {
                    delta.vault_deposits = 1;
                    delta.vault_deposited = amount;
                }
                What::VaultSold {
                    to_depositor,
                    to_treasury,
                    ..
                } => {
                    delta.vault_withdrawals = 1;
                    delta.vault_withdrawn = to_depositor + to_treasury;
                    delta.risk_vault_share = to_treasury;
                }
                _ => {}
            }
            for (period, inside) in within.iter().enumerate() {
                if *inside {
                    out.total[period].add(&delta);
                }
            }
            continue;
        };
        let book = out.markets.entry(id).or_default();
        book.advance(event.time, inputs);
        if event.move_value.is_some() {
            book.move_value = event.move_value;
        }
        let positions = out.positions.entry(id).or_default();
        let notional = |lots: i64| event.move_value.map(|value| schedule.notional(lots, value));
        match &event.what {
            What::Fill {
                maker,
                trader,
                lots,
                fee,
                to_treasury,
                closes,
                ..
            } => {
                let source = source_of(schedule, partners, trader.as_ref());
                let partner = trader.as_ref().and_then(|trader| partners.of(trader));
                let volume = notional(*lots).unwrap_or(0);
                delta.trades = 1;
                delta.volume_lots = lots.abs();
                delta.volume = volume;
                delta.volume_by_source[source as usize] = volume;
                if event.move_value.is_none() {
                    delta.unvalued_lots = lots.abs();
                }
                // the tiers, from the volume of the window before this trade
                let taker_tier = trader.map_or(0, |trader| {
                    schedule.tier_of(
                        traded
                            .entry(trader.to_bytes())
                            .or_default()
                            .at(event.time, tier_window),
                    )
                });
                let maker_tier = schedule.tier_of(
                    made.entry(maker.to_bytes())
                        .or_default()
                        .at(event.time, tier_window),
                );
                let partner_tier =
                    partner.map(|at| schedule.tier_of(routed[at].at(event.time, tier_window)));
                delta.taker_fees = at_rate(volume, schedule.tiers[taker_tier].taker);
                delta.maker_fees = at_rate(volume, schedule.maker_rate(maker, maker_tier));
                if schedule.seeded.has(maker) {
                    delta.rebates = at_rate(volume, schedule.rebate_at(event.time, maker_tier));
                }
                if let (Some(at), Some(tier)) = (partner, partner_tier) {
                    let record = &partners.partners[at];
                    if record
                        .fee_holiday_until
                        .is_some_and(|until| event.time < until)
                    {
                        delta.holidays = delta.taker_fees;
                    }
                    delta.partner_share = share_of(
                        delta.taker_fees - delta.holidays,
                        schedule.partner_share(record.share, tier),
                    );
                    let (_, month) = month_start(event.time);
                    let statement = out.statements[at].entry(month).or_default();
                    statement.volume += volume;
                    statement.gross_fees += delta.taker_fees;
                    statement.revenue_share += delta.partner_share;
                    statement.fees_waived += delta.holidays;
                    statement.collected += fee;
                    if let Some(trader) = trader {
                        let account = statement.accounts.entry(trader.to_bytes()).or_default();
                        account.0 += volume;
                        account.1 += delta.taker_fees;
                    }
                    routed[at].push(event.time, volume);
                }
                if source == Source::Agent {
                    delta.agent_fees = at_rate(volume, schedule.agent_fee.0);
                }
                if let Some(trader) = trader {
                    traded
                        .entry(trader.to_bytes())
                        .or_default()
                        .push(event.time, volume);
                }
                made.entry(maker.to_bytes())
                    .or_default()
                    .push(event.time, volume);
                delta.collected = *fee;
                match to_treasury {
                    Some(part) => {
                        delta.to_treasury = *part;
                        delta.to_fund = fee - part;
                    }
                    None => delta.split_unknown = *fee,
                }
                match trader {
                    Some(trader) => hold(
                        book,
                        positions,
                        Holder::Trader(trader.to_bytes()),
                        maker.to_bytes(),
                        source,
                        *lots,
                    ),
                    // a member's trade opens a position on its side, or closes one on the other
                    None => {
                        let (long, change) = if *closes {
                            (*lots < 0, -lots.abs())
                        } else {
                            (*lots > 0, lots.abs())
                        };
                        let change = if long { change } else { -change };
                        hold(
                            book,
                            positions,
                            ring_side(long),
                            maker.to_bytes(),
                            source,
                            change,
                        );
                    }
                }
            }
            What::Liquidated {
                maker,
                trader,
                closed,
                to_keeper,
                to_insurance,
                from_insurance,
                maker_bears,
                ..
            } => {
                let source = source_of(schedule, partners, trader.as_ref());
                delta.liquidations = 1;
                delta.liquidation_volume = notional(*closed).unwrap_or(0);
                delta.penalties = to_keeper + to_insurance;
                delta.to_keepers = *to_keeper;
                delta.penalties_to_fund = *to_insurance;
                delta.fund_paid = *from_insurance;
                delta.maker_bore = *maker_bears;
                delta.liquidation_cut = share_of(delta.penalties, schedule.liquidation_cut);
                let holder = trader.map_or(ring_side(*closed > 0), |trader| {
                    Holder::Trader(trader.to_bytes())
                });
                hold(book, positions, holder, maker.to_bytes(), source, -closed);
            }
            What::Reduced {
                maker,
                trader,
                closed,
                from_insurance,
                unpaid,
                ..
            } => {
                let source = source_of(schedule, partners, trader.as_ref());
                delta.reductions = 1;
                delta.reduction_volume = notional(*closed).unwrap_or(0);
                delta.fund_paid = *from_insurance;
                delta.unpaid = *unpaid;
                let holder = trader.map_or(ring_side(*closed > 0), |trader| {
                    Holder::Trader(trader.to_bytes())
                });
                hold(book, positions, holder, maker.to_bytes(), source, -closed);
            }
            What::Funding { delta: rate, .. } => {
                if let Some(point_value) = inputs.point_values.get(&id) {
                    for lots in positions.values() {
                        // what this position pays its maker's pool: negative is paid to it
                        let paid = nearest(
                            *lots as i128 * *rate as i128 * *point_value as i128,
                            VALUE_ONE,
                        );
                        delta.funding_accrued += paid.abs();
                        if paid > 0 {
                            delta.funding_from_traders += paid;
                        } else {
                            delta.funding_to_traders -= paid;
                        }
                    }
                    delta.funding_cut = share_of(delta.funding_accrued, schedule.funding_cut);
                }
                // the daily fee: every open lot, long or short, at the rate on its notional
                for lots in positions.values() {
                    if let Some(notional) = notional(*lots) {
                        delta.daily_fee += at_rate(notional, schedule.daily_fee);
                    }
                }
            }
            // these name no market, and are added up above
            What::TreasuryWithdrawn { .. }
            | What::InsurancePaid { .. }
            | What::VaultBought { .. }
            | What::VaultSold { .. } => {}
        }
        if positions.is_empty() {
            out.positions.remove(&id);
        }
        for (period, inside) in within.iter().enumerate() {
            if *inside {
                book.tallies[period].add(&delta);
            }
        }
    }

    // open interest runs on to now, at what a daily move is worth now
    for (id, book) in out.markets.iter_mut() {
        book.advance(inputs.now, inputs);
        if let Some(value) = inputs.moves.get(id) {
            book.move_value = Some(*value);
        }
        for period in 0..3 {
            let tally = book.tallies[period].clone();
            out.total[period].add(&tally);
        }
    }
    out.partner_tiers = routed
        .iter_mut()
        .map(|trailing| schedule.tier_of(trailing.at(inputs.now, tier_window)))
        .collect();
    out
}

impl Books {
    /// Open lots by market, long and short added: what the ledger's records leave open.
    pub fn open_lots(&self) -> BTreeMap<Id, i64> {
        self.markets
            .iter()
            .filter(|(_, book)| book.open() != 0)
            .map(|(id, book)| (*id, book.open()))
            .collect()
    }

    /// How long each period has records for, in seconds: from the first record or the
    /// period's start, whichever is later, to now.
    pub fn measured(&self, inputs: &Inputs) -> [i64; 3] {
        let Some(first) = self.first else {
            return [0; 3];
        };
        let whole = (inputs.now - first).max(0);
        [
            whole,
            whole.min(DAY),
            whole.min(inputs.schedule.run_rate_days * DAY),
        ]
    }
}

// ─── as JSON ─────────────────────────────────────────────────────────────────

/// A ratio as a number of six decimals, or nothing where there is nothing to divide by.
fn ratio(numerator: i128, denominator: i128, scale: f64) -> Value {
    if denominator == 0 {
        return Value::Null;
    }
    let value = numerator as f64 / denominator as f64 * scale;
    json!((value * 1e6).round() / 1e6)
}

fn by_source(values: &[i64; 4]) -> Value {
    let mut out = serde_json::Map::new();
    for source in Source::ALL {
        out.insert(source.name().into(), json!(values[source as usize]));
    }
    Value::Object(out)
}

/// The value of a number of lots at a market's daily move now.
fn open_json(book: &MarketBook, schedule: &Schedule) -> Value {
    let value = |lots: i64| -> Value {
        match book.move_value {
            Some(move_value) => json!(schedule.notional(lots, move_value)),
            None => Value::Null,
        }
    };
    let mut sources = serde_json::Map::new();
    for source in Source::ALL {
        let lots = book.open_by_source[source as usize];
        sources.insert(
            source.name().into(),
            json!({"lots": lots, "notional": value(lots)}),
        );
    }
    json!({
        "lots": book.open(),
        "long_lots": book.open_long,
        "short_lots": book.open_short,
        "notional": value(book.open()),
        "by_source": sources,
    })
}

/// One period's figures, each under the kind of figure it is.
pub fn tally_json(tally: &Tally, seconds: i64, schedule: &Schedule) -> Value {
    let gross = tally.gross();
    let net = tally.net_trading();
    let vault = tally.rwa_vault_fees(schedule);
    let revenue = tally.net_revenue(schedule);
    let volume = tally.volume as i128;
    json!({
        "seconds_measured": seconds,
        "volume": {
            "trades": tally.trades,
            "lots": tally.volume_lots,
            "notional": tally.volume,
            "by_source": by_source(&tally.volume_by_source),
            "lots_with_no_notional": tally.unvalued_lots,
            "liquidations": tally.liquidations,
            "liquidation_notional": tally.liquidation_volume,
            "pool_reductions": tally.reductions,
            "pool_reduction_notional": tally.reduction_volume,
        },
        "open_interest_average": {
            "notional": if seconds > 0 { json!(nearest(tally.oi_seconds, seconds as i128)) } else { Value::Null },
            "by_source": if seconds > 0 {
                let averages = tally.oi_seconds_by_source.map(|held| nearest(held, seconds as i128));
                by_source(&averages)
            } else { Value::Null },
        },
        "computed": {
            "gross_fees": gross,
            "taker_fees": tally.taker_fees,
            "maker_fees": tally.maker_fees,
            "maker_rebates": tally.rebates,
            "partner_share": tally.partner_share,
            "fee_holidays": tally.holidays,
            "net_trading_fees": net,
            "daily_fee": tally.daily_fee,
            "funding_cut": tally.funding_cut,
            "liquidation_cut": tally.liquidation_cut,
            "agent_fees": tally.agent_fees,
            "rwa_vault_fees": vault,
            "risk_vault_share": tally.risk_vault_share,
            "data_feed": 0,
            "net_protocol_revenue": revenue,
            "fees_not_charged_on_chain": gross - tally.holidays - tally.collected,
        },
        "collected": {
            "taker_fees": tally.collected,
            "to_treasury": tally.to_treasury,
            "to_insurance_fund": tally.to_fund,
            "split_not_known": tally.split_unknown,
            "penalties_to_insurance_fund": tally.penalties_to_fund,
            "penalties_to_keepers": tally.to_keepers,
            "daily_fee": tally.daily_fee_collected,
            "risk_vault_share": tally.risk_vault_share,
            "net_protocol_revenue": tally.collected_revenue(),
        },
        "measured": {
            "funding_accrued": tally.funding_accrued,
            "funding_from_traders": tally.funding_from_traders,
            "funding_to_traders": tally.funding_to_traders,
            "liquidation_penalties": tally.penalties,
            "insurance_fund_paid_out": tally.fund_paid,
            "makers_bore": tally.maker_bore,
            "left_unpaid": tally.unpaid,
            "treasury_withdrawn": tally.treasury_withdrawn,
            "insurance_fund_paid_in": tally.insurance_paid_in,
        },
        "rates": {
            "turnover_daily": ratio(volume * DAY as i128, tally.oi_seconds, 1.0),
            "gross_fee_bps": ratio(gross as i128, volume, 1e4),
            "net_take_rate_bps": ratio(net as i128, volume, 1e4),
            "collected_fee_bps": ratio(tally.collected as i128, volume, 1e4),
            "funding_a_year": ratio(tally.funding_accrued as i128 * YEAR as i128, tally.oi_seconds, 1.0),
        },
        "waterfall": [
            {"key": "gross_fees", "amount": gross, "step": "start", "basis": "computed"},
            {"key": "maker_rebates", "amount": -tally.rebates, "step": "deduction", "basis": "computed"},
            {"key": "partner_share", "amount": -tally.partner_share, "step": "deduction", "basis": "computed"},
            {"key": "fee_holidays", "amount": -tally.holidays, "step": "deduction", "basis": "computed"},
            {"key": "net_trading_fees", "amount": net, "step": "subtotal", "basis": "computed"},
            {"key": "daily_fee", "amount": tally.daily_fee, "step": "addition", "basis": "computed"},
            {"key": "funding_cut", "amount": tally.funding_cut, "step": "addition", "basis": "computed"},
            {"key": "liquidation_cut", "amount": tally.liquidation_cut, "step": "addition", "basis": "computed"},
            {"key": "agent_fees", "amount": tally.agent_fees, "step": "addition", "basis": "computed"},
            {"key": "rwa_vault_fees", "amount": vault, "step": "addition", "basis": "computed"},
            {"key": "risk_vault_share", "amount": tally.risk_vault_share, "step": "addition", "basis": "collected"},
            {"key": "data_feed", "amount": 0, "step": "addition", "basis": "computed"},
            {"key": "net_protocol_revenue", "amount": revenue, "step": "total", "basis": "computed"},
        ],
    })
}

fn periods_json(tallies: &[Tally; 3], seconds: &[i64; 3], schedule: &Schedule) -> Value {
    let mut out = serde_json::Map::new();
    for (at, name) in PERIODS.iter().enumerate() {
        out.insert(
            (*name).into(),
            tally_json(&tallies[at], seconds[at], schedule),
        );
    }
    Value::Object(out)
}

/// An amount over a period as an amount a year, or nothing with nothing measured.
fn a_year(amount: i64, seconds: i64) -> Value {
    if seconds <= 0 {
        return Value::Null;
    }
    json!(nearest(amount as i128 * YEAR as i128, seconds as i128))
}

/// What the page says of the two kinds of figure.
pub const BASIS: &str = "collected: moved on chain by the perps program, which charges a taker \
fee as an amount per lot and splits it between the treasury and the insurance fund, and pays \
the treasury the protocol's share of a risk vault depositor's gain. computed: \
what the fee schedule gives for the same trades. Nothing computed is charged or paid on chain. \
Rebates are owed to makers and revenue share to partners.";

pub const NOTICE: &str =
    "A test on Solana devnet. The tokens are test tokens and are worth nothing.";

/// What the reports say of notional.
pub fn notional_words(schedule: &Schedule) -> String {
    format!(
        "A weather index has no price to multiply a size by: it can be near zero or below it. \
         So the notional of a lot is {} of its market's daily moves, at the market's point \
         value, so one daily move is 1% of notional. This definition was decided on 25 \
         November 2026. The daily move is the price file's. Volume and open interest are in \
         this notional, and a fee in basis points is a share of it.",
        schedule.notional_moves as f64 / 1_000.0
    )
}

/// What the ledger knows of the chain beside its records, for the summary.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OnChain {
    pub network: String,
    pub program: String,
    /// What the treasury and the insurance fund hold, as last read.
    pub treasury: Option<i64>,
    pub insurance: Option<i64>,
    /// The fund's target and its shares of the fee, in thousandths, as last read.
    pub fund: Option<(i64, i64, i64)>,
    /// The newest slot the ledger has read to.
    pub slot: u64,
    /// Whether the positions the records leave open are the ones the program holds, as last
    /// compared, and what differed.
    pub compared: Option<(bool, Vec<String>)>,
    pub warnings: Vec<String>,
    /// Each maker's risk vault as last read: its shares, its pool and the pool's value at the
    /// marks. An empty list where no maker has opened one.
    pub risk_vaults: Value,
    pub risk_vaults_as_of: Option<i64>,
}

/// `summary.json`: the totals, the waterfall, the streams, and what was measured.
pub fn summary(books: &Books, inputs: &Inputs, chain: &OnChain) -> Value {
    let schedule = inputs.schedule;
    let seconds = books.measured(inputs);
    let mut open = MarketBook::default();
    let mut notional_now: i64 = 0;
    let mut by_source_now = [0i64; 4];
    let mut unvalued_open: i64 = 0;
    for book in books.markets.values() {
        open.open_long += book.open_long;
        open.open_short += book.open_short;
        for (at, lots) in book.open_by_source.iter().enumerate() {
            open.open_by_source[at] += lots;
            match book.move_value {
                Some(value) => by_source_now[at] += schedule.notional(*lots, value),
                None => unvalued_open += lots,
            }
        }
        if let Some(value) = book.move_value {
            notional_now += schedule.notional(book.open(), value);
        }
    }
    let mut sources = serde_json::Map::new();
    for source in Source::ALL {
        sources.insert(
            source.name().into(),
            json!({"lots": open.open_by_source[source as usize],
                   "notional": by_source_now[source as usize]}),
        );
    }
    let window = &books.total[WINDOW];
    let window_seconds = seconds[WINDOW];
    let rates = tally_json(window, window_seconds, schedule)["rates"].clone();
    json!({
        "as_of": stamp(inputs.now),
        "as_of_unix": inputs.now,
        "notice": NOTICE,
        "network": chain.network,
        "program": chain.program,
        "unit": "Money is in millionths of a test USDC and sizes in thousandths of a lot.",
        "basis": BASIS,
        "notional": {
            "daily_moves": schedule.notional_moves as f64 / 1_000.0,
            "definition": notional_words(schedule),
        },
        "history": {
            "records": inputs.events.len(),
            "first": books.first.map(stamp),
            "last": books.last.map(stamp),
            "slot": chain.slot,
            "positions_agree_with_chain": chain.compared.as_ref().map(|(agree, _)| *agree),
            "differences": chain.compared.as_ref().map(|(_, list)| list.clone()).unwrap_or_default(),
        },
        "open_interest": {
            "lots": open.open(),
            "long_lots": open.open_long,
            "short_lots": open.open_short,
            "notional": notional_now,
            "by_source": sources,
            "lots_with_no_notional": unvalued_open,
            "markets_open": books.markets.values().filter(|book| book.open() != 0).count(),
        },
        "periods": periods_json(&books.total, &seconds, schedule),
        "window_days": schedule.run_rate_days,
        "run_rate": {
            "days_measured": (window_seconds as f64 / DAY as f64 * 1e4).round() / 1e4,
            "computed_a_year": a_year(window.net_revenue(schedule), window_seconds),
            "collected_a_year": a_year(window.collected_revenue(), window_seconds),
        },
        "net_protocol_revenue": {
            "computed_to_date": books.total[TO_DATE].net_revenue(schedule),
            "collected_to_date": books.total[TO_DATE].collected_revenue(),
        },
        // what the scenario tool starts from: each is measured over the window, or is nothing
        "measured": {
            "open_interest": if inputs.events.is_empty() { Value::Null } else { json!(notional_now) },
            "turnover_daily": rates["turnover_daily"],
            "net_fee_rate_bps": rates["net_take_rate_bps"],
            "funding_a_year": rates["funding_a_year"],
            "protocol_funding_cut": schedule.funding_cut as f64 / SHARE_ONE as f64,
            "daily_fee_bps_a_day": schedule.daily_fee as f64 / RATE_ONE as f64 * 1e4,
            "from_schedule": ["protocol_funding_cut", "daily_fee_bps_a_day"],
            "over_days": (window_seconds as f64 / DAY as f64 * 1e4).round() / 1e4,
        },
        "on_chain": {
            "treasury": chain.treasury,
            "treasury_withdrawn": books.total[TO_DATE].treasury_withdrawn,
            "insurance_fund": chain.insurance,
            "insurance_fund_target": chain.fund.map(|fund| fund.0),
            "insurance_fund_share_of_fee": chain.fund.map(|fund| fund.1 as f64 / 1_000.0),
            "insurance_fund_share_above_target": chain.fund.map(|fund| fund.2 as f64 / 1_000.0),
        },
        "streams_not_built": ["agent_fees", "rwa_vault_fees", "data_feed"],
        "risk_vault": {
            "as_of": chain.risk_vaults_as_of.map(stamp),
            "vaults": chain.risk_vaults,
            "deposits": books.total[TO_DATE].vault_deposits,
            "deposited": books.total[TO_DATE].vault_deposited,
            "withdrawals": books.total[TO_DATE].vault_withdrawals,
            "withdrawn": books.total[TO_DATE].vault_withdrawn,
            "protocol_share_of_gains": books.total[TO_DATE].risk_vault_share,
            "note": "A maker's pool opened to depositors. A deposit and a withdrawal are not \
                     trades: they are not volume or open interest. On a withdrawal the \
                     depositor keeps their tier's share of a gain and the rest is paid into \
                     the treasury, which is the protocol's collected revenue, with no partner \
                     share.",
        },
        "daily_fee": {
            "bps_a_day": schedule.daily_fee as f64 / RATE_ONE as f64 * 1e4,
            "charged_on_chain": schedule.daily_fee_charged,
        },
        "founding": {
            "places": schedule.founding_places,
            "months": schedule.founding_months,
            "taken": inputs.partners.partners.iter()
                .filter(|partner| partner.fee_holiday_until.is_some_and(|until| until > inputs.now))
                .count(),
        },
        "schedule": shown(schedule),
        "warnings": chain.warnings,
    })
}

/// `markets.json`: one row for each market and tenor that has traded or is open.
pub fn markets(books: &Books, inputs: &Inputs, registry: &Registry) -> Value {
    let seconds = books.measured(inputs);
    let rows: Vec<Value> = books
        .markets
        .iter()
        .map(|(id, book)| {
            let key = registry.key(*id);
            json!({
                "market": key.as_ref().map(|key| key.market.clone()),
                "tenor": key.as_ref().map(|key| key.tenor.clone()),
                "number": id.0,
                "days": id.1,
                "move_value": book.move_value,
                "point_value": inputs.point_values.get(id),
                "open_interest": open_json(book, inputs.schedule),
                "periods": periods_json(&book.tallies, &seconds, inputs.schedule),
            })
        })
        .collect();
    json!({
        "as_of": stamp(inputs.now),
        "notice": NOTICE,
        "unit": "Money is in millionths of a test USDC and sizes in thousandths of a lot.",
        "rows": rows,
    })
}

/// One partner's statement for a period: the brief's keys first, then what else a partner
/// needs to read it.
fn statement_json(
    books: &Books,
    inputs: &Inputs,
    at: usize,
    from: i64,
    to: i64,
    statement: &Statement,
) -> Value {
    let partner = &inputs.partners.partners[at];
    let tier = books.partner_tiers.get(at).copied().unwrap_or(0);
    let accounts: Vec<Value> = partner
        .accounts
        .iter()
        .map(|account| {
            let (volume, gross) = statement
                .accounts
                .get(&account.to_bytes())
                .copied()
                .unwrap_or((0, 0));
            json!({"account": account.to_string(), "volume": volume, "gross_fees": gross})
        })
        .collect();
    json!({
        "partner": partner.id,
        "kind": partner.kind,
        "period": {"from": stamp(from), "to": stamp(to)},
        "tier": tier,
        "share_rate": inputs.schedule.partner_share(partner.share, tier) as f64 / SHARE_ONE as f64,
        "volume": statement.volume,
        "gross_fees": statement.gross_fees,
        "revenue_share": statement.revenue_share,
        "accounts": accounts,
        "fees_waived": statement.fees_waived,
        "fees_collected_on_chain": statement.collected,
        "fee_holiday_until": partner.holiday_as_written,
        "basis": "computed",
        "note": "gross_fees and revenue_share are computed from the fee schedule and owed. \
                 Nothing of them is paid on chain. This is a test on Solana devnet and the \
                 tokens are worth nothing.",
        "as_of": stamp(inputs.now),
    })
}

/// The first second of the month after the one that starts at `start`.
fn next_month(start: i64) -> i64 {
    month_start(start + 32 * DAY).0
}

/// Each partner's files, by their path under the partners' folder: `<id>.json` for this month
/// to date, and `<id>/<YYYY-MM>.json` for each month that had flow.
pub fn partner_files(books: &Books, inputs: &Inputs) -> Vec<(String, Value)> {
    let (this_start, this_month) = month_start(inputs.now);
    let mut out = Vec::new();
    for (at, partner) in inputs.partners.partners.iter().enumerate() {
        let months = &books.statements[at];
        let none = Statement::default();
        let current = months.get(&this_month).unwrap_or(&none);
        out.push((
            format!("{}.json", partner.id),
            statement_json(books, inputs, at, this_start, inputs.now, current),
        ));
        for (month, statement) in months {
            let start = crate::numbers::day_of(&format!("{month}-01")).expect("a month") * DAY;
            let end = next_month(start).min(inputs.now);
            out.push((
                format!("{}/{month}.json", partner.id),
                statement_json(books, inputs, at, start, end, statement),
            ));
        }
    }
    out
}

/// The address a holder of a position has, for a line about it.
pub fn holder_words(holder: &Holder) -> String {
    match holder {
        Holder::Trader(bytes) => Address::new_from_array(*bytes).to_string(),
        Holder::RingLong => "the ring's longs".into(),
        Holder::RingShort => "the ring's shorts".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::schedule::Partners;
    use crate::numbers::{day_of, USDC};

    const HOUR: i64 = 3_600;
    const MARKET: Id = (5, 7);

    fn key(byte: u8) -> Address {
        Address::new_from_array([byte; 32])
    }

    fn schedule() -> Schedule {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../deploy/perps/fee-schedule.json");
        Schedule::load(&path).unwrap()
    }

    /// A broker whose account is 6, and a founding partner whose account is 7 and whose flow
    /// pays the protocol no fee until May.
    fn partners() -> Partners {
        Partners::from_json(&json!({"partners": [
            {"id": "example-broker", "kind": "introducing_broker", "share": 0.25,
             "fee_holiday_until": null, "accounts": [key(6).to_string()]},
            {"id": "example-founder", "kind": "software", "share": 0.3,
             "fee_holiday_until": "2027-05-24", "accounts": [key(7).to_string()]},
        ]}))
        .unwrap()
    }

    /// Midday on 28 November 2026.
    fn now() -> i64 {
        day_of("2026-11-28").unwrap() * DAY + 12 * HOUR
    }

    fn event(n: u64, time: i64, what: What) -> Event {
        Event {
            signature: format!("sig{n}"),
            slot: 1_000 + n,
            time,
            n: 0,
            id: Some(MARKET),
            // one daily move of one lot is worth 10
            move_value: Some(10 * USDC),
            what,
        }
    }

    fn fill(n: u64, time: i64, trader: u8, lots: i64, fee: i64, to_treasury: Option<i64>) -> Event {
        event(
            n,
            time,
            What::Fill {
                maker: key(4),
                trader: Some(key(trader)),
                lots,
                price: 20_000_000,
                fee,
                to_treasury,
                closes: false,
            },
        )
    }

    /// A direct trader buys two lots, a broker's account one and a founder's one. The window
    /// rolls and longs are paid a quarter of a unit. The direct trader is liquidated in part
    /// and closes the rest.
    fn story() -> Vec<Event> {
        let t = now();
        let mut events = vec![
            fill(1, t - 3 * DAY, 9, 2_000, 400_000, Some(360_000)),
            fill(2, t - 2 * DAY, 6, 1_000, 200_000, Some(180_000)),
            fill(3, t - 2 * DAY + HOUR, 7, 1_000, 200_000, Some(180_000)),
            event(
                4,
                t - DAY,
                What::Funding {
                    index: -250_000,
                    day: 20_782,
                    delta: -250_000,
                },
            ),
            event(
                5,
                t - 12 * HOUR,
                What::Liquidated {
                    maker: key(4),
                    trader: Some(key(9)),
                    closed: 1_200,
                    price: 15_800_000,
                    to_keeper: 3_000_000,
                    to_insurance: 3_000_000,
                    from_insurance: 0,
                    maker_bears: 0,
                },
            ),
            fill(6, t - 6 * HOUR, 9, -800, 160_000, None),
        ];
        in_order(&mut events);
        events
    }

    struct Made {
        books: Books,
        summary: Value,
        markets: Value,
        files: Vec<(String, Value)>,
    }

    fn make(events: &[Event], schedule: &Schedule, partners: &Partners) -> Made {
        let point_values = BTreeMap::from([(MARKET, 20 * USDC)]);
        let moves = BTreeMap::from([(MARKET, 10 * USDC)]);
        let inputs = Inputs {
            events,
            schedule,
            partners,
            point_values: &point_values,
            moves: &moves,
            now: now(),
        };
        let made = books(&inputs);
        let registry = Registry::from_json(&json!({
            "markets": {"dallas_tavg": 5}, "tenors": {"1W": 7},
        }))
        .unwrap();
        let chain = OnChain {
            network: "localnet".into(),
            program: key(1).to_string(),
            treasury: Some(720_000),
            insurance: Some(3_080_000),
            fund: Some((1_000 * USDC, 100, 0)),
            slot: 1_006,
            compared: Some((true, Vec::new())),
            warnings: Vec::new(),
            risk_vaults: json!([]),
            risk_vaults_as_of: None,
        };
        Made {
            summary: summary(&made, &inputs, &chain),
            markets: markets(&made, &inputs, &registry),
            files: partner_files(&made, &inputs),
            books: made,
        }
    }

    #[test]
    fn the_schedule_is_applied_to_each_trade_and_every_deduction_is_its_own_line() {
        let (schedule, partners) = (schedule(), partners());
        let made = make(&story(), &schedule, &partners);
        let all = &made.books.total[0];
        // four trades: 2, 1, 1 and 0.8 lots at 1,000 of notional a lot
        assert_eq!((all.trades, all.volume_lots), (4, 4_800));
        assert_eq!(all.volume, 4_800 * USDC);
        // 7 bps of it, and nothing from the house, which is a seeded maker
        assert_eq!((all.taker_fees, all.maker_fees), (3_360_000, 0));
        // the rebate of months 1 to 6: 1 bps of every trade
        assert_eq!(all.rebates, 480_000);
        // a quarter of the fees on the broker's lot, and nothing on the founder's, which paid none
        assert_eq!(all.partner_share, 175_000);
        assert_eq!(all.holidays, 700_000);
        assert_eq!(all.net_trading(), 3_360_000 - 480_000 - 175_000 - 700_000);
        // funding: four lots long were paid a quarter of a unit at a point value of 20
        assert_eq!(all.funding_accrued, 20 * USDC);
        assert_eq!(
            (all.funding_from_traders, all.funding_to_traders),
            (0, 20 * USDC)
        );
        // the cut of funding is a value of the schedule, and is nothing by default
        assert_eq!(all.funding_cut, 0);
        // the daily fee: at the roll four lots were open, 4,000 of notional at half a bp
        assert_eq!(all.daily_fee, 200_000);
        assert_eq!(
            all.daily_fee_collected, 0,
            "the program does not charge it yet"
        );
        // a liquidation: the two halves of its penalty, and a tenth of it computed
        assert_eq!(
            (all.penalties, all.to_keepers, all.penalties_to_fund),
            (6 * USDC, 3 * USDC, 3 * USDC)
        );
        assert_eq!(all.liquidation_cut, 600_000);
        assert_eq!(all.liquidation_volume, 1_200 * USDC);
        assert_eq!(all.net_revenue(&schedule), 2_005_000 + 200_000 + 600_000);
        // with a cut of funding set, it is a tenth of the funding that accrued
        let mut cut = schedule.clone();
        cut.funding_cut = 100_000;
        let made = make(&story(), &cut, &partners);
        assert_eq!(made.books.total[0].funding_cut, 2 * USDC);
        // and a daily fee of nothing is nothing
        cut.daily_fee = 0;
        assert_eq!(make(&story(), &cut, &partners).books.total[0].daily_fee, 0);
        // collected on chain: the fee per lot, and its split where the chain's record gave it
        assert_eq!(all.collected, 960_000);
        assert_eq!(
            (all.to_treasury, all.to_fund, all.split_unknown),
            (720_000, 80_000, 160_000)
        );
        assert_eq!(all.volume_by_source, [2_800 * USDC, 2_000 * USDC, 0, 0]);
    }

    #[test]
    fn open_interest_is_what_the_records_leave_open_by_where_it_came_from() {
        let (schedule, partners) = (schedule(), partners());
        let made = make(&story(), &schedule, &partners);
        let book = &made.books.markets[&MARKET];
        assert_eq!((book.open_long, book.open_short), (2_000, 0));
        assert_eq!(
            book.open_by_source,
            [0, 2_000, 0, 0],
            "the two partners' lots"
        );
        assert_eq!(made.books.open_lots(), BTreeMap::from([(MARKET, 2_000)]));
        let positions = &made.books.positions[&MARKET];
        assert_eq!(positions.len(), 2);
        assert_eq!(positions[&(Holder::Trader([6; 32]), [4; 32])], 1_000);
        let open = &made.summary["open_interest"];
        assert_eq!(open["lots"], 2_000);
        assert_eq!(open["notional"], 2_000 * USDC);
        assert_eq!(open["by_source"]["partner"]["notional"], 2_000 * USDC);
        assert_eq!(open["by_source"]["direct"]["lots"], 0);
        assert_eq!(open["by_source"]["agent"]["notional"], 0);
        assert_eq!(open["by_source"]["rwa_vault"]["notional"], 0);
        assert_eq!(open["markets_open"], 1);
    }

    #[test]
    fn turnover_and_the_take_rate_are_measured_from_the_records() {
        let (schedule, partners) = (schedule(), partners());
        let made = make(&story(), &schedule, &partners);
        let all = &made.books.total[0];
        // notional held, in units times seconds: 2,000 for a day, 3,000 for an hour, 4,000 for
        // 35 hours, 2,800 for six and 2,000 for the last six
        let held: i128 = (2_000 * 24 + 3_000 + 4_000 * 35 + 2_800 * 6 + 2_000 * 6) * HOUR as i128;
        assert_eq!(all.oi_seconds, held * USDC as i128);
        assert_eq!(
            all.oi_seconds_by_source[Source::Partner as usize]
                + all.oi_seconds_by_source[Source::Direct as usize],
            all.oi_seconds
        );
        let period = &made.summary["periods"]["to_date"];
        let turnover = period["rates"]["turnover_daily"].as_f64().unwrap();
        let expected = 4_800.0 * 86_400.0 / held as f64;
        assert!((turnover - expected).abs() < 1e-6, "{turnover} {expected}");
        let take = period["rates"]["net_take_rate_bps"].as_f64().unwrap();
        assert!(
            (take - 2_005_000.0 / 4_800_000_000.0 * 1e4).abs() < 1e-6,
            "{take}"
        );
        assert_eq!(period["rates"]["gross_fee_bps"], 7.0);
        assert_eq!(period["rates"]["collected_fee_bps"], 2.0);
        // funding paid over open interest, a year
        let funding = period["rates"]["funding_a_year"].as_f64().unwrap();
        assert!(
            (funding - 20.0 * YEAR as f64 / held as f64).abs() < 1e-6,
            "{funding}"
        );
        assert_eq!(period["seconds_measured"], 3 * DAY);
        // the last day holds the liquidation and the close, and not the roll a day ago exactly
        let day = &made.books.total[1];
        assert_eq!(
            (day.trades, day.liquidations, day.volume),
            (1, 1, 800 * USDC)
        );
        assert_eq!(day.funding_accrued, 0);
        assert_eq!(
            day.oi_seconds,
            (4_000 * 12 + 2_800 * 6 + 2_000 * 6) as i128 * HOUR as i128 * USDC as i128
        );
        // nothing traded is nothing to divide by
        let none = make(&[], &schedule, &partners);
        assert_eq!(
            none.summary["periods"]["to_date"]["rates"]["turnover_daily"],
            Value::Null
        );
        assert_eq!(none.summary["measured"]["open_interest"], Value::Null);
        assert_eq!(none.summary["run_rate"]["computed_a_year"], Value::Null);
        assert_eq!(none.summary["history"]["records"], 0);
    }

    #[test]
    fn the_summary_says_which_lines_were_collected_and_which_are_computed() {
        let (schedule, partners) = (schedule(), partners());
        let made = make(&story(), &schedule, &partners);
        let period = &made.summary["periods"]["to_date"];
        assert_eq!(period["computed"]["gross_fees"], 3_360_000);
        assert_eq!(period["computed"]["maker_rebates"], 480_000);
        assert_eq!(period["computed"]["partner_share"], 175_000);
        assert_eq!(period["computed"]["fee_holidays"], 700_000);
        assert_eq!(period["computed"]["net_trading_fees"], 2_005_000);
        assert_eq!(period["computed"]["net_protocol_revenue"], 2_805_000);
        assert_eq!(period["computed"]["daily_fee"], 200_000);
        assert_eq!(period["collected"]["daily_fee"], 0);
        assert_eq!(period["computed"]["funding_cut"], 0);
        // what the schedule charges that the program did not: 3.36 less the holiday less 0.96
        assert_eq!(period["computed"]["fees_not_charged_on_chain"], 1_700_000);
        for stream in [
            "agent_fees",
            "rwa_vault_fees",
            "risk_vault_share",
            "data_feed",
        ] {
            assert_eq!(period["computed"][stream], 0, "{stream}");
        }
        assert_eq!(period["collected"]["taker_fees"], 960_000);
        assert_eq!(period["collected"]["to_treasury"], 720_000);
        assert_eq!(period["collected"]["net_protocol_revenue"], 720_000);
        assert_eq!(period["collected"]["penalties_to_insurance_fund"], 3 * USDC);
        // the waterfall adds up: the start and its deductions, then every other stream
        let lines = period["waterfall"].as_array().unwrap();
        let amount = |key: &str| {
            lines.iter().find(|line| line["key"] == key).unwrap()["amount"]
                .as_i64()
                .unwrap()
        };
        let sum = |step: &str| -> i64 {
            lines
                .iter()
                .filter(|line| line["step"] == step)
                .map(|line| line["amount"].as_i64().unwrap())
                .sum()
        };
        assert_eq!(
            amount("gross_fees") + sum("deduction"),
            amount("net_trading_fees")
        );
        assert_eq!(
            amount("net_trading_fees") + sum("addition"),
            amount("net_protocol_revenue")
        );
        // every line is the schedule's but the risk vault's share, which the program pays
        for line in lines {
            let basis = if line["key"] == "risk_vault_share" {
                "collected"
            } else {
                "computed"
            };
            assert_eq!(line["basis"], basis, "{line}");
        }
        // a run-rate: the window's revenue over the three days it has, as a year
        assert_eq!(made.summary["run_rate"]["days_measured"], 3.0);
        assert_eq!(
            made.summary["run_rate"]["computed_a_year"],
            nearest(2_805_000 * 365, 3)
        );
        assert_eq!(
            made.summary["run_rate"]["collected_a_year"],
            720_000 * 365 / 3
        );
        assert_eq!(
            made.summary["net_protocol_revenue"]["collected_to_date"],
            720_000
        );
        assert_eq!(made.summary["measured"]["protocol_funding_cut"], 0.0);
        assert_eq!(made.summary["measured"]["daily_fee_bps_a_day"], 0.5);
        assert_eq!(
            made.summary["daily_fee"],
            json!({"bps_a_day": 0.5, "charged_on_chain": false})
        );
        assert!(made.summary["notional"]["definition"]
            .as_str()
            .unwrap()
            .contains("decided"));
        assert_eq!(made.summary["notice"], NOTICE);
        assert_eq!(made.summary["notional"]["daily_moves"], 100.0);
        assert_eq!(made.summary["founding"]["taken"], 1);
        assert_eq!(made.summary["on_chain"]["insurance_fund_share_of_fee"], 0.1);
        assert_eq!(
            made.summary["schedule"]["file"]["trading"]["blended_gross_bps"],
            7.0
        );
        assert_eq!(made.summary["history"]["positions_agree_with_chain"], true);
        // the market's row carries its name and the same figures
        let rows = made.markets["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0]["market"].as_str(), rows[0]["tenor"].as_str()),
            (Some("dallas_tavg"), Some("1W"))
        );
        assert_eq!(rows[0]["periods"]["to_date"], *period);
        assert_eq!(rows[0]["open_interest"]["notional"], 2_000 * USDC);
    }

    #[test]
    fn each_partner_has_a_statement_for_the_month_with_the_briefs_keys() {
        let (schedule, partners) = (schedule(), partners());
        let made = make(&story(), &schedule, &partners);
        let file = |path: &str| -> &Value {
            &made
                .files
                .iter()
                .find(|(have, _)| have == path)
                .unwrap_or_else(|| panic!("{path}"))
                .1
        };
        let broker = file("example-broker.json");
        assert_eq!(broker["partner"], "example-broker");
        assert_eq!(broker["kind"], "introducing_broker");
        assert_eq!(broker["period"]["from"], "2026-11-01T00:00:00Z");
        assert_eq!(broker["period"]["to"], "2026-11-28T12:00:00Z");
        assert_eq!(broker["tier"], 0);
        assert_eq!(broker["share_rate"], 0.25);
        assert_eq!(broker["volume"], 1_000 * USDC);
        assert_eq!(broker["gross_fees"], 700_000);
        assert_eq!(broker["revenue_share"], 175_000);
        assert_eq!(
            broker["accounts"],
            json!([{"account": key(6).to_string(), "volume": 1_000 * USDC, "gross_fees": 700_000}])
        );
        assert_eq!(broker["fees_collected_on_chain"], 200_000);
        assert_eq!(broker["basis"], "computed");
        // the month's own file is the same month
        assert_eq!(
            file("example-broker/2026-11.json")["revenue_share"],
            175_000
        );
        let founder = file("example-founder.json");
        assert_eq!(
            founder["revenue_share"], 0,
            "a share of fees that were not charged"
        );
        assert_eq!(
            (
                founder["gross_fees"].as_i64(),
                founder["fees_waived"].as_i64()
            ),
            (Some(700_000), Some(700_000))
        );
        assert_eq!(founder["fee_holiday_until"], "2027-05-24");
        assert_eq!(founder["share_rate"], 0.3);
        // a partner with no flow has a statement of nothing, and its accounts are listed
        let quiet = Partners::from_json(&json!({"partners": [
            {"id": "quiet", "kind": "mga", "share": 0.25, "fee_holiday_until": null,
             "accounts": [key(30).to_string()]},
        ]}))
        .unwrap();
        let made = make(&story(), &schedule, &quiet);
        assert_eq!(made.files.len(), 1);
        assert_eq!(made.files[0].1["volume"], 0);
        assert_eq!(made.files[0].1["accounts"][0]["volume"], 0);
        // and with no partner, the same trades are all direct and nothing is shared
        let alone = make(&story(), &schedule, &Partners::default());
        assert_eq!(alone.books.total[0].partner_share, 0);
        assert_eq!(alone.books.total[0].holidays, 0);
        assert_eq!(alone.books.total[0].volume_by_source[0], 4_800 * USDC);
        assert!(alone.files.is_empty());
    }

    #[test]
    fn a_month_ago_is_a_month_of_its_own_in_a_partners_files() {
        let (schedule, partners) = (schedule(), partners());
        let october = day_of("2026-10-30").unwrap() * DAY;
        let mut events = vec![fill(1, october, 6, 3_000, 600_000, Some(540_000))];
        events.extend(story().into_iter().map(|mut event| {
            event.slot += 10;
            event
        }));
        in_order(&mut events);
        let made = make(&events, &schedule, &partners);
        let file =
            |path: &str| -> &Value { &made.files.iter().find(|(have, _)| have == path).unwrap().1 };
        let last = file("example-broker/2026-10.json");
        assert_eq!(last["volume"], 3_000 * USDC);
        assert_eq!(
            last["period"],
            json!({"from": "2026-10-01T00:00:00Z", "to": "2026-11-01T00:00:00Z"})
        );
        assert_eq!(
            file("example-broker.json")["volume"],
            1_000 * USDC,
            "this month only"
        );
    }

    #[test]
    fn the_other_streams_are_there_and_are_nothing_until_their_accounts_exist() {
        let mut schedule = schedule();
        let t = now();
        // a vault's account holds a lot for ten days, and an agent's trades two lots
        schedule.rwa_vaults.push(key(11));
        schedule.agents.push(key(12));
        let mut events = vec![
            fill(1, t - 10 * DAY, 11, 1_000, 200_000, Some(180_000)),
            fill(2, t - 2 * DAY, 12, 2_000, 400_000, Some(360_000)),
        ];
        in_order(&mut events);
        let made = make(&events, &schedule, &Partners::default());
        let all = &made.books.total[0];
        // 50 bps a year on 1,000 held for ten days
        assert_eq!(all.rwa_vault_fees(&schedule), 136_986);
        // 3 bps of the 2,000 the agent routed
        assert_eq!(all.agent_fees, 600_000);
        let period = &made.summary["periods"]["to_date"]["computed"];
        assert_eq!(
            (
                period["rwa_vault_fees"].as_i64(),
                period["agent_fees"].as_i64()
            ),
            (Some(136_986), Some(600_000))
        );
        assert_eq!(all.volume_by_source, [0, 0, 2_000 * USDC, 1_000 * USDC]);
        let open = &made.summary["open_interest"]["by_source"];
        assert_eq!(open["rwa_vault"]["lots"], 1_000);
        assert_eq!(open["agent"]["lots"], 2_000);
        assert_eq!(made.summary["schedule"]["applied"]["agent_fee_bps"], 3.0);
    }

    #[test]
    fn the_rings_members_are_followed_by_side_and_counted_as_direct() {
        let (schedule, partners) = (schedule(), Partners::default());
        let t = now();
        let ring = |n: u64, time: i64, lots: i64, closes: bool| {
            event(
                n,
                time,
                What::Fill {
                    maker: key(4),
                    trader: None,
                    lots,
                    price: 20_000_000,
                    fee: 200_000,
                    to_treasury: Some(180_000),
                    closes,
                },
            )
        };
        // one member opens long, one opens short, the long is liquidated in part and closes
        let mut events = vec![
            ring(1, t - 5 * HOUR, 1_000, false),
            ring(2, t - 4 * HOUR, -2_000, false),
            event(
                3,
                t - 3 * HOUR,
                What::Liquidated {
                    maker: key(4),
                    trader: None,
                    closed: 400,
                    price: 16_000_000,
                    to_keeper: 1_000_000,
                    to_insurance: 1_000_000,
                    from_insurance: 0,
                    maker_bears: 0,
                },
            ),
            ring(4, t - 2 * HOUR, -600, true),
            event(
                5,
                t - HOUR,
                What::Reduced {
                    maker: key(4),
                    trader: None,
                    closed: -500,
                    price: 16_000_000,
                    from_insurance: 0,
                    unpaid: 0,
                },
            ),
        ];
        in_order(&mut events);
        let made = make(&events, &schedule, &partners);
        let book = &made.books.markets[&MARKET];
        assert_eq!((book.open_long, book.open_short), (0, 1_500));
        assert_eq!(book.open_by_source, [1_500, 0, 0, 0]);
        assert_eq!(
            made.books.positions[&MARKET][&(Holder::RingShort, [4; 32])],
            -1_500
        );
        assert_eq!(made.books.total[0].trades, 3);
        assert_eq!(made.books.total[0].reductions, 1);
    }

    /// The page's tests read the two files from a fixture (`site/test`). This is the same
    /// pair made here, from the story above: what the ledger writes and the page reads must
    /// agree. `WRITE_FIXTURES=1` writes it again after a change to either file's shape.
    #[test]
    fn the_files_the_pages_tests_read_are_the_ones_made_here() {
        let (schedule, partners) = (schedule(), partners());
        let made = make(&story(), &schedule, &partners);
        let both = json!({"summary": made.summary, "markets": made.markets});
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../site/test/fixtures/perps-ledger.json");
        if std::env::var_os("WRITE_FIXTURES").is_some() {
            let mut text = serde_json::to_string_pretty(&both).unwrap();
            text.push('\n');
            std::fs::write(&path, text).unwrap();
        }
        let kept: Value = serde_json::from_str(
            &std::fs::read_to_string(&path).expect("site/test/fixtures/perps-ledger.json"),
        )
        .expect("the fixture is JSON");
        assert_eq!(
            kept, both,
            "site/test/fixtures/perps-ledger.json is not what the ledger writes: run this \
             test once with WRITE_FIXTURES=1"
        );
    }

    fn vault(n: u64, time: i64, what: What) -> Event {
        Event {
            id: None,
            move_value: None,
            ..event(n, time, what)
        }
    }

    #[test]
    fn the_risk_vaults_share_of_a_gain_is_collected_revenue_and_its_money_is_not_volume() {
        let (schedule, partners) = (schedule(), partners());
        let t = now();
        let mut events = story();
        // a depositor buys in, and later sells back at a gain: 85% of it theirs, the rest the
        // protocol's. A deposit by a partner's own account is still no partner's flow.
        events.push(vault(
            20,
            t - 2 * DAY,
            What::VaultBought {
                maker: key(4),
                depositor: key(6),
                tier: 0,
                amount: 1_000 * USDC,
                shares: 1_000 * USDC,
                value: 51_000 * USDC,
                total_shares: 51_000 * USDC,
            },
        ));
        events.push(vault(
            21,
            t - HOUR,
            What::VaultSold {
                maker: key(4),
                depositor: key(6),
                tier: 0,
                shares: 1_000 * USDC,
                to_depositor: 1_085 * USDC,
                to_treasury: 15 * USDC,
                value: 50_000 * USDC,
                total_shares: 50_000 * USDC,
            },
        ));
        in_order(&mut events);
        let before = make(&story(), &schedule, &partners);
        let made = make(&events, &schedule, &partners);
        let (all, was) = (&made.books.total[0], &before.books.total[0]);
        assert_eq!(all.risk_vault_share, 15 * USDC);
        assert_eq!((all.vault_deposits, all.vault_deposited), (1, 1_000 * USDC));
        assert_eq!(
            (all.vault_withdrawals, all.vault_withdrawn),
            (1, 1_100 * USDC)
        );
        // nothing of the vault's money is volume, open interest, a fee or a partner's share
        assert_eq!(
            (all.volume, all.trades, all.oi_seconds),
            (was.volume, was.trades, was.oi_seconds)
        );
        assert_eq!(made.books.markets, before.books.markets);
        assert_eq!(all.partner_share, was.partner_share);
        assert_eq!(made.files, before.files, "no partner's statement changes");
        assert_eq!(
            all.net_revenue(&schedule),
            was.net_revenue(&schedule) + 15 * USDC
        );
        assert_eq!(all.collected_revenue(), was.to_treasury + 15 * USDC);
        let period = &made.summary["periods"]["to_date"];
        assert_eq!(period["collected"]["risk_vault_share"], 15 * USDC);
        assert_eq!(period["computed"]["risk_vault_share"], 15 * USDC);
        assert_eq!(
            period["collected"]["net_protocol_revenue"],
            was.to_treasury + 15 * USDC
        );
        assert_eq!(period["computed"]["rwa_vault_fees"], 0, "another product");
        let line = period["waterfall"]
            .as_array()
            .unwrap()
            .iter()
            .find(|line| line["key"] == "risk_vault_share")
            .unwrap();
        assert_eq!(
            (line["amount"].as_i64(), line["basis"].as_str()),
            (Some(15 * USDC), Some("collected"))
        );
        let shown = &made.summary["risk_vault"];
        assert_eq!(shown["protocol_share_of_gains"], 15 * USDC);
        assert_eq!(
            (shown["deposited"].as_i64(), shown["withdrawn"].as_i64()),
            (Some(1_000 * USDC), Some(1_100 * USDC))
        );
        assert!(!made.summary["streams_not_built"]
            .as_array()
            .unwrap()
            .contains(&json!("risk_vault_share")));
        assert_eq!(
            made.summary["net_protocol_revenue"]["collected_to_date"],
            was.to_treasury + 15 * USDC
        );
    }

    #[test]
    fn a_trade_in_a_market_the_price_file_did_not_have_is_counted_in_lots_only() {
        let (schedule, partners) = (schedule(), Partners::default());
        let mut unpriced = fill(1, now() - HOUR, 9, 2_000, 400_000, Some(360_000));
        unpriced.move_value = None;
        unpriced.id = Some((9, 30));
        let made = make(&[unpriced], &schedule, &partners);
        let all = &made.books.total[0];
        assert_eq!(
            (all.volume, all.unvalued_lots, all.collected),
            (0, 2_000, 400_000)
        );
        assert_eq!(
            made.summary["open_interest"]["lots_with_no_notional"],
            2_000
        );
        assert_eq!(
            made.markets["rows"][0]["open_interest"]["notional"],
            Value::Null
        );
        assert_eq!(made.markets["rows"][0]["market"], Value::Null);
    }

    #[test]
    fn a_tier_is_reached_by_the_volume_of_the_window_before_a_trade() {
        let mut schedule = schedule();
        // a top tier that pays less, from a volume of 5,000
        schedule.tiers = vec![
            schedule.tiers[0],
            super::super::schedule::Tier {
                from_volume: 5_000 * USDC,
                taker: 500_000,
                maker: 0,
            },
        ];
        schedule.share_high_from_tier = 1;
        schedule.rebates.clear();
        let partners = partners();
        let t = now();
        let mut events = vec![
            fill(1, t - 40 * DAY, 6, 9_000, 0, None),
            // the window before this one holds nothing: 40 days ago is out of it
            fill(2, t - 3 * DAY, 6, 6_000, 0, None),
            // and this one follows 6,000 of volume: the lower rate, and the top share
            fill(3, t - 2 * DAY, 6, 1_000, 0, None),
        ];
        in_order(&mut events);
        let made = make(&events, &schedule, &partners);
        let all = &made.books.total[0];
        assert_eq!(all.taker_fees, 6_300_000 + 4_200_000 + 500_000);
        assert_eq!(all.partner_share, 1_575_000 + 1_050_000 + 150_000);
        assert_eq!(made.books.partner_tiers, vec![1, 0]);
        let broker = &made
            .files
            .iter()
            .find(|(path, _)| path == "example-broker.json")
            .unwrap()
            .1;
        assert_eq!(
            (broker["tier"].as_i64(), broker["share_rate"].as_f64()),
            (Some(1), Some(0.3))
        );
    }
}
