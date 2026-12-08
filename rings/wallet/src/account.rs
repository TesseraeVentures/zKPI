//! A member's wallet once they trade from an account note
//! (`docs/collateral_and_makers_spec.md`, sections 14 to 16): one seed, the keys it gives, the
//! member's account note with its list, their positions, and the plain notes that wait to go
//! into the account. It reads no chain and calls no one. Whoever holds it passes in what the
//! venue answered and saves what [`AccountWallet::save`] returns after every change.
//!
//! Every request spends the account note and writes it again. So one request is in flight at a
//! time, and the wallet knows what a request does before it is sent: the member signed its
//! amounts. A request has landed when the account note it writes is in the pool's tree, whatever
//! was or was not heard of its send, and its id is that note's hash.
//!
//! One thing reaches the wallet from outside. A keeper liquidates a position, or closes a winner
//! against a short pool, without the member. The venue says what became of the position
//! ([`AccountWallet::seen`]): it is smaller, or it has ended and a settlement note waits to be
//! claimed.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use solana_pubkey::Pubkey;
use spr_keypair::{ShieldedAddress, ShieldedKeypair, SigningKey};
use whether_perps_ring_sdk::{self as sdk, rules};

use crate::{
    error::{Code, Error, Result},
    requests::{
        list_of, list_wire, AccountWire, Answer, Body, Built, ContractHeldWire, ContractQuoteWire, HeldWire, Parts,
        Request, Seen, SettlementWire, Told, Watch, Watched,
    },
    terms::{Instance, Quoted, Side},
    wire::{hex_of, pool, MemberWire, NoteWire},
};

const VERSION: u32 = 2;

/// How long after a deadline a request that was never answered is given up on: the chain's clock
/// and the device's need not agree.
pub const GRACE_SECS: u64 = 90;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "lowercase")]
pub enum NoteState {
    /// Made by a transaction that has not been seen in the tree yet.
    Arriving,
    /// In the tree and free to spend.
    Ready,
    /// Named in a request that has not been answered. `by` is the request's id.
    Spending {
        by: String,
    },
    Spent,
}

/// A plain note of the member's: test USDC in the ring, on its way into the account.
///
/// Nothing here is found again by scanning the chain. A note reaches the wallet with its
/// opening: the venue's answer carried it. So a wallet that is saved before a request is sent
/// never loses track of a note, and one that is not saved can.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub hash: String,
    pub amount: u64,
    pub blinding: String,
    pub leaf: Option<u64>,
    pub state: NoteState,
    /// Where it came from, such as `faucet`.
    pub source: String,
    /// The request that makes it, while it is arriving, and when that request runs out.
    pub by: Option<String>,
    pub deadline: Option<u64>,
}

fn keys_of(seed: &[u8; 32]) -> Result<ShieldedKeypair> {
    ShieldedKeypair::from_keypair(SigningKey::from_ed25519_bytes(seed)).map_err(pool)
}

/// The closing secret of the `index`th position of the wallet on `seed`: from the seed, so it is
/// the same on every device that holds the seed, and a field element, so the circuit takes it.
fn close_secret_of(seed: &[u8; 32], index: u64) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"whether-perps-ring close secret 1");
    hasher.update(seed);
    hasher.update(index.to_le_bytes());
    let mut secret: [u8; 32] = hasher.finalize().into();
    secret[0] = 0;
    secret
}

/// The member's account note: their free balance and the list of positions they have open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountNote {
    pub hash: String,
    pub amount: u64,
    pub blinding: String,
    pub leaf: Option<u64>,
    /// Each place of the list in hex: a position's commitment, or zero.
    pub list: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PositionState {
    /// The trade that opens it has been asked for and not answered.
    Pending,
    Open,
    /// A close has been asked for and not answered.
    Closing,
    Closed,
    /// A keeper ended it. What is left waits in a settlement note.
    Ended,
    /// The claim of what is left has been asked for and not answered.
    Claiming,
    Claimed,
}

/// What a keeper's ending of a position left its member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settlement {
    pub hash: String,
    pub amount: u64,
    pub blinding: String,
    pub leaf: u64,
}

/// A position the member holds or held. Its id is its commitment, which stays the same when a
/// keeper closes part of it and its note changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub id: String,
    pub market: String,
    pub tenor: String,
    /// The maker whose curve it traded on, by its key.
    pub maker: String,
    pub number: u16,
    pub days: u16,
    pub side: Side,
    pub lots: u64,
    pub entry: i64,
    pub funding_entry: i64,
    pub margin: u64,
    /// Its note: the hash, the blinding and where it sits in the tree.
    pub hash: String,
    pub blinding: String,
    pub leaf: Option<u64>,
    pub close_secret: String,
    /// Its place on the account's list.
    pub place: usize,
    pub state: PositionState,
    pub opened: Option<String>,
    pub closed: Option<String>,
    /// The limit it was closed at, and what that moved into the account: the margin back with
    /// the profit or the loss, less the fee.
    pub exit: Option<i64>,
    pub paid: Option<i64>,
    pub settlement: Option<Settlement>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContractState {
    Pending,
    Open,
    Claiming,
    Claimed,
}

/// A shielded `program/kpi` contract stake (binary, 3-bucket range, or collared slope option)
/// entered from the member's Privacy Ring account note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contract {
    pub id: String,
    pub contract: String,
    pub maker: String,
    pub card: String,
    pub label: String,
    pub kind: String,
    pub side: u8,
    pub side_name: String,
    pub units: u64,
    pub cost: u64,
    pub fee: u64,
    pub price: i64,
    pub hash: String,
    pub blinding: String,
    pub leaf: Option<u64>,
    pub close_secret: String,
    pub place: usize,
    pub state: ContractState,
    pub entered: Option<String>,
    pub claimed: Option<String>,
    pub payout: Option<u64>,
}

