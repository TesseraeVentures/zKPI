//! The zk-TEE (docs/zk_tee.md): quoting keys proved to come from an approved enclave.
//!
//! The platform sets what an attested key is held to (`SetAttestation`): caps on its bounds, the
//! longest an epoch may run, the approved builds' root and the attester's key, and whether every
//! quoting key must be attested. A maker registers a key with an epoch proof
//! (`RegisterAttestedQuoter`): the program puts the proof's one public input together itself,
//! from the settings, the maker, the account's nonce and the instruction, and verifies the proof
//! against the circuit's verifying key. From then on each update the key publishes is held to
//! the bounds it was registered with, until its expiry.
//!
//! On the devnet test the attester is a test key Ben makes, not Intel's or AMD's. The proof says
//! that the attestation is signed by the attester the platform names, not that the hardware is
//! real.

use groth16_solana::decompression::{decompress_g1, decompress_g2};
use groth16_solana::groth16::Groth16Verifier;
use pinocchio::cpi::{invoke_signed, Seed};
use pinocchio::error::ProgramError;
use pinocchio::instruction::{InstructionAccount, InstructionView};
use pinocchio::sysvars::{clock::Clock, rent::Rent, Sysvar};
use pinocchio::{AccountView, Address, ProgramResult};
use spr_hasher::{Hasher, Poseidon};
use whether_program_core::{Entry, Market, CURVE_ONE, PRICE_ONE};

use crate::error::PerpsError;
use crate::processor::{
    bad, check_own, create_pda, derived, first, load_for_maker, load_for_platform, log, signer,
    writable,
};
use crate::state::{
    AttestBounds, AttestSettings, Attested, QuoterEntry, ATTEST_SEED, BUMP, KIND_ATTEST,
    KIND_QUOTER, QUOTER_SEED,
};
use crate::verifying_keys;

const SYSTEM_PROGRAM_ID: Address = Address::new_from_array([0; 32]);

/// The epoch proof as the instruction carries it: `a` negated, every point compressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Proof {
    pub a: [u8; 32],
    pub b: [u8; 64],
    pub c: [u8; 32],
}

/// A whole number as a field element: 32 bytes, big-endian.
fn field(value: u64) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[24..].copy_from_slice(&value.to_be_bytes());
    out
}

/// A 32-byte key's two halves as the circuit takes them: its first 16 bytes and its last 16.
fn halves(key: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let (mut hi, mut lo) = ([0u8; 32], [0u8; 32]);
    hi[16..].copy_from_slice(&key[..16]);
    lo[16..].copy_from_slice(&key[16..]);
    (hi, lo)
}

fn hash(parts: &[&[u8]]) -> Result<[u8; 32], ProgramError> {
    Poseidon::hashv(parts).map_err(|_| PerpsError::ProofFailed.into())
}

/// The epoch proof's one public input, as the circuit makes it (`attest.Epoch`).
pub fn public_input(
    maker: &[u8; 32],
    quoter: &[u8; 32],
    bounds: &AttestBounds,
    settings: &AttestSettings,
    expires_slot: u64,
    nonce: u64,
) -> Result<[u8; 32], ProgramError> {
    let (mh, ml) = halves(maker);
    let (qh, ql) = halves(quoter);
    let keys = hash(&[&mh, &ml, &qh, &ql])?;
    let [b0, b1, b2] = bounds.as_array().map(field);
    let [c0, c1, c2] = settings.caps.as_array().map(field);
    let bounds = hash(&[&b0, &b1, &b2])?;
    let caps = hash(&[&c0, &c1, &c2])?;
    hash(&[
        &keys,
        &bounds,
        &caps,
        &field(expires_slot),
        &field(nonce),
        &settings.builds_root,
        &settings.attester_x,
        &settings.attester_y,
    ])
}

