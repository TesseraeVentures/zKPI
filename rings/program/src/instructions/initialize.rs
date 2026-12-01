//! Initialize: the perps program this ring trades on and the USDC mint, once, by the program's
//! upgrade authority, so no one can take a program deployed and not yet initialized; and the ring
//! registered with the pool, the upgrade authority being the ring config's authority (it may
//! pause the ring).
//!
//! Accounts: the upgrade authority (signer, writable: pays), config (writable), the program's
//! ProgramData, the system program, the pool's protocol config, `ring_auth` (writable), the pool
//! program. Data: the perps program's id (32), the USDC mint (32).

use pinocchio::{
    cpi::{Seed, Signer},
    error::ProgramError,
    sysvars::{rent::Rent, Sysvar},
    AccountView, Address, ProgramResult,
};
use pinocchio_system::instructions::CreateAccount;

use crate::{
    error::RingError,
    instructions::{ring, shared::asset_field},
    state::config,
};

/// The upgradeable loader, `BPFLoaderUpgradeab1e11111111111111111111111`.
pub const BPF_LOADER_UPGRADEABLE_ID: Address = Address::new_from_array([
    0x02, 0xa8, 0xf6, 0x91, 0x4e, 0x88, 0xa1, 0xb0, 0xe2, 0x10, 0x15, 0x3e, 0xf7, 0x63, 0xae, 0x2b, 0x00, 0xc2, 0xb9,
    0x3d, 0x16, 0xc1, 0x24, 0xd2, 0xc0, 0x53, 0x7a, 0x10, 0x04, 0x80, 0x00, 0x00,
]);

pub fn process(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    let [authority, cfg, program_data, system, protocol_config, ring, spp, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if data.len() != 64 {
        return Err(RingError::InvalidInstructionData.into());
    }
    let mut perps = [0u8; 32];
    let mut usdc = [0u8; 32];
    perps.copy_from_slice(&data[..32]);
    usdc.copy_from_slice(&data[32..]);
    if perps == [0u8; 32] || usdc == [0u8; 32] {
        return Err(RingError::ZeroKey.into());
    }
    if !authority.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }

    let (expected, _) = Address::find_program_address(&[crate::ID.as_ref()], &BPF_LOADER_UPGRADEABLE_ID);
    if program_data.address() != &expected || !program_data.owned_by(&BPF_LOADER_UPGRADEABLE_ID) {
        return Err(RingError::WrongAccount.into());
    }
    {
        let d = program_data.try_borrow()?;
        let is_program_data = d.len() >= 45 && d[..4] == 3u32.to_le_bytes();
        if !is_program_data || d[12] != 1 || &d[13..45] != authority.address().as_ref() {
            return Err(RingError::NotUpgradeAuthority.into());
        }
    }

    let (address, bump) = Address::find_program_address(&[crate::CONFIG_SEED], &crate::ID);
    if cfg.address() != &address {
        return Err(RingError::WrongAccount.into());
    }
    if system.address() != &pinocchio_system::ID {
        return Err(ProgramError::IncorrectProgramId);
    }
    let bump_seed = [bump];
    let seeds = [Seed::from(crate::CONFIG_SEED), Seed::from(&bump_seed)];
    CreateAccount {
        from: authority,
        to: cfg,
        lamports: Rent::get()?.try_minimum_balance(config::LEN)?,
        space: config::LEN as u64,
        owner: &crate::ID,
    }
    .invoke_signed(&[Signer::from(&seeds)])?;
    config::init(&mut cfg.try_borrow_mut()?, bump, &perps, &asset_field(&usdc)?, &usdc);

    let authority_address = *authority.address();
    ring::register(
        &[*authority, *protocol_config, *ring, *system, *spp],
        &authority_address,
    )
}
