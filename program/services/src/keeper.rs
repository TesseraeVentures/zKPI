//! A keeper: anyone who does the three things the program leaves to whoever will.
//!
//! - **The mark.** The program computes a market's mark when asked. The keeper works out, by
//!   the same rule, what it would be now, and asks when that is not what the program holds.
//! - **Liquidation.** Every position below maintenance at the mark is liquidated: in part,
//!   or whole, as the program decides.
//! - **A short pool.** While a maker's pool is below its floor, its winning positions are
//!   closed at the mark, the largest first, until it is not.
//!
//! A pass first asks one thing: which transaction last named the program. Nothing the
//! program holds changes without one, so while the answer is the one the keeper last read
//! the chain under, and found nothing to do, the pass ends there. That is one small request
//! where reading the chain is a large one, and it is what lets a keeper run on an RPC that
//! counts requests. Otherwise the pass reads every account the program owns, in one request,
//! and decides by the rules in `program/core`, the ones the program then applies, so it asks
//! only for what the program will do. Two things can change with no transaction, and the
//! keeper reads again for them whatever the chain says: a maker's price that goes stale
//! with time, and something the chain refused, which is tried again after five minutes.
//!
//! The keeper is paid half of each liquidation's penalty, into a token account of its own.
//!
//! - **A vault's requests.** A deposit into a maker's vault, or a withdrawal from it, is a
//!   request and, once the vault's wait is over, a claim that anyone may send (section 20). The
//!   keeper sends each claim that is due. A claim the pool cannot pay yet is tried again after
//!   five minutes. A request comes due with time and no transaction, so the keeper reads the
//!   chain again when the next one does.

use std::collections::BTreeMap;

use solana_address::Address;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::state::{Config, PositionAccount};
use whether_program_core::collateral as rules;

use crate::chain::{pack, Chain};
use crate::client::{token_balance, Id, Program, Snapshot};
use crate::Res;

/// How long a slot is taken to last when a number of slots is made a wait. A cluster's slots
/// are no shorter, so a wait made with it ends no later than the slot it waits for.
pub const SLOT_MS: u64 = 400;

/// The chain is read whole at least this often, whatever it says of itself.
pub const READ_AT_LEAST_MS: u64 = 3_600_000;

/// What the chain refused, or what could not be asked for, is tried again after this long.
/// Until then it is left out, so one position that cannot be liquidated does not have the
/// keeper read the chain and send the same refusal on every pass.
pub const TRY_AGAIN_MS: u64 = 300_000;

/// What a keeper carries from one pass to the next.
#[derive(Debug, Default)]
pub struct Watch {
    /// The newest transaction that named the program when the chain was last read whole and
    /// left with nothing to do. `None` until there is such a reading.
    settled: Option<Option<String>>,
    /// When the chain is read whole whatever it says, on the clock `pass` is given.
    read_by: u64,
    /// What was refused, and when each may be tried again.
    refused: BTreeMap<String, u64>,
}

impl Watch {
    /// Whether the last reading of the chain left nothing to do.
    pub fn settled(&self) -> bool {
        self.settled.is_some()
    }
}

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Did {
    /// Whether the pass read the chain whole. A pass that did not found it unchanged.
    pub read: bool,
    pub marks: usize,
    pub liquidations: usize,
    pub reductions: usize,
    /// Requests of a vault claimed.
    pub claims: usize,
    /// What the chain refused, and why.
    pub failed: Vec<String>,
}

impl Did {
    /// Whether the pass asked the chain for nothing and was refused nothing.
    pub fn idle(&self) -> bool {
        self.marks + self.liquidations + self.reductions + self.claims == 0
            && self.failed.is_empty()
    }

    pub fn line(&self) -> String {
        format!(
            "marks moved {}, liquidations {}, winners closed {}, vault requests claimed {}, refused {}",
            self.marks,
            self.liquidations,
            self.reductions,
            self.claims,
            self.failed.len()
        )
    }
}

