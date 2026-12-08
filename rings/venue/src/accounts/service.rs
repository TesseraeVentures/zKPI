//! The ring service on account notes: what a member's wallet calls. It quotes, gives test USDC,
//! says where notes sit in the pool's tree, and for a request a member signed makes the two
//! proofs and sends the transaction, paying for it as the relayer.
//!
//! One transaction is made at a time. A member's every request spends their account note, and a
//! quote holds only while no other trade lands in the same slot, so there is nothing to gain
//! from making two at once.
//!
//! What the service is trusted with: it sees every note a request opens, the member's nullifier
//! secret and a position's closing secret, so it can tell which requests are one wallet's. It
//! cannot sign for a member. Every request carries the member's signature over the transaction,
//! a close and a claim too, and the pool's circuit checks it. The amounts are not sent: the
//! service works them out from the quote's terms with the rules' own functions, as the wallet
//! did, and a request whose amounts are not the rules' cannot be rebuilt.
//!
//! Every request is written to the journal before it is sent. So a request the service has no
//! record of was never sent, and a wallet may give it up once its deadline is past.

use std::collections::BTreeSet;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use solana_signer::Signer;
use spr_interface::pda;
use spr_program::instruction::{
    DepositAsset, DepositSplAccounts, TransactInterfaceTransferAccounts, TransactSplDepositAccounts,
    TransactSplWithdrawalAccounts,
};
use spr_transaction::instructions::transact::SppProofOutputUtxo;
use whether_perps_ring_sdk::{self as sdk, collateral, rules};
use whether_perps_ring_wallet::{
    format_fixed, wire::member_address, Answer, Ask, Built, Instance, Parts, Proved, Quoted, Request, Seen, Told,
    Watch, LOT_PLACES, PRICE_PLACES, USDC_PLACES,
};

use super::journal::{Booked, Effect, Grant, Journal};
use super::listing::Listing;
use super::quotes::{self, Asked, Chained, Kind};
use crate::chain::{address, custom_code, Chain};
use crate::http::{Refusal, Reply};
use crate::instance::Addresses;
use crate::keys::VenueKeys;
use crate::prove::{Proofs, INDEXER_PATIENCE};
use crate::token::{create_token_account, token_account, TOKEN_PROGRAM};

/// How long before its deadline a request must arrive: the time to prove and send it.
pub const LEAST_LEFT_SECS: u64 = 12;
/// How far off the deadline of a request that carries no quote may be.
pub const FARTHEST_DEADLINE_SECS: u64 = 3_600;
/// How many notes one call may ask the place of.
pub const MAX_LEAVES: usize = 64;
/// How many requests may wait for the one being made before the next is told to come back.
pub const MAX_WAITING: usize = 4;
/// How long after its deadline a request with no clear answer is still treated as one that may
/// have landed: the indexer may be that far behind the chain.
pub const GRACE_SECS: u64 = 120;

/// What every worker shares: the instance, and the two things that must be one.
pub struct Shared {
    pub listing: Listing,
    /// Where the instance is on chain. Its perps program is the one with collateral, and its
    /// house is the maker whose curve the ring trades on.
    pub addresses: Addresses,
    pub instance: Instance,
    pub journal: Mutex<Journal>,
    /// Held while a transaction is made and sent.
    pub work: Mutex<()>,
    pub waiting: Mutex<usize>,
    /// The requests being worked on now, by id. One id is worked on once at a time, so what is
    /// said of a request is never contradicted by a second copy of it.
    pub in_flight: Mutex<BTreeSet<String>>,
    /// How often the keeper passes over the book, in seconds. Zero while no keeper runs.
    pub keeper_every: AtomicU64,
    /// When the keeper last finished a pass, in seconds of this machine's clock. Zero until it
    /// has.
    pub kept_at: AtomicU64,
    /// What the ring program's instructions on chain stated, as far as they were read.
    pub examined: Mutex<super::recover::Examined>,
}

/// This machine's clock, in seconds.
pub(super) fn wall_clock() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// One worker: its own connection to the chain, and the keys the service signs with.
pub struct Worker<'a> {
    pub chain: &'a Chain,
    pub shared: Arc<Shared>,
    pub relayer: &'a Keypair,
    pub venue: &'a VenueKeys,
    pub prover_url: String,
}

fn ok(body: Value) -> Reply {
    Reply { status: 200, body }
}

pub(super) fn unavailable(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(503, "unavailable", format!("The venue could not do this now: {error}"))
}

pub(super) fn chain_trouble(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(502, "chain", format!("The chain did not answer: {error}"))
}

fn usdc_text(raw: u64) -> String {
    format_fixed(i128::from(raw), USDC_PLACES)
}

fn done(id: &str, landed: bool, signature: Option<String>) -> Answer {
    Answer::Done {
        id: id.to_string(),
        landed,
        signature,
    }
}

/// What the page is told when the chain turned a transaction down. `is_final` says whether it
/// can still land: a program's own refusal is final, anything else is not known.
pub struct SendFailure {
    pub refusal: Refusal,
    pub is_final: bool,
}

pub fn send_failure(text: &str) -> SendFailure {
    // The chain's own words go to the service's log, for whoever runs it. The page is told what
    // it can act on. Neither carries the RPC's address: the chain's errors have it cut out.
    eprintln!("ring service: a transaction was turned down: {text}");
    let refused = |status: u16, code: &'static str, message: &str| SendFailure {
        refusal: Refusal::new(status, code, message),
        is_final: true,
    };
    match custom_code(text) {
        // the perps program: no price, another update in force, the curve fills no more this
        // way or is past the limit; the ring: a fill that is not the whole size at the limit
        Some(524..=527 | 607..=609) => refused(
            409,
            "moved",
            "The maker's price moved before your trade landed, so nothing happened. Ask for a new quote.",
        ),
        Some(606) => refused(
            409,
            "expired",
            "The request ran out before it landed. Nothing happened.",
        ),
        Some(610) => refused(400, "proof", "The ring did not accept the proof of this request."),
        Some(620) => refused(
            409,
            "margin",
            "That would leave the position with less than its initial margin. Nothing happened.",
        ),
        Some(514) => refused(409, "pool", "The maker's pool cannot pay this now. Nothing happened."),
        Some(code) => SendFailure {
            refusal: Refusal::new(
                502,
                "chain",
                format!("The chain refused the transaction (error {code}). Nothing happened."),
            ),
            is_final: true,
        },
        None => SendFailure {
            refusal: Refusal::new(
                502,
                "chain",
                "The chain gave no clear answer. The request may still land: the wallet will show it if it does.",
            ),
            is_final: false,
        },
    }
}

impl Shared {
    pub fn new(listing: Listing, addresses: Addresses, venue: &VenueKeys, journal: Journal) -> Result<Self> {
        listing.check()?;
        addresses.check()?;
        anyhow::ensure!(
            listing.network == addresses.network,
            "the listing and the instance name different networks"
        );
        let till = token_account(&sdk::authority_pda(), &addresses.usdc_mint());
        let instance = Instance {
            ring_program: addresses.ring_program.clone(),
            usdc_mint: addresses.usdc_mint.clone(),
            usdc_asset_id: addresses.usdc_asset_id,
            tree: addresses.tree.clone(),
            tree_id: addresses.tree_id,
            relayer: addresses.relayer.clone(),
            venue_viewing_key: hex::encode(venue.pool.viewing_pubkey().as_bytes()),
            till: till.to_string(),
        };
        instance.check().map_err(|error| anyhow!("{error}"))?;
        Ok(Shared {
            listing,
            addresses,
            instance,
            journal: Mutex::new(journal),
            work: Mutex::new(()),
            waiting: Mutex::new(0),
            in_flight: Mutex::new(BTreeSet::new()),
            keeper_every: AtomicU64::new(0),
            kept_at: AtomicU64::new(0),
            examined: Mutex::new(super::recover::Examined::new()),
        })
    }

    /// The maker whose curve the ring trades on.
    pub fn maker(&self) -> Pubkey {
        self.addresses.house()
    }

    /// The ring's till.
    pub fn till(&self) -> Pubkey {
        token_account(&sdk::authority_pda(), &self.addresses.usdc_mint())
    }

    /// The perps program's accounts a trade in `number` at `days` touches.
    pub fn perps(&self, number: u16, days: u16) -> sdk::CollateralAccounts {
        collateral::accounts(
            &self.addresses.perps_program(),
            &self.maker(),
            (number, days),
            self.till(),
            TOKEN_PROGRAM,
        )
    }

    /// What `ring/info` answers: everything fixed about the instance. All public.
    pub fn info(&self) -> Value {
        let mut markets = serde_json::Map::new();
        for (name, tenor, number, days) in self.listing.keys() {
            let accounts = self.perps(number, days);
            let entry = markets
                .entry(name.clone())
                .or_insert_with(|| json!({"number": number, "tenors": {}}));
            entry["tenors"][tenor] = json!({
                "days": days,
                "terms": accounts.terms.to_string(),
                "market": accounts.market.to_string(),
            });
        }
        json!({
            "network": self.listing.network, "test_tokens": true,
            "perps_program": self.addresses.perps_program,
            "ring_program": self.addresses.ring_program,
            "pool_program": Pubkey::new_from_array(spr_interface::SHIELDED_POOL_PROGRAM_ID).to_string(),
            "maker": self.addresses.house,
            "usdc_mint": self.addresses.usdc_mint, "usdc_decimals": USDC_PLACES,
            "allowance": self.listing.allowance,
            "max_order_lots": self.listing.max_order_lots,
            "quote_seconds": self.listing.quote_seconds,
            "faucet": {"amount": self.listing.faucet.amount, "per_address_hours": self.listing.faucet.per_address_hours},
            "markets": markets,
            "wallet": self.instance,
            "notices": {
                "test": "This is a test on Solana devnet. The tokens are test tokens and are worth nothing.",
                "limit": "You trade at your limit price of {limit}. If the maker's price at the moment of the trade is better than your limit, the maker keeps the difference. If it is worse, the trade does not happen.",
                "margin": "A position that falls below its maintenance margin is liquidated: part or all of it is closed at the mark, and a penalty is taken from its margin.",
                "prover": "Your requests are proved on our server, which sees which wallet made them. The chain does not.",
                "signed": "Every request is signed on your device, a close too. Our server proves it and sends it, and cannot change what you signed.",
                "setup": "The proof keys for this test come from one setup run by Whether, not from a ceremony.",
                "ring": "A ring with few members hides little, and a close can often be matched to its open by its market, side and size.",
                "withdraw": "Taking test USDC out of your account is public: the chain shows the amount and the address it is paid to. It does not show whose account it left.",
            },
        })
    }
}

