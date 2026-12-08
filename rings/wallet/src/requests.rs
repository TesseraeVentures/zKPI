//! What travels between a member's wallet and the venue once the member trades from an account
//! note (`docs/collateral_and_makers_spec.md`, sections 14 to 16), and the one way each side
//! turns it back into the ring transaction the member signed.
//!
//! Every request spends the member's account note and writes it again, or makes it. So every
//! request carries the member's signature over the transaction's message, a close and a claim
//! too, and the venue checks it against the transaction it rebuilds before it proves anything.
//! The venue is sent what a proof needs: the notes opened, the member's nullifier secret, and for
//! a position its closing secret. It is not sent the member's signing key or seed, and the
//! closing secret alone closes nothing.
//!
//! The amounts a request moves are not sent. Each side works them out from the quote's terms
//! with the rules' own functions, which are the ones the ring program runs, so a request whose
//! amounts are not the rules' cannot be built at all.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use solana_pubkey::Pubkey;
use spr_keypair::{NullifierKey, ShieldedAddress, ShieldedKeypair};
use spr_transaction::{
    instructions::transact::{SettlementTransfer, SppProofInputs, SppProofOutputUtxo},
    utxo::SppProofInputUtxo,
};
use whether_perps_ring_sdk::{self as sdk, rules};

use crate::{
    error::{Code, Error, Result},
    terms::{Instance, Quoted, Side},
    wire::{hex_of, input, pool, signed_by, EnvelopeWire, MemberWire, NoteWire, MAX_AMOUNT},
};

/// A list as it travels: each place in hex.
pub fn list_wire(list: &sdk::List) -> Vec<String> {
    list.iter().map(hex::encode).collect()
}

/// A list from its places in hex.
pub fn list_of(places: &[String]) -> Result<sdk::List> {
    let mut list = sdk::empty_list();
    if places.len() != list.len() {
        return Err(Error::new(
            Code::Request,
            format!("an account's list has {} places", list.len()),
        ));
    }
    for (place, text) in list.iter_mut().zip(places) {
        *place = hex_of(text, "a place of the list")?;
    }
    Ok(list)
}

fn within(amount: u64, what: &str) -> Result<u64> {
    if amount > MAX_AMOUNT {
        return Err(Error::new(
            Code::Request,
            format!("{what} is beyond what a wallet handles"),
        ));
    }
    Ok(amount)
}

fn rule(error: impl core::fmt::Display) -> Error {
    Error::new(Code::Quote, format!("the rules do not take these terms: {error}"))
}

/// A member's account note, opened: their free balance, and the list of positions they have open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountWire {
    pub amount: u64,
    pub blinding: String,
    /// Where it sits in the pool's tree.
    pub leaf: u64,
    /// Each place of the list in hex: a position's commitment, or zero.
    pub list: Vec<String>,
}

impl AccountWire {
    /// The account note as an input of a transaction or of a proof, and its list.
    pub(crate) fn open(
        &self,
        instance: &Instance,
        owner: &ShieldedAddress,
        key: &NullifierKey,
    ) -> Result<(SppProofInputUtxo, sdk::List)> {
        let list = list_of(&self.list)?;
        let note = sdk::account_input(
            owner,
            key,
            instance.usdc()?,
            within(self.amount, "the account's balance")?,
            hex_of(&self.blinding, "the account note's blinding")?,
            sdk::list_hash(&list)?,
            instance.tree_id,
            self.leaf,
        )?;
        Ok((note, list))
    }
}

/// A position under the collateral rules, opened: everything its note commits to, where the note
/// sits, the secret that closes it, and its place on the member's list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldWire {
    /// The maker whose curve it traded on, by its key.
    pub maker: String,
    pub number: u16,
    pub days: u16,
    /// The position's own side: `sell` for a short.
    pub side: Side,
    pub lots: u64,
    pub entry: i64,
    pub funding_entry: i64,
    /// The note's amount: the margin it holds.
    pub margin: u64,
    pub blinding: String,
    pub leaf: u64,
    pub close_secret: String,
    pub place: usize,
}

struct Opened {
    held: sdk::Held,
    note: SppProofInputUtxo,
    close_secret: [u8; 32],
}