/// The proof against the circuit's verifying key, for this public input.
pub fn verify(proof: &Proof, input: [u8; 32]) -> ProgramResult {
    const ERR: PerpsError = PerpsError::ProofFailed;
    let a = decompress_g1(&proof.a).map_err(|_| ERR)?;
    let b = decompress_g2(&proof.b).map_err(|_| ERR)?;
    let c = decompress_g1(&proof.c).map_err(|_| ERR)?;
    // a build with no key accepts no proof: it is not one an attested key can be registered with
    let key = verifying_keys::attest_key().ok_or(PerpsError::NotAttested)?;
    let inputs = [input];
    let mut verifier = Groth16Verifier::new(&a, &b, &c, &inputs, key).map_err(|_| ERR)?;
    verifier.verify().map_err(|_| ERR)?;
    Ok(())
}

/// The platform's attestation settings, checked to be the program's at their address.
pub fn load_settings(
    program_id: &Address,
    a: &AccountView,
) -> Result<AttestSettings, ProgramError> {
    check_own(program_id, a, KIND_ATTEST, AttestSettings::LEN, |d| {
        derived(&[ATTEST_SEED, &[d[BUMP]]], program_id)
    })?;
    Ok(AttestSettings::load(&a.try_borrow()?))
}

/// The settings at their address, if the platform has set them: an account at another address is
/// refused, so none can be passed off as no settings.
pub fn settings_if_set(
    program_id: &Address,
    a: &AccountView,
) -> Result<Option<AttestSettings>, ProgramError> {
    let (address, _) = Address::find_program_address(&[ATTEST_SEED], program_id);
    if a.address() != &address {
        return Err(bad());
    }
    if !a.owned_by(program_id) {
        return Ok(None);
    }
    load_settings(program_id, a).map(Some)
}

/// A quoter account at either of its sizes: as section 21 made it, and grown to hold an
/// attestation.
pub fn load_quoter(
    program_id: &Address,
    a: &AccountView,
) -> Result<(QuoterEntry, Attested), ProgramError> {
    let len = if a.data_len() == Attested::GROWN {
        Attested::GROWN
    } else {
        QuoterEntry::LEN
    };
    check_own(program_id, a, KIND_QUOTER, len, |d| {
        derived(&[QUOTER_SEED, &d[8..40], &[d[BUMP]]], program_id)
    })?;
    let d = a.try_borrow()?;
    Ok((QuoterEntry::load(&d), Attested::load(&d)))
}

/// Stores a quoter account's key and its attestation. The key's part is written first, since it
/// clears the account.
pub fn store_quoter(a: &AccountView, entry: &QuoterEntry, attested: &Attested) -> ProgramResult {
    let mut d = a.try_borrow_mut()?;
    entry.store(&mut d);
    if d.len() >= Attested::GROWN {
        attested.store(&mut d);
    }
    Ok(())
}

fn now() -> Result<u64, ProgramError> {
    Ok(Clock::get()?.slot)
}

/// `SetAttestation`: the platform sets what an attested key is held to.
pub fn set_attestation(
    program_id: &Address,
    accounts: &[AccountView],
    settings: &AttestSettings,
) -> ProgramResult {
    let [platform, cfg, target, system] = first::<4>(accounts)?;
    load_for_platform(program_id, cfg, platform)?;
    writable(target)?;
    let caps = settings.caps;
    // a cap of nothing would let no key be attested; a spread kept above the whole of itself
    // would let no update narrow it at all, which is allowed, but not above twice
    if caps.most_jump == 0
        || caps.most_stale == 0
        || caps.least_spread > 2_000
        || settings.most_epoch_slots == 0
    {
        return Err(PerpsError::BadAttestation.into());
    }
    let bump = if target.owned_by(program_id) {
        load_settings(program_id, target)?.bump
    } else {
        writable(platform)?;
        let (address, bump) = Address::find_program_address(&[ATTEST_SEED], program_id);
        if target.address() != &address {
            return Err(bad());
        }
        let b = [bump];
        create_pda(
            program_id,
            platform,
            target,
            system,
            &[Seed::from(ATTEST_SEED), Seed::from(&b)],
            AttestSettings::LEN,
        )?;
        bump
    };
    AttestSettings { bump, ..*settings }.store(&mut target.try_borrow_mut()?);
    log(&[
        b"attestation",
        &caps.most_jump.to_le_bytes(),
        &caps.least_spread.to_le_bytes(),
        &caps.most_stale.to_le_bytes(),
        &settings.most_epoch_slots.to_le_bytes(),
        &[u8::from(settings.required)],
        &settings.builds_root,
    ]);
    Ok(())
}

