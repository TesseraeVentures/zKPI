//! The platform's publisher: from a price file, each market listed once and each market's
//! terms published with every file.
//!
//! One pass reads what the program holds, works out what it lacks, and sends that. It keeps
//! no record of its own of what it has sent: the chain is the record.
//!
//! - A market and tenor the program does not hold is listed, with the point value the row
//!   gives it that day and the bounds the numbers set.
//! - A market whose published terms are already the terms this file gives is left alone. So
//!   a pass run twice sends nothing the second time, and a pass that stopped half way goes on
//!   from where it stopped.
//! - A market the program has funded for a later issue date than the file's is left alone
//!   too: an old file is never published over a new one. The program would refuse it anyway.
//! - The terms that bring a later issue date make the program add the day's funding first.
//!   It does that once, in the instruction that sets the terms, so no pass can add it twice.
//!
//! The insurance fund's target follows open interest (`docs/collateral_and_makers_spec.md`,
//! section 18.2). Where the platform's numbers name the fund, a pass ends by reading what is
//! open, working out the target from it, and setting the fund where the chain's numbers are
//! not those. A target within a hundredth of the chain's is left alone, so a pass does not
//! send for every lot that opens.
//!
//! 850 markets and tenors do not fit one transaction. The instructions are packed into as
//! few as hold them. When a transaction is refused, each of its instructions is sent again
//! on its own, so one market that cannot be published does not hold up the others.

use std::path::Path;

use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::error::PerpsError;
use whether_perps_collateral::state::Published;

use crate::chain::{pack, Chain};
use crate::client::{Id, Program, Snapshot};
use crate::numbers::{Fund, Numbers, Prices};
use crate::registry::Registry;
use crate::Res;

/// A market to list: its point value, and the floor and the cap of its index if it has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listing {
    pub id: Id,
    pub point_value: i64,
    pub floor: Option<i64>,
    pub cap: Option<i64>,
}

/// What one pass has to do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Markets to list.
    pub list: Vec<Listing>,
    /// Terms to publish.
    pub publish: Vec<(Id, Published)>,
    /// Markets whose terms on the chain are already these.
    pub unchanged: usize,
    /// Markets the program has funded for a later issue date than this file's.
    pub newer_on_chain: Vec<Id>,
    /// Rows no terms can be made from, and why.
    pub refused: Vec<(String, String, String)>,
}

/// What a pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub issue: String,
    pub listed: usize,
    pub published: usize,
    pub unchanged: usize,
    pub newer_on_chain: usize,
    /// What could not be listed or published, and why: the market, the tenor, the reason.
    pub failed: Vec<(String, String, String)>,
    pub transactions: usize,
    /// The fund's numbers, if this pass set them.
    pub fund: Option<FundSet>,
}

impl Report {
    pub fn line(&self) -> String {
        let fund = self
            .fund
            .map_or(String::new(), |set| format!(". {}", set.line()));
        format!(
            "issue {}: listed {}, published {}, already there {}, newer on the chain {}, \
             failed {}, in {} transaction(s){fund}",
            self.issue,
            self.listed,
            self.published,
            self.unchanged,
            self.newer_on_chain,
            self.failed.len(),
            self.transactions
        )
    }
}

/// What the fund was set to: its target in raw money, and its two shares in thousandths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FundSet {
    pub target: i64,
    pub share: i64,
    pub share_above: i64,
    /// The maintenance margin of the open interest the target was made from, in raw money.
    pub open_maintenance: i64,
}

impl FundSet {
    pub fn line(&self) -> String {
        let units = |raw: i64| raw as f64 / crate::numbers::USDC as f64;
        format!(
            "the fund's target set to {:.6} for open interest that holds {:.6} at maintenance, \
             its share {} below and {} above",
            units(self.target),
            units(self.open_maintenance),
            self.share as f64 / 1_000.0,
            self.share_above as f64 / 1_000.0
        )
    }
}

/// A target within this share of the chain's, in thousandths, is left as it is.
pub const FUND_TOLERANCE: i64 = 10;

/// What the fund should be set to, or `None` if the chain's numbers are close enough: the
/// shares are the platform's, and the target is within [`FUND_TOLERANCE`] of the one the open
/// interest gives.
pub fn fund_plan(fund: &Fund, snapshot: &Snapshot) -> Res<Option<FundSet>> {
    let config = snapshot
        .config
        .ok_or("the program is not initialized: there is no fund to set")?;
    let open_maintenance = snapshot.open_maintenance()?;
    let target = fund.target_for(open_maintenance)?;
    let apart = (target as i128 - config.fund_target as i128).abs();
    let near = apart * 1_000 <= target.max(config.fund_target) as i128 * FUND_TOLERANCE as i128;
    if near && (config.fund_share, config.fund_share_above) == (fund.share, fund.share_above) {
        return Ok(None);
    }
    Ok(Some(FundSet {
        target,
        share: fund.share,
        share_above: fund.share_above,
        open_maintenance,
    }))
}

