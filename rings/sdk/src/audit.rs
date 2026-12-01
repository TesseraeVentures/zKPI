//! What a member shows an auditor, and how the auditor checks it
//! (`docs/collateral_and_makers_spec.md`, sections 17.12 and 17.13).
//!
//! The chain states every position's commitment with its terms, its margin and each note written
//! for it ([`crate::read`]). What it does not say is whose a commitment is. So to show that a
//! position is theirs, a member gives the auditor the position's close key, from which, with the
//! member's address, the commitment follows, and signs a value the auditor chose with the key of
//! that address. No proof is made and no circuit is run ([`ShownPosition`]).
//!
//! The close key is `Poseidon("WCLS", secret)` and not the secret. It closes nothing, and it
//! says nothing of the member's other positions. The signature is what the ring service cannot
//! give in the member's place: it is sent a member's secrets when it makes their proofs, and
//! never their signing key.
//!
//! To show that a list of positions is all of theirs, a member shows their account note
//! ([`ShownAccount`]): its list, its nullifier, and a proof that a note with that list and that
//! nullifier is the account note of their address, in the pool's tree and not in its nullifier
//! tree, at two roots. The note's amount, which is the member's free balance, is not shown. A
//! member has one account note, and a position leaves its list only when the member closes or
//! claims it, so the list is never short.
//!
//! The proof alone does not say the note is unspent now. A spend's nullifier waits in a queue
//! before it reaches the nullifier tree, and until then only the nullifier's account on chain
//! shows it. So whoever checks a [`ShownAccount`] also reads the chain: both roots are in the
//! tree account's histories, and no nullifier account exists for the nullifier shown. That is
//! why the nullifier is shown at all, and what it costs is that the auditor can recognise the
//! transaction that next spends the account note.

use anyhow::{anyhow, ensure, Result};
use solana_address::Address;
use spr_interface::tree_slot::tree_id_field;
use spr_keypair::{ShieldedAddress, ShieldedKeypair};
pub use whether_perps_ring::instructions::shared::Proof;
use whether_perps_ring::{
    instructions::shared::{asset_field, public_input, verify},
    verifying_keys,
};

use crate::notes::{commitment, err, list_hash, program_id, ring_field, List};

/// What separates a showing of one position from every other message the key signs.
pub const POSITION_DOMAIN: &[u8] = b"whether-ring/audit/position/v1";

/// The message a member signs to show that the position with `commitment` is theirs: the ring it
/// is in, the value the auditor chose, and the commitment. A signature made for one auditor's
/// value is none for another's, nor for another ring or another position.
pub fn position_message(challenge: &[u8; 32], commitment: &[u8; 32]) -> Vec<u8> {
    let mut message = Vec::with_capacity(POSITION_DOMAIN.len() + 96);
    message.extend_from_slice(POSITION_DOMAIN);
    message.extend_from_slice(&program_id().to_bytes());
    message.extend_from_slice(challenge);
    message.extend_from_slice(commitment);
    message
}

/// One position, as its member shows it to an auditor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownPosition {
    /// The member's address in the pool.
    pub address: ShieldedAddress,
    /// The position's close key.
    pub close_key: [u8; 32],
    /// The value the auditor chose.
    pub challenge: [u8; 32],
    /// The member's signature over [`position_message`].
    pub signature: [u8; 64],
}

impl ShownPosition {
    /// The member with `keys` shows the position with `close_key` to the auditor who chose
    /// `challenge`.
    pub fn make(keys: &ShieldedKeypair, close_key: [u8; 32], challenge: [u8; 32]) -> Result<Self> {
        let address = keys.shielded_address().map_err(err)?;
        let named = commitment(&address.owner_hash().map_err(err)?, &close_key)?;
        Ok(Self {
            address,
            close_key,
            challenge,
            signature: keys.sign_message(&position_message(&challenge, &named)).map_err(err)?,
        })
    }

    /// The commitment this shows as the member's, if it holds: it is made for `challenge`, the
    /// auditor's own value, and the key of the address signed it. What the chain says of the
    /// commitment is the auditor's to read ([`crate::read::history_of`]): a commitment the chain
    /// does not hold is a position of no one's.
    pub fn check(&self, challenge: &[u8; 32]) -> Result<[u8; 32]> {
        ensure!(
            &self.challenge == challenge,
            "what is shown was not made for this auditor's value"
        );
        let named = commitment(&self.address.owner_hash().map_err(err)?, &self.close_key)?;
        ensure!(
            self.address
                .signing_pubkey
                .verify_message(&position_message(challenge, &named), &self.signature),
            "the signature is not the member's over this value and this position"
        );
        Ok(named)
    }
}

