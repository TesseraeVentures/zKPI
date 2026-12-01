//! The fee schedule and the partners, each a file. The ledger applies the schedule as
//! accounting: the perps program charges an amount per lot that the platform publishes with
//! each market's terms, and nothing here changes that. No rate is a constant in this code.
//!
//! A rate is kept as a whole number, so that the same trades always give the same figures:
//! basis points as billionths, and shares as millionths.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use solana_address::Address;

use crate::numbers::{day_of, USDC};
use crate::Res;

/// A rate in billionths: one basis point is 100,000.
pub type Rate = i64;
/// A share in millionths: a quarter is 250,000.
pub type Share = i64;

pub const RATE_ONE: i128 = 1_000_000_000;
pub const SHARE_ONE: i128 = 1_000_000;
const PER_BPS: f64 = 100_000.0;
pub const DAY: i64 = 86_400;

/// `amount` at `rate`, to the nearest millionth of a test USDC.
pub fn at_rate(amount: i64, rate: Rate) -> i64 {
    nearest(amount as i128 * rate as i128, RATE_ONE)
}

/// `share` of `amount`, to the nearest millionth.
pub fn share_of(amount: i64, share: Share) -> i64 {
    nearest(amount as i128 * share as i128, SHARE_ONE)
}

/// A quotient to the nearest whole number, a half away from zero.
pub fn nearest(numerator: i128, denominator: i128) -> i64 {
    let half = denominator / 2;
    let rounded = if numerator >= 0 {
        (numerator + half) / denominator
    } else {
        (numerator - half) / denominator
    };
    rounded.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

/// One volume tier: the notional volume it starts at, over the schedule's window of days, and
/// what a taker and a maker pay in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tier {
    pub from_volume: i64,
    pub taker: Rate,
    pub maker: Rate,
}

/// A rebate paid to a seeded maker: in these months since the launch, counted from 1, to a
/// maker in this tier or a higher one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rebate {
    pub from_month: i64,
    pub to_month: i64,
    pub rate: Rate,
    pub min_tier: usize,
}

/// Which accounts a rule names: every one, or a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Accounts {
    All,
    Listed(Vec<Address>),
}

