//! What a member shows an auditor, as text the two pass between them
//! (`docs/collateral_and_makers_spec.md`, sections 17.12 and 17.13).
//!
//! To show that one position is theirs, a member gives the auditor the position's close key and
//! their address, and signs a value the auditor chose ([`Shown`]). The auditor works out the
//! position's commitment from the two and reads its terms and its state from the chain. The
//! close key is not the closing secret: it closes nothing, and it says nothing of any other
//! position.
//!
//! To show that a list is all of their positions, a member shows their account note
//! ([`ShownAll`]): its list, its nullifier, and a proof that this is the account note of their
//! address, in the pool's tree and not spent. The proof needs a prover, which a wallet does not
//! carry, so the ring service makes it, as it makes the proofs of a member's requests: it is
//! sent the note opened and the member's nullifier secret ([`Ask`]), and answers with the proof
//! and the two roots it was made at ([`Proved`]). The member's signature is made first, on
//! their device, over the auditor's value, the nullifier and the list. The service cannot make
//! it, so it cannot show a member's account in their place.
//!
//! The auditor is shown the list and not the balance. They are also shown the account note's
//! nullifier, with which they can recognise the one transaction that next spends that note.

use serde::{Deserialize, Serialize};
use spr_keypair::{NullifierKey, ShieldedAddress, ShieldedKeypair};
use spr_transaction::utxo::SppProofInputUtxo;
use whether_perps_ring_sdk::{
    self as sdk,
    audit::{ShownAccount, ShownPosition},
};

use crate::{
    error::{Code, Error, Result},
    requests::{list_of, list_wire, AccountWire},
    terms::Instance,
    wire::{hex_of, member_address, pool, MemberWire},
};

/// The two kinds of statement: one position, and the account note with every position on it.
pub const POSITION: &str = "position";
pub const ACCOUNT: &str = "account";

/// One position, as its member shows it to an auditor: every value in hex, the address as the
/// pool writes one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub kind: String,
    /// The member's address in the pool.
    pub address: String,
    /// The position's close key. Not its closing secret.
    pub close_key: String,
    /// The value the auditor chose.
    pub challenge: String,
    /// The member's signature, by the key of their address.
    pub signature: String,
}

/// An auditor's value from the text they gave: 32 bytes in hex.
pub fn challenge_of(text: &str) -> Result<[u8; 32]> {
    hex_of(text.trim(), "the auditor's value")
}

impl Shown {
    pub fn of(shown: &ShownPosition) -> Self {
        Shown {
            kind: POSITION.to_string(),
            address: shown.address.to_string(),
            close_key: hex::encode(shown.close_key),
            challenge: hex::encode(shown.challenge),
            signature: hex::encode(shown.signature),
        }
    }

    /// The commitment this shows as the member's, in hex, if it holds for the auditor's value
    /// `challenge`: it was made for that value, and the key of the address signed it. What the
    /// chain says of the commitment is the auditor's to read.
    pub fn check(&self, challenge: &str) -> Result<String> {
        if self.kind != POSITION {
            return Err(Error::new(
                Code::Request,
                format!("`{}` is not a kind of statement an auditor is shown", self.kind),
            ));
        }
        let shown = ShownPosition {
            address: member_address(&self.address)?,
            close_key: hex_of(&self.close_key, "the close key")?,
            challenge: challenge_of(&self.challenge)?,
            signature: hex_of(&self.signature, "the signature")?,
        };
        shown
            .check(&challenge_of(challenge)?)
            .map(hex::encode)
            .map_err(|error| Error::new(Code::Request, format!("{error:#}")))
    }
}

fn said(error: impl core::fmt::Display) -> Error {
    Error::new(Code::Request, format!("{error:#}"))
}

/// What a wallet asks the ring service for, to show its account note to an auditor: the note
/// opened, the member's nullifier secret, the auditor's value, and the member's signature for
/// showing this note and this list to that auditor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub member: MemberWire,
    pub account: AccountWire,
    /// The value the auditor chose.
    pub challenge: String,
    /// The member's signature, by the key of their address.
    pub signature: String,
}

/// An [`Ask`] opened: the account note as a proof takes it, and what was signed.
pub struct Asked {
    pub owner: ShieldedAddress,
    pub nullifier_key: NullifierKey,
    pub account: SppProofInputUtxo,
    pub list: sdk::List,
    pub challenge: [u8; 32],
    pub signature: [u8; 64],
}

impl Ask {
    /// The member with `keys` asks for the proof that shows `account` to the auditor who chose
    /// `challenge`, and signs for it.
    pub fn make(keys: &ShieldedKeypair, instance: &Instance, account: AccountWire, challenge: &str) -> Result<Self> {
        let owner = keys.shielded_address().map_err(pool)?;
        let (note, list) = account.open(instance, &owner, &keys.nullifier_key)?;
        let value = challenge_of(challenge)?;
        let signature = ShownAccount::sign(keys, &value, &note.nullifier, &list)?;
        Ok(Ask {
            member: MemberWire::of(keys)?,
            account,
            challenge: hex::encode(value),
            signature: hex::encode(signature),
        })
    }