/// The markets whose mark the program would move if asked now.
pub fn stale_marks(snapshot: &Snapshot, slot: u64) -> Vec<Id> {
    let mut out = Vec::new();
    for terms in snapshot.terms.iter().filter(|terms| terms.terms_slot != 0) {
        let id = (terms.market, terms.days);
        let mut fairs: Vec<i64> = snapshot
            .markets
            .iter()
            .filter(|(_, market)| (market.market, market.days) == id)
            .filter(|(_, market)| rules::fresh(&market.state, slot))
            .map(|(_, market)| market.state.fair)
            .collect();
        let wanted = rules::mark(
            terms.published.reference_fair,
            &mut fairs,
            terms.mark,
            terms.published.mark_max_move,
        );
        if wanted.is_ok_and(|mark| Some(mark) != terms.mark) {
            out.push(id);
        }
    }
    out
}

/// The positions the program would liquidate if asked now.
pub fn below_maintenance(snapshot: &Snapshot) -> Vec<&PositionAccount> {
    snapshot
        .positions
        .iter()
        .filter(|position| {
            let Some(held) = position.held() else {
                return false;
            };
            snapshot
                .terms_of((position.market, position.days))
                .and_then(|terms| {
                    rules::liquidatable(&held, terms.mark?, terms.funding_index, &terms.terms())
                        .ok()
                })
                .unwrap_or(false)
        })
        .collect()
}

/// A maker's winning positions, the largest gain first.
pub fn winners<'a>(snapshot: &'a Snapshot, maker: &[u8; 32]) -> Vec<&'a PositionAccount> {
    let mut found: Vec<(i64, &PositionAccount)> = snapshot
        .positions
        .iter()
        .filter(|position| position.maker == *maker)
        .filter_map(|position| {
            let held = position.held()?;
            let terms = snapshot.terms_of((position.market, position.days))?;
            let gain = rules::pnl(
                held.lots,
                held.entry,
                held.funding_entry,
                terms.mark?,
                terms.funding_index,
                terms.point_value,
            )
            .ok()?;
            (gain > 0).then_some((gain, position))
        })
        .collect();
    found.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| {
            (a.1.trader, a.1.market, a.1.days).cmp(&(b.1.trader, b.1.market, b.1.days))
        })
    });
    found.into_iter().map(|(_, position)| position).collect()
}

fn tokens_of(chain: &mut dyn Chain, config: &Config, owner: &[u8; 32]) -> Res<Option<Address>> {
    Ok(chain
        .token_accounts(
            &Address::new_from_array(*owner),
            &Address::new_from_array(config.mint),
        )?
        .into_iter()
        .next())
}

fn balance(chain: &mut dyn Chain, address: &Address) -> Res<i64> {
    let account = chain
        .account(address)?
        .ok_or(format!("{address}: no such token account"))?;
    token_balance(&account.data)
}

/// Where the cluster keeps its clock.
const CLOCK_SYSVAR: &str = "SysvarC1ock11111111111111111111111111111111";

/// The cluster's time, in seconds since 1970, from its clock: what a vault's wait is counted in.
fn cluster_time(chain: &mut dyn Chain) -> Res<i64> {
    let account = chain
        .account(&crate::cli::address(CLOCK_SYSVAR)?)?
        .ok_or("the chain has no clock")?;
    account
        .data
        .get(32..40)
        .and_then(|bytes| bytes.try_into().ok())
        .map(i64::from_le_bytes)
        .ok_or_else(|| "the chain's clock is not one".to_string())
}

/// How long until the first maker's price that counts toward a mark stops counting, if any
/// will: the one change to what a keeper does that no transaction announces.
fn until_stale_ms(snapshot: &Snapshot, slot: u64) -> Option<u64> {
    snapshot
        .markets
        .iter()
        .filter(|(_, market)| {
            market.state.stale_after_slots != 0 && rules::fresh(&market.state, slot)
        })
        .map(|(_, market)| {
            stale_in_ms(
                market.state.updated_slot,
                market.state.stale_after_slots,
                slot,
            )
        })
        .min()
}

/// How long from `slot` until the first slot at which a price published at `updated_slot`
/// no longer counts, taking a slot to last [`SLOT_MS`].
fn stale_in_ms(updated_slot: u64, stale_after_slots: u64, slot: u64) -> u64 {
    updated_slot
        .saturating_add(stale_after_slots)
        .saturating_sub(slot)
        .saturating_add(1)
        .saturating_mul(SLOT_MS)
}