impl Accounts {
    pub fn has(&self, account: &Address) -> bool {
        match self {
            Accounts::All => true,
            Accounts::Listed(listed) => listed.contains(account),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Schedule {
    /// The file as it was read, to be shown with the figures made from it.
    pub raw: Value,
    /// The day month 1 starts, in days since 1970 UTC, and as written.
    pub launch_day: i64,
    pub launch: String,
    /// A lot's notional is this many of its market's daily moves, in thousandths.
    pub notional_moves: i64,
    /// The days of volume an account's tier is read from.
    pub tier_window_days: i64,
    /// The days a run-rate is measured over.
    pub run_rate_days: i64,
    /// The blended gross fee the schedule aims at. The measured one is reported beside it.
    pub blended_gross: Rate,
    pub tiers: Vec<Tier>,
    pub seeded: Accounts,
    /// What a seeded maker pays, in place of its tier's maker rate.
    pub seeded_fee: Rate,
    pub rebates: Vec<Rebate>,
    /// A partner's share of the fees on the flow it routed: never under the low, never over
    /// the high, and the high from this tier up.
    pub share_low: Share,
    pub share_high: Share,
    pub share_high_from_tier: usize,
    /// The founding programme: how many partners may hold a fee holiday, and for how long.
    pub founding_places: usize,
    pub founding_months: i64,
    /// The daily fee on open interest: a rate of notional a day, charged at each roll on
    /// every open lot, long or short, with no partner share. And whether the program charges
    /// it yet: until it does, the fee is computed and nothing of it is collected.
    pub daily_fee: Rate,
    pub daily_fee_charged: bool,
    /// The protocol's part of funding paid and of liquidation penalties. No partner shares
    /// in either.
    pub funding_cut: Share,
    pub liquidation_cut: Share,
    /// The fee on volume an agent routed, lowest and highest, and the accounts that are
    /// agents'. The lowest is the one applied.
    pub agent_fee: (Rate, Rate),
    pub agents: Vec<Address>,
    /// A vault's management fee a year on what it holds open, lowest and highest, and the
    /// accounts that are vaults'. The lowest is the one applied.
    pub rwa_vault_fee: (Rate, Rate),
    pub rwa_vaults: Vec<Address>,
}

fn number(value: &Value, name: &str) -> Res<f64> {
    value
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .ok_or(format!(
            "the schedule's `{name}` is not a number, zero or more"
        ))
}

fn bps(value: &Value, name: &str) -> Res<Rate> {
    let rate = number(value, name)?;
    if rate > 10_000.0 {
        return Err(format!("the schedule's `{name}` is more than the whole"));
    }
    Ok((rate * PER_BPS).round() as Rate)
}

fn share(value: &Value, name: &str) -> Res<Share> {
    let part = number(value, name)?;
    if part > 1.0 {
        return Err(format!("the schedule's `{name}` is more than the whole"));
    }
    Ok((part * SHARE_ONE as f64).round() as Share)
}

fn count(value: &Value, name: &str) -> Res<i64> {
    value.as_i64().filter(|n| *n >= 0).ok_or(format!(
        "the schedule's `{name}` is not a whole number, zero or more"
    ))
}

fn addresses(value: &Value, name: &str) -> Res<Vec<Address>> {
    value
        .as_array()
        .ok_or(format!("`{name}` is not a list of addresses"))?
        .iter()
        .map(|item| {
            let text = item
                .as_str()
                .ok_or(format!("`{name}` holds something that is not an address"))?;
            crate::cli::address(text).map_err(|error| format!("`{name}`: {error}"))
        })
        .collect()
}

impl Schedule {
    pub fn from_json(value: &Value) -> Res<Self> {
        let need = |name: &str| -> Res<&Value> {
            value
                .get(name)
                .filter(|found| !found.is_null())
                .ok_or(format!("the schedule has no `{name}`"))
        };
        let inside = |group: &str, name: &str| -> Res<&Value> {
            need(group)?
                .get(name)
                .filter(|found| !found.is_null())
                .ok_or(format!("the schedule's `{group}` has no `{name}`"))
        };
        let launch = need("launch")?
            .as_str()
            .ok_or("the schedule's `launch` is not a date")?
            .to_string();
        let notional_moves = (number(inside("notional", "daily_moves")?, "notional.daily_moves")?
            * 1_000.0)
            .round() as i64;
        if notional_moves <= 0 {
            return Err("the schedule's `notional.daily_moves` is more than zero".into());
        }
        let days = |name: &str| -> Res<i64> {
            let days = count(need(name)?, name)?;
            if days == 0 {
                return Err(format!("the schedule's `{name}` is at least one day"));
            }
            Ok(days)
        };
        let mut tiers = Vec::new();
        for tier in inside("trading", "tiers")?
            .as_array()
            .ok_or("the schedule's `trading.tiers` is not a list")?
        {
            let from = number(&tier["from_volume"], "trading.tiers.from_volume")?;
            tiers.push(Tier {
                from_volume: (from * USDC as f64).round() as i64,
                taker: bps(&tier["taker_bps"], "trading.tiers.taker_bps")?,
                maker: bps(&tier["maker_bps"], "trading.tiers.maker_bps")?,
            });
        }
        if tiers.first().map(|tier| tier.from_volume) != Some(0) {
            return Err("the schedule's first tier starts at a volume of nothing".into());
        }
        if tiers
            .windows(2)
            .any(|pair| pair[1].from_volume <= pair[0].from_volume)
        {
            return Err("the schedule's tiers each start above the one before".into());
        }
        let seeded = match inside("seeded_makers", "accounts")? {
            Value::String(all) if all == "all" => Accounts::All,
            list => Accounts::Listed(addresses(list, "seeded_makers.accounts")?),
        };
        let mut rebates = Vec::new();
        for rebate in inside("seeded_makers", "rebates")?
            .as_array()
            .ok_or("the schedule's `seeded_makers.rebates` is not a list")?
        {
            let made = Rebate {
                from_month: count(&rebate["from_month"], "seeded_makers.rebates.from_month")?,
                to_month: count(&rebate["to_month"], "seeded_makers.rebates.to_month")?,
                rate: bps(&rebate["bps"], "seeded_makers.rebates.bps")?,
                min_tier: count(&rebate["min_tier"], "seeded_makers.rebates.min_tier")? as usize,
            };
            if made.from_month < 1 || made.to_month < made.from_month {
                return Err(
                    "a rebate's months run from 1 and end no earlier than they start".into(),
                );
            }
            if made.min_tier >= tiers.len() {
                return Err("a rebate names a tier the schedule does not have".into());
            }
            rebates.push(made);
        }
        let share_low = share(inside("partners", "share_low")?, "partners.share_low")?;
        let share_high = share(inside("partners", "share_high")?, "partners.share_high")?;
        if share_high < share_low {
            return Err("the schedule's `partners.share_high` is at least its `share_low`".into());
        }
        let range = |group: &str, low: &str, high: &str| -> Res<(Rate, Rate)> {
            let low_rate = bps(inside(group, low)?, low)?;
            let high_rate = bps(inside(group, high)?, high)?;
            if high_rate < low_rate {
                return Err(format!(
                    "the schedule's `{group}.{high}` is at least its `{low}`"
                ));
            }
            Ok((low_rate, high_rate))
        };
        Ok(Schedule {
            raw: value.clone(),
            launch_day: day_of(&launch)
                .map_err(|error| format!("the schedule's launch: {error}"))?,
            launch,
            notional_moves,
            tier_window_days: days("tier_window_days")?,
            run_rate_days: days("run_rate_days")?,
            blended_gross: bps(
                inside("trading", "blended_gross_bps")?,
                "trading.blended_gross_bps",
            )?,
            tiers,
            seeded,
            seeded_fee: bps(inside("seeded_makers", "fee_bps")?, "seeded_makers.fee_bps")?,
            rebates,
            share_low,
            share_high,
            share_high_from_tier: count(
                inside("partners", "share_high_from_tier")?,
                "partners.share_high_from_tier",
            )? as usize,
            founding_places: count(inside("founding", "places")?, "founding.places")? as usize,
            founding_months: count(inside("founding", "months")?, "founding.months")?,
            daily_fee: bps(inside("daily_fee", "bps_a_day")?, "daily_fee.bps_a_day")?,
            daily_fee_charged: inside("daily_fee", "charged_on_chain")?
                .as_bool()
                .ok_or("the schedule's `daily_fee.charged_on_chain` is true or false")?,
            funding_cut: share(inside("funding", "protocol_cut")?, "funding.protocol_cut")?,
            liquidation_cut: share(
                inside("liquidation", "protocol_cut")?,
                "liquidation.protocol_cut",
            )?,
            agent_fee: range("agent", "fee_bps_low", "fee_bps_high")?,
            agents: addresses(inside("agent", "accounts")?, "agent.accounts")?,
            rwa_vault_fee: range("rwa_vault", "fee_bps_a_year_low", "fee_bps_a_year_high")?,
            rwa_vaults: addresses(inside("rwa_vault", "accounts")?, "rwa_vault.accounts")?,
        })
    }

    pub fn load(path: &std::path::Path) -> Res<Self> {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        Self::from_json(&value).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// The tier a volume over the window puts an account in: the highest it has reached.
    pub fn tier_of(&self, volume: i64) -> usize {
        self.tiers
            .iter()
            .rposition(|tier| volume >= tier.from_volume)
            .unwrap_or(0)
    }

    /// The month of the schedule a time falls in, counted from 1 at the launch. A time before
    /// the launch is in month 1.
    pub fn month_of(&self, time: i64) -> i64 {
        let (launch_year, launch_month, launch_date) = civil(self.launch_day);
        let (year, month, date) = civil(time.div_euclid(DAY));
        let whole =
            (year - launch_year) * 12 + (month - launch_month) - i64::from(date < launch_date);
        whole.max(0) + 1
    }

    /// The rebate a seeded maker in `tier` is owed on volume traded at `time`, as a rate.
    pub fn rebate_at(&self, time: i64, tier: usize) -> Rate {
        let month = self.month_of(time);
        self.rebates
            .iter()
            .filter(|rebate| {
                (rebate.from_month..=rebate.to_month).contains(&month) && tier >= rebate.min_tier
            })
            .map(|rebate| rebate.rate)
            .max()
            .unwrap_or(0)
    }

    /// What a maker pays on its side of a trade.
    pub fn maker_rate(&self, maker: &Address, tier: usize) -> Rate {
        if self.seeded.has(maker) {
            self.seeded_fee
        } else {
            self.tiers[tier].maker
        }
    }

    /// A partner's share of the fees on its routed flow: the share its own record names, held
    /// to the schedule's range, and the top of the range from the top tier.
    pub fn partner_share(&self, named: Share, tier: usize) -> Share {
        if tier >= self.share_high_from_tier {
            self.share_high
        } else {
            named.clamp(self.share_low, self.share_high)
        }
    }

    /// The notional of `lots` (thousandths of a lot) in a market where one daily move of one
    /// lot is worth `move_value`: so many daily moves a lot, as the schedule says.
    pub fn notional(&self, lots: i64, move_value: i64) -> i64 {
        nearest(
            (lots as i128).abs() * move_value as i128 * self.notional_moves as i128,
            1_000 * 1_000,
        )
    }
}

/// A day since 1970 as its year, month and date.
pub fn civil(day: i64) -> (i64, i64, i64) {
    let shifted = day + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * of_year + 2) / 153;
    let date = of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, date)
}

/// Seconds since 1970 as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn stamp(time: i64) -> String {
    let (year, month, date) = civil(time.div_euclid(DAY));
    let of_day = time.rem_euclid(DAY);
    format!(
        "{year:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}Z",
        of_day / 3_600,
        of_day % 3_600 / 60,
        of_day % 60
    )
}

/// The first second of the month a time is in, and its name as `YYYY-MM`.
pub fn month_start(time: i64) -> (i64, String) {
    let (year, month, _) = civil(time.div_euclid(DAY));
    let first = day_of(&format!("{year:04}-{month:02}-01")).expect("a first of a month");
    (first * DAY, format!("{year:04}-{month:02}"))
}

/// A time as a partner's record may write it: a date, which is the start of that day, a time
/// ending in `Z`, or seconds since 1970.
pub fn time_of(value: &Value) -> Res<i64> {
    if let Some(seconds) = value.as_i64() {
        return Ok(seconds);
    }
    let text = value.as_str().ok_or("not a date or a time")?;
    let (date, clock) = match text.split_once('T') {
        Some((date, clock)) => (date, Some(clock)),
        None => (text, None),
    };
    let mut seconds = day_of(date)? * DAY;
    if let Some(clock) = clock {
        let wrong = || format!("`{text}` is not a time as YYYY-MM-DDTHH:MM:SSZ");
        let clock = clock.strip_suffix('Z').ok_or_else(wrong)?;
        let clock = clock.split('.').next().unwrap_or(clock);
        let parts: Vec<&str> = clock.split(':').collect();
        let [hours, minutes, secs] = parts.as_slice() else {
            return Err(wrong());
        };
        let part = |text: &str, most: i64| -> Res<i64> {
            text.parse::<i64>()
                .ok()
                .filter(|n| text.len() == 2 && (0..=most).contains(n))
                .ok_or_else(wrong)
        };
        seconds += part(hours, 23)? * 3_600 + part(minutes, 59)? * 60 + part(secs, 59)?;
    }
    Ok(seconds)
}

// ─── the partners ────────────────────────────────────────────────────────────

/// The kinds of partner the brief names.
pub const KINDS: [&str; 5] = [
    "introducing_broker",
    "mga",
    "software",
    "vault_curator",
    "rwa_issuer",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partner {
    pub id: String,
    pub kind: String,
    pub share: Share,
    /// The protocol charges this partner's flow no fee before this time, in seconds since
    /// 1970, as the schedule's founding programme allows.
    pub fee_holiday_until: Option<i64>,
    /// The record's own words for that time, to be shown as written.
    pub holiday_as_written: Value,
    pub accounts: Vec<Address>,
}

impl Partner {
    /// Whether a vault's curator or issuer: its accounts are vaults.
    pub fn is_rwa_vault(&self) -> bool {
        self.kind == "vault_curator" || self.kind == "rwa_issuer"
    }
}

/// `partners.json`: who routes flow, and from which accounts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Partners {
    pub partners: Vec<Partner>,
    by_account: BTreeMap<[u8; 32], usize>,
}

/// A partner's id is the name of its file: letters, digits, `-` and `_`, and nothing else.
fn id_is_safe(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

impl Partners {
    pub fn from_json(value: &Value) -> Res<Self> {
        let list = value["partners"]
            .as_array()
            .ok_or("the partners file has no list `partners`")?;
        let mut out = Partners::default();
        for item in list {
            let id = item["id"]
                .as_str()
                .ok_or("a partner has no `id`")?
                .to_string();
            if !id_is_safe(&id) {
                return Err(format!(
                    "`{id}` is not a partner's id: letters, digits, - and _ only"
                ));
            }
            if out.partners.iter().any(|have| have.id == id) {
                return Err(format!("the partner `{id}` is listed twice"));
            }
            let kind = item["kind"]
                .as_str()
                .ok_or(format!("the partner `{id}` has no `kind`"))?
                .to_string();
            if !KINDS.contains(&kind.as_str()) {
                return Err(format!(
                    "the partner `{id}` is of kind `{kind}`, which is not one of {}",
                    KINDS.join(", ")
                ));
            }
            let named = item["share"]
                .as_f64()
                .filter(|part| part.is_finite() && (0.0..=1.0).contains(part))
                .ok_or(format!("the partner `{id}` has no `share` between 0 and 1"))?;
            let fee_holiday_until = match &item["fee_holiday_until"] {
                Value::Null => None,
                written => Some(
                    time_of(written)
                        .map_err(|error| format!("the partner `{id}`'s fee holiday: {error}"))?,
                ),
            };
            let accounts = addresses(&item["accounts"], "accounts")
                .map_err(|error| format!("the partner `{id}`: {error}"))?;
            let at = out.partners.len();
            for account in &accounts {
                if let Some(other) = out.by_account.insert(account.to_bytes(), at) {
                    let other = &out
                        .partners
                        .get(other)
                        .map_or(id.as_str(), |p| p.id.as_str());
                    return Err(format!(
                        "the account {account} is listed under `{other}` and under `{id}`: its \
                         flow can be one partner's only"
                    ));
                }
            }
            out.partners.push(Partner {
                id,
                kind,
                share: (named * SHARE_ONE as f64).round() as Share,
                fee_holiday_until,
                holiday_as_written: item["fee_holiday_until"].clone(),
                accounts,
            });
        }
        Ok(out)
    }

    /// The partners in a file, or none where there is no file: a venue with no partner yet.
    pub fn load(path: &std::path::Path) -> Res<Self> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let value: Value = serde_json::from_slice(&bytes)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                Self::from_json(&value).map_err(|error| format!("{}: {error}", path.display()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Partners::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    /// The partner an account's flow is routed by, as its place in the list.
    pub fn of(&self, account: &Address) -> Option<usize> {
        self.by_account.get(&account.to_bytes()).copied()
    }
}

/// Where flow comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Direct,
    Partner,
    Agent,
    RwaVault,
}

impl Source {
    pub const ALL: [Source; 4] = [
        Source::Direct,
        Source::Partner,
        Source::Agent,
        Source::RwaVault,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Source::Direct => "direct",
            Source::Partner => "partner",
            Source::Agent => "agent",
            Source::RwaVault => "rwa_vault",
        }
    }
}

/// Where an account's flow comes from. An agent's account is the agent's whatever else names
/// it, then a vault's, then a partner's. A member of the ring has no address and is direct.
pub fn source_of(schedule: &Schedule, partners: &Partners, account: Option<&Address>) -> Source {
    let Some(account) = account else {
        return Source::Direct;
    };
    if schedule.agents.contains(account) {
        return Source::Agent;
    }
    let partner = partners.of(account).map(|at| &partners.partners[at]);
    if schedule.rwa_vaults.contains(account) || partner.is_some_and(Partner::is_rwa_vault) {
        return Source::RwaVault;
    }
    if partner.is_some() {
        Source::Partner
    } else {
        Source::Direct
    }
}

/// What the schedule and the partners file say that cannot both hold, in words for the
/// operator. None of these stops the ledger.
pub fn warnings(schedule: &Schedule, partners: &Partners, now: i64) -> Vec<String> {
    let mut out = Vec::new();
    let on_holiday: Vec<&Partner> = partners
        .partners
        .iter()
        .filter(|partner| partner.fee_holiday_until.is_some_and(|until| until > now))
        .collect();
    if on_holiday.len() > schedule.founding_places {
        out.push(format!(
            "{} partners hold a fee holiday and the founding programme has {} places",
            on_holiday.len(),
            schedule.founding_places
        ));
    }
    // no holiday can have more left to run than the programme's whole length
    let longest = now + schedule.founding_months * 31 * DAY;
    for partner in on_holiday {
        if partner
            .fee_holiday_until
            .is_some_and(|until| until > longest)
        {
            out.push(format!(
                "the partner `{}` holds a fee holiday that runs more than {} months from now",
                partner.id, schedule.founding_months
            ));
        }
    }
    for partner in &partners.partners {
        if partner.share < schedule.share_low || partner.share > schedule.share_high {
            out.push(format!(
                "the partner `{}` names a share outside the schedule's range: it is held to \
                 the range",
                partner.id
            ));
        }
    }
    out
}

/// The schedule as the reports show it: the file itself, and what is applied where it gives a
/// range.
pub fn shown(schedule: &Schedule) -> Value {
    json!({
        "file": schedule.raw,
        "applied": {
            "agent_fee_bps": schedule.agent_fee.0 as f64 / PER_BPS,
            "rwa_vault_fee_bps_a_year": schedule.rwa_vault_fee.0 as f64 / PER_BPS,
            "note": "Where the schedule gives a range, the lowest rate is the one applied.",
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn default_schedule() -> Schedule {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../deploy/perps/fee-schedule.json");
        Schedule::load(&path).unwrap()
    }

    fn key(byte: u8) -> Address {
        Address::new_from_array([byte; 32])
    }

    #[test]
    fn the_shipped_schedule_holds_the_briefs_defaults() {
        let schedule = default_schedule();
        assert_eq!(schedule.blended_gross, 700_000, "7.0 bps");
        assert_eq!(
            schedule
                .tiers
                .iter()
                .map(|tier| tier.from_volume / USDC)
                .collect::<Vec<_>>(),
            vec![0, 10_000_000, 50_000_000, 250_000_000]
        );
        assert!(schedule.tiers.iter().all(|tier| tier.taker == 700_000));
        assert_eq!(schedule.seeded, Accounts::All);
        assert_eq!(schedule.seeded_fee, 0);
        assert_eq!(
            (schedule.share_low, schedule.share_high),
            (250_000, 300_000)
        );
        assert_eq!(
            (schedule.founding_places, schedule.founding_months),
            (10, 6)
        );
        // the daily fee on open interest replaced the cut of funding as the daily stream
        assert_eq!(
            (schedule.daily_fee, schedule.daily_fee_charged),
            (50_000, false)
        );
        assert_eq!(
            (schedule.funding_cut, schedule.liquidation_cut),
            (0, 100_000)
        );
        assert_eq!(schedule.agent_fee, (300_000, 500_000));
        assert_eq!(schedule.rwa_vault_fee, (5_000_000, 7_500_000));
        assert_eq!(schedule.notional_moves, 100_000);
        assert!(schedule.agents.is_empty() && schedule.rwa_vaults.is_empty());
    }

    #[test]
    fn a_rebate_follows_the_months_since_the_launch_and_the_makers_tier() {
        let schedule = default_schedule();
        let at = |date: &str| day_of(date).unwrap() * DAY + 3_600;
        assert_eq!(schedule.month_of(at("2026-11-24")), 1);
        assert_eq!(schedule.month_of(at("2026-11-01")), 1, "before the launch");
        assert_eq!(schedule.month_of(at("2026-12-23")), 1);
        assert_eq!(schedule.month_of(at("2026-12-24")), 2);
        assert_eq!(schedule.month_of(at("2027-05-23")), 6);
        assert_eq!(schedule.month_of(at("2027-05-24")), 7);
        assert_eq!(schedule.month_of(at("2028-05-23")), 18);
        assert_eq!(schedule.month_of(at("2028-05-24")), 19);
        // 1.0 bps in months 1 to 6 whatever the tier
        assert_eq!(schedule.rebate_at(at("2026-12-01"), 0), 100_000);
        // 0.5 bps in months 7 to 18, on the top tiers only
        assert_eq!(schedule.rebate_at(at("2027-06-01"), 1), 0);
        assert_eq!(schedule.rebate_at(at("2027-06-01"), 2), 50_000);
        assert_eq!(schedule.rebate_at(at("2027-06-01"), 3), 50_000);
        assert_eq!(schedule.rebate_at(at("2028-06-01"), 3), 0, "after month 18");
    }

    #[test]
    fn a_tier_is_the_highest_a_volume_has_reached() {
        let schedule = default_schedule();
        assert_eq!(schedule.tier_of(0), 0);
        assert_eq!(schedule.tier_of(10_000_000 * USDC - 1), 0);
        assert_eq!(schedule.tier_of(10_000_000 * USDC), 1);
        assert_eq!(schedule.tier_of(60_000_000 * USDC), 2);
        assert_eq!(schedule.tier_of(900_000_000 * USDC), 3);
    }

    #[test]
    fn a_partners_share_is_held_to_the_range_and_is_the_top_of_it_from_the_top_tier() {
        let schedule = default_schedule();
        assert_eq!(schedule.partner_share(250_000, 0), 250_000);
        assert_eq!(schedule.partner_share(280_000, 1), 280_000);
        assert_eq!(schedule.partner_share(100_000, 0), 250_000);
        assert_eq!(schedule.partner_share(900_000, 2), 300_000);
        assert_eq!(schedule.partner_share(250_000, 3), 300_000);
    }

    #[test]
    fn notional_is_so_many_daily_moves_a_lot() {
        let schedule = default_schedule();
        // two lots where a daily move of a lot is worth 10: 2 x 10 x 100
        assert_eq!(schedule.notional(2_000, 10 * USDC), 2_000 * USDC);
        assert_eq!(schedule.notional(-500, 10 * USDC), 500 * USDC);
        // 7 bps of it
        assert_eq!(at_rate(2_000 * USDC, 700_000), 1_400_000);
        assert_eq!(share_of(1_400_000, 250_000), 350_000);
        assert_eq!(nearest(5, 10), 1);
        assert_eq!(nearest(-5, 10), -1);
        assert_eq!(nearest(4, 10), 0);
    }

    #[test]
    fn a_schedule_that_cannot_be_applied_is_refused_with_the_field_named() {
        let good = default_schedule().raw;
        let broken = |change: &dyn Fn(&mut Value)| -> String {
            let mut value = good.clone();
            change(&mut value);
            Schedule::from_json(&value).unwrap_err()
        };
        assert!(broken(&|v| v["launch"] = json!("soon")).contains("launch"));
        assert!(broken(&|v| v["notional"]["daily_moves"] = json!(0)).contains("daily_moves"));
        assert!(
            broken(&|v| v["trading"]["tiers"][0]["from_volume"] = json!(5)).contains("first tier")
        );
        assert!(broken(&|v| v["trading"]["tiers"][2]["from_volume"] = json!(1)).contains("above"));
        assert!(broken(&|v| v["partners"]["share_high"] = json!(0.1)).contains("share_high"));
        assert!(broken(&|v| v["funding"]["protocol_cut"] = json!(1.5)).contains("protocol_cut"));
        assert!(broken(&|v| v["daily_fee"]["bps_a_day"] = json!(-1)).contains("bps_a_day"));
        assert!(
            broken(&|v| v["daily_fee"]["charged_on_chain"] = json!("no"))
                .contains("charged_on_chain")
        );
        assert!(broken(&|v| v["agent"]["fee_bps_high"] = json!(1)).contains("fee_bps_high"));
        assert!(
            broken(&|v| v["seeded_makers"]["rebates"][0]["min_tier"] = json!(9)).contains("tier")
        );
        assert!(
            broken(&|v| v["seeded_makers"]["accounts"] = json!(["nobody"])).contains("address")
        );
        assert!(broken(&|v| {
            v.as_object_mut().unwrap().remove("rwa_vault");
        })
        .contains("rwa_vault"));
    }

    #[test]
    fn dates_and_times_are_read_and_written() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(day_of("2026-11-25").unwrap()), (2026, 11, 25));
        assert_eq!(civil(day_of("2028-02-29").unwrap()), (2028, 2, 29));
        let noon = day_of("2026-11-25").unwrap() * DAY + 12 * 3_600 + 61;
        assert_eq!(stamp(noon), "2026-11-25T12:01:01Z");
        assert_eq!(
            month_start(noon),
            (day_of("2026-11-01").unwrap() * DAY, "2026-11".to_string())
        );
        assert_eq!(time_of(&json!("2026-11-25T12:01:01Z")), Ok(noon));
        assert_eq!(time_of(&json!("2026-11-25T12:01:01.250Z")), Ok(noon));
        assert_eq!(
            time_of(&json!("2026-11-25")),
            Ok(day_of("2026-11-25").unwrap() * DAY)
        );
        assert_eq!(time_of(&json!(1_795_262_400)), Ok(1_795_262_400));
        assert!(time_of(&json!("2026-11-25T25:00:00Z")).is_err());
        assert!(time_of(&json!("2026-11-25T12:00:00")).is_err());
        assert!(time_of(&json!(true)).is_err());
    }

    fn partners_json() -> Value {
        json!({"partners": [
            {"id": "example-broker", "kind": "introducing_broker", "share": 0.25,
             "fee_holiday_until": null, "accounts": [key(6).to_string()]},
            {"id": "example-vault", "kind": "vault_curator", "share": 0.3,
             "fee_holiday_until": "2027-05-24", "accounts": [key(7).to_string(), key(8).to_string()]},
        ]})
    }

    #[test]
    fn partners_are_read_and_an_account_is_one_partners_only() {
        let partners = Partners::from_json(&partners_json()).unwrap();
        assert_eq!(partners.partners.len(), 2);
        assert_eq!(partners.of(&key(6)), Some(0));
        assert_eq!(partners.of(&key(8)), Some(1));
        assert_eq!(partners.of(&key(9)), None);
        assert_eq!(
            partners.partners[1].fee_holiday_until,
            Some(day_of("2027-05-24").unwrap() * DAY)
        );
        let broken = |change: &dyn Fn(&mut Value)| -> String {
            let mut value = partners_json();
            change(&mut value);
            Partners::from_json(&value).unwrap_err()
        };
        assert!(
            broken(&|v| v["partners"][1]["accounts"][0] = json!(key(6).to_string()))
                .contains("one partner's only")
        );
        assert!(broken(&|v| v["partners"][0]["kind"] = json!("bank")).contains("kind"));
        assert!(broken(&|v| v["partners"][0]["id"] = json!("../etc")).contains("id"));
        assert!(broken(&|v| v["partners"][1]["id"] = json!("example-broker")).contains("twice"));
        assert!(broken(&|v| v["partners"][0]["share"] = json!(3)).contains("share"));
        assert!(
            broken(&|v| v["partners"][0]["fee_holiday_until"] = json!("later"))
                .contains("fee holiday")
        );
        // no file is no partners, and a file that is not JSON is an error
        let nowhere = std::env::temp_dir().join("perps-ledger-no-such-partners.json");
        assert_eq!(Partners::load(&nowhere), Ok(Partners::default()));
    }

    #[test]
    fn flow_has_one_source() {
        let mut schedule = default_schedule();
        let partners = Partners::from_json(&partners_json()).unwrap();
        assert_eq!(source_of(&schedule, &partners, None), Source::Direct);
        assert_eq!(
            source_of(&schedule, &partners, Some(&key(9))),
            Source::Direct
        );
        assert_eq!(
            source_of(&schedule, &partners, Some(&key(6))),
            Source::Partner
        );
        assert_eq!(
            source_of(&schedule, &partners, Some(&key(7))),
            Source::RwaVault
        );
        schedule.rwa_vaults.push(key(9));
        assert_eq!(
            source_of(&schedule, &partners, Some(&key(9))),
            Source::RwaVault
        );
        schedule.agents.push(key(6));
        assert_eq!(
            source_of(&schedule, &partners, Some(&key(6))),
            Source::Agent
        );
    }

    #[test]
    fn what_the_two_files_say_that_cannot_both_hold_is_told() {
        let mut schedule = default_schedule();
        let mut value = partners_json();
        value["partners"][0]["share"] = json!(0.5);
        let partners = Partners::from_json(&value).unwrap();
        let now = day_of("2026-11-25").unwrap() * DAY;
        let told = warnings(&schedule, &partners, now);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains("example-broker"));
        // a holiday past the programme's length, and more holidays than places
        schedule.founding_places = 0;
        schedule.founding_months = 1;
        let told = warnings(&schedule, &partners, now);
        assert!(told.iter().any(|line| line.contains("places")));
        assert!(told.iter().any(|line| line.contains("more than 1 months")));
        // a holiday that is over counts for nothing
        let later = day_of("2028-01-01").unwrap() * DAY;
        assert!(!warnings(&schedule, &partners, later)
            .iter()
            .any(|line| line.contains("places")));
    }
}