/// What the request in flight does, beyond writing the account note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "does", rename_all = "lowercase")]
enum Doing {
    /// Makes the account, or adds to it, from the plain note with this hash.
    Deposit {
        funding: String,
    },
    Trade {
        position: String,
    },
    Close {
        position: String,
        exit: i64,
        paid: i64,
    },
    /// Writes the position's note again with this margin.
    Margin {
        position: String,
        margin: u64,
        hash: String,
        blinding: String,
    },
    Claim {
        position: String,
    },
    /// Takes USDC out of the account: the account note it writes holds the rest.
    Withdraw,
    EnterContract {
        contract_id: String,
    },
    ClaimContract {
        contract_id: String,
        payout: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Pending {
    /// The request's id: the hash of the account note it writes.
    id: String,
    kind: String,
    deadline: u64,
    after: AccountNote,
    doing: Doing,
}

/// The request in flight, as whoever holds the wallet sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InFlight<'a> {
    pub id: &'a str,
    /// `open`, `fund`, `trade`, `close`, `margin`, `claim`, `withdraw`, `entercontract` or `claimcontract`.
    pub kind: &'a str,
    pub deadline: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    version: u32,
    /// The ring this wallet's notes are in.
    ring: String,
    seed: String,
    /// The next of the member's view tags, and the next closing secret.
    next_tag: u64,
    next_secret: u64,
    /// Plain notes of the member's: test USDC that waits to go into the account.
    notes: Vec<Note>,
    account: Option<AccountNote>,
    pending: Option<Pending>,
    positions: Vec<Position>,
    #[serde(default)]
    contracts: Vec<Contract>,
}

pub struct AccountWallet {
    instance: Instance,
    keys: ShieldedKeypair,
    owner: ShieldedAddress,
    seed: [u8; 32],
    state: State,
}

fn wallet_error(message: impl Into<String>) -> Error {
    Error::new(Code::Wallet, message)
}

impl AccountWallet {
    /// A new wallet on `seed`, which must be 32 bytes from the device's own randomness.
    pub fn create(instance: Instance, seed: [u8; 32]) -> Result<Self> {
        instance.check()?;
        instance.till()?;
        let keys = keys_of(&seed)?;
        Ok(AccountWallet {
            owner: keys.shielded_address().map_err(pool)?,
            keys,
            seed,
            state: State {
                version: VERSION,
                ring: instance.ring_program.clone(),
                seed: hex::encode(seed),
                next_tag: 0,
                next_secret: 0,
                notes: Vec::new(),
                account: None,
                pending: None,
                positions: Vec::new(),
                contracts: Vec::new(),
            },
            instance,
        })
    }

    /// A wallet as [`AccountWallet::save`] left it.
    pub fn restore(instance: Instance, saved: &str) -> Result<Self> {
        instance.check()?;
        instance.till()?;
        let state: State = serde_json::from_str(saved)
            .map_err(|error| wallet_error(format!("the saved wallet does not parse: {error}")))?;
        if state.version != VERSION {
            return Err(wallet_error(format!(
                "the saved wallet is version {}, and this one reads {VERSION}",
                state.version
            )));
        }
        if state.ring != instance.ring_program {
            return Err(wallet_error(
                "the saved wallet is for another ring: its notes are not on this one",
            ));
        }
        let seed: [u8; 32] = hex_of(&state.seed, "the seed").map_err(|error| wallet_error(error.message))?;
        let keys = keys_of(&seed)?;
        Ok(AccountWallet {
            owner: keys.shielded_address().map_err(pool)?,
            keys,
            seed,
            state,
            instance,
        })
    }

    /// The whole wallet as text. It holds the seed: whoever reads it can spend.
    pub fn save(&self) -> String {
        serde_json::to_string(&self.state).expect("a wallet's state serialises")
    }

    /// The seed alone, for the member to keep. A wallet made again from it has the same keys
    /// and none of the notes: those are only in what [`AccountWallet::save`] returns.
    pub fn seed(&self) -> String {
        self.state.seed.clone()
    }

    /// The member's address in the pool: what the faucet's grant is made out to.
    pub fn address(&self) -> String {
        self.owner.to_string()
    }

    /// The member as a request names them.
    pub fn member(&self) -> Result<MemberWire> {
        MemberWire::of(&self.keys)
    }

    pub fn instance(&self) -> &Instance {
        &self.instance
    }

    /// The plain notes that wait to go into the account.
    pub fn notes(&self) -> &[Note] {
        &self.state.notes
    }

    pub fn account(&self) -> Option<&AccountNote> {
        self.state.account.as_ref()
    }

    pub fn positions(&self) -> &[Position] {
        &self.state.positions
    }

    pub fn contracts(&self) -> &[Contract] {
        &self.state.contracts
    }

    pub fn in_flight(&self) -> Option<InFlight<'_>> {
        self.state.pending.as_ref().map(|pending| InFlight {
            id: &pending.id,
            kind: &pending.kind,
            deadline: pending.deadline,
        })
    }

    /// The account's free balance, raw USDC: what a new position's margin and fee are paid from.
    pub fn balance(&self) -> u64 {
        self.state.account.as_ref().map_or(0, |account| account.amount)
    }

    /// Test USDC in plain notes that are in the tree and wait to go into the account.
    pub fn waiting(&self) -> u64 {
        self.state
            .notes
            .iter()
            .filter(|note| note.state == NoteState::Ready)
            .map(|note| note.amount)
            .sum()
    }