/// One pass. `tokens` is the keeper's own token account of the program's mint, `watch` is
/// what the keeper's last pass left, and `now_ms` is a clock that only goes forward.
pub fn pass(
    chain: &mut dyn Chain,
    program: &Program,
    keeper: &Keypair,
    tokens: &Address,
    watch: &mut Watch,
    now_ms: u64,
) -> Res<Did> {
    let mut did = Did::default();
    let who = keeper.pubkey();

    // asked before the chain is read, so a transaction that lands while it is read shows as
    // a change on the next pass
    let newest = chain.newest(&program.id)?;
    if watch.settled.as_ref() == Some(&newest) && now_ms < watch.read_by {
        return Ok(did);
    }
    watch.settled = None;
    watch.refused.retain(|_, again| *again > now_ms);
    did.read = true;
    let again = now_ms.saturating_add(TRY_AGAIN_MS);
    let mut sent = 0usize;

    // the marks first: what follows is decided at them
    let mut snapshot = Snapshot::whole(chain, program)?;
    let Some(config) = snapshot.config else {
        return Err("the program is not initialized".into());
    };
    let token_program = Address::new_from_array(config.token_program);
    let slot = chain.slot()?;
    let mark_of = |id: Id| format!("the mark of market {} at {} days", id.0, id.1);
    let stale: Vec<Id> = stale_marks(&snapshot, slot)
        .into_iter()
        .filter(|id| !watch.refused.contains_key(&mark_of(*id)))
        .collect();
    let marks = stale
        .iter()
        .map(|id| program.update_mark(*id, &snapshot.makers_in_order(program, *id)))
        .collect();
    // each mark is its own market's: they are sent in a row and waited for together
    let batches = pack(marks, &who, 1)?;
    let answers = chain.send_each(&batches, keeper, &[]);
    let mut asked = stale.iter();
    for (batch, answer) in batches.iter().zip(answers) {
        let count = batch.len();
        let ids: Vec<Id> = asked.by_ref().take(count).copied().collect();
        sent += 1;
        match answer?.error {
            None => did.marks += count,
            Some(error) => {
                did.failed.push(format!("a mark: {error}"));
                for id in ids {
                    watch.refused.insert(mark_of(id), again);
                }
            }
        }
    }
    if sent > 0 {
        snapshot = Snapshot::whole(chain, program)?;
    }

    let before = sent;
    for position in below_maintenance(&snapshot) {
        let trader = Address::new_from_array(position.trader);
        let maker = Address::new_from_array(position.maker);
        let what = format!(
            "a liquidation of {trader} against {maker} in market {} at {} days",
            position.market, position.days
        );
        if watch.refused.contains_key(&what) {
            continue;
        }
        let Some(trader_tokens) = tokens_of(chain, &config, &position.trader)? else {
            did.failed
                .push(format!("{trader} has no token account to be paid into"));
            watch.refused.insert(what, again);
            continue;
        };
        let instruction = program.liquidate(
            &who,
            tokens,
            &trader,
            &trader_tokens,
            &maker,
            (position.market, position.days),
            &token_program,
        );
        sent += 1;
        match chain.send(&[instruction], keeper, &[])?.error {
            None => did.liquidations += 1,
            Some(error) => {
                did.failed
                    .push(format!("a liquidation of {trader}: {error}"));
                watch.refused.insert(what, again);
            }
        }
    }
    if sent > before {
        snapshot = Snapshot::whole(chain, program)?;
    }

    // a maker whose pool is below its floor: its winners, the largest first, until it is not
    for maker in &snapshot.makers {
        let key = Address::new_from_array(maker.key);
        let what = format!("the winners of {key}");
        if watch.refused.contains_key(&what) {
            continue;
        }
        let pool = program.pool(&key);
        if balance(chain, &pool)? >= maker.floor_total {
            continue;
        }
        for position in winners(&snapshot, &maker.key) {
            let trader = Address::new_from_array(position.trader);
            let Some(trader_tokens) = tokens_of(chain, &config, &position.trader)? else {
                did.failed
                    .push(format!("{trader} has no token account to be paid into"));
                watch.refused.insert(what.clone(), again);
                continue;
            };
            let instruction = program.reduce_maker(
                &who,
                &trader,
                &trader_tokens,
                &key,
                (position.market, position.days),
                &token_program,
            );
            sent += 1;
            match chain.send(&[instruction], keeper, &[])?.error {
                None => did.reductions += 1,
                // the pool is covered again, or this one is no longer a winner: stop here
                Some(error) => {
                    did.failed.push(format!("a winner of {key}: {error}"));
                    watch.refused.insert(what.clone(), again);
                    break;
                }
            }
            let now = chain
                .account(&program.maker(&key))?
                .map(|account| whether_perps_collateral::state::Maker::load(&account.data));
            if now.is_none_or(|maker| {
                balance(chain, &pool).is_ok_and(|held| held >= maker.floor_total)
            }) {
                break;
            }
        }
    }

    // a vault's requests whose wait is over, claimed at the cluster's own time
    let mut claim_in_ms = None;
    if snapshot
        .receipts
        .iter()
        .any(|receipt| receipt.pending != whether_perps_collateral::state::Pending::Nothing)
    {
        let now = cluster_time(chain)?;
        for receipt in crate::vault::claims_due(&snapshot, now) {
            let (maker, depositor) = (
                Address::new_from_array(receipt.maker),
                Address::new_from_array(receipt.depositor),
            );
            let what = format!(
                "the claim of {depositor} in tier {} of {maker}'s vault",
                receipt.tier
            );
            if watch.refused.contains_key(&what) {
                continue;
            }
            let Some(depositor_tokens) = tokens_of(chain, &config, &receipt.depositor)? else {
                did.failed
                    .push(format!("{depositor} has no token account to be paid into"));
                watch.refused.insert(what, again);
                continue;
            };
            let instruction = program.claim(
                &maker,
                &depositor,
                receipt.tier,
                &depositor_tokens,
                &token_program,
            );
            sent += 1;
            match chain.send(&[instruction], keeper, &[])?.error {
                None => did.claims += 1,
                // the pool cannot pay it yet: it waits, and is tried again
                Some(error) => {
                    did.failed.push(format!("{what}: {error}"));
                    watch.refused.insert(what, again);
                }
            }
        }
        claim_in_ms = crate::vault::next_claim_in(&snapshot, now)
            .filter(|secs| *secs > 0)
            .map(|secs| (secs as u64).saturating_add(1).saturating_mul(1_000));
    }

    // A pass that sent nothing read the chain as it stands: until a transaction names the
    // program, a price goes stale or a refusal is due again, there is nothing to do. A pass
    // that sent something changed the chain, and the next one reads it again.
    if sent == 0 {
        let waits = [
            Some(READ_AT_LEAST_MS),
            until_stale_ms(&snapshot, slot),
            claim_in_ms,
            watch
                .refused
                .values()
                .min()
                .map(|due| due.saturating_sub(now_ms)),
        ];
        watch.read_by = now_ms.saturating_add(waits.into_iter().flatten().min().unwrap_or(0));
        watch.settled = Some(newest);
    }
    Ok(did)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_price_is_waited_for_until_the_first_slot_it_no_longer_counts_at() {
        // published at slot 100 and good for 50 more: it counts at 150 and not at 151
        assert_eq!(stale_in_ms(100, 50, 100), 51 * SLOT_MS);
        assert_eq!(stale_in_ms(100, 50, 150), SLOT_MS);
        // read late, it is already due
        assert_eq!(stale_in_ms(100, 50, 400), SLOT_MS);
        assert_eq!(stale_in_ms(u64::MAX, u64::MAX, 0), u64::MAX);
    }

    #[test]
    fn a_pass_that_did_nothing_is_idle_and_one_that_was_refused_is_not() {
        assert!(Did::default().idle());
        assert!(Did {
            read: true,
            ..Did::default()
        }
        .idle());
        assert!(!Did {
            marks: 1,
            ..Did::default()
        }
        .idle());
        assert!(!Did {
            failed: vec!["a mark: refused".into()],
            ..Did::default()
        }
        .idle());
    }
}