impl HeldWire {
    fn open(&self, instance: &Instance, owner: &ShieldedAddress) -> Result<Opened> {
        let maker = Pubkey::from_str(&self.maker)
            .map_err(|_| Error::new(Code::Request, "the position's maker is not an address"))?;
        let close_secret = hex_of(&self.close_secret, "the closing secret")?;
        let held = sdk::Held {
            maker: maker.to_bytes(),
            market: self.number,
            days: self.days,
            sell: self.side.is_sell(),
            lots: self.lots,
            entry: self.entry,
            funding_entry: self.funding_entry,
            commitment: sdk::commitment(&owner.owner_hash().map_err(pool)?, &sdk::close_key(&close_secret)?)?,
        };
        let note = sdk::authority_input(
            instance.usdc()?,
            within(self.margin, "the margin")?,
            hex_of(&self.blinding, "the position's blinding")?,
            Some(held.data_hash()?),
            instance.tree_id,
            self.leaf,
        )?;
        Ok(Opened {
            held,
            note,
            close_secret,
        })
    }

    /// The position as the rules take it: its size signed by its side.
    fn position(&self) -> Result<rules::Position> {
        let size = i64::try_from(self.lots).map_err(|_| Error::new(Code::Request, "the size is too large"))?;
        Ok(rules::Position {
            lots: if self.side.is_sell() { -size } else { size },
            entry: self.entry,
            margin: i64::try_from(self.margin).map_err(|_| Error::new(Code::Request, "the margin is too large"))?,
            funding_entry: self.funding_entry,
        })
    }
}

/// What a keeper's ending of a position left its member, opened: a note of the ring's authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettlementWire {
    pub amount: u64,
    pub blinding: String,
    pub leaf: u64,
}

/// A signed `program/kpi` RFQ quote for entering a binary, 3-bucket range, or collared option
/// privately through the Privacy Ring.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractQuoteWire {
    pub contract: String,
    pub maker: String,
    pub quoter: String,
    pub side: u8,
    pub units: u64,
    pub cost: u64,
    pub fee: u64,
    pub quote_units: u64,
    pub price: i64,
    pub last_slot: u64,
    pub quote_id: u64,
    /// The maker quoter's 64-byte Ed25519 signature over the canonical `KPIQUOTE` bytes, in hex.
    pub quote_signature: String,
}

/// An open shielded `program/kpi` contract note held by the member, opened for claiming or refunding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractHeldWire {
    pub contract: String,
    pub maker: String,
    pub side: u8,
    pub units: u64,
    pub cost: u64,
    pub blinding: String,
    pub leaf: u64,
    pub close_secret: String,
    pub place: usize,
}

struct OpenedContract {
    contract: Pubkey,
    maker: Pubkey,
    stake: sdk::ContractStake,
    note: SppProofInputUtxo,
    close_secret: [u8; 32],
}

impl ContractHeldWire {
    fn open(&self, instance: &Instance, owner: &ShieldedAddress) -> Result<OpenedContract> {
        let contract = Pubkey::from_str(&self.contract)
            .map_err(|_| Error::new(Code::Request, "the contract is not an address"))?;
        let maker = Pubkey::from_str(&self.maker)
            .map_err(|_| Error::new(Code::Request, "the contract's maker is not an address"))?;
        if self.side >= 3 || self.units == 0 || self.cost == 0 {
            return Err(Error::new(Code::Request, "the contract stake terms are out of range"));
        }
        let close_secret = hex_of(&self.close_secret, "the closing secret")?;
        let commitment = sdk::commitment(&owner.owner_hash().map_err(pool)?, &sdk::close_key(&close_secret)?)?;
        let stake = sdk::ContractStake {
            contract: contract.to_bytes(),
            maker: maker.to_bytes(),
            side: self.side,
            units: self.units,
            cost: self.cost,
            commitment,
        };
        let note = sdk::authority_input(
            instance.usdc()?,
            0,
            hex_of(&self.blinding, "the contract note's blinding")?,
            Some(stake.data_hash()?),
            instance.tree_id,
            self.leaf,
        )?;
        Ok(OpenedContract {
            contract,
            maker,
            stake,
            note,
            close_secret,
        })
    }
}