    /// Test USDC on its way in: a plain note not yet seen in the tree.
    pub fn arriving(&self) -> u64 {
        self.state
            .notes
            .iter()
            .filter(|note| note.state == NoteState::Arriving)
            .map(|note| note.amount)
            .sum()
    }

    fn plain_hash(&self, amount: u64, blinding: &[u8; 32]) -> Result<String> {
        let note = sdk::member_input(
            &self.owner,
            &self.keys.nullifier_key,
            self.instance.usdc()?,
            amount,
            *blinding,
            true,
            self.instance.tree_id,
            0,
        )?;
        Ok(hex::encode(note.utxo_hash))
    }

    /// A position as its note says it.
    fn held_of(position: &Position) -> Result<sdk::Held> {
        let maker: Pubkey = position
            .maker
            .parse()
            .map_err(|_| wallet_error("a position's maker is not an address"))?;
        Ok(sdk::Held {
            maker: maker.to_bytes(),
            market: position.number,
            days: position.days,
            sell: position.side.is_sell(),
            lots: position.lots,
            entry: position.entry,
            funding_entry: position.funding_entry,
            commitment: hex_of(&position.id, "a position's commitment")?,
        })
    }

    /// The hash of a note of the authority's with this amount, blinding and data.
    fn authority_hash(&self, amount: u64, blinding: &str, data: [u8; 32]) -> Result<String> {
        let note = sdk::authority_input(
            self.instance.usdc()?,
            amount,
            hex_of(blinding, "a note's blinding")?,
            Some(data),
            self.instance.tree_id,
            0,
        )?;
        Ok(hex::encode(note.utxo_hash))
    }

    /// The note hashes the wallet does not know the place of yet, and the account note the
    /// request in flight writes. The venue's `leaves` call answers for them, and
    /// [`AccountWallet::located`] takes the answer.
    pub fn missing(&self) -> Vec<String> {
        let mut hashes: Vec<String> = self
            .state
            .notes
            .iter()
            .filter(|note| note.leaf.is_none() && note.state != NoteState::Spent)
            .map(|note| note.hash.clone())
            .collect();
        hashes.extend(
            self.state
                .account
                .iter()
                .filter(|account| account.leaf.is_none())
                .map(|account| account.hash.clone()),
        );
        hashes.extend(self.state.pending.iter().map(|pending| pending.after.hash.clone()));
        hashes.extend(
            self.state
                .positions
                .iter()
                .filter(|held| {
                    held.leaf.is_none()
                        && matches!(
                            held.state,
                            PositionState::Pending | PositionState::Open | PositionState::Closing
                        )
                })
                .map(|held| held.hash.clone()),
        );
        hashes.extend(
            self.state
                .contracts
                .iter()
                .filter(|held| {
                    held.leaf.is_none()
                        && matches!(
                            held.state,
                            ContractState::Pending | ContractState::Open | ContractState::Claiming
                        )
                })
                .map(|held| held.hash.clone()),
        );
        hashes
    }

    /// Where notes sit in the tree, by hash. The account note a request writes being in the
    /// tree means the request landed. Returns whether anything changed.
    pub fn located(&mut self, leaves: &[(String, u64)]) -> bool {
        let mut changed = false;
        let landed = self
            .state
            .pending
            .as_ref()
            .is_some_and(|pending| leaves.iter().any(|(hash, _)| *hash == pending.after.hash));
        if landed {
            self.land(None);
            changed = true;
        }
        for (hash, leaf) in leaves {
            for note in self.state.notes.iter_mut().filter(|note| &note.hash == hash) {
                if note.leaf != Some(*leaf) {
                    note.leaf = Some(*leaf);
                    changed = true;
                }
                if note.state == NoteState::Arriving {
                    note.state = NoteState::Ready;
                    changed = true;
                }
            }
            for account in self.state.account.iter_mut().filter(|account| &account.hash == hash) {
                if account.leaf != Some(*leaf) {
                    account.leaf = Some(*leaf);
                    changed = true;
                }
            }
            for held in self.state.positions.iter_mut().filter(|held| &held.hash == hash) {
                if held.leaf != Some(*leaf) {
                    held.leaf = Some(*leaf);
                    changed = true;
                }
            }
            for held in self.state.contracts.iter_mut().filter(|held| &held.hash == hash) {
                if held.leaf != Some(*leaf) {
                    held.leaf = Some(*leaf);
                    changed = true;
                }
            }
        }
        changed
    }

    /// The request in flight landed: the account note is the one it wrote, and what it did is
    /// done.
    fn land(&mut self, signature: Option<String>) {
        let Some(pending) = self.state.pending.take() else {
            return;
        };
        self.state.account = Some(pending.after);
        match pending.doing {
            Doing::Deposit { funding } => {
                for note in self.state.notes.iter_mut().filter(|note| note.hash == funding) {
                    note.state = NoteState::Spent;
                }
            }
            Doing::Trade { position } => {
                for held in self.state.positions.iter_mut().filter(|held| held.id == position) {
                    held.state = PositionState::Open;
                    held.opened = signature.clone();
                }
            }
            Doing::Close { position, exit, paid } => {
                for held in self.state.positions.iter_mut().filter(|held| held.id == position) {
                    held.state = PositionState::Closed;
                    held.closed = signature.clone();
                    held.exit = Some(exit);
                    held.paid = Some(paid);
                }
            }
            Doing::Margin {
                position,
                margin,
                hash,
                blinding,
            } => {
                for held in self.state.positions.iter_mut().filter(|held| held.id == position) {
                    held.margin = margin;
                    held.hash = hash.clone();
                    held.blinding = blinding.clone();
                    held.leaf = None;
                }
            }
            Doing::Claim { position } => {
                for held in self.state.positions.iter_mut().filter(|held| held.id == position) {
                    held.state = PositionState::Claimed;
                    held.closed = signature.clone();
                }
            }
            Doing::Withdraw => {}
            Doing::EnterContract { contract_id } => {
                for held in self.state.contracts.iter_mut().filter(|held| held.id == contract_id) {
                    held.state = ContractState::Open;
                    held.entered = signature.clone();
                }
            }
            Doing::ClaimContract { contract_id, payout } => {
                for held in self.state.contracts.iter_mut().filter(|held| held.id == contract_id) {
                    held.state = ContractState::Claimed;
                    held.claimed = signature.clone();
                    held.payout = Some(payout);
                }
            }
        }
    }