/// `RegisterAttestedQuoter`: a maker names a quoting key with the epoch proof that an approved
/// enclave made it and bound it to these bounds and this expiry.
pub fn register(
    program_id: &Address,
    accounts: &[AccountView],
    quoter: &[u8; 32],
    bounds: &AttestBounds,
    expires_slot: u64,
    proof: &Proof,
) -> ProgramResult {
    let [key, maker_account, target, settings_account, system] = first::<5>(accounts)?;
    let maker = load_for_maker(program_id, maker_account, key)?;
    let settings = load_settings(program_id, settings_account)?;
    writable(target)?;
    if quoter == &maker.key || quoter == &[0u8; 32] {
        return Err(bad());
    }
    let slot = now()?;
    if expires_slot <= slot || expires_slot - slot > settings.most_epoch_slots {
        return Err(PerpsError::QuoterExpired.into());
    }
    let (address, bump) = Address::find_program_address(&[QUOTER_SEED, &maker.key], program_id);
    if target.address() != &address {
        return Err(bad());
    }
    let nonce = if target.owned_by(program_id) {
        let (_, attested) = load_quoter(program_id, target)?;
        if target.data_len() < Attested::GROWN {
            grow(key, target)?;
        }
        attested.nonce
    } else {
        writable(key)?;
        let b = [bump];
        let seeds = [
            Seed::from(QUOTER_SEED),
            Seed::from(maker.key.as_slice()),
            Seed::from(&b),
        ];
        create_pda(program_id, key, target, system, &seeds, Attested::GROWN)?;
        0
    };
    verify(
        proof,
        public_input(&maker.key, quoter, bounds, &settings, expires_slot, nonce)?,
    )?;
    let entry = QuoterEntry {
        bump,
        maker: maker.key,
        quoter: *quoter,
    };
    let attested = Attested {
        live: true,
        bounds: *bounds,
        expires_slot,
        nonce: nonce + 1,
        builds_root: settings.builds_root,
    };
    store_quoter(target, &entry, &attested)?;
    log(&[
        b"attested_quoter",
        &maker.key,
        quoter,
        &expires_slot.to_le_bytes(),
        &nonce.to_le_bytes(),
    ]);
    Ok(())
}

/// Grows a quoter account of section 21 to hold an attestation, at the maker's cost.
fn grow(payer: &AccountView, target: &AccountView) -> ProgramResult {
    signer(payer)?;
    writable(payer)?;
    let rent = Rent::get()?.try_minimum_balance(Attested::GROWN)?;
    let held = target.lamports();
    if held < rent {
        let mut data = [0u8; 12];
        data[..4].copy_from_slice(&2u32.to_le_bytes());
        data[4..12].copy_from_slice(&(rent - held).to_le_bytes());
        let metas = [
            InstructionAccount::writable_signer(payer.address()),
            InstructionAccount::writable(target.address()),
        ];
        let ix = InstructionView {
            program_id: &SYSTEM_PROGRAM_ID,
            data: &data,
            accounts: &metas,
        };
        invoke_signed(&ix, &[payer, target], &[])?;
    }
    target.resize(Attested::GROWN)?;
    Ok(())
}