/// What separates a showing of an account from every other message the key signs.
pub const ACCOUNT_DOMAIN: &[u8] = b"whether-ring/audit/account/v1";

/// The message a member signs to show their account note: the ring it is in, the value the
/// auditor chose, the note's nullifier, and each place of its list. So the list an auditor is
/// given is the one the member signed for, and a signature made for one auditor's value is none
/// for another's.
pub fn account_message(challenge: &[u8; 32], nullifier: &[u8; 32], list: &List) -> Vec<u8> {
    let mut message = Vec::with_capacity(ACCOUNT_DOMAIN.len() + 96 + 32 * list.len());
    message.extend_from_slice(ACCOUNT_DOMAIN);
    message.extend_from_slice(&program_id().to_bytes());
    message.extend_from_slice(challenge);
    message.extend_from_slice(nullifier);
    for place in list {
        message.extend_from_slice(place);
    }
    message
}

/// An auditor's value as the circuit takes it. The value is any 32 bytes, which need not be
/// below the field's size, so it is hashed as an address is.
pub fn challenge_field(challenge: &[u8; 32]) -> Result<[u8; 32]> {
    asset_field(challenge).map_err(err)
}

/// The audit circuit's one public input, from the values as the circuit takes them: the ring,
/// the asset, the account note's owner, its ring data and its tree, the auditor's value, the
/// note's nullifier and the two roots.
#[allow(clippy::too_many_arguments)]
pub fn account_public_of(
    usdc_asset: &[u8; 32],
    owner_hash: &[u8; 32],
    ring_data: &[u8; 32],
    tree: &[u8; 32],
    challenge: &[u8; 32],
    nullifier: &[u8; 32],
    utxo_root: &[u8; 32],
    nullifier_root: &[u8; 32],
) -> Result<[u8; 32]> {
    public_input(&[
        &ring_field()?,
        usdc_asset,
        owner_hash,
        ring_data,
        tree,
        &challenge_field(challenge)?,
        nullifier,
        utxo_root,
        nullifier_root,
    ])
    .map_err(err)
}

/// A member's account note, as they show it to an auditor: every position on its list, and
/// nothing of its balance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownAccount {
    /// The member's address in the pool.
    pub address: ShieldedAddress,
    /// The value the auditor chose.
    pub challenge: [u8; 32],
    /// The account note's list: a position's commitment in each place that holds one.
    pub list: List,
    /// The account note's nullifier: what its spend will publish.
    pub nullifier: [u8; 32],
    /// The root of the pool's tree the note is shown in.
    pub utxo_root: [u8; 32],
    /// The root of the nullifier tree the nullifier is shown to be absent from.
    pub nullifier_root: [u8; 32],
    /// The proof of the audit circuit.
    pub proof: Proof,
    /// The member's signature over [`account_message`].
    pub signature: [u8; 64],
}

impl ShownAccount {
    /// The member's signature for showing the account note with `nullifier` and `list` to the
    /// auditor who chose `challenge`. It is made before any proof is: it names no root.
    pub fn sign(keys: &ShieldedKeypair, challenge: &[u8; 32], nullifier: &[u8; 32], list: &List) -> Result<[u8; 64]> {
        keys.sign_message(&account_message(challenge, nullifier, list))
            .map_err(err)
    }

    /// Whether `signature` is the signature of the key of `address` for showing this note and
    /// this list to the auditor who chose `challenge`.
    pub fn signed(
        address: &ShieldedAddress,
        challenge: &[u8; 32],
        nullifier: &[u8; 32],
        list: &List,
        signature: &[u8; 64],
    ) -> Result<()> {
        ensure!(
            address
                .signing_pubkey
                .verify_message(&account_message(challenge, nullifier, list), signature),
            "the signature is not the member's over this value, this account note and this list"
        );
        Ok(())
    }

