//! The keeper of the ring's positions (`docs/collateral_and_makers_spec.md`, sections 4.5, 4.7
//! and 16.3). It works from the book of open positions the journal keeps, and for each one asks
//! the rules' own functions two things at the market's mark as the chain holds it:
//!
//! - Is it below its maintenance margin? Then it is liquidated: part of it or all of it, as the
//!   rules say. What is left of the position is written as a smaller position, or, when nothing
//!   is left open, what is left for the member is written as a settlement note.
//! - Is it winning against a maker whose pool is below its floor? Then it is closed whole at the
//!   mark, and the settlement note holds the member's margin and what the pool can pay.
//!
//! The member has no part in either, and the keeper holds no key of theirs. A position's note is
//! the authority's: its nullifier secret is zero and the ring program signs for it. The keeper
//! needs the note's opening, which the instruction that wrote the note states in the clear
//! (`docs/collateral_and_makers_spec.md`, section 17). The service has it in its book, from the
//! request it proved or from the chain.
//!
//! The note a keeper writes is one its member needs later, and they cannot spend it without its
//! blinding. The keeper's instruction states it, so the member can read it from the chain. The
//! service also writes what the keeper is about to do into the journal before it is sent, and
//! tells the member's wallet of it by `ring/positions`.
//!
//! One pass over the book is [`Worker::keep`]. The program that serves the ring calls [`run`],
//! which passes, waits and passes again. A ring with no keeper running liquidates nothing, and
//! `health` says whether one runs and when it last finished a pass.
//!
//! A pass of [`run`] first asks two small things: which transaction last named the ring's
//! program, and which the perps program. Nothing either holds changes without one, so while
//! both answers are the ones the keeper last read the chain under, and found nothing to do,
//! the pass ends there ([`Worker::pass`]). Reading the ring's record is a request to the
//! pool's indexer, which a hosted one counts as ten, and this is what lets a keeper run
//! where requests are counted.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use solana_instruction::Instruction;
use solana_pubkey::Pubkey;
use solana_signer::Signer;
use spr_transaction::instructions::transact::{SettlementTransfer, SppProofOutputUtxo};
use whether_perps_ring_sdk::{self as sdk, collateral};

use super::journal::{Booked, Effect, Left};
use super::recover;
use super::service::{booked, from_the_till, held_of, send_failure, to_the_till, wall_clock, Worker};
use crate::chain::{self, address};
use crate::token::token_account;

/// How long a keeper's transaction has to land.
pub const KEEPER_SECS: u64 = 120;
/// The shortest and the longest wait between two passes that a keeper may be given.
pub const SHORTEST_WAIT_SECS: u64 = 1;
pub const LONGEST_WAIT_SECS: u64 = 3_600;

/// How long after a transaction last named the ring's program the ring's record is read on
/// every pass. The pool's indexer learns of a transaction a little after the chain confirms
/// it, and a record read in between does not have it yet.
pub const INDEXER_SETTLES: Duration = Duration::from_secs(60);
/// The chain is read at least this often, whatever it says of itself.
pub const READ_AT_LEAST: Duration = Duration::from_secs(3_600);

/// What a keeper carries from one pass to the next.
#[derive(Debug, Default)]
pub struct Watch {
    /// The newest transactions that named the ring's program and the perps program at the
    /// last pass that read the chain and was left with nothing to do.
    rested: Option<(Option<String>, Option<String>)>,
    /// When the chain is read whatever it says.
    read_by: Option<Instant>,
    /// The newest transaction that named the ring's program, and when that was first seen.
    ring: Option<(Option<String>, Instant)>,
    /// The newest transaction that named the ring's program when its record was last read.
    followed: Option<Option<String>>,
}

impl Watch {
    /// Whether the last pass that read the chain left nothing to do.
    pub fn rested(&self) -> bool {
        self.rested.is_some()
    }
}

/// What one pass of [`Worker::pass`] did.
#[derive(Debug, Default)]
pub struct Passed {
    /// Whether the pass read the chain. One that did not found it unchanged.
    pub read: bool,
    /// What others did to the book that no request of this service made.
    pub found: Vec<Effect>,
    /// Why the ring's record could not be read, if it could not.
    pub unread: Option<String>,
    pub kept: Vec<Kept>,
}

