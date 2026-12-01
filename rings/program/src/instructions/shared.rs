//! What the instructions share: the proof and its public input, and the numbers as the circuits
//! take them.

use groth16_solana::{
    decompression::{decompress_g1, decompress_g2},
    groth16::{Groth16Verifier, Groth16Verifyingkey},
};
use pinocchio::{
    sysvars::{clock::Clock, Sysvar},
    ProgramResult,
};
use spr_hasher::{Hasher, Poseidon};
use wincode::{SchemaRead, SchemaWrite};

use crate::error::RingError;

/// A circuit's verifying key, as `verifying_keys` holds one for each circuit.
pub type VerifyingKey = Groth16Verifyingkey<'static>;

/// A compressed Groth16 proof of one of the ring's circuits (no commitment).
#[derive(Clone, Copy, Debug, PartialEq, Eq, SchemaRead, SchemaWrite)]
pub struct Proof {
    pub a: [u8; 32],
    pub b: [u8; 64],
    pub c: [u8; 32],
}

/// A big-endian field element of a value below 2^128.
pub fn right_align(value: u128) -> [u8; 32] {
    let mut bytes = [0u8; 32];
    bytes[16..32].copy_from_slice(&value.to_be_bytes());
    bytes
}

/// A mint or a program id as the pool's notes name it: `hash_bytes` of the address.
pub fn asset_field(address: &[u8; 32]) -> Result<[u8; 32], RingError> {
    spr_hasher::primitives::hash_bytes(address).map_err(|_| RingError::HashingFailed)
}

/// A market at a tenor as the circuits take it: the market's number, then the tenor's days.
pub fn market_field(market: u16, days: u16) -> [u8; 32] {
    right_align((u128::from(market) << 16) | u128::from(days))
}

/// A side as the circuits take it: zero for a buy (a long), one for a sell (a short).
pub fn side_field(sell: bool) -> [u8; 32] {
    right_align(u128::from(sell))
}

/// A price as the circuits take it. A price is signed (a temperature can be below zero), and a
/// field element is not, so it is carried as `price + 2^63`. A difference of two prices is then
/// the same in the field as in whole numbers.
pub fn price_field(price: i64) -> [u8; 32] {
    right_align(u128::from((price as u64) ^ (1 << 63)))
}

/// What an instruction states of a note of the authority's it writes, beyond the note's terms and
/// its amount (`docs/collateral_and_makers_spec.md`, section 17): the position's commitment and
/// the note's blinding. The proof takes both among its public values, so they are the note's own.
/// With the terms and the amount, which the instruction also carries, they are everything the
/// note's hash is made of, so anyone can open the note from what the chain shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, SchemaRead, SchemaWrite)]
pub struct Stated {
    /// The position's commitment: what stands in its data for its member and its close key.
    pub commitment: [u8; 32],
    /// The blinding of the note written, which the pool's own proof derives.
    pub blinding: [u8; 32],
}

impl Stated {
    /// The two as the circuits take them among their public values (`position.Stated`).
    pub fn field(&self) -> Result<[u8; 32], RingError> {
        public_input(&[&self.commitment, &self.blinding])
    }
}

/// The circuit's one public input: the Poseidon hash of what it is checked against.
pub fn public_input(parts: &[&[u8]]) -> Result<[u8; 32], RingError> {
    Poseidon::hashv(parts).map_err(|_| RingError::HashingFailed)
}

#[inline(never)]
pub fn verify(proof: &Proof, public_input: [u8; 32], verifying_key: &Groth16Verifyingkey) -> ProgramResult {
    const ERR: RingError = RingError::ProofVerificationFailed;
    let a = decompress_g1(&proof.a).map_err(|_| ERR)?;
    let b = decompress_g2(&proof.b).map_err(|_| ERR)?;
    let c = decompress_g1(&proof.c).map_err(|_| ERR)?;
    let inputs = [public_input];
    let mut verifier = Groth16Verifier::new(&a, &b, &c, &inputs, verifying_key).map_err(|_| ERR)?;
    verifier.verify().map_err(|_| ERR)?;
    Ok(())
}

/// The quote's deadline: the pool transaction's own expiry, which the pool also enforces and the
/// proofs cover. A transaction with none is refused.
pub fn check_deadline(expiry_unix_ts: u64) -> ProgramResult {
    let now = u64::try_from(Clock::get()?.unix_timestamp).map_err(|_| RingError::QuoteExpired)?;
    if expiry_unix_ts == 0 || now > expiry_unix_ts {
        return Err(RingError::QuoteExpired.into());
    }
    Ok(())
}

/// The most lots a trade may name, as the perps program counts sizes.
pub const MAX_LOTS: u64 = whether_program_core::MAX_LOTS as u64;

/// A size the perps program would take, as its own number.
pub fn checked_lots(lots: u64) -> Result<i64, RingError> {
    if lots == 0 || lots > MAX_LOTS {
        return Err(RingError::BadSize);
    }
    Ok(lots as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_price_keeps_its_order_and_its_differences_as_a_field_element() {
        let field = |price: i64| u128::from_be_bytes(price_field(price)[16..].try_into().unwrap());
        assert_eq!(field(0), 1 << 63);
        assert_eq!(field(i64::MIN), 0);
        assert_eq!(field(i64::MAX), u128::from(u64::MAX));
        assert!(field(-1) < field(0) && field(0) < field(1));
        assert_eq!(field(18_500_000) - field(-2_250_000), 20_750_000);
    }

    #[test]
    fn what_is_stated_of_a_note_is_one_field_of_its_commitment_and_its_blinding_in_that_order() {
        let stated = Stated {
            commitment: right_align(11),
            blinding: right_align(12),
        };
        let field = stated.field().unwrap();
        assert_eq!(field, public_input(&[&right_align(11), &right_align(12)]).unwrap());
        let swapped = Stated {
            commitment: stated.blinding,
            blinding: stated.commitment,
        };
        assert_ne!(field, swapped.field().unwrap());
        for other in [
            Stated {
                commitment: right_align(10),
                ..stated
            },
            Stated {
                blinding: right_align(13),
                ..stated
            },
        ] {
            assert_ne!(field, other.field().unwrap());
        }
        // a value that is no field element is no statement
        let beyond = Stated {
            commitment: [0xff; 32],
            ..stated
        };
        assert_eq!(beyond.field(), Err(RingError::HashingFailed));
    }

    #[test]
    fn a_market_and_a_tenor_make_one_number() {
        assert_eq!(market_field(7, 30)[28..], [0, 7, 0, 30]);
        assert_ne!(market_field(1, 0), market_field(0, 1));
    }

    #[test]
    fn a_size_is_above_nothing_and_within_what_the_perps_program_takes() {
        assert_eq!(checked_lots(0), Err(RingError::BadSize));
        assert_eq!(checked_lots(MAX_LOTS + 1), Err(RingError::BadSize));
        assert_eq!(checked_lots(MAX_LOTS), Ok(10_000_000));
    }
}