    /// The request in flight did not land and cannot: everything it had spoken for is as it was.
    fn release(&mut self) {
        let Some(pending) = self.state.pending.take() else {
            return;
        };
        match pending.doing {
            Doing::Deposit { funding } => {
                for note in self.state.notes.iter_mut().filter(|note| note.hash == funding) {
                    note.state = NoteState::Ready;
                }
            }
            Doing::Trade { position } => self
                .state
                .positions
                .retain(|held| !(held.id == position && held.state == PositionState::Pending)),
            Doing::Close { position, .. } => {
                for held in self.state.positions.iter_mut().filter(|held| held.id == position) {
                    if held.state == PositionState::Closing {
                        held.state = PositionState::Open;
                    }
                }
            }
            Doing::Margin { .. } | Doing::Withdraw => {}
            Doing::Claim { position } => {
                for held in self.state.positions.iter_mut().filter(|held| held.id == position) {
                    if held.state == PositionState::Claiming {
                        held.state = PositionState::Ended;
                    }
                }
            }
            Doing::EnterContract { contract_id } => self
                .state
                .contracts
                .retain(|held| !(held.id == contract_id && held.state == ContractState::Pending)),
            Doing::ClaimContract { contract_id, .. } => {
                for held in self.state.contracts.iter_mut().filter(|held| held.id == contract_id) {
                    if held.state == ContractState::Claiming {
                        held.state = ContractState::Open;
                    }
                }
            }
        }
    }

    /// Gives up on the request in flight, when the venue has said it has no record of it and its
    /// deadline is well past. The venue records every request before it sends it, so one it has
    /// no record of was never sent, and after the deadline it can no longer be. Before the
    /// deadline the request may still be on its way, so nothing changes. True if it was given up.
    pub fn forget(&mut self, id: &str, now: u64) -> bool {
        let over = self
            .state
            .pending
            .as_ref()
            .is_some_and(|pending| pending.id == id && now > pending.deadline + GRACE_SECS);
        if over {
            self.release();
        }
        over
    }

    fn free(&self) -> Result<()> {
        if self.state.pending.is_some() {
            return Err(Error::new(
                Code::Busy,
                "a request from this account has not been answered yet: one is made at a time",
            ));
        }
        Ok(())
    }

    /// The account note as a request names it, and its list.
    fn account_wire(&self) -> Result<(AccountWire, sdk::List)> {
        let account = self.state.account.as_ref().ok_or_else(|| {
            Error::new(
                Code::Account,
                "this wallet has no account yet: put test USDC into it first",
            )
        })?;
        let leaf = account.leaf.ok_or_else(|| {
            Error::new(
                Code::Account,
                "the account note has not been seen in the tree yet: try again in a moment",
            )
        })?;
        let list = list_of(&account.list)?;
        Ok((
            AccountWire {
                amount: account.amount,
                blinding: account.blinding.clone(),
                leaf,
                list: account.list.clone(),
            },
            list,
        ))
    }

    fn sign(&mut self, body: Body, deadline: u64) -> Result<(Request, Built)> {
        let tag = self
            .keys
            .get_recipient_request_view_tag(self.state.next_tag)
            .map_err(pool)?;
        let signed = Request::sign(&self.keys, &self.instance, body, deadline, tag)?;
        self.state.next_tag += 1;
        Ok(signed)
    }

    /// Holds the request as in flight: the account note it writes, with `list`, and what it does.
    fn fly(&mut self, built: &Built, kind: &str, deadline: u64, list: &sdk::List, doing: Doing) -> Result<()> {
        let written = built.account();
        if written.ring_data_hash != Some(sdk::list_hash(list)?) {
            return Err(Error::new(
                Code::Request,
                "the account note the request writes does not carry the list the wallet expects",
            ));
        }
        self.state.pending = Some(Pending {
            id: built.id()?,
            kind: kind.to_string(),
            deadline,
            after: AccountNote {
                hash: built.id()?,
                amount: written.amount,
                blinding: hex::encode(written.blinding),
                leaf: None,
                list: list_wire(list),
            },
            doing,
        });
        Ok(())
    }