/// Holds a place in the line for the one transaction being made. Dropping it gives the place up.
pub(super) struct Turn<'a> {
    shared: &'a Shared,
    _work: std::sync::MutexGuard<'a, ()>,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if let Ok(mut waiting) = self.shared.waiting.lock() {
            *waiting = waiting.saturating_sub(1);
        }
    }
}

/// One request's hold on its id while it is worked on. Dropping it lets the id go.
struct Claim<'a> {
    shared: &'a Shared,
    id: String,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if let Ok(mut in_flight) = self.shared.in_flight.lock() {
            in_flight.remove(&self.id);
        }
    }
}

/// A refusal of a request that was not sent, with the answer that says so. The wallet takes the
/// answer and puts back what the request had spoken for, so nothing is left waiting on an
/// answer that will never come.
fn not_sent(refusal: Refusal, id: &str) -> Reply {
    let mut body = refusal.json();
    body["answer"] = json!(done(id, false, None));
    Reply {
        status: refusal.status,
        body,
    }
}

/// The pool's accounts for USDC that leaves the ring's notes for the till.
pub(super) fn to_the_till(mint: Pubkey, till: Pubkey) -> TransactInterfaceTransferAccounts {
    TransactInterfaceTransferAccounts::SplWithdrawal(TransactSplWithdrawalAccounts {
        mint,
        spl_interface: pda::spl_interface(&mint),
        user_token_account: till,
        token_program: TOKEN_PROGRAM,
    })
}

/// The pool's accounts for USDC the till pays into the ring's notes. The ring's authority owns
/// the till, and the ring program signs for it.
pub(super) fn from_the_till(mint: Pubkey, till: Pubkey) -> TransactInterfaceTransferAccounts {
    TransactInterfaceTransferAccounts::SplDeposit(TransactSplDepositAccounts {
        mint,
        spl_interface: pda::spl_interface(&mint),
        token_authority: sdk::authority_pda(),
        user_token_account: till,
        token_program: TOKEN_PROGRAM,
    })
}

fn bytes32(text: &str) -> Option<[u8; 32]> {
    hex::decode(text).ok().and_then(|bytes| bytes.try_into().ok())
}

/// A position's note as the book holds it: what the note commits to, and its opening.
pub(super) fn booked(held: &sdk::Held, note: &SppProofOutputUtxo, tree_id: u16) -> Result<Booked> {
    Ok(Booked {
        commitment: hex::encode(held.commitment),
        maker: hex::encode(held.maker),
        market: held.market,
        days: held.days,
        sell: held.sell,
        lots: held.lots,
        entry: held.entry,
        funding_entry: held.funding_entry,
        margin: note.amount,
        blinding: hex::encode(note.blinding),
        hash: hex::encode(note.hash(tree_id).map_err(|error| anyhow!("{error:?}"))?),
    })
}

/// What a booked position's note commits to.
pub(super) fn held_of(booked: &Booked) -> Result<sdk::Held> {
    let damaged = || anyhow!("a position's record is damaged");
    Ok(sdk::Held {
        maker: bytes32(&booked.maker).ok_or_else(damaged)?,
        market: booked.market,
        days: booked.days,
        sell: booked.sell,
        lots: booked.lots,
        entry: booked.entry,
        funding_entry: booked.funding_entry,
        commitment: bytes32(&booked.commitment).ok_or_else(damaged)?,
    })
}

/// What a member's request does to the book of positions if it lands.
fn effect_of(built: &Built, tree_id: u16) -> Result<Option<Effect>> {
    let written = || {
        built
            .position()
            .ok_or_else(|| anyhow!("the request writes no position"))
    };
    Ok(match &built.parts {
        Parts::Open { .. }
        | Parts::Fund { .. }
        | Parts::Withdraw { .. }
        | Parts::EnterContract { .. }
        | Parts::ClaimContract { .. } => None,
        Parts::Trade { held, .. } | Parts::Margin { held, .. } => Some(Effect::Written {
            position: booked(held, written()?, tree_id)?,
        }),
        Parts::Close { held, .. } => Some(Effect::Closed {
            commitment: hex::encode(held.commitment),
        }),
        Parts::Claim { commitment, .. } => Some(Effect::Claimed {
            commitment: hex::encode(commitment),
        }),
    })
}

/// A position as the rules take it, from its note's data and the margin the note holds.
fn position_of(held: &sdk::Held, margin: u64) -> Result<rules::Position, Refusal> {
    let too_large = || Refusal::bad("The position is too large.");
    let size = i64::try_from(held.lots).map_err(|_| too_large())?;
    Ok(rules::Position {
        lots: if held.sell { -size } else { size },
        entry: held.entry,
        margin: i64::try_from(margin).map_err(|_| too_large())?,
        funding_entry: held.funding_entry,
    })
}