/// What a request does, with the notes it opens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Body {
    /// The member's account made from a plain note of theirs.
    Open { funding: NoteWire },
    /// A plain note of the member's added to their account.
    Fund { account: AccountWire, funding: NoteWire },
    /// A position opened from the account on a quote: the account posts the margin and pays the
    /// taker fee, and its list takes the position in `place`.
    Trade {
        terms: Quoted,
        account: AccountWire,
        place: usize,
        /// What the position's commitment carries of its closing secret.
        close_key: String,
    },
    /// The whole of a position closed into the account, on a quote for its other side.
    Close {
        terms: Quoted,
        account: AccountWire,
        position: HeldWire,
    },
    /// Margin added to a position from the account, or taken out of it into the account.
    Margin {
        account: AccountWire,
        position: HeldWire,
        margin_after: u64,
    },
    /// What a keeper's ending of a position left, taken into the account, and the position off
    /// its list.
    Claim {
        account: AccountWire,
        close_secret: String,
        place: usize,
        settlement: SettlementWire,
    },
    /// USDC taken out of the account and out of the pool, to the token account of `to`. The
    /// chain shows the amount and who is paid, and not whose account it left.
    Withdraw {
        account: AccountWire,
        amount: u64,
        /// The address that is paid: its token account for the instance's mint takes the USDC.
        to: String,
    },
    /// A `program/kpi` contract (binary, 3-bucket range, or collared slope option) entered
    /// privately from the member's shielded account note.
    EnterContract {
        quote: ContractQuoteWire,
        account: AccountWire,
        place: usize,
        close_key: String,
    },
    /// A settled or timed-out `program/kpi` contract claimed or refunded back into the member's
    /// shielded account note.
    ClaimContract {
        account: AccountWire,
        contract: ContractHeldWire,
        payout: u64,
        refund: bool,
    },
}

impl Body {
    pub fn kind(&self) -> &'static str {
        match self {
            Body::Open { .. } => "open",
            Body::Fund { .. } => "fund",
            Body::Trade { .. } => "trade",
            Body::Close { .. } => "close",
            Body::Margin { .. } => "margin",
            Body::Claim { .. } => "claim",
            Body::Withdraw { .. } => "withdraw",
            Body::EnterContract { .. } => "entercontract",
            Body::ClaimContract { .. } => "claimcontract",
        }
    }
}

/// A request from a member's wallet: what it does, who the member is, and their signature over
/// the transaction it stands for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub body: Body,
    pub member: MemberWire,
    /// Unix seconds. The transaction fails after it. For a trade and a close it is the quote's.
    pub deadline: u64,
    pub blinding_seed: String,
    pub envelope: EnvelopeWire,
    /// The member's signature over the transaction's message.
    pub signature: String,
}

/// What a request's transaction is made of beyond its notes, for the ring's proof and the
/// instruction that carries it. One is made for a request and read once, so its size on the
/// stack is of no account.
#[allow(clippy::large_enum_variant)]
pub enum Parts {
    Open {
        funding: SppProofInputUtxo,
    },
    Fund {
        account: SppProofInputUtxo,
        funding: SppProofInputUtxo,
    },
    Trade {
        terms: Quoted,
        account: SppProofInputUtxo,
        list: sdk::List,
        place: usize,
        held: sdk::Held,
        close_key: [u8; 32],
        /// What the position posts and what the trade pays the till, raw USDC.
        margin: u64,
        fee: u64,
    },
    Close {
        terms: Quoted,
        account: SppProofInputUtxo,
        list: sdk::List,
        place: usize,
        position: SppProofInputUtxo,
        held: sdk::Held,
        margin: u64,
        close_secret: [u8; 32],
        /// What leaves the ring's notes for the till: the loss and the fee. Negative when the
        /// till pays the notes.
        out_of_the_notes: i64,
    },
    Margin {
        account: SppProofInputUtxo,
        position: SppProofInputUtxo,
        held: sdk::Held,
        margin_before: u64,
        margin_after: u64,
        close_secret: [u8; 32],
    },
    Claim {
        account: SppProofInputUtxo,
        list: sdk::List,
        place: usize,
        settlement: SppProofInputUtxo,
        commitment: [u8; 32],
        close_secret: [u8; 32],
    },
    Withdraw {
        account: SppProofInputUtxo,
        amount: u64,
        /// Who is paid, and the token account of theirs that takes it.
        to: Pubkey,
        token_account: Pubkey,
    },
    EnterContract {
        account: SppProofInputUtxo,
        list: sdk::List,
        place: usize,
        contract: Pubkey,
        maker: Pubkey,
        quoter: Pubkey,
        stake: sdk::ContractStake,
        fee: u64,
        quote_units: u64,
        price: i64,
        last_slot: u64,
        quote_id: u64,
        quote_signature: [u8; 64],
        close_key: [u8; 32],
    },
    ClaimContract {
        account: SppProofInputUtxo,
        list: sdk::List,
        place: usize,
        contract_note: SppProofInputUtxo,
        contract: Pubkey,
        maker: Pubkey,
        stake: sdk::ContractStake,
        payout: u64,
        refund: bool,
        close_secret: [u8; 32],
    },
}