    /// Checks everything that needs no chain: this was made for `challenge`, the auditor's own
    /// value, the key of the address signed it, and the proof holds for the address, the list,
    /// the nullifier and the two roots, in the instance's asset and tree.
    ///
    /// It is not yet shown that the note is unspent. For that the auditor reads the chain: both
    /// roots are in the tree account's histories, and no nullifier account exists for
    /// [`Self::nullifier`]. Without those two reads a list from before the member's last trade
    /// would pass.
    pub fn check(&self, usdc_mint: &Address, tree_id: u16, challenge: &[u8; 32]) -> Result<()> {
        ensure!(
            &self.challenge == challenge,
            "what is shown was not made for this auditor's value"
        );
        Self::signed(&self.address, challenge, &self.nullifier, &self.list, &self.signature)?;
        let public = account_public_of(
            &asset_field(usdc_mint.as_array()).map_err(err)?,
            &self.address.owner_hash().map_err(err)?,
            &list_hash(&self.list)?,
            &tree_id_field(tree_id),
            challenge,
            &self.nullifier,
            &self.utxo_root,
            &self.nullifier_root,
        )?;
        verify(&self.proof, public, &verifying_keys::audit::VERIFYINGKEY).map_err(|_| {
            anyhow!(
                "the proof does not hold: it is not of the account note of this address with this list and this                  nullifier at these roots"
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use spr_keypair::SigningKey;

    use super::*;
    use crate::notes::close_key;

    fn keys(fill: u8) -> ShieldedKeypair {
        ShieldedKeypair::from_keypair(SigningKey::from_ed25519_bytes(&[fill; 32])).unwrap()
    }

    #[test]
    fn a_position_is_shown_to_one_auditor_by_the_key_of_its_members_address() {
        let (member, other) = (keys(1), keys(2));
        let key = close_key(&[7u8; 32]).unwrap();
        let challenge = [9u8; 32];
        let shown = ShownPosition::make(&member, key, challenge).unwrap();
        // The commitment is the one a trade puts on the member's list for this close key.
        let owner = member.shielded_address().unwrap().owner_hash().unwrap();
        assert_eq!(shown.check(&challenge).unwrap(), commitment(&owner, &key).unwrap());

        // Shown to another auditor, it is not for them.
        assert!(shown.check(&[10u8; 32]).is_err());
        // Nor does it hold with the value changed and the old signature kept.
        let mut replayed = shown.clone();
        replayed.challenge = [10u8; 32];
        assert!(replayed.check(&[10u8; 32]).is_err());
        // Another position's close key is not what the member signed.
        let mut another = shown.clone();
        another.close_key = close_key(&[8u8; 32]).unwrap();
        assert!(another.check(&challenge).is_err());
        // Someone who knows the close key, as the ring service does, cannot show the position as
        // the member's: they hold no key of the member's address.
        let mut claimed = ShownPosition::make(&other, key, challenge).unwrap();
        claimed.address = shown.address;
        assert!(claimed.check(&challenge).is_err());
        // Shown by another member with the same close key, it holds, and names another
        // commitment: one the chain does not hold for them.
        let theirs = ShownPosition::make(&other, key, challenge).unwrap();
        assert_ne!(theirs.check(&challenge).unwrap(), shown.check(&challenge).unwrap());
        // A signature for one position is none for another ring's message.
        assert_ne!(
            position_message(&challenge, &[1u8; 32]),
            position_message(&challenge, &[2u8; 32])
        );
    }

    #[test]
    fn an_account_is_shown_for_one_value_one_note_and_one_list_by_the_key_of_its_address() {
        let (member, other) = (keys(1), keys(2));
        let address = member.shielded_address().unwrap();
        let challenge = [9u8; 32];
        let nullifier = [5u8; 32];
        let mut list = crate::notes::empty_list();
        list[0] = [1u8; 32];
        list[3] = [2u8; 32];
        let signature = ShownAccount::sign(&member, &challenge, &nullifier, &list).unwrap();
        ShownAccount::signed(&address, &challenge, &nullifier, &list, &signature).unwrap();

        // another auditor's value, another note, and a list with a position left out or moved
        assert!(ShownAccount::signed(&address, &[10u8; 32], &nullifier, &list, &signature).is_err());
        assert!(ShownAccount::signed(&address, &challenge, &[6u8; 32], &list, &signature).is_err());
        let mut short = list;
        short[3] = [0u8; 32];
        assert!(ShownAccount::signed(&address, &challenge, &nullifier, &short, &signature).is_err());
        let mut moved = list;
        moved.swap(0, 1);
        assert!(ShownAccount::signed(&address, &challenge, &nullifier, &moved, &signature).is_err());
        // the ring service knows the note and the list, and holds no key of the member's address
        let theirs = ShownAccount::sign(&other, &challenge, &nullifier, &list).unwrap();
        assert!(ShownAccount::signed(&address, &challenge, &nullifier, &list, &theirs).is_err());
        // a signature that shows one position shows no account, and the other way round
        assert!(!address
            .signing_pubkey
            .verify_message(&position_message(&challenge, &nullifier), &signature));
        // any 32 bytes are a value an auditor may choose, also ones above the field's size
        assert_ne!(
            challenge_field(&[0xffu8; 32]).unwrap(),
            challenge_field(&[0xfeu8; 32]).unwrap()
        );
    }
}