/// One pass over the book, and whether anything in it waits on the pool's indexer.
#[derive(Debug, Default)]
pub struct Pass {
    pub kept: Vec<Kept>,
    /// A position the rules say to act on, whose note the indexer has not seen yet, or one
    /// that could not be acted on: the next pass is to look again.
    pub waiting: bool,
}

/// What became of one position in a pass.
enum Outcome {
    Healthy,
    Waiting,
    Did(Kept),
}

/// What a token account holds, from its data. An account that is not there holds nothing.
fn tokens_in(data: Option<&Vec<u8>>, account: &Pubkey) -> Result<u64> {
    match data {
        Some(data) if data.len() >= 72 => Ok(u64::from_le_bytes(data[64..72].try_into()?)),
        Some(_) => Err(anyhow!("{account} is not a token account")),
        None => Ok(0),
    }
}

/// What one pass of the keeper did to one position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    /// The position's commitment, in hex.
    pub position: String,
    /// `liquidated_part`, `liquidated` or `reduced`.
    pub did: &'static str,
    /// Whether the transaction landed. One the chain gave no clear answer for is looked for in
    /// the tree on the next pass.
    pub landed: bool,
    pub signature: Option<String>,
}

impl Kept {
    pub fn json(&self) -> Value {
        json!({"position": self.position, "did": self.did, "landed": self.landed, "signature": self.signature})
    }

    /// One line for the service's log.
    pub fn line(&self) -> String {
        match &self.signature {
            Some(signature) => format!("ring keeper: {} {} in {signature}", self.did, self.position),
            None => format!(
                "ring keeper: {} {} did not land for certain; the next pass looks for it in the tree",
                self.did, self.position
            ),
        }
    }
}

/// Keeps the ring's positions until `stop` is set: a pass, a wait, and again. The wait is
/// `quiet` after a pass that left nothing to do, and `every` after one that did something or
/// left something waiting. A pass that fails, because the chain or the prover cannot be reached, is reported and the
/// next one tries again: a keeper that gave up would leave every position unkept. Once an
/// hour it reports what the whole service asked of the RPC and of the pool's indexer.
pub fn run(worker: &Worker, every: Duration, quiet: Duration, stop: &AtomicBool, report: &mut dyn FnMut(&str)) {
    let shared = &worker.shared;
    shared.keeper_every.store(every.as_secs().max(1), Ordering::Relaxed);
    let quiet = quiet.max(every);
    let mut watch = Watch::default();
    let (mut metered, mut before) = (Instant::now(), chain::usage());
    while !stop.load(Ordering::Relaxed) {
        match worker.pass(&mut watch, Instant::now()) {
            Ok(passed) => {
                // What others did comes first: a position opened past this service is kept
                // like any other, and one another keeper ended is not tried again.
                if !passed.found.is_empty() {
                    report(&format!(
                        "ring keeper: the chain shows {} change(s) to the book that no request of this service made",
                        passed.found.len()
                    ));
                }
                if let Some(error) = &passed.unread {
                    report(&format!(
                        "ring keeper: the chain could not be read for what others did, and the next pass will try \
                         again: {error}"
                    ));
                }
                passed.kept.iter().for_each(|done| report(&done.line()));
            }
            Err(error) => report(&format!(
                "ring keeper: a pass failed and the next will try again: {error:#}"
            )),
        }
        if metered.elapsed() >= Duration::from_secs(3_600) {
            let now = chain::usage();
            report(&format!(
                "ring venue: the RPC and the pool's indexer were asked {} in the last {} minute(s)",
                chain::usage_line(&before, &now),
                metered.elapsed().as_secs() / 60
            ));
            (metered, before) = (Instant::now(), now);
        }
        // Waited in short steps, so a stop is heard within one of them.
        let wait = if watch.rested() { quiet } else { every };
        let until = Instant::now() + wait;
        while !stop.load(Ordering::Relaxed) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(Duration::from_millis(200)));
        }
    }
    shared.keeper_every.store(0, Ordering::Relaxed);
}