/// A request as the pool's proof and the ring's proof take it.
pub struct Built {
    pub transaction: SppProofInputs,
    pub owner: ShieldedAddress,
    pub nullifier_key: NullifierKey,
    pub signature: [u8; 64],
    pub parts: Parts,
}

impl Built {
    /// The account note the transaction writes.
    pub fn account(&self) -> &SppProofOutputUtxo {
        match self.parts {
            Parts::Trade { .. } | Parts::Margin { .. } | Parts::EnterContract { .. } => {
                &self.transaction.output_utxos[1]
            }
            _ => &self.transaction.output_utxos[0],
        }
    }

    /// The position or contract note the transaction writes, when it writes one.
    pub fn position(&self) -> Option<&SppProofOutputUtxo> {
        match self.parts {
            Parts::Trade { .. } | Parts::Margin { .. } | Parts::EnterContract { .. } => {
                Some(&self.transaction.output_utxos[0])
            }
            _ => None,
        }
    }

    /// The request's id: the hash of the account note it writes. A note with that hash in the
    /// pool's tree means the request landed.
    pub fn id(&self) -> Result<String> {
        Ok(hex::encode(
            self.account().hash(self.transaction.output_tree_id).map_err(pool)?,
        ))
    }
}

/// Who an output is encrypted to.
#[derive(Clone, Copy)]
enum Reader {
    /// The venue, under a tag no wallet derives: a note of the authority's.
    Venue,
    /// The member, under one of their own view tags.
    Member,
}

struct Plan {
    inputs: Vec<SppProofInputUtxo>,
    outputs: Vec<SppProofOutputUtxo>,
    readers: Vec<Reader>,
    /// The transaction's one public amount: to or from the till, or out of the pool to whoever
    /// a withdrawal pays.
    crossing: Option<SettlementTransfer>,
    parts: Parts,
}

fn crossing(instance: &Instance, is_deposit: bool, amount: u64) -> Result<Option<SettlementTransfer>> {
    if amount == 0 {
        return Ok(None);
    }
    Ok(Some(SettlementTransfer::Spl {
        mint: instance.usdc()?.asset,
        is_deposit,
        amount,
        user_spl_token: solana_address::Address::new_from_array(instance.till()?.to_bytes()),
    }))
}