/// Sets the fund from what is open now, if the platform's numbers name the fund and the
/// chain's are not close enough. Returns what was set.
pub fn fund_pass(
    chain: &mut dyn Chain,
    program: &Program,
    platform: &Keypair,
    numbers: &Numbers,
) -> Res<Option<FundSet>> {
    let Some(fund) = &numbers.fund else {
        return Ok(None);
    };
    let snapshot = Snapshot::markets(chain, program)?;
    let Some(set) = fund_plan(fund, &snapshot)? else {
        return Ok(None);
    };
    let instruction = program.set_fund(&platform.pubkey(), set.target, set.share, set.share_above);
    chain.send(&[instruction], platform, &[])?.ok()?;
    Ok(Some(set))
}

/// [`fund_pass`] from the numbers file.
pub fn fund_pass_from_file(
    chain: &mut dyn Chain,
    program: &Program,
    platform: &Keypair,
    numbers: &Path,
) -> Res<Option<FundSet>> {
    let bytes =
        std::fs::read(numbers).map_err(|error| format!("{}: {error}", numbers.display()))?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("{}: {error}", numbers.display()))?;
    let numbers =
        Numbers::from_json(&value).map_err(|error| format!("{}: {error}", numbers.display()))?;
    fund_pass(chain, program, platform, &numbers)
}

/// [`fund_pass_from_file`], unless no transaction has named the program since the fund was
/// last found right. The target follows what is open, and that changes only by a transaction,
/// so on a chain where nothing has happened this is one small request. `seen` is the caller's
/// to keep between askings, and starts as `None`.
pub fn fund_pass_if_changed(
    chain: &mut dyn Chain,
    program: &Program,
    platform: &Keypair,
    numbers: &Path,
    seen: &mut Option<Option<String>>,
) -> Res<Option<FundSet>> {
    let newest = chain.newest(&program.id)?;
    if seen.as_ref() == Some(&newest) {
        return Ok(None);
    }
    *seen = None;
    let set = fund_pass_from_file(chain, program, platform, numbers)?;
    // setting it is a transaction of its own, and the next asking reads what it left
    if set.is_none() {
        *seen = Some(newest);
    }
    Ok(set)
}

/// What the program lacks of a price file. The registry gives a new market its number.
pub fn plan(
    prices: &Prices,
    numbers: &Numbers,
    registry: &mut Registry,
    snapshot: &Snapshot,
) -> Res<Plan> {
    let mut plan = Plan::default();
    for row in &prices.rows {
        let id = registry.assign(&row.key, row.days)?;
        let mut refuse = |reason: String| {
            plan.refused
                .push((row.key.market.clone(), row.key.tenor.clone(), reason));
        };
        match snapshot.terms_of(id) {
            None => {
                let listed = numbers.point_value(row).and_then(|value| {
                    Ok((value, numbers.published(row, value, prices.issue_day)?))
                });
                match listed {
                    Ok((point_value, published)) => {
                        plan.list.push(Listing {
                            id,
                            point_value,
                            floor: row.floor,
                            cap: row.cap,
                        });
                        plan.publish.push((id, published));
                    }
                    Err(reason) => refuse(reason),
                }
            }
            Some(held) => {
                // a market's cap is set when it is listed and never changed: a price file that
                // says another is not this market's
                if held.cap != row.cap {
                    let said = |cap: Option<i64>| {
                        cap.map_or("no cap".to_string(), |cap| {
                            format!("a cap of {} millionths", cap)
                        })
                    };
                    refuse(format!(
                        "the market is listed with {} and the price file gives it {}",
                        said(held.cap),
                        said(row.cap)
                    ));
                    continue;
                }
                let published = match numbers.published(row, held.point_value, prices.issue_day) {
                    Ok(published) => published,
                    Err(reason) => {
                        refuse(reason);
                        continue;
                    }
                };
                let has_terms = held.terms_slot != 0;
                if has_terms && held.funding_day > prices.issue_day as u64 {
                    plan.newer_on_chain.push(id);
                } else if has_terms && held.published == published {
                    plan.unchanged += 1;
                } else {
                    plan.publish.push((id, published));
                }
            }
        }
    }
    Ok(plan)
}

