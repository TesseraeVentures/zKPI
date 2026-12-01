//! The ring: this program is a custom ring of Helius's pool. Every note it governs carries the
//! program's id as its ring, and the pool moves such a note only on an instruction the ring's
//! `ring_auth` PDA signs, which only this program can sign for. So the program's rules are the
//! ring's rules:
//!
//! - Every instruction that moves a note checks a proof of the ring's own first, and then
//!   forwards the pool's transaction signed as `ring_auth`, and as the authority where a note
//!   of the authority's moves. The program forwards no transaction without one: the pool
//!   writes into a ring's note whatever ring data the transaction's maker gives, so a
//!   transaction forwarded as it came could write a member a second account note.
//! - **Shield** (anyone) forwards a ring deposit: a public deposit whose notes join the ring with
//!   their owners hidden. The pool gives a deposit's note no data, and a deposit that names
//!   ring data is refused, so a deposit writes neither a position nor an account note.

#[cfg(any(target_os = "solana", target_arch = "bpf"))]
use pinocchio::{
    address::address_eq,
    cpi::{invoke_signed_with_bounds, Seed, Signer},
    instruction::{InstructionAccount, InstructionView},
};
use pinocchio::{error::ProgramError, AccountView, Address, ProgramResult};
#[cfg(any(target_os = "solana", target_arch = "bpf"))]
use spr_interface::PROGRAM_ID_PUBKEY;
use spr_interface::{
    instruction::{instruction_data::RingDepositIxData, tag},
    RING_AUTH_PDA_SEED,
};

use crate::{error::RingError, instructions::shared::asset_field};

/// The ring's config in the pool: the program's `["ring_auth"]` address, which the pool owns.
pub fn ring_auth() -> (Address, u8) {
    Address::find_program_address(&[RING_AUTH_PDA_SEED], &crate::ID)
}

/// The ring as its notes carry it: `hash_bytes` of the program's id.
pub fn ring_field() -> Result<[u8; 32], RingError> {
    asset_field(crate::ID.as_array())
}

/// Whether a pool instruction signs for the authority as well as for the ring.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Signs {
    Ring,
    RingAndAuthority,
}

/// The most accounts a forwarded pool instruction carries: a 2-in, 4-out ring transaction with a
/// withdrawal and every optional account.
#[cfg(any(target_os = "solana", target_arch = "bpf"))]
const MAX_SPP_ACCOUNTS: usize = 24;

/// Invokes the pool's instruction `spp_tag` with `data` over `accounts` (the pool's own layout,
/// with the pool program at `spp_index`), signing as `ring_auth` and, for
/// `Signs::RingAndAuthority`, as the authority wherever they appear.
#[cfg(any(target_os = "solana", target_arch = "bpf"))]
#[inline(never)]
pub fn invoke_spp(accounts: &[AccountView], spp_index: usize, spp_tag: u8, data: &[u8], signs: Signs) -> ProgramResult {
    let spp = accounts.get(spp_index).ok_or(ProgramError::NotEnoughAccountKeys)?;
    if !address_eq(spp.address(), &PROGRAM_ID_PUBKEY) {
        return Err(RingError::InvalidShieldedPoolProgram.into());
    }
    let (ring, ring_bump) = ring_auth();
    let (authority, authority_bump) = Address::find_program_address(&[crate::AUTHORITY_SEED], &crate::ID);
    let signs_authority = signs == Signs::RingAndAuthority;
    if signs_authority && !accounts.iter().any(|account| address_eq(account.address(), &authority)) {
        return Err(RingError::MissingAuthority.into());
    }
    let metas: Vec<InstructionAccount> = accounts
        .iter()
        .map(|account| {
            let address = account.address();
            let signs_here = address_eq(address, &ring) || (signs_authority && address_eq(address, &authority));
            InstructionAccount::new(address, account.is_writable(), account.is_signer() || signs_here)
        })
        .collect();
    let mut instruction_data = Vec::with_capacity(1 + data.len());
    instruction_data.push(spp_tag);
    instruction_data.extend_from_slice(data);
    let instruction = InstructionView {
        program_id: &PROGRAM_ID_PUBKEY,
        accounts: &metas,
        data: &instruction_data,
    };
    let ring_bump = [ring_bump];
    let ring_seeds = [Seed::from(RING_AUTH_PDA_SEED), Seed::from(&ring_bump)];
    let authority_bump = [authority_bump];
    let authority_seeds = [Seed::from(crate::AUTHORITY_SEED), Seed::from(&authority_bump)];
    if signs_authority {
        invoke_signed_with_bounds::<MAX_SPP_ACCOUNTS, _>(
            &instruction,
            accounts,
            &[Signer::from(&ring_seeds), Signer::from(&authority_seeds)],
        )
    } else {
        invoke_signed_with_bounds::<MAX_SPP_ACCOUNTS, _>(&instruction, accounts, &[Signer::from(&ring_seeds)])
    }
}