impl Worker<'_> {
    pub(super) fn proofs(&self) -> Proofs<'_> {
        Proofs {
            chain: self.chain,
            tree: self.shared.addresses.tree(),
            prover_url: self.prover_url.clone(),
        }
    }

    pub(super) fn journal(&self) -> Result<std::sync::MutexGuard<'_, Journal>, Refusal> {
        self.shared
            .journal
            .lock()
            .map_err(|_| unavailable("its records are locked"))
    }

    pub(super) fn chain_now(&self) -> Result<u64, Refusal> {
        let (_, now) = self.chain.clock().map_err(chain_trouble)?;
        Ok(u64::try_from(now).unwrap_or(0))
    }

    /// Waits for the turn to make a transaction, unless too many already wait.
    pub(super) fn turn(&self) -> Result<Turn<'_>, Refusal> {
        {
            let mut waiting = self
                .shared
                .waiting
                .lock()
                .map_err(|_| unavailable("its line is broken"))?;
            if *waiting >= MAX_WAITING {
                return Err(Refusal::new(
                    503,
                    "busy",
                    "The venue is busy. Try again in a few seconds.",
                ));
            }
            *waiting += 1;
        }
        match self.shared.work.lock() {
            Ok(work) => Ok(Turn {
                shared: &self.shared,
                _work: work,
            }),
            Err(_) => {
                if let Ok(mut waiting) = self.shared.waiting.lock() {
                    *waiting = waiting.saturating_sub(1);
                }
                Err(unavailable("its line is broken"))
            }
        }
    }

    /// Takes hold of a request by its id, unless a copy of the same request is being worked on
    /// now.
    fn claim(&self, id: &str) -> Result<Claim<'_>, Refusal> {
        let mut in_flight = self
            .shared
            .in_flight
            .lock()
            .map_err(|_| unavailable("its line is broken"))?;
        if !in_flight.insert(id.to_string()) {
            return Err(Refusal::new(
                409,
                "busy",
                "This request is already being made. Wait for its answer.",
            ));
        }
        Ok(Claim {
            shared: &self.shared,
            id: id.to_string(),
        })
    }

    /// Whether the account note a request writes is in the pool's tree: if it is, the request
    /// landed, whatever was or was not heard of its send.
    fn made(&self, id: &str) -> Result<bool, Refusal> {
        let hash: [u8; 32] = hex::decode(id)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| unavailable("a request's id is damaged"))?;
        Ok(self
            .chain
            .leaves(&self.shared.addresses.tree(), &[hash])
            .map_err(chain_trouble)?[0]
            .is_some())
    }

    fn answered(&self, answer: Answer) -> Reply {
        ok(json!({"network": self.shared.listing.network, "test_tokens": true, "answer": answer}))
    }

    /// What is already known of a request with this id, before any work is done on it: its
    /// answer if it landed or can no longer land, a refusal while an earlier send of it may
    /// still land, and nothing if it is new.
    fn known(&self, id: &str) -> Result<Option<Reply>, Refusal> {
        if let Some(answer) = self.journal()?.answer(id).cloned() {
            if matches!(answer, Answer::Done { landed: true, .. }) {
                return Ok(Some(self.answered(answer)));
            }
        }
        let Some(intent) = self.journal()?.intent(id).cloned() else {
            return Ok(None);
        };
        if self.made(id)? {
            self.journal()?.answered(id, true, None).map_err(unavailable)?;
            return Ok(Some(self.answered(done(id, true, None))));
        }
        if self.chain_now()? <= intent.deadline + GRACE_SECS {
            return Err(Refusal::new(
                409,
                "busy",
                "This request was sent and the chain has not answered yet. It may still land.",
            ));
        }
        self.journal()?.answered(id, false, None).map_err(unavailable)?;
        Ok(Some(not_sent(
            Refusal::new(
                409,
                "expired",
                "This request ran out before it landed. Nothing happened.",
            ),
            id,
        )))
    }

    /// Answers for every request that was to be sent and has no answer in the records: one whose
    /// account note is in the tree landed, and one whose deadline is well past did not. This is
    /// what makes a crash between a send and its record harmless.
    pub fn settle(&self) -> Result<()> {
        let locked = || anyhow!("the journal is locked");
        let pending = self.shared.journal.lock().map_err(|_| locked())?.open_intents();
        if pending.is_empty() {
            return Ok(());
        }
        let tree = self.shared.addresses.tree();
        let (_, now) = self.chain.clock()?;
        let now = u64::try_from(now).unwrap_or(0);
        for (id, intent) in pending {
            let hash: [u8; 32] = hex::decode(&id)
                .ok()
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(|| anyhow!("a request's record is damaged"))?;
            let landed = self.chain.leaves(&tree, &[hash])?[0].is_some();
            let mut journal = self.shared.journal.lock().map_err(|_| locked())?;
            if landed {
                journal.answered(&id, true, None)?;
            } else if now > intent.deadline + GRACE_SECS {
                journal.answered(&id, false, None)?;
            }
        }
        Ok(())
    }

    /// A market's terms as the chain holds them now.
    fn listed(&self, number: u16, days: u16) -> Result<rules::Listed, Refusal> {
        let account = self.shared.perps(number, days).terms;
        let data = self
            .chain
            .account(&account)
            .map_err(chain_trouble)?
            .ok_or_else(|| Refusal::new(409, "not_published", "The market is not on chain yet."))?;
        rules::listed_of(&data).ok_or_else(|| unavailable("the market's account is not a market's terms"))
    }

    /// `GET quote`.
    pub fn quote(&self, query: &[(String, String)]) -> Result<Value, Refusal> {
        let asked = Asked::parse(query, &self.shared.listing)?;
        let accounts = self.shared.perps(asked.number, asked.days);
        let not_there = || Refusal::new(409, "not_published", "The market is not on chain yet.");
        let mut read = self
            .chain
            .accounts(&[accounts.terms, accounts.market])
            .map_err(chain_trouble)?
            .into_iter();
        let terms = read.next().flatten().ok_or_else(not_there)?;
        let market = read.next().flatten().ok_or_else(not_there)?;
        let listed =
            rules::listed_of(&terms).ok_or_else(|| unavailable("the market's account is not a market's terms"))?;
        // the curve as a fill on chain prices against it: with the cap of the market's terms,
        // which the maker's own account does not hold
        let curve = collateral::market_of(&market)
            .map_err(unavailable)?
            .priced(&collateral::terms_of(&terms).map_err(unavailable)?);
        let (slot, now) = self.chain.clock().map_err(chain_trouble)?;
        quotes::answer(
            &self.shared.listing,
            &self.venue.quotes,
            &asked,
            &Chained {
                maker: &self.shared.maker(),
                listed: &listed,
                curve: &curve,
                slot,
                now: u64::try_from(now).unwrap_or(0),
            },
        )
    }

    /// `POST ring/leaves`: where notes sit in the tree, by hash.
    pub fn leaves(&self, body: &Value) -> Result<Value, Refusal> {
        let asked = body["hashes"]
            .as_array()
            .filter(|hashes| hashes.len() <= MAX_LEAVES)
            .ok_or_else(|| {
                Refusal::bad(format!(
                    "`hashes` is a list of at most {MAX_LEAVES} note hashes in hex."
                ))
            })?;
        let mut hashes = Vec::with_capacity(asked.len());
        for hash in asked {
            let bytes: [u8; 32] = hash
                .as_str()
                .and_then(|text| hex::decode(text).ok())
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(|| Refusal::bad("A note hash is 32 bytes in hex."))?;
            hashes.push(bytes);
        }
        let found = self
            .chain
            .leaves(&self.shared.addresses.tree(), &hashes)
            .map_err(chain_trouble)?;
        let mut leaves = serde_json::Map::new();
        for (hash, leaf) in hashes.iter().zip(found) {
            leaves.insert(hex::encode(hash), json!(leaf));
        }
        Ok(json!({"leaves": leaves}))
    }

    /// `POST ring/faucet`: test USDC for a member's address, shielded into the ring from the
    /// relayer as a plain note of the member's. A member who was served within the faucet's wait
    /// is told so, with the grant they already have, in case its answer was lost.
    pub fn faucet(&self, body: &Value) -> Result<Reply, Refusal> {
        let text = body["address"]
            .as_str()
            .ok_or_else(|| Refusal::bad("`address` is the wallet's address."))?;
        let member = member_address(text).map_err(|_| Refusal::bad("`address` is not a wallet's address."))?;
        let key = member.to_string();
        let owner_hash = member.owner_hash().map_err(unavailable)?;
        let now = self.chain_now()?;
        let wait = self.shared.listing.faucet.per_address_hours * 3_600;
        let _turn = self.turn()?;
        if let Some(grant) = self.journal()?.grant_of(&key).cloned() {
            if now < grant.at + wait {
                return Ok(Reply {
                    status: 429,
                    body: json!({
                        "error": "faucet_wait",
                        "message": format!("This wallet was given test USDC less than {} hours ago.", self.shared.listing.faucet.per_address_hours),
                        "again_at": grant.at + wait,
                        "answer": Answer::Grant { amount: grant.amount, blinding: grant.blinding, signature: grant.signature },
                    }),
                });
            }
        }
        let amount = self.shared.listing.faucet_amount().map_err(unavailable)?;
        let index = self.journal()?.next_grant();
        let blinding = self.venue.blinding("faucet", index);
        let mint = self.shared.addresses.usdc_mint();
        let from = DepositAsset::Spl(DepositSplAccounts {
            mint: address(&mint),
            user_token: address(&token_account(&self.relayer.pubkey(), &mint)),
            token_program: address(&TOKEN_PROGRAM),
        });
        let deposit =
            sdk::ring_deposit(from, &owner_hash, amount, &blinding, sdk::untraced_tag()).map_err(unavailable)?;
        let instruction =
            sdk::shield(self.shared.addresses.tree(), self.relayer.pubkey(), vec![deposit]).map_err(unavailable)?;
        let signature = self
            .chain
            .send(&[instruction], self.relayer, &[self.relayer])
            .map(|signature| signature.to_string())
            .map_err(|error| send_failure(&format!("{error:#}")).refusal)?;
        let grant = Grant {
            index,
            amount,
            blinding: hex::encode(blinding),
            signature: signature.clone(),
            at: now,
        };
        self.journal()?.granted(&key, grant.clone()).map_err(unavailable)?;
        Ok(ok(json!({
            "network": self.shared.listing.network, "test_tokens": true,
            "amount": usdc_text(amount), "signature": signature,
            "answer": Answer::Grant { amount, blinding: grant.blinding, signature },
        })))
    }

    /// Terms a request carries, held to what the venue quoted and to the chain as it stands.
    fn accept(&self, terms: &Quoted, kind: Kind, now: u64) -> Result<(), Refusal> {
        quotes::accept(&self.venue.quotes, terms, kind, now, LEAST_LEFT_SECS)?;
        let moved = || {
            Refusal::new(
                409,
                "moved",
                "The market's terms changed since the quote. Ask for a new one.",
            )
        };
        let listing = &self.shared.listing;
        if !listing.lists(&terms.market, &terms.tenor, terms.number, terms.days)
            || terms.maker != self.shared.addresses.house
        {
            return Err(moved());
        }
        if !quotes::still_stands(terms, &self.listed(terms.number, terms.days)?) {
            return Err(moved());
        }
        Ok(())
    }

    /// Whether a request may be proved and sent now: its deadline, its quote if it carries one,
    /// and what the chain would refuse it for.
    fn check(&self, request: &Request, built: &Built) -> Result<(), Refusal> {
        let now = self.chain_now()?;
        match &built.parts {
            Parts::Trade { terms, .. } => {
                let max = self.shared.listing.max_order().map_err(unavailable)?;
                if terms.lots > max {
                    return Err(Refusal::bad(format!(
                        "An order is at most {} lots.",
                        self.shared.listing.max_order_lots
                    )));
                }
                self.accept(terms, Kind::Open, now)
            }
            Parts::Close { terms, .. } => self.accept(terms, Kind::Close, now),
            other => {
                if now + LEAST_LEFT_SECS >= request.deadline || request.deadline > now + FARTHEST_DEADLINE_SECS {
                    return Err(Refusal::new(
                        409,
                        "expired",
                        "The request's deadline is past or too far off. Make it again.",
                    ));
                }
                let Parts::Margin {
                    held,
                    margin_before,
                    margin_after,
                    ..
                } = other
                else {
                    return Ok(());
                };
                if held.maker != self.shared.maker().to_bytes()
                    || !self.shared.listing.lists_number(held.market, held.days)
                {
                    return Err(Refusal::bad("The position is not one of this venue's markets."));
                }
                let after = i64::try_from(*margin_after).map_err(|_| Refusal::bad("The margin is too large."))?;
                rules::check_margin(
                    &position_of(held, *margin_before)?,
                    after,
                    &self.listed(held.market, held.days)?,
                )
                .map_err(|_| {
                    Refusal::new(
                        409,
                        "margin",
                        "That would leave the position with less than its initial margin.",
                    )
                })
            }
        }
    }

    /// The pool's proof and the ring's proof of a request, and the instructions of the
    /// transaction that carries both: the ring's own, and before it, for a withdrawal, the one
    /// that makes the token account it pays if that is not there, or for entering a KPI
    /// contract, the Ed25519 check of the maker's signed quote.
    fn prove(&self, built: &Built) -> Result<Vec<Instruction>> {
        let before = match &built.parts {
            // The relayer pays the account's rent, as it pays a member's place in the register.
            Parts::Withdraw { to, .. } => vec![create_token_account(
                &self.relayer.pubkey(),
                to,
                &self.shared.addresses.usdc_mint(),
            )],
            Parts::EnterContract {
                contract,
                maker,
                quoter,
                stake,
                quote_units,
                price,
                last_slot,
                quote_id,
                quote_signature,
                ..
            } => {
                let kpi_program = self
                    .linked_kpi_program()
                    .map_err(|r| anyhow!("{}", r.message))?
                    .ok_or_else(|| anyhow!("the privacy ring has no linked program/kpi"))?;
                let message = kpi_quote_bytes(
                    &kpi_program,
                    maker,
                    &sdk::authority_pda(),
                    contract,
                    stake.side,
                    *quote_units,
                    *price,
                    *last_slot,
                    *quote_id,
                );
                vec![ed25519_check_ix(quoter, quote_signature, &message)]
            }
            _ => Vec::new(),
        };
        let mut instructions = before;
        instructions.push(self.prove_ring(built)?);
        Ok(instructions)
    }

    /// The ring's own instruction for a request, with both proofs.
    fn prove_ring(&self, built: &Built) -> Result<Instruction> {
        let shared = &self.shared;
        let transaction = &built.transaction;
        let relayer = self.relayer.pubkey();
        let tree = shared.addresses.tree();
        let tree_id = shared.addresses.tree_id;
        let mint = shared.addresses.usdc_mint();
        let usdc = address(&mint);
        let till = shared.till();
        let pool_proof = self
            .proofs()
            .member(transaction, &built.owner, built.signature, &built.nullifier_key)?;
        let blinding = transaction
            .private_tx_blinding()
            .map_err(|error| anyhow!("{error:?}"))?;
        let pool_hash = pool_proof.private_tx_hash;
        let failed = |what: &'static str| move |error| anyhow!("the proof of {what}: {error:?}");
        match &built.parts {
            Parts::Open { funding } => {
                let (witness, tag) = sdk::open_witness(
                    &usdc,
                    funding,
                    built.account(),
                    &built.owner.signing_pubkey,
                    &built.nullifier_key,
                    blinding,
                    tree_id,
                    &pool_hash,
                )?;
                let proof = sdk::proof_of(&witness.prove().map_err(failed("an account opened"))?);
                sdk::open(relayer, tree, proof, tag, pool_proof)
            }
            Parts::Fund { account, funding } => {
                let witness =
                    sdk::fund_witness(&usdc, account, funding, built.account(), blinding, tree_id, &pool_hash)?;
                let proof = sdk::proof_of(&witness.prove().map_err(failed("an account funded"))?);
                sdk::fund(relayer, tree, proof, pool_proof)
            }
            Parts::Trade {
                terms,
                account,
                list,
                place,
                held,
                close_key,
                ..
            } => {
                let witness = sdk::open_position_witness(
                    &sdk::OpenPositionFacts {
                        usdc_mint: usdc,
                        position: *held,
                        margin_per_lot: u64::try_from(terms.initial_per_lot)?,
                        deadline: terms.deadline,
                    },
                    account,
                    built.position().ok_or_else(|| anyhow!("a trade writes its position"))?,
                    built.account(),
                    list,
                    *place,
                    *close_key,
                    blinding,
                    tree_id,
                    &pool_hash,
                )?;
                let proof = sdk::proof_of(&witness.prove().map_err(failed("a position opened"))?);
                anyhow::ensure!(
                    held.lots == terms.lots && held.entry == terms.limit,
                    "the position is not the one the quote's terms give"
                );
                let (margin, _) = sdk::margin_of(u64::try_from(terms.initial_per_lot)?, held.lots)?;
                sdk::open_position(
                    relayer,
                    &shared.perps(terms.number, terms.days),
                    tree,
                    proof,
                    held,
                    margin,
                    witness.position.blinding,
                    terms.sequence,
                    pool_proof,
                    to_the_till(mint, till),
                )
            }
            Parts::Close {
                terms,
                account,
                list,
                place,
                position,
                held,
                margin,
                close_secret,
                out_of_the_notes,
            } => {
                let witness = sdk::close_position_witness(
                    &sdk::ClosePositionFacts {
                        usdc_mint: usdc,
                        position: *held,
                        margin: *margin,
                        deadline: terms.deadline,
                    },
                    account,
                    position,
                    built.account(),
                    list,
                    *place,
                    *close_secret,
                    blinding,
                    tree_id,
                    &pool_hash,
                )?;
                let proof = sdk::proof_of(&witness.prove().map_err(failed("a position closed"))?);
                let crossing = match out_of_the_notes {
                    0 => None,
                    out if *out > 0 => Some(to_the_till(mint, till)),
                    _ => Some(from_the_till(mint, till)),
                };
                sdk::close_position(
                    relayer,
                    &shared.perps(terms.number, terms.days),
                    tree,
                    proof,
                    held,
                    *margin,
                    terms.limit,
                    terms.sequence,
                    pool_proof,
                    crossing,
                )
            }
            Parts::Margin {
                account,
                position,
                held,
                margin_before,
                margin_after,
                close_secret,
            } => {
                let witness = sdk::margin_witness(
                    &sdk::MarginFacts {
                        usdc_mint: usdc,
                        position: *held,
                        margin_before: *margin_before,
                        margin_after: *margin_after,
                        deadline: transaction.external_data.expiry_unix_ts,
                    },
                    account,
                    position,
                    built
                        .position()
                        .ok_or_else(|| anyhow!("a change of margin writes its position"))?,
                    built.account(),
                    *close_secret,
                    blinding,
                    tree_id,
                    &pool_hash,
                )?;
                let proof = sdk::proof_of(&witness.prove().map_err(failed("a change of margin"))?);
                sdk::adjust_margin(
                    relayer,
                    &shared.perps(held.market, held.days),
                    tree,
                    proof,
                    held,
                    *margin_before,
                    *margin_after,
                    witness.position_after.blinding,
                    pool_proof,
                )
            }
            Parts::Claim {
                account,
                list,
                place,
                settlement,
                close_secret,
                ..
            } => {
                let witness = sdk::claim_witness(
                    &usdc,
                    account,
                    settlement,
                    built.account(),
                    list,
                    *place,
                    *close_secret,
                    transaction.external_data.expiry_unix_ts,
                    blinding,
                    tree_id,
                    &pool_hash,
                )?;
                let proof = sdk::proof_of(&witness.prove().map_err(failed("a settlement note claimed"))?);
                sdk::claim(relayer, tree, proof, pool_proof)
            }
            Parts::Withdraw {
                account, token_account, ..
            } => {
                // Nothing is written but the account note: what is taken out leaves the pool.
                let witness =
                    sdk::withdraw_witness(&usdc, account, built.account(), None, blinding, tree_id, &pool_hash)?;
                let proof = sdk::proof_of(&witness.prove().map_err(failed("a withdrawal"))?);
                sdk::withdraw(
                    relayer,
                    tree,
                    proof,
                    pool_proof,
                    vec![TransactInterfaceTransferAccounts::SplWithdrawal(
                        TransactSplWithdrawalAccounts {
                            mint,
                            spl_interface: pda::spl_interface(&mint),
                            user_token_account: *token_account,
                            token_program: TOKEN_PROGRAM,
                        },
                    )],
                )
            }
            Parts::EnterContract {
                account,
                list,
                place,
                contract,
                maker,
                stake,
                quote_units,
                price,
                last_slot,
                quote_id,
                close_key,
                ..
            } => {
                let kpi_program = self
                    .linked_kpi_program()
                    .map_err(|r| anyhow!("{}", r.message))?
                    .ok_or_else(|| anyhow!("the privacy ring has no linked program/kpi"))?;
                let contract_note = built
                    .position()
                    .ok_or_else(|| anyhow!("entering a contract writes its contract note"))?;
                let witness = sdk::enter_contract_witness(
                    &sdk::ContractFacts {
                        usdc_mint: usdc,
                        stake: *stake,
                        deadline: transaction.external_data.expiry_unix_ts,
                    },
                    account,
                    contract_note,
                    built.account(),
                    list,
                    *place,
                    *close_key,
                    blinding,
                    tree_id,
                    &pool_hash,
                )?;
                let proof = sdk::proof_of(&witness.prove().map_err(failed("a contract entered"))?);
                let kpi = kpi_accounts_for(kpi_program, *contract, *maker, Some(*quote_id), till);
                sdk::enter_contract_ix(
                    relayer,
                    tree,
                    &kpi,
                    proof,
                    stake,
                    *quote_units,
                    *price,
                    *last_slot,
                    *quote_id,
                    contract_note.blinding,
                    pool_proof,
                    to_the_till(mint, till),
                )
            }
            Parts::ClaimContract {
                account,
                list,
                place,
                contract_note,
                contract,
                maker,
                stake,
                payout,
                refund,
                close_secret,
            } => {
                let kpi_program = self
                    .linked_kpi_program()
                    .map_err(|r| anyhow!("{}", r.message))?
                    .ok_or_else(|| anyhow!("the privacy ring has no linked program/kpi"))?;
                let witness = sdk::claim_contract_witness(
                    &sdk::ContractFacts {
                        usdc_mint: usdc,
                        stake: *stake,
                        deadline: transaction.external_data.expiry_unix_ts,
                    },
                    account,
                    contract_note,
                    built.account(),
                    list,
                    *place,
                    *close_secret,
                    blinding,
                    tree_id,
                    &pool_hash,
                )?;
                let proof = sdk::proof_of(&witness.prove().map_err(failed("a contract claimed"))?);
                let kpi = kpi_accounts_for(kpi_program, *contract, *maker, None, till);
                let crossing = if *payout > 0 {
                    Some(from_the_till(mint, till))
                } else {
                    None
                };
                sdk::claim_contract_ix(
                    relayer,
                    tree,
                    &kpi,
                    proof,
                    stake,
                    *refund,
                    pool_proof,
                    crossing,
                )
            }
        }
    }

    /// What a request that landed did, as the page shows it. Every figure is the request's own:
    /// the member signed it, and the chain held the transaction to it.
    fn shown(&self, built: &Built) -> Value {
        let account = usdc_text(built.account().amount);
        let lots = |raw: u64| format_fixed(i128::from(raw), LOT_PLACES);
        let price = |raw: i64| format_fixed(i128::from(raw), PRICE_PLACES);
        let side = |sell: bool| if sell { "sell" } else { "buy" };
        match &built.parts {
            Parts::Open { .. } | Parts::Fund { .. } | Parts::Claim { .. } => json!({"account": account}),
            Parts::Withdraw { amount, to, .. } => json!({
                "account": account,
                "amount": usdc_text(*amount), "to": to.to_string(),
            }),
            Parts::Trade {
                terms,
                held,
                margin,
                fee,
                ..
            } => json!({
                "account": account,
                "market": terms.market, "tenor": terms.tenor, "side": side(held.sell),
                "lots": lots(terms.lots), "limit": price(terms.limit),
                "margin": usdc_text(*margin), "fee": usdc_text(*fee),
            }),
            Parts::Close {
                terms,
                held,
                margin,
                out_of_the_notes,
                ..
            } => json!({
                "account": account,
                "market": terms.market, "tenor": terms.tenor,
                // the fill is the other side of the position
                "side": side(!held.sell),
                "lots": lots(terms.lots), "limit": price(terms.limit),
                "margin": usdc_text(*margin),
                // what the close added to the margin it gave back: the result less the fee
                "paid": format_fixed(-i128::from(*out_of_the_notes), USDC_PLACES),
            }),
            Parts::Margin {
                margin_before,
                margin_after,
                ..
            } => json!({
                "account": account,
                "margin_before": usdc_text(*margin_before), "margin": usdc_text(*margin_after),
            }),
            Parts::EnterContract {
                contract,
                stake,
                fee,
                price: quote_price,
                ..
            } => json!({
                "account": account,
                "contract": contract.to_string(),
                "side": stake.side,
                "units": stake.units,
                "cost": usdc_text(stake.cost),
                "fee": usdc_text(*fee),
                "price": price(*quote_price),
            }),
            Parts::ClaimContract {
                contract,
                stake,
                payout,
                refund,
                ..
            } => json!({
                "account": account,
                "contract": contract.to_string(),
                "side": stake.side,
                "units": stake.units,
                "payout": usdc_text(*payout),
                "refund": refund,
            }),
        }
    }

    /// `POST ring/request`: a request a member's wallet signed. It is rebuilt, held to the quote
    /// and the chain, proved, recorded and sent.
    pub fn request(&self, body: &Value) -> Result<Reply, Refusal> {
        let request: Request = serde_json::from_value(body["request"].clone())
            .map_err(|error| Refusal::bad(format!("`request` is what the wallet returned: {error}")))?;
        let built = request
            .rebuild(&self.shared.instance)
            .map_err(|error| Refusal::new(400, error.code.as_str(), error.message))?;
        let id = built.id().map_err(unavailable)?;
        let kind = request.body.kind();
        let effect = effect_of(&built, self.shared.addresses.tree_id).map_err(unavailable)?;

        // From here the request has an id, so every refusal says whether it was sent.
        let _claim = self.claim(&id)?;
        if let Some(known) = self.known(&id)? {
            return Ok(known);
        }
        let prepared = (|| -> Result<_, Refusal> {
            self.check(&request, &built)?;
            let turn = self.turn()?;
            let instructions = self
                .prove(&built)
                .map_err(|error| Refusal::new(400, "proof", format!("The request could not be proved: {error:#}")))?;
            // Recorded before it is sent: from this line on the request may be on chain.
            self.journal()?
                .intended(&id, kind, request.deadline, effect.clone())
                .map_err(unavailable)?;
            Ok((turn, instructions))
        })();
        let (_turn, instructions) = match prepared {
            Ok(prepared) => prepared,
            Err(refusal) => {
                // Refused before it was sent. If the note it would make is in the tree all the
                // same, an earlier copy of it landed, and that is the answer.
                if self.made(&id)? {
                    let mut journal = self.journal()?;
                    // A service that lost its records is told of the request again here, and
                    // books what it did.
                    if journal.intent(&id).is_none() {
                        journal
                            .intended(&id, kind, request.deadline, effect)
                            .map_err(unavailable)?;
                    }
                    journal.answered(&id, true, None).map_err(unavailable)?;
                    drop(journal);
                    return Ok(self.answered(done(&id, true, None)));
                }
                return Ok(not_sent(refusal, &id));
            }
        };
        match self.chain.send(&instructions, self.relayer, &[self.relayer]) {
            Ok(signature) => {
                let signature = signature.to_string();
                self.journal()?
                    .answered(&id, true, Some(signature.clone()))
                    .map_err(unavailable)?;
                let mut body = self.shown(&built);
                body["network"] = json!(self.shared.listing.network);
                body["test_tokens"] = json!(true);
                body["kind"] = json!(kind);
                body["signature"] = json!(signature);
                body["answer"] = json!(done(&id, true, Some(signature)));
                Ok(ok(body))
            }
            Err(error) => {
                let failure = send_failure(&format!("{error:#}"));
                let mut body = failure.refusal.json();
                if failure.is_final {
                    self.journal()?.answered(&id, false, None).map_err(unavailable)?;
                    body["answer"] = json!(done(&id, false, None));
                } else {
                    // Its record stays open: the tree will say whether it landed.
                    body["may_land"] = json!(true);
                }
                Ok(Reply {
                    status: failure.refusal.status,
                    body,
                })
            }
        }
    }

    /// `GET ring/request?id=`: the venue's answer to a request, for a wallet that lost it. Three
    /// answers: the answer, `pending` while the request may still land, and `unknown` when the
    /// venue never sent it.
    pub fn answer(&self, query: &[(String, String)]) -> Result<Value, Refusal> {
        self.settle().map_err(chain_trouble)?;
        let id = query
            .iter()
            .find(|(key, _)| key == "id")
            .map(|(_, value)| value.as_str())
            .filter(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| Refusal::bad("`id` is a request's id: 32 bytes in hex."))?;
        if let Some(answer) = self.journal()?.answer(id) {
            return Ok(json!({"answer": answer}));
        }
        // No answer yet is not the same as never seen: a request that is being worked on, or was
        // sent and may still land, is pending, and the wallet must go on waiting for it.
        let in_flight = self
            .shared
            .in_flight
            .lock()
            .map_err(|_| unavailable("its line is broken"))?
            .contains(id);
        if in_flight || self.journal()?.intent(id).is_some() {
            return Err(Refusal::new(
                409,
                "pending",
                "The venue is working on this request, or sent it and has no answer yet.",
            ));
        }
        Err(Refusal::new(
            404,
            "unknown",
            "The venue has no record of a request with this id: it was never sent.",
        ))
    }

    /// `POST ring/positions`: what has become of a wallet's positions. A member has no part in
    /// a liquidation or in a close against a short pool, so their wallet learns of one here: the
    /// position is smaller, or it has ended and a settlement note waits to be claimed. Each
    /// position is asked about with the close key that opens its commitment, which only the
    /// member's wallet and the venue hold.
    pub fn positions(&self, body: &Value) -> Result<Value, Refusal> {
        let watch: Watch = serde_json::from_value(body.clone())
            .map_err(|error| Refusal::bad(format!("The body is what the wallet's watch returned: {error}")))?;
        if watch.positions.len() > sdk::empty_list().len() {
            return Err(Refusal::bad("An account holds at most that many positions."));
        }
        let member =
            member_address(&watch.address).map_err(|_| Refusal::bad("`address` is not a wallet's address."))?;
        let owner_hash = member.owner_hash().map_err(unavailable)?;
        self.settle().map_err(chain_trouble)?;
        // What the book says of each, and the note to find in the tree for it.
        let mut asked = Vec::new();
        {
            let journal = self.journal()?;
            for watched in &watch.positions {
                let opens = bytes32(&watched.close_key)
                    .and_then(|key| sdk::commitment(&owner_hash, &key).ok())
                    .is_some_and(|commitment| hex::encode(commitment) == watched.id);
                if !opens {
                    return Err(Refusal::bad(
                        "A position is asked about with the close key that opens its commitment.",
                    ));
                }
                let found = match (journal.position(&watched.id), journal.left(&watched.id)) {
                    (Some(open), _) => Some((
                        open.hash.clone(),
                        Seen::Open {
                            lots: open.lots,
                            funding_entry: open.funding_entry,
                            margin: open.margin,
                            blinding: open.blinding.clone(),
                            leaf: 0,
                        },
                    )),
                    (None, Some(left)) => Some((
                        left.hash.clone(),
                        Seen::Ended {
                            amount: left.amount,
                            blinding: left.blinding.clone(),
                            leaf: 0,
                        },
                    )),
                    (None, None) => None,
                };
                asked.push((watched.id.clone(), found));
            }
        }
        let hashes: Vec<[u8; 32]> = asked
            .iter()
            .filter_map(|(_, found)| found.as_ref())
            .map(|(hash, _)| bytes32(hash).ok_or_else(|| unavailable("a position's record is damaged")))
            .collect::<Result<_, _>>()?;
        let mut leaves = self
            .chain
            .leaves(&self.shared.addresses.tree(), &hashes)
            .map_err(chain_trouble)?
            .into_iter();
        let mut positions = std::collections::BTreeMap::new();
        for (id, found) in asked {
            // A note the indexer has not seen yet is not told of: the wallet asks again.
            let seen = found.and_then(|(_, seen)| {
                let leaf = leaves.next().flatten()?;
                Some(match seen {
                    Seen::Open {
                        lots,
                        funding_entry,
                        margin,
                        blinding,
                        ..
                    } => Seen::Open {
                        lots,
                        funding_entry,
                        margin,
                        blinding,
                        leaf,
                    },
                    Seen::Ended { amount, blinding, .. } => Seen::Ended { amount, blinding, leaf },
                })
            });
            positions.insert(id, seen);
        }
        serde_json::to_value(Told { positions }).map_err(unavailable)
    }

    /// `POST ring/audit`: the proof that shows a member's account note to their auditor
    /// (`docs/collateral_and_makers_spec.md`, section 17.12). The wallet sends the note opened,
    /// the member's nullifier secret and the member's signature for showing this note and its
    /// list to one auditor. The answer is the proof and the two roots it was made at. Nothing is
    /// sent to the chain and nothing is recorded.
    ///
    /// The service proves only what the member signed for, and it cannot make that signature.
    /// It refuses a note that is spent already: an auditor would refuse it too.
    pub fn audit(&self, body: &Value) -> Result<Value, Refusal> {
        let ask: Ask = serde_json::from_value(body["ask"].clone())
            .map_err(|error| Refusal::bad(format!("`ask` is what the wallet's ask_account returned: {error}")))?;
        let asked = ask
            .open(&self.shared.instance)
            .map_err(|error| Refusal::bad(error.message))?;
        let tree = self.shared.addresses.tree();
        let behind = || {
            Refusal::new(
                409,
                "account",
                "That is not the account note that stands now: it has been spent. Bring the wallet up to date and ask \
                 again.",
            )
        };
        // Asked once, with no waiting: a note with another list than the member's own, or with
        // another balance, is a note the tree does not hold.
        let in_tree = self
            .chain
            .leaves(&tree, &[asked.account.utxo_hash])
            .map_err(chain_trouble)?;
        if in_tree.first().copied().flatten().is_none() {
            return Err(Refusal::new(
                409,
                "account",
                "The pool's tree holds no account note like that one. If the wallet has just made a request, ask \
                 again in a moment.",
            ));
        }
        if self
            .chain
            .nullifier_spent(&tree, &asked.account.nullifier)
            .map_err(chain_trouble)?
        {
            return Err(behind());
        }
        let state = self
            .chain
            .state_proofs(&tree, &[asked.account.utxo_hash], INDEXER_PATIENCE)
            .map_err(chain_trouble)?
            .pop()
            .ok_or_else(|| chain_trouble("the indexer gave no proof of the account note"))?;
        let absent = self
            .chain
            .unspent_proofs(&tree, &[asked.account.nullifier], INDEXER_PATIENCE)
            .map_err(chain_trouble)?
            .pop()
            .ok_or_else(|| chain_trouble("the indexer gave no proof that the account note is unspent"))?;
        let witness = sdk::audit_witness(
            &address(&self.shared.addresses.usdc_mint()),
            &asked.account,
            &asked.owner.signing_pubkey,
            &asked.nullifier_key,
            &asked.challenge,
            state,
            absent,
        )
        .map_err(|error| Refusal::bad(format!("{error:#}")))?;
        let proof = witness.prove().map_err(|error| {
            // The witness was held to the note and to the indexer's two proofs before this, so
            // a proof that cannot be made is the service's trouble and not the member's.
            eprintln!("ring service: the proof of an account shown could not be made: {error:?}");
            unavailable("the proof could not be made")
        })?;
        serde_json::to_value(Proved::of(
            &witness.utxo_root,
            &witness.nullifier_root,
            &sdk::proof_of(&proof),
        ))
        .map_err(unavailable)
    }

    /// `GET health`.
    pub fn health(&self) -> Result<Value, Refusal> {
        let (slot, now) = self.chain.clock().map_err(chain_trouble)?;
        let relayer = self.relayer.pubkey();
        let lamports = self.chain.lamports(&relayer).map_err(chain_trouble)?;
        let mint = self.shared.addresses.usdc_mint();
        let float = self
            .chain
            .token_balance(&token_account(&relayer, &mint))
            .map_err(chain_trouble)?
            .unwrap_or(0);
        // The till is empty between instructions. Anything in it was left by a transaction the
        // ring should have refused.
        let till = self.chain.token_balance(&self.shared.till()).map_err(chain_trouble)?;
        let faucet = self.shared.listing.faucet_amount().map_err(unavailable)?;
        // The keeper is late when it runs and has not finished a pass in three of its waits and
        // the time one of its transactions has to land.
        let every = self.shared.keeper_every.load(Ordering::Relaxed);
        let kept_at = self.shared.kept_at.load(Ordering::Relaxed);
        let keeper_late = every > 0 && wall_clock().saturating_sub(kept_at) > 3 * every + super::keeper::KEEPER_SECS;
        let journal = self.journal()?;
        Ok(json!({
            "ok": true, "network": self.shared.listing.network, "test_tokens": true,
            "slot": slot, "clock": now,
            "relayer_lamports": lamports,
            "relayer_low": lamports < 100_000_000,
            "faucet_usdc": usdc_text(float),
            "faucet_low": float < faucet,
            "till": till.map(usdc_text),
            "unanswered": journal.open_intents().len(),
            "positions": journal.positions().len(),
            "unclaimed": journal.unclaimed(),
            "keeper_seconds": (every > 0).then_some(every),
            "keeper_last_pass": (kept_at > 0).then_some(kept_at),
            "keeper_late": keeper_late,
        }))
    }

    /// Reads the `program/kpi` program id registered on the ring's `["kpi_config"]` PDA.
    fn linked_kpi_program(&self) -> Result<Option<Pubkey>, Refusal> {
        let data = self
            .chain
            .account(&sdk::kpi_config_pda())
            .map_err(chain_trouble)?;
        Ok(data.as_deref().and_then(parse_ring_kpi_config))
    }

    /// `GET api/kpi/info`: live on-chain verification of the bidirectional CPI link between
    /// `rings/program` and `program/kpi`, plus contract circuit descriptors.
    pub fn kpi_info(&self) -> Result<Value, Refusal> {
        let ring_authority = sdk::authority_pda();
        let kpi_config_pda = sdk::kpi_config_pda();
        let till = self.shared.till();
        let kpi_program = self.linked_kpi_program()?;
        let (kpi_program_config_pda, kpi_ring_pda, authorized_ring) = match kpi_program {
            Some(kpi) => {
                let config_pda = Pubkey::find_program_address(&[b"config"], &kpi).0;
                let ring_pda = Pubkey::find_program_address(&[b"ring"], &kpi).0;
                let data = self.chain.account(&ring_pda).map_err(chain_trouble)?;
                let auth = data.as_deref().and_then(parse_kpi_ring_authority);
                (Some(config_pda), Some(ring_pda), auth)
            }
            None => (None, None, None),
        };
        let linked = authorized_ring == Some(ring_authority);
        Ok(json!({
            "network": self.shared.listing.network,
            "test_tokens": true,
            "ring_program": self.shared.addresses.ring_program,
            "ring_authority_pda": ring_authority.to_string(),
            "ring_till": till.to_string(),
            "kpi_config_pda": kpi_config_pda.to_string(),
            "kpi_program": kpi_program.map(|p| p.to_string()),
            "kpi_program_config_pda": kpi_program_config_pda.map(|p| p.to_string()),
            "kpi_ring_pda": kpi_ring_pda.map(|p| p.to_string()),
            "kpi_authorized_ring": authorized_ring.map(|p| p.to_string()),
            "linked": linked,
            "circuits": {
                "enter_contract": {
                    "tag": 16,
                    "witness": "EnterContractWitness",
                    "cpi": "EnterViaRing",
                },
                "claim_contract": {
                    "tag": 17,
                    "witness": "ClaimContractWitness",
                    "cpi": "ClaimViaRing",
                    "refund": false,
                },
                "refund_contract": {
                    "tag": 17,
                    "witness": "ClaimContractWitness",
                    "cpi": "RefundViaRing",
                    "refund": true,
                },
            },
            "prover_circuits": [
                "open", "fund", "withdraw", "trade", "margin", "close", "claim",
                "enter_contract", "claim_contract"
            ],
        }))
    }

    /// `GET api/kpi/accounts?contract=<pubkey>[&maker=<pubkey>[&quote_id=<u64>]]`:
    /// resolves the complete `KpiAccounts` PDA set required by `rings/sdk::enter_contract_ix`
    /// and `claim_contract_ix`, plus the live on-chain state of `contract` if deployed.
    pub fn kpi_accounts(&self, query: &[(String, String)]) -> Result<Value, Refusal> {
        let param = |name: &str| query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        let contract_str = param("contract").ok_or_else(|| Refusal::bad("`contract` is missing."))?;
        let contract: Pubkey = contract_str
            .parse()
            .map_err(|_| Refusal::bad("`contract` is not a valid Solana public key."))?;
        let maker: Option<Pubkey> = match param("maker") {
            Some(text) => Some(
                text.parse()
                    .map_err(|_| Refusal::bad("`maker` is not a valid Solana public key."))?,
            ),
            None => None,
        };
        let quote_id: Option<u64> = match param("quote_id") {
            Some(text) => Some(
                text.parse::<u64>()
                    .map_err(|_| Refusal::bad("`quote_id` must be an unsigned integer."))?,
            ),
            None => None,
        };
        let kpi_program = self.linked_kpi_program()?.ok_or_else(|| {
            Refusal::new(
                409,
                "not_linked",
                "No `program/kpi` instance is linked on this Privacy Ring.",
            )
        })?;
        let config = Pubkey::find_program_address(&[b"config"], &kpi_program).0;
        let ring_pda = Pubkey::find_program_address(&[b"ring"], &kpi_program).0;
        let escrow = Pubkey::find_program_address(&[b"escrow", contract.as_ref()], &kpi_program).0;
        let treasury = Pubkey::find_program_address(&[b"treasury"], &kpi_program).0;
        let maker_pda = maker.map(|m| Pubkey::find_program_address(&[b"maker", m.as_ref()], &kpi_program).0);
        let pool = maker.map(|m| Pubkey::find_program_address(&[b"pool", m.as_ref()], &kpi_program).0);
        let used = match (maker, quote_id) {
            (Some(m), Some(qid)) => Some(
                Pubkey::find_program_address(&[b"used", m.as_ref(), &qid.to_le_bytes()], &kpi_program).0,
            ),
            _ => None,
        };
        let contract_state = self
            .chain
            .account(&contract)
            .map_err(chain_trouble)?
            .as_deref()
            .and_then(parse_kpi_contract);
        Ok(json!({
            "network": self.shared.listing.network,
            "kpi_program": kpi_program.to_string(),
            "accounts": {
                "ring_config": sdk::config_pda().to_string(),
                "ring_kpi_config": sdk::kpi_config_pda().to_string(),
                "ring_authority": sdk::authority_pda().to_string(),
                "config": config.to_string(),
                "ring_pda": ring_pda.to_string(),
                "contract": contract.to_string(),
                "escrow": escrow.to_string(),
                "treasury": treasury.to_string(),
                "till": self.shared.till().to_string(),
                "maker": maker_pda.map(|p| p.to_string()),
                "pool": pool.map(|p| p.to_string()),
                "used": used.map(|p| p.to_string()),
                "instructions_sysvar": "Sysvar1nstructions1111111111111111111111111",
                "token_program": TOKEN_PROGRAM.to_string(),
            },
            "contract_state": contract_state,
        }))
    }

    /// `GET api/kpi/quote?contract=<pubkey>&side=<0|1|2>&units=<u64>&price=<i64>[&maker=<pubkey>]`:
    /// validates on-chain contract status and computes exact shielded `EnterContract` escrow
    /// amounts, protocol fee (from live `program/kpi` `Config.fee_bps`), and `KpiAccounts` PDAs.
    pub fn kpi_quote(&self, query: &[(String, String)]) -> Result<Value, Refusal> {
        let param = |name: &str| query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        let contract_str = param("contract").ok_or_else(|| Refusal::bad("`contract` is missing."))?;
        let contract: Pubkey = contract_str
            .parse()
            .map_err(|_| Refusal::bad("`contract` is not a valid Solana public key."))?;
        let side: u8 = param("side")
            .ok_or_else(|| Refusal::bad("`side` is missing (0, 1, or 2)."))?
            .parse()
            .map_err(|_| Refusal::bad("`side` must be an integer side index."))?;
        let units: u64 = param("units")
            .ok_or_else(|| Refusal::bad("`units` is missing."))?
            .parse()
            .ok()
            .filter(|&u| u > 0)
            .ok_or_else(|| Refusal::bad("`units` must be a positive integer."))?;
        let price: i64 = param("price")
            .unwrap_or("500000")
            .parse()
            .ok()
            .filter(|&p| p > 0 && p < 1_000_000)
            .ok_or_else(|| Refusal::bad("`price` must be strictly between 0 and 1,000,000 micro-USDC."))?;
        let maker: Pubkey = match param("maker") {
            Some(text) => text
                .parse()
                .map_err(|_| Refusal::bad("`maker` is not a valid Solana public key."))?,
            None => self.shared.maker(),
        };

        let kpi_program = self.linked_kpi_program()?.ok_or_else(|| {
            Refusal::new(
                409,
                "not_linked",
                "No `program/kpi` instance is linked on this Privacy Ring.",
            )
        })?;
        let config_pda = Pubkey::find_program_address(&[b"config"], &kpi_program).0;
        let ring_pda = Pubkey::find_program_address(&[b"ring"], &kpi_program).0;
        let escrow = Pubkey::find_program_address(&[b"escrow", contract.as_ref()], &kpi_program).0;
        let treasury = Pubkey::find_program_address(&[b"treasury"], &kpi_program).0;
        let maker_pda = Pubkey::find_program_address(&[b"maker", maker.as_ref()], &kpi_program).0;
        let pool = Pubkey::find_program_address(&[b"pool", maker.as_ref()], &kpi_program).0;

        let (slot, now) = self.chain.clock().map_err(chain_trouble)?;
        let config_bytes = self
            .chain
            .account(&config_pda)
            .map_err(chain_trouble)?
            .ok_or_else(|| Refusal::new(409, "not_initialized", "The KPI config account is missing."))?;
        let (paused, fee_bps) = parse_kpi_config_fee(&config_bytes)
            .ok_or_else(|| unavailable("could not parse KPI config account"))?;
        if paused {
            return Err(Refusal::new(409, "paused", "New KPI contract entries are paused."));
        }
        let contract_bytes = self
            .chain
            .account(&contract)
            .map_err(chain_trouble)?
            .ok_or_else(|| Refusal::new(404, "unknown_contract", "That KPI contract is not on chain."))?;
        let contract_state = parse_kpi_contract(&contract_bytes)
            .ok_or_else(|| unavailable("could not parse KPI contract account"))?;
        if contract_state["settled"] == Value::Bool(true) {
            return Err(Refusal::new(409, "settled", "That contract is already settled."));
        }
        let close_slot = contract_state["close_slot"].as_u64().unwrap_or(0);
        let levels_len = contract_state["levels"].as_array().map_or(1, Vec::len) as u8;
        let max_sides = if contract_state["kind"] == "slope" { 2 } else { levels_len + 1 };
        if side >= max_sides {
            return Err(Refusal::bad("`side` is out of range for this contract."));
        }

        let payout_total = i128::from(units) * 1_000_000i128;
        let taker_cost = i128::from(units) * i128::from(price);
        let maker_locked = payout_total - taker_cost;
        let fee = (payout_total * i128::from(fee_bps)) / 10_000;
        let total_from_account_note = taker_cost + fee;
        let deadline = u64::try_from(now).unwrap_or(0).saturating_add(self.shared.listing.quote_seconds);

        Ok(json!({
            "network": self.shared.listing.network,
            "slot": slot,
            "open_for_entry": slot < close_slot,
            "close_slot": close_slot,
            "contract": contract.to_string(),
            "maker": maker.to_string(),
            "side": side,
            "units": units,
            "price": price,
            "fee_bps": fee_bps,
            "taker_cost": taker_cost as i64,
            "fee": fee as i64,
            "total_shielded_debit": total_from_account_note as i64,
            "maker_locked": maker_locked as i64,
            "max_payout": payout_total as i64,
            "deadline": deadline,
            "circuit": {
                "name": "enter_contract",
                "instruction_tag": 16,
                "witness": "EnterContractWitness",
                "claim_tag": 17,
            },
            "accounts": {
                "ring_config": sdk::config_pda().to_string(),
                "ring_kpi_config": sdk::kpi_config_pda().to_string(),
                "ring_authority": sdk::authority_pda().to_string(),
                "kpi_program": kpi_program.to_string(),
                "config": config_pda.to_string(),
                "ring_pda": ring_pda.to_string(),
                "contract": contract.to_string(),
                "escrow": escrow.to_string(),
                "treasury": treasury.to_string(),
                "till": self.shared.till().to_string(),
                "maker": maker_pda.to_string(),
                "pool": pool.to_string(),
                "instructions_sysvar": "Sysvar1nstructions1111111111111111111111111",
                "token_program": TOKEN_PROGRAM.to_string(),
            },
            "contract_state": contract_state,
        }))
    }

    /// `GET api/escape-hatch`: direct-to-Solana self-close & shielded withdrawal parameters
    /// so any member can exit positions at the public index or withdraw collateral directly
    /// without depending on the venue matching engine (Spec v1.1 Sec. 10.4 & 11.1).
    pub fn escape_hatch(&self) -> Result<Value, Refusal> {
        let (slot, now) = self.chain.clock().map_err(chain_trouble)?;
        let mut markets = Vec::new();
        for (name, tenor, number, days) in self.shared.listing.keys() {
            let accounts = self.shared.perps(number, days);
            let terms_data = self.chain.account(&accounts.terms).map_err(chain_trouble)?;
            let listed = terms_data.as_deref().and_then(rules::listed_of);
            markets.push(json!({
                "market": name,
                "tenor": tenor,
                "number": number,
                "days": days,
                "terms_pda": accounts.terms.to_string(),
                "maker_market_pda": accounts.market.to_string(),
                "public_index_mark": listed.as_ref().and_then(|l| l.mark),
                "funding_index": listed.as_ref().map(|l| l.funding_index),
                "point_value": listed.as_ref().map(|l| l.rules.point_value),
                "maintenance_per_lot": listed.as_ref().map(|l| l.rules.maintenance_per_lot),
            }));
        }
        Ok(json!({
            "network": self.shared.listing.network,
            "slot": slot,
            "clock": now,
            "operator_required": false,
            "ring_program": self.shared.addresses.ring_program,
            "perps_program": self.shared.addresses.perps_program,
            "pool_program": Pubkey::new_from_array(spr_interface::SHIELDED_POOL_PROGRAM_ID).to_string(),
            "ring_config_pda": sdk::config_pda().to_string(),
            "ring_authority_pda": sdk::authority_pda().to_string(),
            "ring_till": self.shared.till().to_string(),
            "tree": self.shared.addresses.tree,
            "tree_id": self.shared.addresses.tree_id,
            "usdc_mint": self.shared.addresses.usdc_mint,
            "usdc_asset_id": self.shared.addresses.usdc_asset_id,
            "direct_exit_circuits": {
                "self_close_perp": "close_position",
                "self_claim_liquidated": "claim",
                "self_claim_kpi_contract": "claim_contract",
                "shielded_withdraw": "withdraw",
            },
            "markets": markets,
        }))
    }
}

