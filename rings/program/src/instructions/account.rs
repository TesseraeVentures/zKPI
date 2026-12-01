//! Open, Fund and Withdraw: a member's account note (`docs/collateral_and_makers_spec.md`,
//! section 14).
//!
//! A member has one account note in the ring. Its amount is their free balance, and its ring data
//! is the hash of the list of positions they have open. It is the only note of the ring with ring
//! data, and only the ring's own proofs write one: a deposit that names ring data is refused
//! (`ring::shield`), and every circuit says for each note it moves whether it is an account note.
//!
//! - **Open** makes it, from a plain note of the member, with an empty list. The proof gives the
//!   member's tag, which only the member can work out, and the program makes the register's
//!   account for that tag. A tag already registered is refused, so a member has one account.
//! - **Fund** adds a plain note of the member to it.
//! - **Withdraw** takes USDC out of it: into a plain note, or out of the pool to a token account.
//!
//! None of them changes the list. The member's key signs each inside the pool's proof (its
//! anonymous rail), and anyone sends it. The program signs as the ring and never as the
//! authority: these move only notes the member owns.
//!
//! Accounts of Open: config, the payer of the register's rent (signer, writable), the member's
//! place in the register (writable), the system program, then the ring transaction's accounts as
//! the pool takes them. Accounts of Fund and Withdraw: config, then the ring transaction's.

use pinocchio::{
    cpi::{Seed, Signer},
    error::ProgramError,
    sysvars::{rent::Rent, Sysvar},
    AccountView, Address, ProgramResult,
};
use pinocchio_system::instructions::{Allocate, Assign, CreateAccount, Transfer};
use spr_interface::instruction::{instruction_data::transact::TransactIxData, tag::RING_TRANSACT};
use wincode::{SchemaRead, SchemaWrite};

use crate::{
    error::RingError,
    instructions::{
        ring::{invoke_spp, ring_field, Signs, TRANSACT_SPP_INDEX},
        shared::{check_deadline, public_input, right_align, verify, Proof, VerifyingKey},
    },
    state::{member, read_config},
    verifying_keys,
};

#[derive(Clone, Debug, PartialEq, Eq, SchemaRead, SchemaWrite)]
pub struct OpenIxData {
    pub proof: Proof,
    /// The member's tag: `Poseidon(MEMBER_DOMAIN, owner hash, nullifier secret)`.
    pub tag: [u8; 32],
    pub transact: TransactIxData,
}

/// Fund's and Withdraw's data: the proof and the pool's transaction.
#[derive(Clone, Debug, PartialEq, Eq, SchemaRead, SchemaWrite)]
pub struct MoveIxData {
    pub proof: Proof,
    pub transact: TransactIxData,
}

/// The register's address for a tag.
pub fn member_address(tag: &[u8; 32]) -> (Address, u8) {
    Address::find_program_address(&[crate::MEMBER_SEED, tag], &crate::ID)
}

/// Makes the register's account for `tag`, paid for by `payer`. It is refused if it is there
/// already. Lamports someone sent to the address beforehand do not stop it: the account is then
/// topped up, given its space and assigned, in place of being created.
fn register(payer: &AccountView, target: &mut AccountView, system: &AccountView, tag: &[u8; 32]) -> ProgramResult {
    let (address, bump) = member_address(tag);
    if target.address() != &address {
        return Err(RingError::WrongAccount.into());
    }
    if system.address() != &pinocchio_system::ID {
        return Err(ProgramError::IncorrectProgramId);
    }
    if !payer.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    if !target.owned_by(&pinocchio_system::ID) || target.data_len() != 0 {
        return Err(RingError::AlreadyRegistered.into());
    }
    let bump_seed = [bump];
    let seeds = [
        Seed::from(crate::MEMBER_SEED),
        Seed::from(tag.as_slice()),
        Seed::from(&bump_seed),
    ];
    let signer = [Signer::from(&seeds)];
    let rent = Rent::get()?.try_minimum_balance(member::LEN)?;
    let held = target.lamports();
    if held == 0 {
        CreateAccount {
            from: payer,
            to: target,
            lamports: rent,
            space: member::LEN as u64,
            owner: &crate::ID,
        }
        .invoke_signed(&signer)?;
    } else {
        if held < rent {
            Transfer {
                from: payer,
                to: target,
                lamports: rent - held,
            }
            .invoke()?;
        }
        Allocate {
            account: target,
            space: member::LEN as u64,
        }
        .invoke_signed(&signer)?;
        Assign {
            account: target,
            owner: &crate::ID,
        }
        .invoke_signed(&signer)?;
    }
    member::init(&mut target.try_borrow_mut()?, bump);
    Ok(())
}