/// Off chain there is no runtime to invoke: the host build serves the SDK's types and the tests
/// of the rules.
#[cfg(not(any(target_os = "solana", target_arch = "bpf")))]
pub fn invoke_spp(
    _accounts: &[AccountView],
    _spp_index: usize,
    _spp_tag: u8,
    _data: &[u8],
    _signs: Signs,
) -> ProgramResult {
    Err(RingError::OffChain.into())
}

/// The pool program's place in a ring transaction's accounts: payer, output tree, then the pool.
pub const TRANSACT_SPP_INDEX: usize = 2;
/// The pool program's place in a ring deposit's accounts: tree, depositor, ring config, the pool.
pub const DEPOSIT_SPP_INDEX: usize = 3;

/// Registers the ring with the pool (`create_ring_config`), the config's authority being
/// `authority`, who pays. The pool creates it active only where its protocol config allows rings
/// to activate themselves; otherwise the pool's governance activates it.
///
/// Accounts: the payer (signer, writable), the pool's protocol config, `ring_auth` (writable), the
/// system program, the pool program.
pub fn register(accounts: &[AccountView], authority: &Address) -> ProgramResult {
    let [_payer, _protocol_config, ring, _system, _spp, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if ring.address() != &ring_auth().0 {
        return Err(RingError::WrongAccount.into());
    }
    let mut data = [0u8; 64];
    data[..32].copy_from_slice(crate::ID.as_ref());
    data[32..].copy_from_slice(authority.as_ref());
    invoke_spp_at(accounts, 4, tag::CREATE_RING_CONFIG, &data)
}

#[cfg(any(target_os = "solana", target_arch = "bpf"))]
fn invoke_spp_at(accounts: &[AccountView], spp_index: usize, spp_tag: u8, data: &[u8]) -> ProgramResult {
    // The pool takes the accounts before its own program account, which only the runtime needs.
    let (layout, rest) = accounts.split_at(spp_index);
    let spp = rest.first().ok_or(ProgramError::NotEnoughAccountKeys)?;
    if !address_eq(spp.address(), &PROGRAM_ID_PUBKEY) {
        return Err(RingError::InvalidShieldedPoolProgram.into());
    }
    let (ring, ring_bump) = ring_auth();
    let metas: Vec<InstructionAccount> = layout
        .iter()
        .map(|account| {
            let address = account.address();
            InstructionAccount::new(
                address,
                account.is_writable(),
                account.is_signer() || address_eq(address, &ring),
            )
        })
        .collect();
    let mut instruction_data = Vec::with_capacity(1 + data.len());
    instruction_data.push(spp_tag);
    instruction_data.extend_from_slice(data);
    let instruction = InstructionView {
        program_id: &PROGRAM_ID_PUBKEY,
        accounts: &metas,
        data: &instruction_data,
    };
    let ring_bump = [ring_bump];
    let ring_seeds = [Seed::from(RING_AUTH_PDA_SEED), Seed::from(&ring_bump)];
    invoke_signed_with_bounds::<8, _>(&instruction, accounts, &[Signer::from(&ring_seeds)])
}

#[cfg(not(any(target_os = "solana", target_arch = "bpf")))]
fn invoke_spp_at(_accounts: &[AccountView], _spp_index: usize, _spp_tag: u8, _data: &[u8]) -> ProgramResult {
    Err(RingError::OffChain.into())
}

/// Shield: a ring deposit, forwarded with the ring's signature. Accounts and data are the pool's
/// `ring_deposit`'s.
///
/// The pool writes into each deposited note whatever ring data the deposit names. Ring data is
/// what marks a member's account note, and only the ring's own proofs may write one, so a deposit
/// that names any is refused.
pub fn shield(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    let deposit = RingDepositIxData::deserialize(data).map_err(|_| RingError::InvalidInstructionData)?;
    if deposit.deposits.iter().any(|entry| entry.ring_data_hash != [0u8; 32]) {
        return Err(RingError::RingDataInDeposit.into());
    }
    invoke_spp(accounts, DEPOSIT_SPP_INDEX, tag::RING_DEPOSIT, data, Signs::Ring)
}