impl Body {
    /// The transaction this request stands for, before its blindings are assigned: the notes in,
    /// the notes out, who reads each, and what crosses to or from the till.
    fn plan(&self, instance: &Instance, owner: &ShieldedAddress, key: &NullifierKey) -> Result<Plan> {
        let usdc = instance.usdc()?;
        let owner_hash = owner.owner_hash().map_err(pool)?;
        let short = |what: &str| Error::new(Code::Funds, format!("your account does not cover {what}"));
        match self {
            Body::Open { funding } => {
                let funding_note = input(instance, owner, key, funding)?;
                Ok(Plan {
                    outputs: vec![
                        sdk::account_output(usdc, funding.amount, *owner, sdk::list_hash(&sdk::empty_list())?)?,
                        sdk::compact(),
                    ],
                    inputs: vec![funding_note.clone()],
                    readers: vec![Reader::Member],
                    crossing: None,
                    parts: Parts::Open { funding: funding_note },
                })
            }
            Body::Fund { account, funding } => {
                let (account_note, list) = account.open(instance, owner, key)?;
                let funding_note = input(instance, owner, key, funding)?;
                let total = within(
                    account
                        .amount
                        .checked_add(funding.amount)
                        .ok_or_else(|| Error::new(Code::Request, "the two notes are too large together"))?,
                    "the account's balance",
                )?;
                Ok(Plan {
                    outputs: vec![
                        sdk::account_output(usdc, total, *owner, sdk::list_hash(&list)?)?,
                        sdk::compact(),
                    ],
                    inputs: vec![account_note.clone(), funding_note.clone()],
                    readers: vec![Reader::Member],
                    crossing: None,
                    parts: Parts::Fund {
                        account: account_note,
                        funding: funding_note,
                    },
                })
            }
            Body::Trade {
                terms,
                account,
                place,
                close_key,
            } => {
                terms.check()?;
                let (account_note, list) = account.open(instance, owner, key)?;
                let close_key = hex_of(close_key, "the close key")?;
                let size = i64::try_from(terms.lots).map_err(rule)?;
                let margin = rules::requirement(terms.initial_per_lot, size).map_err(rule)?;
                let fee = rules::requirement(terms.fee_per_lot, size).map_err(rule)?;
                let left = account
                    .amount
                    .checked_sub(margin)
                    .and_then(|left| left.checked_sub(fee))
                    .ok_or_else(|| short("the margin this position posts and its fee"))?;
                let held = sdk::Held {
                    maker: terms.maker_key()?,
                    market: terms.number,
                    days: terms.days,
                    sell: terms.side.is_sell(),
                    lots: terms.lots,
                    entry: terms.limit,
                    funding_entry: terms.funding_index,
                    commitment: sdk::commitment(&owner_hash, &close_key)?,
                };
                let listed = sdk::list_with(&list, *place, &held.commitment)?;
                Ok(Plan {
                    outputs: vec![
                        sdk::authority_output(
                            instance.venue_viewing_key()?,
                            usdc,
                            margin,
                            [0u8; 32],
                            Some(held.data_hash()?),
                        )?,
                        sdk::account_output(usdc, left, *owner, sdk::list_hash(&listed)?)?,
                    ],
                    inputs: vec![account_note.clone()],
                    readers: vec![Reader::Venue, Reader::Member],
                    crossing: crossing(instance, false, fee)?,
                    parts: Parts::Trade {
                        terms: terms.clone(),
                        account: account_note,
                        list,
                        place: *place,
                        held,
                        close_key,
                        margin,
                        fee,
                    },
                })
            }
            Body::Close {
                terms,
                account,
                position,
            } => {
                terms.check()?;
                if terms.side != position.side.opposite() {
                    return Err(Error::new(
                        Code::Quote,
                        "a close is quoted on the other side of the position",
                    ));
                }
                if (terms.number, terms.days, terms.lots, terms.maker.as_str())
                    != (position.number, position.days, position.lots, position.maker.as_str())
                {
                    return Err(Error::new(
                        Code::Quote,
                        "a close is quoted for the position's own market and maker, and its whole size",
                    ));
                }
                let (account_note, list) = account.open(instance, owner, key)?;
                let opened = position.open(instance, owner)?;
                // The insurance fund pays the maker's pool, never the member, so what crosses
                // between the notes and the till is the same whatever the fund holds.
                let settled = rules::settle(&position.position()?, terms.limit, &terms.listed(), 0).map_err(rule)?;
                let after =
                    i128::from(account.amount) + i128::from(position.margin) - i128::from(settled.out_of_the_notes);
                let after = within(
                    u64::try_from(after).map_err(|_| short("the fee of this close"))?,
                    "the account's balance",
                )?;
                let cleared = sdk::list_without(&list, position.place, &opened.held.commitment)?;
                Ok(Plan {
                    outputs: vec![
                        sdk::account_output(usdc, after, *owner, sdk::list_hash(&cleared)?)?,
                        sdk::compact(),
                    ],
                    inputs: vec![account_note.clone(), opened.note.clone()],
                    readers: vec![Reader::Member],
                    crossing: crossing(
                        instance,
                        settled.out_of_the_notes < 0,
                        settled.out_of_the_notes.unsigned_abs(),
                    )?,
                    parts: Parts::Close {
                        terms: terms.clone(),
                        account: account_note,
                        list,
                        place: position.place,
                        position: opened.note,
                        held: opened.held,
                        margin: position.margin,
                        close_secret: opened.close_secret,
                        out_of_the_notes: settled.out_of_the_notes,
                    },
                })
            }
            Body::Margin {
                account,
                position,
                margin_after,
            } => {
                if *margin_after == position.margin {
                    return Err(Error::new(Code::Request, "a change of margin moves an amount"));
                }
                let (account_note, list) = account.open(instance, owner, key)?;
                let opened = position.open(instance, owner)?;
                let after = (i128::from(account.amount) + i128::from(position.margin) - i128::from(*margin_after))
                    .try_into()
                    .map_err(|_| short("the margin added"))?;
                Ok(Plan {
                    outputs: vec![
                        sdk::authority_output(
                            instance.venue_viewing_key()?,
                            usdc,
                            within(*margin_after, "the margin")?,
                            [0u8; 32],
                            Some(opened.held.data_hash()?),
                        )?,
                        sdk::account_output(
                            usdc,
                            within(after, "the account's balance")?,
                            *owner,
                            sdk::list_hash(&list)?,
                        )?,
                    ],
                    inputs: vec![account_note.clone(), opened.note.clone()],
                    readers: vec![Reader::Venue, Reader::Member],
                    crossing: None,
                    parts: Parts::Margin {
                        account: account_note,
                        position: opened.note,
                        held: opened.held,
                        margin_before: position.margin,
                        margin_after: *margin_after,
                        close_secret: opened.close_secret,
                    },
                })
            }
            Body::Claim {
                account,
                close_secret,
                place,
                settlement,
            } => {
                let (account_note, list) = account.open(instance, owner, key)?;
                let close_secret = hex_of(close_secret, "the closing secret")?;
                let commitment = sdk::commitment(&owner_hash, &sdk::close_key(&close_secret)?)?;
                let settlement_note = sdk::authority_input(
                    usdc,
                    within(settlement.amount, "the settlement note")?,
                    hex_of(&settlement.blinding, "the settlement note's blinding")?,
                    Some(sdk::end_hash(&commitment)?),
                    instance.tree_id,
                    settlement.leaf,
                )?;
                let total = within(
                    account
                        .amount
                        .checked_add(settlement.amount)
                        .ok_or_else(|| Error::new(Code::Request, "the two notes are too large together"))?,
                    "the account's balance",
                )?;
                let cleared = sdk::list_without(&list, *place, &commitment)?;
                Ok(Plan {
                    outputs: vec![
                        sdk::account_output(usdc, total, *owner, sdk::list_hash(&cleared)?)?,
                        sdk::compact(),
                    ],
                    inputs: vec![account_note.clone(), settlement_note.clone()],
                    readers: vec![Reader::Member],
                    crossing: None,
                    parts: Parts::Claim {
                        account: account_note,
                        list,
                        place: *place,
                        settlement: settlement_note,
                        commitment,
                        close_secret,
                    },
                })
            }
            Body::Withdraw { account, amount, to } => {
                let (account_note, list) = account.open(instance, owner, key)?;
                let paid = Pubkey::from_str(to)
                    .map_err(|_| Error::new(Code::Request, "who a withdrawal pays is an address"))?;
                if *amount == 0 {
                    return Err(Error::new(Code::Request, "a withdrawal takes out an amount"));
                }
                let left = account
                    .amount
                    .checked_sub(within(*amount, "the withdrawal")?)
                    .ok_or_else(|| short("what you want to take out"))?;
                let mint = Pubkey::new_from_array(usdc.asset.to_bytes());
                let token_account = sdk::token_account(&paid, &mint);
                // The till is the ring's own, and holds nothing between transactions.
                if token_account == instance.till()? {
                    return Err(Error::new(
                        Code::Request,
                        "a withdrawal does not pay the ring's own till",
                    ));
                }
                Ok(Plan {
                    outputs: vec![
                        sdk::account_output(usdc, left, *owner, sdk::list_hash(&list)?)?,
                        sdk::compact(),
                    ],
                    inputs: vec![account_note.clone()],
                    readers: vec![Reader::Member],
                    crossing: Some(SettlementTransfer::Spl {
                        mint: usdc.asset,
                        is_deposit: false,
                        amount: *amount,
                        user_spl_token: solana_address::Address::new_from_array(token_account.to_bytes()),
                    }),
                    parts: Parts::Withdraw {
                        account: account_note,
                        amount: *amount,
                        to: paid,
                        token_account,
                    },
                })
            }
            Body::EnterContract {
                quote,
                account,
                place,
                close_key,
            } => {
                let contract = Pubkey::from_str(&quote.contract)
                    .map_err(|_| Error::new(Code::Quote, "the contract is not an address"))?;
                let maker = Pubkey::from_str(&quote.maker)
                    .map_err(|_| Error::new(Code::Quote, "the maker is not an address"))?;
                let quoter = Pubkey::from_str(&quote.quoter)
                    .map_err(|_| Error::new(Code::Quote, "the quoter is not an address"))?;
                let quote_signature: [u8; 64] = hex_of(&quote.quote_signature, "the quote signature")?;
                if quote.side >= 3 || quote.units == 0 || quote.cost == 0 || quote.quote_units < quote.units {
                    return Err(Error::new(Code::Quote, "the contract quote terms are out of range"));
                }
                if quote.price <= 0 || quote.price >= 1_000_000 {
                    return Err(Error::new(Code::Quote, "the quote price is out of range"));
                }
                let (account_note, list) = account.open(instance, owner, key)?;
                let close_key = hex_of(close_key, "the close key")?;
                let total_out = within(
                    quote
                        .cost
                        .checked_add(quote.fee)
                        .ok_or_else(|| Error::new(Code::Quote, "cost and fee overflow"))?,
                    "the contract cost and fee",
                )?;
                let left = account
                    .amount
                    .checked_sub(total_out)
                    .ok_or_else(|| short("the contract cost and fee"))?;
                let commitment = sdk::commitment(&owner_hash, &close_key)?;
                let stake = sdk::ContractStake {
                    contract: contract.to_bytes(),
                    maker: maker.to_bytes(),
                    side: quote.side,
                    units: quote.units,
                    cost: quote.cost,
                    commitment,
                };
                let listed = sdk::list_with(&list, *place, &commitment)?;
                Ok(Plan {
                    outputs: vec![
                        sdk::authority_output(
                            instance.venue_viewing_key()?,
                            usdc,
                            0,
                            [0u8; 32],
                            Some(stake.data_hash()?),
                        )?,
                        sdk::account_output(usdc, left, *owner, sdk::list_hash(&listed)?)?,
                    ],
                    inputs: vec![account_note.clone()],
                    readers: vec![Reader::Venue, Reader::Member],
                    crossing: crossing(instance, false, total_out)?,
                    parts: Parts::EnterContract {
                        account: account_note,
                        list,
                        place: *place,
                        contract,
                        maker,
                        quoter,
                        stake,
                        fee: quote.fee,
                        quote_units: quote.quote_units,
                        price: quote.price,
                        last_slot: quote.last_slot,
                        quote_id: quote.quote_id,
                        quote_signature,
                        close_key,
                    },
                })
            }
            Body::ClaimContract {
                account,
                contract,
                payout,
                refund,
            } => {
                let (account_note, list) = account.open(instance, owner, key)?;
                let opened = contract.open(instance, owner)?;
                let total = within(
                    account
                        .amount
                        .checked_add(within(*payout, "the contract payout")?)
                        .ok_or_else(|| Error::new(Code::Request, "the account balance overflows"))?,
                    "the account's balance",
                )?;
                let cleared = sdk::list_without(&list, contract.place, &opened.stake.commitment)?;
                Ok(Plan {
                    outputs: vec![
                        sdk::account_output(usdc, total, *owner, sdk::list_hash(&cleared)?)?,
                        sdk::compact(),
                    ],
                    inputs: vec![account_note.clone(), opened.note.clone()],
                    readers: vec![Reader::Member],
                    crossing: crossing(instance, true, *payout)?,
                    parts: Parts::ClaimContract {
                        account: account_note,
                        list,
                        place: contract.place,
                        contract_note: opened.note,
                        contract: opened.contract,
                        maker: opened.maker,
                        stake: opened.stake,
                        payout: *payout,
                        refund: *refund,
                        close_secret: opened.close_secret,
                    },
                })
            }
        }
    }