    /// Puts the largest plain note that waits into the account, to run out at `deadline`: the
    /// request to send. A wallet with no account makes it. Save before sending.
    pub fn deposit(&mut self, deadline: u64) -> Result<Request> {
        self.free()?;
        let funding = self
            .state
            .notes
            .iter()
            .filter(|note| note.state == NoteState::Ready && note.leaf.is_some())
            .max_by_key(|note| note.amount)
            .cloned()
            .ok_or_else(|| Error::new(Code::Funds, "there is no test USDC waiting to go into your account"))?;
        let wire = NoteWire {
            amount: funding.amount,
            blinding: funding.blinding.clone(),
            leaf: funding.leaf.expect("a waiting note has its leaf"),
        };
        let (body, list) = match &self.state.account {
            None => (Body::Open { funding: wire }, sdk::empty_list()),
            Some(_) => {
                let (account, list) = self.account_wire()?;
                (Body::Fund { account, funding: wire }, list)
            }
        };
        let kind = body.kind();
        let (request, built) = self.sign(body, deadline)?;
        self.fly(
            &built,
            kind,
            deadline,
            &list,
            Doing::Deposit {
                funding: funding.hash.clone(),
            },
        )?;
        let id = built.id()?;
        for note in self.state.notes.iter_mut().filter(|note| note.hash == funding.hash) {
            note.state = NoteState::Spending { by: id.clone() };
        }
        Ok(request)
    }

    /// A position opened on a quote as the venue answered it: the request to send, signed. The
    /// wallet now holds the position as pending. Save before sending.
    pub fn trade(&mut self, quote: &Value, now: u64) -> Result<Request> {
        let terms = Quoted::from_quote(quote)?;
        if now >= terms.deadline {
            return Err(Error::new(Code::Expired, "the quote has run out: ask for a new one"));
        }
        self.free()?;
        let (account, list) = self.account_wire()?;
        let place = sdk::empty_place(&list).ok_or_else(|| {
            Error::new(
                Code::Position,
                format!(
                    "your account holds {} open positions, which is the most it can",
                    list.len()
                ),
            )
        })?;
        let close_secret = close_secret_of(&self.seed, self.state.next_secret);
        let body = Body::Trade {
            terms: terms.clone(),
            account,
            place,
            close_key: hex::encode(sdk::close_key(&close_secret)?),
        };
        let (request, built) = self.sign(body, terms.deadline)?;
        let Parts::Trade { held, margin, .. } = &built.parts else {
            return Err(Error::new(Code::Request, "a trade did not build as one"));
        };
        let note = built
            .position()
            .ok_or_else(|| Error::new(Code::Request, "a trade writes its position"))?;
        let id = hex::encode(held.commitment);
        let listed = sdk::list_with(&list, place, &held.commitment)?;
        self.fly(
            &built,
            "trade",
            terms.deadline,
            &listed,
            Doing::Trade { position: id.clone() },
        )?;
        self.state.next_secret += 1;
        self.state.positions.push(Position {
            id,
            market: terms.market.clone(),
            tenor: terms.tenor.clone(),
            maker: terms.maker.clone(),
            number: terms.number,
            days: terms.days,
            side: terms.side,
            lots: terms.lots,
            entry: terms.limit,
            funding_entry: terms.funding_index,
            margin: *margin,
            hash: hex::encode(note.hash(self.instance.tree_id).map_err(pool)?),
            blinding: hex::encode(note.blinding),
            leaf: None,
            close_secret: hex::encode(close_secret),
            place,
            state: PositionState::Pending,
            opened: None,
            closed: None,
            exit: None,
            paid: None,
            settlement: None,
        });
        Ok(request)
    }

    /// Shows the position `id` to the auditor who chose `challenge`, 32 bytes in hex: the
    /// position's close key, the member's address, and the member's signature over the
    /// auditor's value and the position (`docs/collateral_and_makers_spec.md`, section 17.12).
    /// It is made on the member's device and sent to no one: the member hands it over. Any
    /// position the wallet holds can be shown, also one that is closed, since what is shown is
    /// that the trade on chain was the member's.
    pub fn show_position(&self, id: &str, challenge: &str) -> Result<crate::audit::Shown> {
        let held = self.held(id)?;
        let secret: [u8; 32] = hex_of(&held.close_secret, "the closing secret")?;
        let shown = sdk::audit::ShownPosition::make(
            &self.keys,
            sdk::close_key(&secret)?,
            crate::audit::challenge_of(challenge)?,
        )?;
        Ok(crate::audit::Shown::of(&shown))
    }

    /// What to ask the ring service for, to show this wallet's account note to the auditor who
    /// chose `challenge`, 32 bytes in hex (`docs/collateral_and_makers_spec.md`, section 17.12):
    /// the note opened, the member's nullifier secret, and the member's signature for showing
    /// it. The service makes the proof, since a wallet carries no prover. It is asked while no
    /// request is in flight, so the note shown is the one that stands.
    pub fn ask_account(&self, challenge: &str) -> Result<crate::audit::Ask> {
        self.free()?;
        let (account, _) = self.account_wire()?;
        crate::audit::Ask::make(&self.keys, &self.instance, account, challenge)
    }

    /// The statement the member hands the auditor, from what [`Self::ask_account`] asked and
    /// the service answered: the member's address, the account's whole list, the note's
    /// nullifier, the proof and the member's signature. It shows every position the account
    /// holds and nothing of its balance. With the nullifier the auditor can tell when the
    /// account note is next spent, which is the member's next request.
    pub fn shown_account(
        &self,
        ask: &crate::audit::Ask,
        proved: &crate::audit::Proved,
    ) -> Result<crate::audit::ShownAll> {
        if ask.member.address != self.address() {
            return Err(Error::new(Code::Request, "that was not asked by this wallet"));
        }
        crate::audit::ShownAll::of(ask, &self.instance, proved)
    }

    fn held(&self, id: &str) -> Result<&Position> {
        self.state
            .positions
            .iter()
            .find(|held| held.id == id)
            .ok_or_else(|| Error::new(Code::Position, "the wallet holds no such position"))
    }