/// Canonical 169-byte `KPIQUOTE` payload signed by a `program/kpi` maker's quoting key.
#[allow(clippy::too_many_arguments)]
fn kpi_quote_bytes(
    kpi_program: &Pubkey,
    maker: &Pubkey,
    taker: &Pubkey,
    contract: &Pubkey,
    side: u8,
    quote_units: u64,
    price: i64,
    last_slot: u64,
    quote_id: u64,
) -> [u8; 169] {
    let mut out = [0u8; 169];
    out[..8].copy_from_slice(b"KPIQUOTE");
    out[8..40].copy_from_slice(kpi_program.as_ref());
    out[40..72].copy_from_slice(maker.as_ref());
    out[72..104].copy_from_slice(taker.as_ref());
    out[104..136].copy_from_slice(contract.as_ref());
    out[136] = side;
    out[137..145].copy_from_slice(&(quote_units as i64).to_le_bytes());
    out[145..153].copy_from_slice(&price.to_le_bytes());
    out[153..161].copy_from_slice(&last_slot.to_le_bytes());
    out[161..169].copy_from_slice(&quote_id.to_le_bytes());
    out
}

/// Solana's native Ed25519SigVerify instruction verifying `signature` by `quoter` over `message`.
fn ed25519_check_ix(quoter: &Pubkey, signature: &[u8; 64], message: &[u8]) -> Instruction {
    let ed25519_id = Pubkey::from_str("Ed25519SigVerify111111111111111111111111111").expect("valid ed25519 id");
    let mut data = Vec::with_capacity(112 + message.len());
    data.extend_from_slice(&[1u8, 0u8]);
    for word in [
        48u16,
        u16::MAX,
        16u16,
        u16::MAX,
        112u16,
        message.len() as u16,
        u16::MAX,
    ] {
        data.extend_from_slice(&word.to_le_bytes());
    }
    data.extend_from_slice(quoter.as_ref());
    data.extend_from_slice(signature);
    data.extend_from_slice(message);
    Instruction {
        program_id: ed25519_id,
        accounts: Vec::new(),
        data,
    }
}