/// Whether the chain refused a transaction because a market's makers are not the ones it was
/// given. A maker has opened the market since the chain was read: the terms are right and the
/// reading is old, so the remedy is to read again, not to send the same thing alone.
pub fn makers_changed(error: &str) -> bool {
    let code = PerpsError::BadMakers as u32;
    [
        format!("Custom({code})"),
        format!("\"Custom\":{code}}}"),
        format!("\"Custom\": {code}}}"),
    ]
    .iter()
    .any(|form| error.contains(form))
}

/// Send instructions packed into transactions. A transaction the chain refuses is sent again
/// one instruction at a time, unless it was refused because a market's makers have changed:
/// then each of its instructions is given that reason and nothing more is sent. Returns which
/// instructions landed, and the reason for each that did not.
fn send_all(
    chain: &mut dyn Chain,
    platform: &Keypair,
    instructions: Vec<Instruction>,
    sent: &mut usize,
) -> Res<Vec<Result<(), String>>> {
    let batches = pack(instructions, &platform.pubkey(), 1)?;
    *sent += batches.len();
    // None of these depends on another, so they are sent in a row and waited for together.
    let answers = chain.send_each(&batches, platform, &[]);
    let mut results = Vec::new();
    for (batch, answer) in batches.into_iter().zip(answers) {
        match answer?.error {
            None => results.extend(batch.iter().map(|_| Ok(()))),
            Some(error) if batch.len() == 1 => results.push(Err(error)),
            Some(error) if makers_changed(&error) => {
                results.extend(batch.iter().map(|_| Err(error.clone())))
            }
            // refused whole: each of its instructions alone, to find the one at fault
            Some(_) => {
                for instruction in batch {
                    *sent += 1;
                    let alone = chain.send(&[instruction], platform, &[])?;
                    results.push(alone.error.map_or(Ok(()), Err));
                }
            }
        }
    }
    Ok(results)
}

/// One pass: list what is not listed, publish what is not published.
pub fn pass(
    chain: &mut dyn Chain,
    program: &Program,
    platform: &Keypair,
    prices: &Prices,
    numbers: &Numbers,
    registry: &mut Registry,
) -> Res<Report> {
    let snapshot = Snapshot::markets(chain, program)?;
    let config = snapshot
        .config
        .ok_or("the program is not initialized: there is no platform to publish as")?;
    if config.platform != platform.pubkey().to_bytes() {
        return Err("this key is not the program's platform key".into());
    }
    let plan = plan(prices, numbers, registry, &snapshot)?;
    let name = |id: Id| {
        registry.key(id).map_or(
            (format!("market {}", id.0), format!("{} days", id.1)),
            |key| (key.market, key.tenor),
        )
    };
    let mut report = Report {
        issue: prices.issue.clone(),
        unchanged: plan.unchanged,
        newer_on_chain: plan.newer_on_chain.len(),
        failed: plan.refused.clone(),
        ..Report::default()
    };
    let who = platform.pubkey();

    // list first: a market's terms need its account
    let listings: Vec<Instruction> = plan
        .list
        .iter()
        .map(|listing| {
            program.list_market(
                &who,
                listing.id,
                listing.point_value,
                listing.floor,
                listing.cap,
                numbers.bounds,
            )
        })
        .collect();
    let mut unlisted: Vec<Id> = Vec::new();
    for (Listing { id, .. }, result) in plan.list.iter().zip(send_all(
        chain,
        platform,
        listings,
        &mut report.transactions,
    )?) {
        match result {
            Ok(()) => report.listed += 1,
            Err(reason) => {
                let (market, tenor) = name(*id);
                report
                    .failed
                    .push((market, tenor, format!("not listed: {reason}")));
                unlisted.push(*id);
            }
        }
    }

    // A market's terms name every maker in it, and a maker may open a market the moment it is
    // listed: the house's link does, for every market, on an instance's first start. So the
    // makers are read after the listing, and once more if the chain says they have changed
    // while the terms were being sent. What is still refused then is tried again next pass.
    let mut wanted: Vec<&(Id, Published)> = plan
        .publish
        .iter()
        .filter(|(id, _)| !unlisted.contains(id))
        .collect();
    let mut read_again = match report.listed {
        0 => None,
        _ => Some(Snapshot::markets(chain, program)?),
    };
    for last in [false, true] {
        let makers = read_again.as_ref().unwrap_or(&snapshot);
        let publications: Vec<Instruction> = wanted
            .iter()
            .map(|(id, published)| {
                program.publish_terms(&who, *id, published, &makers.makers_in_order(program, *id))
            })
            .collect();
        let mut changed: Vec<&(Id, Published)> = Vec::new();
        for (entry, result) in wanted.iter().zip(send_all(
            chain,
            platform,
            publications,
            &mut report.transactions,
        )?) {
            match result {
                Ok(()) => report.published += 1,
                Err(reason) if !last && makers_changed(&reason) => changed.push(*entry),
                Err(reason) => {
                    let (market, tenor) = name(entry.0);
                    report
                        .failed
                        .push((market, tenor, format!("not published: {reason}")));
                }
            }
        }
        if changed.is_empty() {
            break;
        }
        read_again = Some(Snapshot::markets(chain, program)?);
        wanted = changed;
    }
    // last, the fund: its target from what is open now, at the terms just published
    match fund_pass(chain, program, platform, numbers) {
        Ok(set) => {
            report.transactions += usize::from(set.is_some());
            report.fund = set;
        }
        Err(reason) => report.failed.push((
            "the insurance fund".into(),
            "its target".into(),
            format!("not set: {reason}"),
        )),
    }
    Ok(report)
}