    /// An open position as a request names it.
    fn held_wire(&self, id: &str) -> Result<(Position, HeldWire)> {
        let held = self.held(id)?.clone();
        if held.state != PositionState::Open {
            return Err(Error::new(Code::Position, "the position is not open"));
        }
        let leaf = held.leaf.ok_or_else(|| {
            Error::new(
                Code::Position,
                "the position's note has not been seen in the tree yet: try again in a moment",
            )
        })?;
        let wire = HeldWire {
            maker: held.maker.clone(),
            number: held.number,
            days: held.days,
            side: held.side,
            lots: held.lots,
            entry: held.entry,
            funding_entry: held.funding_entry,
            margin: held.margin,
            blinding: held.blinding.clone(),
            leaf,
            close_secret: held.close_secret.clone(),
            place: held.place,
        };
        Ok((held, wire))
    }

    fn set_state(&mut self, id: &str, state: PositionState) {
        for held in self.state.positions.iter_mut().filter(|held| held.id == id) {
            held.state = state;
        }
    }

    /// A close of an open position on an exit quote as the venue answered it: the request to
    /// send, signed. The position is now closing. Save before sending.
    pub fn close(&mut self, id: &str, quote: &Value, now: u64) -> Result<Request> {
        let terms = Quoted::from_quote(quote)?;
        if now >= terms.deadline {
            return Err(Error::new(Code::Expired, "the quote has run out: ask for a new one"));
        }
        self.free()?;
        let (held, position) = self.held_wire(id)?;
        let (account, list) = self.account_wire()?;
        let body = Body::Close {
            terms: terms.clone(),
            account,
            position,
        };
        let (request, built) = self.sign(body, terms.deadline)?;
        let Parts::Close { out_of_the_notes, .. } = &built.parts else {
            return Err(Error::new(Code::Request, "a close did not build as one"));
        };
        let paid = i64::try_from(held.margin)
            .ok()
            .and_then(|margin| margin.checked_sub(*out_of_the_notes))
            .ok_or_else(|| Error::new(Code::Request, "the close's amounts are too large"))?;
        let cleared = sdk::list_without(&list, held.place, &hex_of(&held.id, "a position's commitment")?)?;
        self.fly(
            &built,
            "close",
            terms.deadline,
            &cleared,
            Doing::Close {
                position: held.id.clone(),
                exit: terms.limit,
                paid,
            },
        )?;
        self.set_state(id, PositionState::Closing);
        Ok(request)
    }

    /// What closing an open position on a quote would move into the account, and the profit or
    /// loss in that against its margin, fee included, by the rules' own function: raw USDC.
    pub fn value(&self, id: &str, quote: &Value) -> Result<(i64, i64)> {
        let terms = Quoted::from_quote(quote)?;
        let held = self.held(id)?;
        let size = i64::try_from(held.lots).map_err(|_| wallet_error("a position's size is too large"))?;
        let margin = i64::try_from(held.margin).map_err(|_| wallet_error("a position's margin is too large"))?;
        let settled = rules::settle(
            &rules::Position {
                lots: if held.side.is_sell() { -size } else { size },
                entry: held.entry,
                margin,
                funding_entry: held.funding_entry,
            },
            terms.limit,
            &terms.listed(),
            0,
        )
        .map_err(|error| Error::new(Code::Quote, format!("the rules do not close on these terms: {error}")))?;
        Ok((margin - settled.out_of_the_notes, -settled.out_of_the_notes))
    }

    /// Moves an open position's margin to `margin_after`, from the account or back into it, to
    /// run out at `deadline`: the request to send, signed. The ring refuses margin taken out
    /// below what the rules ask. Save before sending.
    pub fn margin(&mut self, id: &str, margin_after: u64, deadline: u64) -> Result<Request> {
        self.free()?;
        let (held, position) = self.held_wire(id)?;
        let (account, list) = self.account_wire()?;
        let body = Body::Margin {
            account,
            position,
            margin_after,
        };
        let (request, built) = self.sign(body, deadline)?;
        let note = built
            .position()
            .ok_or_else(|| Error::new(Code::Request, "a change of margin writes its position"))?;
        self.fly(
            &built,
            "margin",
            deadline,
            &list,
            Doing::Margin {
                position: held.id.clone(),
                margin: margin_after,
                hash: hex::encode(note.hash(self.instance.tree_id).map_err(pool)?),
                blinding: hex::encode(note.blinding),
            },
        )?;
        Ok(request)
    }

    /// Takes what a keeper's ending of a position left into the account, and the position off
    /// its list, to run out at `deadline`: the request to send, signed. Save before sending.
    pub fn claim(&mut self, id: &str, deadline: u64) -> Result<Request> {
        self.free()?;
        let held = self.held(id)?.clone();
        let settlement = match (&held.state, &held.settlement) {
            (PositionState::Ended, Some(settlement)) => settlement.clone(),
            _ => {
                return Err(Error::new(
                    Code::Position,
                    "there is nothing to claim for this position",
                ))
            }
        };
        let (account, list) = self.account_wire()?;
        let body = Body::Claim {
            account,
            close_secret: held.close_secret.clone(),
            place: held.place,
            settlement: SettlementWire {
                amount: settlement.amount,
                blinding: settlement.blinding,
                leaf: settlement.leaf,
            },
        };
        let (request, built) = self.sign(body, deadline)?;
        let cleared = sdk::list_without(&list, held.place, &hex_of(&held.id, "a position's commitment")?)?;
        self.fly(
            &built,
            "claim",
            deadline,
            &cleared,
            Doing::Claim {
                position: held.id.clone(),
            },
        )?;
        self.set_state(id, PositionState::Claiming);
        Ok(request)
    }