/// Forwards the member's transaction to the pool, signed as the ring alone.
fn forward(spp_accounts: &[AccountView], transact: &TransactIxData) -> ProgramResult {
    let transact_bytes = transact.serialize().map_err(|_| RingError::InvalidInstructionData)?;
    invoke_spp(
        spp_accounts,
        TRANSACT_SPP_INDEX,
        RING_TRANSACT,
        &transact_bytes,
        Signs::Ring,
    )
}

pub fn open(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    if accounts.len() < 4 {
        return Err(ProgramError::NotEnoughAccountKeys);
    }
    let (ours, spp_accounts) = accounts.split_at_mut(4);
    let [cfg, payer, target, system] = ours else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let OpenIxData { proof, tag, transact } =
        wincode::deserialize_exact(data).map_err(|_| RingError::InvalidInstructionData)?;
    let config = read_config(cfg)?;
    check_deadline(transact.expiry_unix_ts)?;

    let input = public_input(&[&transact.private_tx_hash, &ring_field()?, &config.usdc_asset, &tag])?;
    verify(&proof, input, &verifying_keys::open::VERIFYINGKEY)?;
    register(payer, target, system, &tag)?;
    forward(spp_accounts, &transact)
}

fn moved(accounts: &mut [AccountView], data: &[u8], verifying_key: &VerifyingKey) -> ProgramResult {
    let Some((cfg, spp_accounts)) = accounts.split_first() else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let MoveIxData { proof, transact } =
        wincode::deserialize_exact(data).map_err(|_| RingError::InvalidInstructionData)?;
    let config = read_config(cfg)?;
    check_deadline(transact.expiry_unix_ts)?;

    let input = public_input(&[&transact.private_tx_hash, &ring_field()?, &config.usdc_asset])?;
    verify(&proof, input, verifying_key)?;
    forward(spp_accounts, &transact)
}

pub fn fund(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    moved(accounts, data, &verifying_keys::fund::VERIFYINGKEY)
}

pub fn withdraw(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    moved(accounts, data, &verifying_keys::withdraw::VERIFYINGKEY)
}

/// Claim: a member takes what a keeper's ending of their position left, into their account note,
/// and the position off their list (`circuits/account`, `Claim`).
///
/// Accounts: config, then the ring transaction's accounts as the pool takes them. The owner
/// signer is the authority, which owns the settlement note, and the program signs for it.
///
/// Only the member can make the proof, and their key signs the pool's transaction. Nothing
/// leaves the ring: the account note takes exactly what the settlement note held, which may be
/// nothing, and that is the pool's own proof to check.
pub fn claim(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    let Some((cfg, spp_accounts)) = accounts.split_first() else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let MoveIxData { proof, transact } =
        wincode::deserialize_exact(data).map_err(|_| RingError::InvalidInstructionData)?;
    let config = read_config(cfg)?;
    check_deadline(transact.expiry_unix_ts)?;

    let input = public_input(&[
        &transact.private_tx_hash,
        &ring_field()?,
        &config.usdc_asset,
        &crate::AUTHORITY_OWNER,
        &right_align(u128::from(transact.expiry_unix_ts)),
    ])?;
    verify(&proof, input, &verifying_keys::claim::VERIFYINGKEY)?;
    let transact_bytes = transact.serialize().map_err(|_| RingError::InvalidInstructionData)?;
    invoke_spp(
        spp_accounts,
        TRANSACT_SPP_INDEX,
        RING_TRANSACT,
        &transact_bytes,
        Signs::RingAndAuthority,
    )
}