    /// A trade and a close run out when their quote does, and at no other time.
    fn check_deadline(&self, deadline: u64) -> Result<()> {
        match self {
            Body::Trade { terms, .. } | Body::Close { terms, .. } if terms.deadline != deadline => Err(Error::new(
                Code::Request,
                "a trade and a close run out when their quote does",
            )),
            _ => Ok(()),
        }
    }
}

impl Request {
    /// The request for `body`, to run out at `deadline`, signed with the member's key. What the
    /// member reads of it is published under `tag`, one of their own view tags.
    pub fn sign(
        keys: &ShieldedKeypair,
        instance: &Instance,
        body: Body,
        deadline: u64,
        tag: [u8; 32],
    ) -> Result<(Self, Built)> {
        body.check_deadline(deadline)?;
        let owner = keys.shielded_address().map_err(pool)?;
        let plan = body.plan(instance, &owner, &keys.nullifier_key)?;
        let venue = instance.venue_viewing_key()?;
        let tagged: Vec<_> = plan
            .readers
            .iter()
            .map(|reader| match reader {
                Reader::Venue => (sdk::untraced_tag(), venue),
                Reader::Member => (tag, keys.viewing_pubkey()),
            })
            .collect();
        let mut outputs = plan.outputs;
        let (transaction, envelope) = sdk::ring_transaction(
            instance.tree_id,
            keys,
            plan.inputs,
            &mut outputs,
            &tagged,
            &instance.relayer()?,
            deadline,
            plan.crossing,
        )?;
        let message = transaction.message_hash().map_err(pool)?;
        let request = Request {
            body,
            member: MemberWire::of(keys)?,
            deadline,
            blinding_seed: hex::encode(transaction.blinding_seed),
            envelope: EnvelopeWire::from(&envelope),
            signature: hex::encode(keys.sign_message(&message).map_err(pool)?),
        };
        // What is sent must give back exactly what was signed, or the venue could not prove it.
        let built = request.rebuild(instance)?;
        Ok((request, built))
    }