    /// Takes `amount` of USDC out of the account and out of the pool, to the token account of
    /// the address `to`, to run out at `deadline`: the request to send, signed. The chain shows
    /// the amount and who is paid. Positions keep their margin: only the free balance can be
    /// taken. Save before sending.
    pub fn withdraw(&mut self, amount: u64, to: &str, deadline: u64) -> Result<Request> {
        self.free()?;
        let (account, list) = self.account_wire()?;
        let body = Body::Withdraw {
            account,
            amount,
            to: to.to_string(),
        };
        let (request, built) = self.sign(body, deadline)?;
        self.fly(&built, "withdraw", deadline, &list, Doing::Withdraw)?;
        Ok(request)
    }

    /// Enters any `program/kpi` contract (binary, 3-bucket range, or collared option) privately
    /// from the member's shielded account note using a signed `kpi-rfq` quote JSON object.
    pub fn enter_contract(&mut self, quote: &Value, deadline: u64) -> Result<Request> {
        self.free()?;
        let str_field = |key: &str| -> Result<String> {
            quote
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| Error::new(Code::Quote, format!("the contract quote is missing `{key}`")))
        };
        let u64_field = |key: &str| -> Result<u64> {
            quote
                .get(key)
                .and_then(Value::as_u64)
                .ok_or_else(|| Error::new(Code::Quote, format!("the contract quote is missing `{key}`")))
        };
        let contract = str_field("contract")?;
        let maker = str_field("maker")?;
        let quoter = str_field("quoter")?;
        let quote_signature = str_field("quote_signature")?;
        let side = quote
            .get("side_number")
            .and_then(Value::as_u64)
            .or_else(|| quote.get("side").and_then(Value::as_u64))
            .and_then(|v| u8::try_from(v).ok())
            .filter(|v| *v < 3)
            .ok_or_else(|| Error::new(Code::Quote, "the contract quote has no valid `side_number`"))?;
        let units = u64_field("units")?;
        let quote_units = quote.get("quote_units").and_then(Value::as_u64).unwrap_or(units);
        let cost = quote
            .get("pays_raw")
            .and_then(Value::as_u64)
            .or_else(|| quote.get("cost").and_then(Value::as_u64))
            .ok_or_else(|| Error::new(Code::Quote, "the contract quote is missing `pays_raw`"))?;
        let fee = quote
            .get("fee_raw")
            .and_then(Value::as_u64)
            .or_else(|| quote.get("fee").and_then(Value::as_u64))
            .ok_or_else(|| Error::new(Code::Quote, "the contract quote is missing `fee_raw`"))?;
        let price = quote
            .get("price_raw")
            .and_then(Value::as_i64)
            .or_else(|| quote.get("price").and_then(Value::as_i64))
            .ok_or_else(|| Error::new(Code::Quote, "the contract quote is missing `price_raw`"))?;
        let last_slot = u64_field("last_slot")?;
        let quote_id = u64_field("quote_id")?;