/// Derives the complete `sdk::KpiAccounts` PDA bundle for `EnterContract` / `ClaimContract`.
fn kpi_accounts_for(
    kpi_program: Pubkey,
    contract: Pubkey,
    maker: Pubkey,
    quote_id: Option<u64>,
    till: Pubkey,
) -> sdk::KpiAccounts {
    let config = Pubkey::find_program_address(&[b"config"], &kpi_program).0;
    let ring_pda = Pubkey::find_program_address(&[b"ring"], &kpi_program).0;
    let escrow = Pubkey::find_program_address(&[b"escrow", contract.as_ref()], &kpi_program).0;
    let maker_pda = Pubkey::find_program_address(&[b"maker", maker.as_ref()], &kpi_program).0;
    let pool = Pubkey::find_program_address(&[b"pool", maker.as_ref()], &kpi_program).0;
    let treasury = Pubkey::find_program_address(&[b"treasury"], &kpi_program).0;
    let used = quote_id
        .map(|qid| Pubkey::find_program_address(&[b"used", maker.as_ref(), &qid.to_le_bytes()], &kpi_program).0)
        .unwrap_or_default();
    let instructions_sysvar =
        Pubkey::from_str("Sysvar1nstructions1111111111111111111111111").expect("valid sysvar id");
    sdk::KpiAccounts {
        program: kpi_program,
        config,
        ring_pda,
        contract,
        escrow,
        maker: maker_pda,
        pool,
        used,
        till,
        treasury,
        instructions_sysvar,
        token_program: TOKEN_PROGRAM,
    }
}