/// A keeper's transaction, proved: the instruction, the note it writes and what that does to the
/// book.
struct Made {
    instruction: Instruction,
    did: &'static str,
    kind: &'static str,
    written: SppProofOutputUtxo,
    effect: Effect,
    deadline: u64,
}

fn bytes32(text: &str) -> Result<[u8; 32]> {
    hex::decode(text)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| anyhow!("a position's record is damaged"))
}

impl Worker<'_> {
    /// Brings the book to what the chain shows, and gives what that changed: what others did to
    /// the ring's positions that no request of this service made
    /// (`docs/collateral_and_makers_spec.md`, section 17). The whole of the ring's record is
    /// read, or nothing is changed.
    pub fn follow(&self) -> Result<Vec<Effect>> {
        let shared = &self.shared;
        let notes = {
            let mut examined = shared
                .examined
                .lock()
                .map_err(|_| anyhow!("the record of what was read is locked"))?;
            recover::read_notes(self.chain, &shared.addresses, &mut examined)?
        };
        let mut journal = shared.journal.lock().map_err(|_| anyhow!("the journal is locked"))?;
        let effects = recover::catch_up(
            &journal.positions(),
            &journal.left_behind(),
            &|hash| journal.has_seen(hash),
            &notes,
            shared.addresses.tree_id,
        );
        for effect in &effects {
            journal.found(effect.clone())?;
        }
        Ok(effects)
    }

    /// One pass of a keeper that carries `watch` from pass to pass, at `now`. It asks which
    /// transactions last named the ring's program and the perps program. If both are the ones
    /// the chain was last read under, with nothing then left to do, the pass ends there.
    /// Otherwise the book is brought to what the chain shows ([`Worker::follow`]) and passed
    /// over ([`Worker::keep_pass`]).
    pub fn pass(&self, watch: &mut Watch, now: Instant) -> Result<Passed> {
        let shared = &self.shared;
        // asked before anything is read, so that a transaction that lands meanwhile shows as
        // a change on the next pass
        let heads = (
            self.chain.newest(&sdk::program_id())?,
            self.chain.newest(&shared.addresses.perps_program())?,
        );
        if watch.ring.as_ref().is_none_or(|(seen, _)| *seen != heads.0) {
            watch.ring = Some((heads.0.clone(), now));
        }
        let settling = watch
            .ring
            .as_ref()
            .is_some_and(|(_, since)| now.saturating_duration_since(*since) < INDEXER_SETTLES);
        let unanswered = |shared: &super::service::Shared| -> Result<bool> {
            Ok(!shared
                .journal
                .lock()
                .map_err(|_| anyhow!("the journal is locked"))?
                .open_intents()
                .is_empty())
        };
        let rested = watch.rested.as_ref() == Some(&heads) && watch.read_by.is_some_and(|by| now < by);
        if rested && !settling && !unanswered(shared)? {
            shared.kept_at.store(wall_clock(), Ordering::Relaxed);
            return Ok(Passed::default());
        }
        // The ring's record changes only by a transaction that names the ring's program, and
        // reading it is the costly request: a change to the perps program alone, such as a
        // mark that moved, has the book passed over and the record left unread.
        let due = watch.read_by.is_none_or(|by| now >= by);
        let (found, unread) = if due || settling || watch.followed.as_ref() != Some(&heads.0) {
            match self.follow() {
                Ok(found) => {
                    watch.followed = Some(heads.0.clone());
                    (found, None)
                }
                Err(error) => {
                    watch.followed = None;
                    (Vec::new(), Some(format!("{error:#}")))
                }
            }
        } else {
            (Vec::new(), None)
        };
        watch.rested = None;
        let pass = self.keep_pass()?;
        if found.is_empty()
            && unread.is_none()
            && pass.kept.is_empty()
            && !pass.waiting
            && !settling
            && !unanswered(shared)?
        {
            watch.rested = Some(heads);
            watch.read_by = Some(now + READ_AT_LEAST);
        }
        Ok(Passed {
            read: true,
            found,
            unread,
            kept: pass.kept,
        })
    }

    /// One pass over the book: every position the rules say to liquidate or to close against its
    /// maker's short pool is, one transaction at a time. A position that cannot be acted on now
    /// is left for the next pass, and one failure does not stop the others.
    pub fn keep(&self) -> Result<Vec<Kept>> {
        Ok(self.keep_pass()?.kept)
    }

    /// [`Worker::keep`], and whether anything waits for the next pass. Every account the rules
    /// read is asked for in one request: each position's market and maker, the makers' pools
    /// and the insurance fund. They are read again after a transaction of this pass, which
    /// moves them.
    pub fn keep_pass(&self) -> Result<Pass> {
        self.settle()?;
        let shared = &self.shared;
        let positions = shared
            .journal
            .lock()
            .map_err(|_| anyhow!("the journal is locked"))?
            .positions();
        let mut wanted: Vec<Pubkey> = positions
            .iter()
            .filter_map(|position| held_of(position).ok())
            .flat_map(|held| {
                let accounts = shared.perps(held.market, held.days);
                [accounts.terms, accounts.maker, accounts.insurance, accounts.pool]
            })
            .collect();
        wanted.sort();
        wanted.dedup();
        let read = |wanted: &[Pubkey]| -> Result<HashMap<Pubkey, Vec<u8>>> {
            Ok(wanted
                .iter()
                .copied()
                .zip(self.chain.accounts(wanted)?)
                .filter_map(|(key, data)| Some((key, data?)))
                .collect())
        };
        let mut held = read(&wanted)?;
        let mut pass = Pass::default();
        for position in positions {
            match self.keep_one(&position, &held) {
                Ok(Outcome::Did(done)) => {
                    pass.kept.push(done);
                    held = read(&wanted)?;
                }
                Ok(Outcome::Waiting) => pass.waiting = true,
                Ok(Outcome::Healthy) => {}
                Err(error) => {
                    pass.waiting = true;
                    eprintln!(
                        "ring keeper: the position {} was left for the next pass: {error:#}",
                        position.commitment
                    );
                }
            }
        }
        shared.kept_at.store(wall_clock(), Ordering::Relaxed);
        Ok(pass)
    }

    /// Acts on one position if the rules say to, at the chain as `read` has it.
    fn keep_one(&self, position: &Booked, read: &HashMap<Pubkey, Vec<u8>>) -> Result<Outcome> {
        let shared = &self.shared;
        let held = held_of(position)?;
        let margin = position.margin;
        let accounts = shared.perps(held.market, held.days);
        let (Some(terms), Some(maker)) = (read.get(&accounts.terms), read.get(&accounts.maker)) else {
            return Ok(Outcome::Healthy);
        };
        let fund = tokens_in(read.get(&accounts.insurance), &accounts.insurance)?;
        // The rules refuse a healthy position, and a winner while its maker's pool covers it.
        let liquidation = collateral::liquidation(&held, margin, terms, fund).ok();
        let reduction = match liquidation {
            Some(_) => None,
            None => {
                let pool = tokens_in(read.get(&accounts.pool), &accounts.pool)?;
                collateral::reduction(&held, margin, terms, maker, pool, fund).ok()
            }
        };
        if liquidation.is_none() && reduction.is_none() {
            return Ok(Outcome::Healthy);
        }
        let tree = shared.addresses.tree();
        let Some(leaf) = self.chain.leaves(&tree, &[bytes32(&position.hash)?])?[0] else {
            // the indexer has not seen the position's note yet
            return Ok(Outcome::Waiting);
        };
        let _turn = self.turn().map_err(|refusal| anyhow!("{}", refusal.message))?;
        let now = self.chain_now().map_err(|refusal| anyhow!("{}", refusal.message))?;
        let made = self.make(position, &held, leaf, liquidation, reduction, now + KEEPER_SECS)?;
        let id = hex::encode(
            made.written
                .hash(shared.addresses.tree_id)
                .map_err(|error| anyhow!("{error:?}"))?,
        );
        // Recorded before it is sent: from this line on the note may be on chain, and the
        // service must be able to tell its member's wallet of it.
        let journal = || shared.journal.lock().map_err(|_| anyhow!("the journal is locked"));
        journal()?.intended(&id, made.kind, made.deadline, Some(made.effect))?;
        let (landed, signature) = match self.chain.send(&[made.instruction], self.relayer, &[self.relayer]) {
            Ok(signature) => {
                let signature = signature.to_string();
                journal()?.answered(&id, true, Some(signature.clone()))?;
                (true, Some(signature))
            }
            Err(error) => {
                if send_failure(&format!("{error:#}")).is_final {
                    journal()?.answered(&id, false, None)?;
                }
                (false, None)
            }
        };
        Ok(Outcome::Did(Kept {
            position: position.commitment.clone(),
            did: made.did,
            landed,
            signature,
        }))
    }

    /// The keeper's transaction for one position: the position's note in, one note out, the
    /// pool's proof and the ring's proof.
    fn make(
        &self,
        position: &Booked,
        held: &sdk::Held,
        leaf: u64,
        liquidation: Option<collateral::Liquidation>,
        reduction: Option<collateral::Reduction>,
        deadline: u64,
    ) -> Result<Made> {
        let shared = &self.shared;
        let relayer = self.relayer.pubkey();
        let tree = shared.addresses.tree();
        let tree_id = shared.addresses.tree_id;
        let mint = shared.addresses.usdc_mint();
        let usdc = shared.instance.usdc().map_err(|error| anyhow!("{error}"))?;
        let till = shared.till();
        let accounts = shared.perps(held.market, held.days);
        let venue_key = self.venue.pool.viewing_pubkey();
        let margin = position.margin;
        let position_in = sdk::authority_input(
            usdc,
            margin,
            bytes32(&position.blinding)?,
            Some(held.data_hash()?),
            tree_id,
            leaf,
        )?;

        // What the transaction writes, and what crosses between the notes and the till.
        struct Plan {
            did: &'static str,
            kind: &'static str,
            amount: u64,
            /// What the note it writes is: the position, smaller, or what is left for its member.
            opening: sdk::Opening,
            /// What is left open: its size, its funding index and its margin.
            left: Option<(u64, i64, u64)>,
            /// The market's funding index the position is settled to.
            funding: i64,
            /// Raw USDC out of the notes to the till, or, negative, from the till into them.
            out_of_the_notes: i64,
        }
        let end = sdk::Opening::Settlement {
            commitment: held.commitment,
        };
        let plan = match (liquidation, reduction) {
            (Some(worked_out), _) => {
                let owed = u64::try_from(worked_out.flows.to_trader)?;
                match worked_out.left {
                    Some(left) => {
                        let (lots, funding, margin_left) = (
                            left.lots.unsigned_abs(),
                            left.funding_entry,
                            u64::try_from(left.margin)?,
                        );
                        Plan {
                            did: "liquidated_part",
                            kind: "liquidate",
                            amount: margin_left,
                            opening: sdk::Opening::Position(sdk::Held {
                                lots,
                                funding_entry: funding,
                                ..*held
                            }),
                            left: Some((lots, funding, margin_left)),
                            funding,
                            out_of_the_notes: worked_out.out_of_the_notes,
                        }
                    }
                    None => Plan {
                        did: "liquidated",
                        kind: "liquidate",
                        amount: owed,
                        opening: end,
                        left: None,
                        funding: worked_out.funding,
                        out_of_the_notes: worked_out.out_of_the_notes,
                    },
                }
            }
            (None, Some(worked_out)) => {
                let owed = u64::try_from(worked_out.flows.to_trader)?;
                Plan {
                    did: "reduced",
                    kind: "reduce",
                    amount: owed,
                    opening: end,
                    left: None,
                    funding: worked_out.funding,
                    // the margin is in the position's note: the till pays in the rest
                    out_of_the_notes: i64::try_from(margin)? - i64::try_from(owed)?,
                }
            }
            (None, None) => return Err(anyhow!("the rules say to leave this position")),
        };
        let crossing = plan.out_of_the_notes.unsigned_abs();
        let settlement = (crossing > 0).then_some(SettlementTransfer::Spl {
            mint: address(&mint),
            is_deposit: plan.out_of_the_notes < 0,
            amount: crossing,
            user_spl_token: address(&till),
        });
        let crossing_accounts = match plan.out_of_the_notes {
            0 => None,
            out if out > 0 => Some(to_the_till(mint, till)),
            _ => Some(from_the_till(mint, till)),
        };
        let mut outputs = vec![
            sdk::authority_output(venue_key, usdc, plan.amount, [0u8; 32], Some(plan.opening.data_hash()?))?,
            sdk::compact(),
        ];
        let (transaction, _) = sdk::ring_transaction(
            tree_id,
            &self.venue.pool,
            vec![position_in.clone()],
            &mut outputs,
            &[(sdk::untraced_tag(), venue_key)],
            &relayer,
            deadline,
            settlement,
        )?;
        // No member's key: the authority's note needs no secret, and the program signs for it.
        let pool_proof = self.proofs().authority(&transaction)?;
        let written = outputs.swap_remove(0);
        let facts = sdk::KeeperFacts {
            usdc_mint: address(&mint),
            position: *held,
            margin,
            deadline,
        };
        let blinding = transaction
            .private_tx_blinding()
            .map_err(|error| anyhow!("{error:?}"))?;
        let proof = match plan.left {
            Some((lots, funding, margin_left)) => sdk::liquidate_witness(
                &facts,
                &position_in,
                &written,
                lots,
                funding,
                margin_left,
                blinding,
                tree_id,
                &pool_proof.private_tx_hash,
            )?
            .prove(),
            None => sdk::end_witness(
                &facts,
                &position_in,
                &written,
                plan.amount,
                blinding,
                tree_id,
                &pool_proof.private_tx_hash,
            )?
            .prove(),
        }
        .map_err(|error| anyhow!("the keeper's proof: {error:?}"))?;
        let proof = sdk::proof_of(&proof);
        // The instruction states the note it writes, whole: its member reads it from the chain.
        let stated = sdk::Left {
            lots: plan.left.map_or(0, |(lots, _, _)| lots),
            funding: plan.funding,
            amount: plan.amount,
            blinding: written.blinding,
        };
        let instruction = match plan.kind {
            "liquidate" => sdk::liquidate(
                relayer,
                &accounts,
                // the keeper's half of the penalty goes where the relayer's test USDC is
                token_account(&relayer, &mint),
                tree,
                proof,
                held,
                margin,
                &stated,
                pool_proof,
                crossing_accounts,
            )?,
            _ => sdk::reduce(
                relayer,
                &accounts,
                tree,
                proof,
                held,
                margin,
                &stated,
                pool_proof,
                crossing_accounts,
            )?,
        };
        let effect = match plan.left {
            Some((lots, funding, _)) => Effect::Written {
                position: booked(
                    &sdk::Held {
                        lots,
                        funding_entry: funding,
                        ..*held
                    },
                    &written,
                    tree_id,
                )?,
            },
            None => Effect::Ended {
                left: Left {
                    commitment: position.commitment.clone(),
                    amount: written.amount,
                    blinding: hex::encode(written.blinding),
                    hash: hex::encode(written.hash(tree_id).map_err(|error| anyhow!("{error:?}"))?),
                },
            },
        };
        Ok(Made {
            instruction,
            did: plan.did,
            kind: plan.kind,
            written,
            effect,
            deadline,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_pass_did_is_one_line_of_the_log() {
        let landed = Kept {
            position: "ab".repeat(32),
            did: "liquidated_part",
            landed: true,
            signature: Some("5sig".into()),
        };
        assert_eq!(
            landed.line(),
            format!("ring keeper: liquidated_part {} in 5sig", "ab".repeat(32))
        );
        assert_eq!(landed.json()["did"], "liquidated_part");
        let unsure = Kept {
            landed: false,
            signature: None,
            did: "reduced",
            ..landed
        };
        assert!(unsure.line().contains("reduced") && unsure.line().contains("did not land for certain"));
    }
}