/// One pass from files: the price file, the numbers, and the registry, which is saved before
/// anything is sent so that a number given to a market is never given to another.
pub fn pass_from_files(
    chain: &mut dyn Chain,
    program: &Program,
    platform: &Keypair,
    prices: &Path,
    numbers: &Path,
    registry_path: &Path,
) -> Res<Report> {
    let read =
        |path: &Path| std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()));
    let prices = Prices::parse(&read(prices)?).map_err(|e| format!("{}: {e}", prices.display()))?;
    let numbers_value: serde_json::Value = serde_json::from_slice(&read(numbers)?)
        .map_err(|error| format!("{}: {error}", numbers.display()))?;
    let numbers = Numbers::from_json(&numbers_value)
        .map_err(|error| format!("{}: {error}", numbers.display()))?;
    let mut registry = Registry::load(registry_path)?;
    for row in &prices.rows {
        registry.assign(&row.key, row.days)?;
    }
    registry.save(registry_path)?;
    pass(chain, program, platform, &prices, &numbers, &mut registry)
}

/// Spec v1.1 Sec. 4.2 & 10.2: hourly funding rate in basis points clamped to `±75 bps/hr`
/// (`±0.75%/hr`), computed from `(mark - index) / index`.
pub const MAX_HOURLY_FUNDING_BPS: i64 = 75;

pub fn funding_per_hour_bps(mark: i64, index: i64) -> i64 {
    if index <= 0 {
        return 0;
    }
    let raw = ((i128::from(mark) - i128::from(index)) * 10_000) / i128::from(index);
    raw.clamp(
        i128::from(-MAX_HOURLY_FUNDING_BPS),
        i128::from(MAX_HOURLY_FUNDING_BPS),
    ) as i64
}

/// Applies the multi-maker median mark funding rate to `published.roll_per_day` when
/// `funding_active` is true (`>= 3` fresh admitted makers). With fewer than 3 fresh makers,
/// funding stays unchanged (zero mark-vs-index funding per Spec Sec. 10.2).
pub fn apply_median_funding(published: &mut Published, mark: i64, index: i64, funding_active: bool) -> i64 {
    if !funding_active || index <= 0 {
        return 0;
    }
    let bps_hr = funding_per_hour_bps(mark, index);
    let daily_delta = ((i128::from(index) * i128::from(bps_hr) * 24) / 10_000)
        .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
    published.roll_per_day = published.roll_per_day.saturating_add(daily_delta);
    bps_hr
}

#[cfg(test)]
mod median_funding_tests {
    use super::*;

    #[test]
    fn hourly_funding_clamps_to_75_bps_and_respects_active_flag() {
        assert_eq!(funding_per_hour_bps(425_000_000, 425_000_000), 0);
        // +0.50% -> +50 bps/hr
        assert_eq!(funding_per_hour_bps(402_000_000, 400_000_000), 50);
        // +3.00% -> clamped at +75 bps/hr
        assert_eq!(funding_per_hour_bps(412_000_000, 400_000_000), 75);
        // -4.00% -> clamped at -75 bps/hr
        assert_eq!(funding_per_hour_bps(384_000_000, 400_000_000), -75);

        let mut p = Published::default();
        assert_eq!(apply_median_funding(&mut p, 412_000_000, 400_000_000, false), 0);
        assert_eq!(p.roll_per_day, 0);

        let bps = apply_median_funding(&mut p, 402_000_000, 400_000_000, true);
        assert_eq!(bps, 50);
        // 400M * 50 bps * 24h / 10_000 = 48_000_000
        assert_eq!(p.roll_per_day, 48_000_000);
    }
}