        let (account, list) = self.account_wire()?;
        let place = sdk::empty_place(&list).ok_or_else(|| {
            Error::new(
                Code::Position,
                format!(
                    "your account holds {} open positions/contracts, which is the most it can",
                    list.len()
                ),
            )
        })?;
        let close_secret = close_secret_of(&self.seed, self.state.next_secret);
        let wire = ContractQuoteWire {
            contract: contract.clone(),
            maker: maker.clone(),
            quoter,
            side,
            units,
            cost,
            fee,
            quote_units,
            price,
            last_slot,
            quote_id,
            quote_signature,
        };
        let body = Body::EnterContract {
            quote: wire,
            account,
            place,
            close_key: hex::encode(sdk::close_key(&close_secret)?),
        };
        let (request, built) = self.sign(body, deadline)?;
        let Parts::EnterContract { stake, .. } = &built.parts else {
            return Err(Error::new(Code::Request, "an enter contract did not build as one"));
        };
        let note = built
            .position()
            .ok_or_else(|| Error::new(Code::Request, "an enter contract writes its contract note"))?;
        let id = hex::encode(stake.commitment);
        let listed = sdk::list_with(&list, place, &stake.commitment)?;
        self.fly(
            &built,
            "entercontract",
            deadline,
            &listed,
            Doing::EnterContract {
                contract_id: id.clone(),
            },
        )?;
        self.state.next_secret += 1;
        let card = quote
            .get("card")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let label = quote
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let kind = quote
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("over_under")
            .to_string();
        let side_name = quote
            .get("side")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("side {side}"));
        self.state.contracts.push(Contract {
            id,
            contract,
            maker,
            card,
            label,
            kind,
            side,
            side_name,
            units,
            cost,
            fee,
            price,
            hash: hex::encode(note.hash(self.instance.tree_id).map_err(pool)?),
            blinding: hex::encode(note.blinding),
            leaf: None,
            close_secret: hex::encode(close_secret),
            place,
            state: ContractState::Pending,
            entered: None,
            claimed: None,
            payout: None,
        });
        Ok(request)
    }

    /// Claims a settled or timed-out `program/kpi` contract privately back into the member's
    /// shielded account note.
    pub fn claim_contract(&mut self, id: &str, payout: u64, refund: bool, deadline: u64) -> Result<Request> {
        self.free()?;
        let held = self
            .state
            .contracts
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .ok_or_else(|| Error::new(Code::Position, "there is no such contract in this wallet"))?;
        if held.state != ContractState::Open {
            return Err(Error::new(Code::Position, "this contract is not open to claim"));
        }
        let leaf = held.leaf.ok_or_else(|| {
            Error::new(
                Code::Position,
                "this contract note is not in the pool's tree yet: refresh first",
            )
        })?;
        let (account, list) = self.account_wire()?;
        let body = Body::ClaimContract {
            account,
            contract: ContractHeldWire {
                contract: held.contract.clone(),
                maker: held.maker.clone(),
                side: held.side,
                units: held.units,
                cost: held.cost,
                blinding: held.blinding.clone(),
                leaf,
                close_secret: held.close_secret.clone(),
                place: held.place,
            },
            payout,
            refund,
        };
        let (request, built) = self.sign(body, deadline)?;
        let cleared = sdk::list_without(&list, held.place, &hex_of(&held.id, "a contract's commitment")?)?;
        self.fly(
            &built,
            "claimcontract",
            deadline,
            &cleared,
            Doing::ClaimContract {
                contract_id: held.id.clone(),
                payout,
            },
        )?;
        for item in self.state.contracts.iter_mut().filter(|c| c.id == id) {
            item.state = ContractState::Claiming;
        }
        Ok(request)
    }

    /// What to ask the venue about: every position a keeper may have touched since the wallet
    /// last looked. A member has no part in a liquidation, so a wallet asks this whenever it
    /// shows its positions, and gives the answer to [`AccountWallet::told`].
    pub fn watch(&self) -> Result<Watch> {
        let mut positions = Vec::new();
        for held in &self.state.positions {
            if !matches!(held.state, PositionState::Open | PositionState::Closing) {
                continue;
            }
            let secret = hex_of(&held.close_secret, "the closing secret")?;
            positions.push(Watched {
                id: held.id.clone(),
                close_key: hex::encode(sdk::close_key(&secret)?),
            });
        }
        Ok(Watch {
            address: self.address(),
            positions,
        })
    }

    /// Takes the venue's answer to [`AccountWallet::watch`]. Returns whether anything changed.
    /// An answer about a position the wallet does not hold is passed over.
    pub fn told(&mut self, told: &Told) -> Result<bool> {
        let mut changed = false;
        for (id, seen) in &told.positions {
            let Some(seen) = seen else { continue };
            if self.state.positions.iter().any(|held| held.id == *id) {
                changed |= self.seen(id, seen)?;
            }
        }
        Ok(changed)
    }

    /// What the venue says has become of a position a keeper touched. Returns whether anything
    /// changed. A position the member has closed or claimed is not touched, and neither is one
    /// whose trade has not landed.
    pub fn seen(&mut self, id: &str, seen: &Seen) -> Result<bool> {
        let held = self.held(id)?.clone();
        if !matches!(held.state, PositionState::Open | PositionState::Closing) {
            return Ok(false);
        }
        let terms = Self::held_of(&held)?;
        match seen {
            Seen::Open {
                lots,
                funding_entry,
                margin,
                blinding,
                leaf,
            } => {
                if *lots == 0 || *lots > held.lots {
                    return Err(Error::new(
                        Code::Request,
                        "a keeper leaves a position smaller, never larger and never empty",
                    ));
                }
                let left = sdk::Held {
                    lots: *lots,
                    funding_entry: *funding_entry,
                    ..terms
                };
                let hash = self.authority_hash(*margin, blinding, left.data_hash()?)?;
                if hash == held.hash && held.leaf == Some(*leaf) {
                    return Ok(false);
                }
                for position in self.state.positions.iter_mut().filter(|position| position.id == id) {
                    position.lots = *lots;
                    position.funding_entry = *funding_entry;
                    position.margin = *margin;
                    position.blinding = blinding.clone();
                    position.hash = hash.clone();
                    position.leaf = Some(*leaf);
                }
            }
            Seen::Ended { amount, blinding, leaf } => {
                let hash = self.authority_hash(*amount, blinding, sdk::end_hash(&terms.commitment)?)?;
                for position in self.state.positions.iter_mut().filter(|position| position.id == id) {
                    position.state = PositionState::Ended;
                    position.settlement = Some(Settlement {
                        hash: hash.clone(),
                        amount: *amount,
                        blinding: blinding.clone(),
                        leaf: *leaf,
                    });
                }
            }
        }
        Ok(true)
    }

    fn add_note(&mut self, amount: u64, blinding: &[u8; 32], source: &str) -> Result<()> {
        if amount == 0 {
            return Ok(()); // nothing to spend, so nothing to keep
        }
        let hash = self.plain_hash(amount, blinding)?;
        if self.state.notes.iter().any(|note| note.hash == hash) {
            return Ok(());
        }
        self.state.notes.push(Note {
            hash,
            amount,
            blinding: hex::encode(blinding),
            leaf: None,
            state: NoteState::Arriving,
            source: source.to_string(),
            by: None,
            deadline: None,
        });
        Ok(())
    }

    /// Takes the venue's answer to a request. An answer for a request that is no longer in
    /// flight changes nothing: the wallet has already seen its account note in the tree, or
    /// given it up.
    pub fn settle(&mut self, answer: &Answer) -> Result<()> {
        match answer {
            Answer::Grant { amount, blinding, .. } => {
                let blinding = hex_of(blinding, "the grant's blinding")?;
                self.add_note(*amount, &blinding, "faucet")
            }
            Answer::Done { id, landed, signature } => {
                let ours = self.state.pending.as_ref().is_some_and(|pending| pending.id == *id);
                if ours && *landed {
                    self.land(signature.clone());
                } else if ours {
                    self.release();
                }
                Ok(())
            }
        }
    }
}