    /// The note this asks about, built again from what it carries, with the member's signature
    /// checked against it. The ring service proves nothing for an ask that does not open.
    pub fn open(&self, instance: &Instance) -> Result<Asked> {
        let (owner, nullifier_key) = self.member.open()?;
        let (account, list) = self.account.open(instance, &owner, &nullifier_key)?;
        let challenge = challenge_of(&self.challenge)?;
        let signature: [u8; 64] = hex_of(&self.signature, "the signature")?;
        ShownAccount::signed(&owner, &challenge, &account.nullifier, &list, &signature).map_err(said)?;
        Ok(Asked {
            owner,
            nullifier_key,
            account,
            list,
            challenge,
            signature,
        })
    }
}

/// The ring service's answer to an [`Ask`]: the proof, and the two roots it was made at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proved {
    /// The root of the pool's tree the note is shown in.
    pub utxo_root: String,
    /// The root of the nullifier tree the nullifier is shown to be absent from.
    pub nullifier_root: String,
    /// The proof: its three parts one after the other, in hex.
    pub proof: String,
}

impl Proved {
    pub fn of(utxo_root: &[u8; 32], nullifier_root: &[u8; 32], proof: &sdk::audit::Proof) -> Self {
        let mut bytes = Vec::with_capacity(128);
        bytes.extend_from_slice(&proof.a);
        bytes.extend_from_slice(&proof.b);
        bytes.extend_from_slice(&proof.c);
        Proved {
            utxo_root: hex::encode(utxo_root),
            nullifier_root: hex::encode(nullifier_root),
            proof: hex::encode(bytes),
        }
    }
}

fn proof_of(text: &str) -> Result<sdk::audit::Proof> {
    let bytes: [u8; 128] = hex_of(text, "the proof")?;
    let (mut a, mut b, mut c) = ([0u8; 32], [0u8; 64], [0u8; 32]);
    a.copy_from_slice(&bytes[..32]);
    b.copy_from_slice(&bytes[32..96]);
    c.copy_from_slice(&bytes[96..]);
    Ok(sdk::audit::Proof { a, b, c })
}

/// A member's account note, as they show it to an auditor: every position on its list, and
/// nothing of its balance. Every value in hex, the address as the pool writes one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownAll {
    pub kind: String,
    /// The member's address in the pool.
    pub address: String,
    /// The value the auditor chose.
    pub challenge: String,
    /// Each place of the account's list: a position's commitment, or zero.
    pub list: Vec<String>,
    /// The account note's nullifier. Whoever holds it can tell when the note is spent.
    pub nullifier: String,
    pub utxo_root: String,
    pub nullifier_root: String,
    pub proof: String,
    /// The member's signature, by the key of their address.
    pub signature: String,
}

impl ShownAll {
    /// The statement for what `ask` asked and the service proved. Everything but the proof and
    /// its roots is the wallet's own: the service's answer cannot change what is shown.
    pub fn of(ask: &Ask, instance: &Instance, proved: &Proved) -> Result<Self> {
        let asked = ask.open(instance)?;
        let shown = ShownAll {
            kind: ACCOUNT.to_string(),
            address: ask.member.address.clone(),
            challenge: ask.challenge.clone(),
            list: list_wire(&asked.list),
            nullifier: hex::encode(asked.account.nullifier),
            utxo_root: proved.utxo_root.clone(),
            nullifier_root: proved.nullifier_root.clone(),
            proof: proved.proof.clone(),
            signature: ask.signature.clone(),
        };
        // What the service answered is read once here, so a member is not handed text that an
        // auditor's program could not read.
        shown.open()?;
        Ok(shown)
    }

    /// The statement as an auditor's program checks it.
    pub fn open(&self) -> Result<ShownAccount> {
        if self.kind != ACCOUNT {
            return Err(Error::new(
                Code::Request,
                format!("`{}` is not the statement that shows an account", self.kind),
            ));
        }
        Ok(ShownAccount {
            address: member_address(&self.address)?,
            challenge: challenge_of(&self.challenge)?,
            list: list_of(&self.list)?,
            nullifier: hex_of(&self.nullifier, "the nullifier")?,
            utxo_root: hex_of(&self.utxo_root, "the tree's root")?,
            nullifier_root: hex_of(&self.nullifier_root, "the nullifier tree's root")?,
            proof: proof_of(&self.proof)?,
            signature: hex_of(&self.signature, "the signature")?,
        })
    }
}
