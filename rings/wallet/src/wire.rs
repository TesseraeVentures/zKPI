//! What travels between a member's wallet and the venue of a note, a member and a transaction's
//! envelope, and the checks both sides make of them. The requests themselves are in
//! [`crate::requests`].
//!
//! The venue makes the proofs, so it is sent what a proof needs: the notes a transaction spends
//! and makes, opened, and the member's nullifier secret. It is not sent the member's signing key
//! or seed. The member signs the transaction's message on their own device, and the venue checks
//! that signature against the transaction it rebuilds before it proves anything.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use spr_keypair::{constants::BLINDING_LEN, NullifierKey, ShieldedAddress, ShieldedKeypair};
use spr_transaction::{instructions::transact::SppProofInputs, utxo::SppProofInputUtxo};
use whether_perps_ring_sdk as sdk;

use crate::{
    error::{Code, Error, Result},
    terms::Instance,
};

/// The largest amount a wallet handles: what a browser's numbers hold exactly.
pub const MAX_AMOUNT: u64 = (1 << 53) - 1;

pub(crate) fn hex_of<const N: usize>(text: &str, what: &str) -> Result<[u8; N]> {
    hex::decode(text)
        .ok()
        .and_then(|bytes| <[u8; N]>::try_from(bytes).ok())
        .ok_or_else(|| Error::new(Code::Request, format!("{what} is not {N} bytes of hex")))
}

/// 32 bytes from hex, for whoever reads a wallet's records from outside this crate.
pub fn hex_of_public(text: &str) -> Result<[u8; 32]> {
    hex_of(text, "a value")
}

/// A note of the member's in the ring, opened: USDC, no data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteWire {
    pub amount: u64,
    pub blinding: String,
    /// Where it sits in the pool's tree.
    pub leaf: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputWire {
    pub tag: String,
    pub data: String,
}

/// A ring transaction's envelope ([`sdk::Envelope`]) in hex.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvelopeWire {
    pub tx_viewing_pk: String,
    pub salt: String,
    pub outputs: Vec<OutputWire>,
}

impl From<&sdk::Envelope> for EnvelopeWire {
    fn from(envelope: &sdk::Envelope) -> Self {
        EnvelopeWire {
            tx_viewing_pk: hex::encode(envelope.tx_viewing_pk),
            salt: hex::encode(envelope.salt),
            outputs: envelope
                .outputs
                .iter()
                .map(|(tag, data)| OutputWire {
                    tag: hex::encode(tag),
                    data: hex::encode(data),
                })
                .collect(),
        }
    }
}

impl EnvelopeWire {
    pub fn envelope(&self) -> Result<sdk::Envelope> {
        Ok(sdk::Envelope {
            tx_viewing_pk: hex_of(&self.tx_viewing_pk, "the transaction's viewing key")?,
            salt: hex_of(&self.salt, "the salt")?,
            outputs: self
                .outputs
                .iter()
                .map(|output| {
                    let data = hex::decode(&output.data)
                        .map_err(|_| Error::new(Code::Request, "an output's ciphertext is not hex"))?;
                    Ok((hex_of(&output.tag, "an output's tag")?, data))
                })
                .collect::<Result<Vec<_>>>()?,
        })
    }
}

/// The member as a request names them: their address in the pool, and the nullifier secret a
/// proof of their spend needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberWire {
    pub address: String,
    pub nullifier_secret: String,
}

impl MemberWire {
    pub fn of(keys: &ShieldedKeypair) -> Result<Self> {
        Ok(MemberWire {
            address: keys.shielded_address().map_err(pool)?.to_string(),
            nullifier_secret: hex::encode(*keys.nullifier_key.secret()),
        })
    }

    /// The member's address, and their nullifier key if it is the address's own.
    pub fn open(&self) -> Result<(ShieldedAddress, NullifierKey)> {
        let address = member_address(&self.address)?;
        let key = NullifierKey::from_secret(hex_of::<BLINDING_LEN>(&self.nullifier_secret, "the nullifier secret")?);
        if key.pubkey().map_err(pool)? != address.nullifier_pubkey {
            return Err(Error::new(
                Code::Request,
                "the nullifier secret is not the one the member's address names",
            ));
        }
        Ok((address, key))
    }
}

pub fn member_address(text: &str) -> Result<ShieldedAddress> {
    ShieldedAddress::from_str(text).map_err(|_| Error::new(Code::Request, "the member's address does not parse"))
}

pub(crate) fn pool(error: impl core::fmt::Debug) -> Error {
    Error::new(Code::Request, format!("{error:?}"))
}

pub(crate) fn input(
    instance: &Instance,
    owner: &ShieldedAddress,
    key: &NullifierKey,
    note: &NoteWire,
) -> Result<SppProofInputUtxo> {
    if note.amount > MAX_AMOUNT {
        return Err(Error::new(
            Code::Request,
            "a note's amount is beyond what a wallet handles",
        ));
    }
    Ok(sdk::member_input(
        owner,
        key,
        instance.usdc()?,
        note.amount,
        hex_of(&note.blinding, "a note's blinding")?,
        true,
        instance.tree_id,
        note.leaf,
    )?)
}

pub(crate) fn signed_by(owner: &ShieldedAddress, transaction: &SppProofInputs, signature: &str) -> Result<[u8; 64]> {
    let signature: [u8; 64] = hex_of(signature, "the signature")?;
    let message = transaction.message_hash().map_err(pool)?;
    if !owner.signing_pubkey.verify_message(&message, &signature) {
        return Err(Error::new(
            Code::Request,
            "the member's signature is not for this transaction",
        ));
    }
    Ok(signature)
}