/// An attested key may quote only until its expiry.
pub fn check_live(attested: &Attested) -> ProgramResult {
    if attested.live && now()? > attested.expires_slot {
        return Err(PerpsError::QuoterExpired.into());
    }
    Ok(())
}

/// Whether an update keeps a market within the bounds an attested key was registered with: its
/// price is never left without a staleness or past the longest, and against the market's curve
/// before it, its fair value moves no further and its half spread narrows no more than allowed.
/// A market's first update has no curve before it to move from.
pub fn check_update(bounds: &AttestBounds, before: &Market, update: &Entry) -> ProgramResult {
    let out = || ProgramError::from(PerpsError::OutsideAttestedBounds);
    if update.stale_after_slots == 0 || update.stale_after_slots > bounds.most_stale {
        return Err(out());
    }
    if before.sequence == 0 {
        return Ok(());
    }
    // the fair value is in millionths of the unit and the half spread in billionths, as the fill
    // rule keeps them: the move is put in the half spread's units before they are set side by side
    let old = i128::from(before.half_spread);
    let step = i128::from(CURVE_ONE / PRICE_ONE);
    let moved = (i128::from(update.fair) - i128::from(before.fair)).abs() * step;
    if moved * 1_000 > i128::from(bounds.most_jump) * old {
        return Err(out());
    }
    if i128::from(update.half_spread) * 1_000 < i128::from(bounds.least_spread) * old {
        return Err(out());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn market(fair: i64, half_spread: i64, sequence: u64) -> Market {
        let mut m = Market::new(whether_program_core::Settings {
            convex_inventory: 50_000,
            slot_cap: 20_000,
            surge: 0,
            max_inventory: 200_000,
            floor: None,
            cap: None,
        })
        .unwrap();
        m.fair = fair;
        m.half_spread = half_spread;
        m.sequence = sequence;
        m
    }

    fn update(fair: i64, half_spread: i64, stale: u64) -> Entry {
        Entry {
            fair,
            half_spread,
            slope: 0,
            release_slot: 0,
            release_window_slots: 0,
            stale_after_slots: stale,
        }
    }

    const BOUNDS: AttestBounds = AttestBounds {
        most_jump: 1_500,
        least_spread: 600,
        most_stale: 54_000,
    };

    #[test]
    fn an_update_inside_its_bounds_passes_and_one_outside_is_refused() {
        // a half spread of 0.1 before, in billionths: a fair value may move 0.15 at most, in
        // millionths, and the half spread narrow to 0.06
        let before = market(20_000_000, 100_000_000, 3);
        assert!(check_update(&BOUNDS, &before, &update(20_150_000, 60_000_000, 54_000)).is_ok());
        assert!(check_update(&BOUNDS, &before, &update(19_850_000, 100_000_000, 1)).is_ok());
        for refused in [
            update(20_150_001, 100_000_000, 1_000),
            update(19_849_999, 100_000_000, 1_000),
            update(20_000_000, 59_999_999, 1_000),
            update(20_000_000, 100_000_000, 54_001),
            update(20_000_000, 100_000_000, 0),
        ] {
            assert_eq!(
                check_update(&BOUNDS, &before, &refused),
                Err(PerpsError::OutsideAttestedBounds.into())
            );
        }
        // a market's first update moves from nothing, and still keeps its staleness
        let first = market(0, 0, 0);
        assert!(check_update(&BOUNDS, &first, &update(31_000_000, 5, 10)).is_ok());
        assert!(check_update(&BOUNDS, &first, &update(31_000_000, 5, 0)).is_err());
    }

    #[test]
    fn a_key_is_two_halves_and_a_number_a_big_endian_field_element() {
        let mut key = [0u8; 32];
        key[0] = 1;
        key[31] = 2;
        let (hi, lo) = halves(&key);
        assert_eq!((hi[16], hi[31], lo[31]), (1, 0, 2));
        assert_eq!(&hi[..16], &[0u8; 16]);
        assert_eq!(field(258)[30..], [1, 2]);
    }
}