    /// The transaction this request is for, built again from what it carries, with the member's
    /// signature checked against it.
    pub fn rebuild(&self, instance: &Instance) -> Result<Built> {
        self.body.check_deadline(self.deadline)?;
        let (owner, nullifier_key) = self.member.open()?;
        let plan = self.body.plan(instance, &owner, &nullifier_key)?;
        let mut outputs = plan.outputs;
        let blinding_seed = hex_of(&self.blinding_seed, "the blinding seed")?;
        sdk::assign_blindings(&plan.inputs, &mut outputs, &blinding_seed)?;
        let envelope = self.envelope.envelope()?;
        if envelope.outputs.len() != plan.readers.len() {
            return Err(Error::new(
                Code::Request,
                format!(
                    "a request to {} publishes {} of its outputs",
                    self.body.kind(),
                    plan.readers.len()
                ),
            ));
        }
        let transaction = sdk::ring_transaction_of(
            instance.tree_id,
            plan.inputs,
            outputs,
            blinding_seed,
            &envelope,
            &instance.relayer()?,
            self.deadline,
            plan.crossing,
        )?;
        let signature = signed_by(&owner, &transaction, &self.signature)?;
        Ok(Built {
            transaction,
            owner,
            nullifier_key,
            signature,
            parts: plan.parts,
        })
    }
}