/// Parses `program/kpi` `Config` (kind 1, version 1, 216 bytes) -> `(paused, fee_bps)`.
fn parse_kpi_config_fee(d: &[u8]) -> Option<(bool, u16)> {
    if d.len() != 216 || d[0] != 1 || d[1] != 1 {
        return None;
    }
    let paused = d[3] == 1;
    let fee_bps = u16::from_le_bytes(d[6..8].try_into().ok()?);
    Some((paused, fee_bps))
}

/// Parses `rings/program` `["kpi_config"]` PDA (kind 4, version 1, 40 bytes).
fn parse_ring_kpi_config(d: &[u8]) -> Option<Pubkey> {
    if d.len() != 40 || d[0] != 4 || d[1] != 1 {
        return None;
    }
    let key: [u8; 32] = d[8..40].try_into().ok()?;
    Some(Pubkey::new_from_array(key))
}

/// Parses `program/kpi` `["ring"]` PDA (kind 7, version 1, 40 bytes).
fn parse_kpi_ring_authority(d: &[u8]) -> Option<Pubkey> {
    if d.len() != 40 || d[0] != 7 || d[1] != 1 || d[3] != 1 {
        return None;
    }
    let key: [u8; 32] = d[8..40].try_into().ok()?;
    Some(Pubkey::new_from_array(key))
}

/// Parses `program/kpi` `ContractAccount` (kind 3, version 1, >= 72 bytes).
fn parse_kpi_contract(d: &[u8]) -> Option<Value> {
    if d.len() < 72 || d[0] != 3 || d[1] != 1 {
        return None;
    }
    let index = u16::from_le_bytes(d[4..6].try_into().ok()?);
    let epochs = d[6];
    let level_count = d[7] as usize;
    let counted = d[8];
    let settled = d[9] == 1;
    let outcome = d[10];
    let kind = match d[11] {
        0 => "levels",
        1 => "slope",
        _ => "unknown",
    };
    let number = d[12];
    let first_epoch = u64::from_le_bytes(d[16..24].try_into().ok()?);
    let mut levels = Vec::with_capacity(level_count.min(2));
    for at in 0..level_count.min(2) {
        let start = 24 + 8 * at;
        levels.push(i64::from_le_bytes(d[start..start + 8].try_into().ok()?));
    }
    let close_slot = u64::from_le_bytes(d[40..48].try_into().ok()?);
    let timeout_slot = u64::from_le_bytes(d[48..56].try_into().ok()?);
    let open_units = i64::from_le_bytes(d[64..72].try_into().ok()?);
    Some(json!({
        "index": index,
        "kind": kind,
        "number": number,
        "epochs": epochs,
        "first_epoch": first_epoch,
        "levels": levels,
        "counted": counted,
        "settled": settled,
        "outcome": outcome,
        "close_slot": close_slot,
        "timeout_slot": timeout_slot,
        "open_units": open_units,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_send_the_chain_turned_down_is_named_for_what_it_was() {
        let cases = [
            ("InstructionError(0, Custom(525))", "moved", true),
            ("InstructionError(0, Custom(526))", "moved", true),
            ("InstructionError(0, Custom(527))", "moved", true),
            ("InstructionError(0, Custom(608))", "moved", true),
            ("InstructionError(0, Custom(606))", "expired", true),
            ("InstructionError(0, Custom(610))", "proof", true),
            ("InstructionError(0, Custom(620))", "margin", true),
            ("InstructionError(0, Custom(514))", "pool", true),
            ("InstructionError(0, Custom(618))", "chain", true),
            ("InstructionError(0, Custom(7008))", "chain", true),
            (
                "Transaction simulation failed: custom program error: 0x20f",
                "moved",
                true,
            ),
            (
                "Transaction simulation failed: custom program error: 0x25e",
                "expired",
                true,
            ),
            ("the transaction was not confirmed in 30 seconds", "chain", false),
            ("connection reset", "chain", false),
        ];
        for (text, code, is_final) in cases {
            let failure = send_failure(text);
            assert_eq!((failure.refusal.code, failure.is_final), (code, is_final), "{text}");
        }
    }

    #[test]
    fn a_request_that_was_not_sent_is_answered_as_not_landed() {
        let reply = not_sent(Refusal::new(409, "expired", "The quote has run out."), "ab");
        assert_eq!(reply.status, 409);
        assert_eq!(reply.body["error"], "expired");
        assert_eq!(
            serde_json::from_value::<Answer>(reply.body["answer"].clone()).unwrap(),
            Answer::Done {
                id: "ab".into(),
                landed: false,
                signature: None
            }
        );
    }

    #[test]
    fn a_booked_position_gives_back_what_its_note_commits_to() {
        let venue = VenueKeys::from_seed([77u8; 32]).unwrap();
        let usdc = spr_transaction::Mint::new(address(&Pubkey::new_from_array([3u8; 32])), 2);
        let held = sdk::Held {
            maker: [6u8; 32],
            market: 7,
            days: 30,
            sell: true,
            lots: 3_000,
            entry: 100_260_000,
            funding_entry: -250_000,
            commitment: [1u8; 32],
        };
        let mut blinding = [9u8; 32];
        blinding[0] = 0;
        let note = sdk::authority_output(
            venue.pool.viewing_pubkey(),
            usdc,
            24_000_000,
            blinding,
            Some(held.data_hash().unwrap()),
        )
        .unwrap();
        let record = booked(&held, &note, 1).unwrap();
        assert_eq!(held_of(&record).unwrap(), held);
        assert_eq!(
            (record.margin, record.blinding.as_str()),
            (24_000_000, hex::encode(blinding).as_str())
        );
        // the hash is the note's own, so the keeper finds it in the tree and can spend it
        let spent = sdk::authority_input(usdc, 24_000_000, blinding, Some(held.data_hash().unwrap()), 1, 0).unwrap();
        assert_eq!(record.hash, hex::encode(spent.utxo_hash));
        // a damaged record is refused, not guessed at
        let mut damaged = record.clone();
        damaged.commitment = "zz".into();
        assert!(held_of(&damaged).is_err());
    }

    #[test]
    fn a_position_is_taken_by_the_rules_with_its_size_signed_by_its_side() {
        let held = sdk::Held {
            maker: [6u8; 32],
            market: 7,
            days: 7,
            sell: true,
            lots: 3_000,
            entry: 18_700_000,
            funding_entry: -250_000,
            commitment: [1u8; 32],
        };
        let short = position_of(&held, 24_000_000).unwrap();
        assert_eq!(
            (short.lots, short.entry, short.margin, short.funding_entry),
            (-3_000, 18_700_000, 24_000_000, -250_000)
        );
        let long = position_of(&sdk::Held { sell: false, ..held }, 24_000_000).unwrap();
        assert_eq!(long.lots, 3_000);
        assert!(position_of(&held, u64::MAX).is_err());
    }

    #[test]
    fn kpi_link_and_contract_parsers_match_onchain_layouts() {
        let kpi_key = Pubkey::new_from_array([11u8; 32]);
        let mut kc = [0u8; 40];
        kc[0] = 4;
        kc[1] = 1;
        kc[8..40].copy_from_slice(kpi_key.as_ref());
        assert_eq!(parse_ring_kpi_config(&kc), Some(kpi_key));
        kc[0] = 9;
        assert_eq!(parse_ring_kpi_config(&kc), None);

        let auth = Pubkey::new_from_array([22u8; 32]);
        let mut r = [0u8; 40];
        r[0] = 7;
        r[1] = 1;
        r[3] = 1;
        r[8..40].copy_from_slice(auth.as_ref());
        assert_eq!(parse_kpi_ring_authority(&r), Some(auth));
        r[3] = 0;
        assert_eq!(parse_kpi_ring_authority(&r), None);

        let mut c = [0u8; 72];
        c[0] = 3;
        c[1] = 1;
        c[4..6].copy_from_slice(&3u16.to_le_bytes());
        c[6] = 7;
        c[7] = 1;
        c[8] = 2;
        c[9] = 0;
        c[10] = 0;
        c[11] = 0;
        c[12] = 0;
        c[16..24].copy_from_slice(&1100u64.to_le_bytes());
        c[24..32].copy_from_slice(&2_900_000_000i64.to_le_bytes());
        c[40..48].copy_from_slice(&500u64.to_le_bytes());
        c[48..56].copy_from_slice(&900u64.to_le_bytes());
        c[64..72].copy_from_slice(&190i64.to_le_bytes());
        let parsed = parse_kpi_contract(&c).unwrap();
        assert_eq!(parsed["index"], 3);
        assert_eq!(parsed["kind"], "levels");
        assert_eq!(parsed["first_epoch"], 1100);
        assert_eq!(parsed["levels"], json!([2_900_000_000i64]));
        assert_eq!(parsed["open_units"], 190);
        assert_eq!(parsed["settled"], false);

        let mut cfg = [0u8; 216];
        cfg[0] = 1;
        cfg[1] = 1;
        cfg[3] = 0;
        cfg[6..8].copy_from_slice(&15u16.to_le_bytes());
        assert_eq!(parse_kpi_config_fee(&cfg), Some((false, 15)));
        cfg[3] = 1;
        assert_eq!(parse_kpi_config_fee(&cfg), Some((true, 15)));
    }
}