/// What the venue answers once a request is done with: it landed or it did not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Answer {
    /// Test USDC shielded into the ring for the member: a plain note of theirs.
    Grant {
        amount: u64,
        blinding: String,
        signature: String,
    },
    /// A request made from the account, named by the account note it writes. The wallet knows
    /// what the request did: the member signed its amounts.
    Done {
        id: String,
        landed: bool,
        signature: Option<String>,
    },
}

/// What a wallet asks the venue about: its positions that a keeper may have touched. Each is
/// named by its commitment, with the close key that opens the commitment for the member at
/// `address`. Only the member's wallet and the venue hold a position's close key, so whoever
/// gives it is that wallet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    pub address: String,
    pub positions: Vec<Watched>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watched {
    /// The position's commitment, in hex.
    pub id: String,
    pub close_key: String,
}

/// The venue's answer to a [`Watch`]: what has become of each position asked about. A position
/// has no answer when the venue holds it neither as open nor as ended, or when its note is not
/// in the pool's tree yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    pub positions: std::collections::BTreeMap<String, Option<Seen>>,
}

/// What the venue says has become of a position, when a keeper has touched it. The member has no
/// part in a liquidation or in a close against a short pool, so their wallet learns of one here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "lowercase")]
pub enum Seen {
    /// Still open, as this note: smaller after a keeper closed part of it, with its funding
    /// settled and what is left of its margin.
    Open {
        lots: u64,
        funding_entry: i64,
        margin: u64,
        blinding: String,
        leaf: u64,
    },
    /// Ended by a keeper. What is left for the member, which may be nothing, is in a settlement
    /// note they claim.
    Ended { amount: u64, blinding: String, leaf: u64 },
}
