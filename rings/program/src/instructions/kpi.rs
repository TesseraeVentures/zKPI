//! `program/kpi` (indices, binaries, 3-bucket ranges, and slope options) as the ring calls it
//! and reads it via CPI.

#[cfg(any(target_os = "solana", target_arch = "bpf"))]
use pinocchio::{
    address::address_eq,
    cpi::{get_return_data, invoke_signed_with_bounds},
    instruction::{InstructionAccount, InstructionView},
};
use pinocchio::{
    cpi::{Seed, Signer},
    error::ProgramError,
    sysvars::{rent::Rent, Sysvar},
    AccountView, Address, ProgramResult,
};
use pinocchio_system::instructions::CreateAccount;

use crate::{error::RingError, instructions::initialize::BPF_LOADER_UPGRADEABLE_ID, state::kpi_config};

/// `EnterRing`'s tag in `program/kpi`.
pub const ENTER_RING: u8 = 19;
/// `ClaimRing`'s tag in `program/kpi`.
pub const CLAIM_RING: u8 = 20;
/// `RefundRing`'s tag in `program/kpi`.
pub const REFUND_RING: u8 = 21;

/// `EnterRing` returns five i64 values: taker, maker, fee, units, price.
pub const ENTERED_LEN: usize = 40;
/// `ClaimRing` and `RefundRing` return two i64 values: to_taker, to_maker.
pub const PAID_LEN: usize = 16;

/// Account layout offsets of `program/kpi` (`whether-kpi::state`, layout version 1).
pub mod layout {
    pub const LAYOUT_VERSION: u8 = 1;
    pub const KIND_CONTRACT: u8 = 3;
    pub const CONTRACT_LEN: usize = 72;
    pub const KIND_MAKER: u8 = 4;
    pub const MAKER_LEN: usize = 72;
    pub const MAKER_KEY: usize = 8;
}

/// Checks that `account` is a `program/kpi` contract account owned by `kpi_program`.
pub fn check_contract(kpi_program: &Address, account: &AccountView) -> Result<(), RingError> {
    if !account.owned_by(kpi_program) {
        return Err(RingError::WrongAccount);
    }
    let d = account.try_borrow().map_err(|_| RingError::WrongAccount)?;
    if d.len() != layout::CONTRACT_LEN || d[0] != layout::KIND_CONTRACT || d[1] != layout::LAYOUT_VERSION {
        return Err(RingError::WrongAccount);
    }
    Ok(())
}

/// Reads a maker's pubkey from a `program/kpi` maker account owned by `kpi_program`.
pub fn read_maker(kpi_program: &Address, account: &AccountView) -> Result<[u8; 32], RingError> {
    if !account.owned_by(kpi_program) {
        return Err(RingError::WrongAccount);
    }
    let d = account.try_borrow().map_err(|_| RingError::WrongAccount)?;
    if d.len() != layout::MAKER_LEN || d[0] != layout::KIND_MAKER || d[1] != layout::LAYOUT_VERSION {
        return Err(RingError::WrongAccount);
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&d[layout::MAKER_KEY..layout::MAKER_KEY + 32]);
    Ok(key)
}

/// SetKpi (tag 15): the ring's upgrade authority registers or updates the `program/kpi` program
/// id stored in `["kpi_config"]`.
///
/// Accounts: upgrade authority (signer, writable), kpi_config (writable), ProgramData, system.
/// Data: kpi program id (32).
pub fn set_kpi(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    let [authority, cfg, program_data, system, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    if data.len() != 32 {
        return Err(RingError::InvalidInstructionData.into());
    }
    let mut kpi = [0u8; 32];
    kpi.copy_from_slice(data);
    if kpi == [0u8; 32] {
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

    let (address, bump) = Address::find_program_address(&[crate::KPI_CONFIG_SEED], &crate::ID);
    if cfg.address() != &address {
        return Err(RingError::WrongAccount.into());
    }
    if system.address() != &pinocchio_system::ID {
        return Err(ProgramError::IncorrectProgramId);
    }
    if cfg.is_data_empty() {
        let bump_seed = [bump];
        let seeds = [Seed::from(crate::KPI_CONFIG_SEED), Seed::from(&bump_seed)];
        CreateAccount {
            from: authority,
            to: cfg,
            lamports: Rent::get()?.try_minimum_balance(kpi_config::LEN)?,
            space: kpi_config::LEN as u64,
            owner: &crate::ID,
        }
        .invoke_signed(&[Signer::from(&seeds)])?;
    } else if !cfg.owned_by(&crate::ID) {
        return Err(RingError::WrongAccount.into());
    }
    kpi_config::init(&mut cfg.try_borrow_mut()?, bump, &kpi);
    Ok(())
}

/// Accounts needed to invoke `program/kpi`'s `EnterRing`.
pub struct EnterAccounts<'a> {
    pub program: &'a AccountView,
    pub payer: &'a AccountView,
    pub config: &'a AccountView,
    pub ring_pda: &'a AccountView,
    pub contract: &'a AccountView,
    pub escrow: &'a AccountView,
    pub maker: &'a AccountView,
    pub pool: &'a AccountView,
    pub used: &'a AccountView,
    pub till: &'a AccountView,
    pub treasury: &'a AccountView,
    pub instructions_sysvar: &'a AccountView,
    pub token_program: &'a AccountView,
    pub system_program: &'a AccountView,
}

/// Parameters for `program/kpi`'s `EnterRing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnterRequest {
    pub units: i64,
    pub side: u8,
    pub quote_units: i64,
    pub price: i64,
    pub last_slot: u64,
    pub quote_id: u64,
}

impl EnterRequest {
    pub fn data(&self) -> [u8; 42] {
        let mut d = [0u8; 42];
        d[0] = ENTER_RING;
        d[1..9].copy_from_slice(&self.units.to_le_bytes());
        d[9] = self.side;
        d[10..18].copy_from_slice(&self.quote_units.to_le_bytes());
        d[18..26].copy_from_slice(&self.price.to_le_bytes());
        d[26..34].copy_from_slice(&self.last_slot.to_le_bytes());
        d[34..42].copy_from_slice(&self.quote_id.to_le_bytes());
        d
    }
}

/// Return data from `program/kpi`'s `EnterRing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entered {
    pub taker: i64,
    pub maker: i64,
    pub fee: i64,
    pub units: i64,
    pub price: i64,
}

impl Entered {
    pub fn parse(d: &[u8]) -> Result<Self, RingError> {
        if d.len() != ENTERED_LEN {
            return Err(RingError::UnexpectedFill);
        }
        let at = |i: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&d[i * 8..i * 8 + 8]);
            i64::from_le_bytes(b)
        };
        Ok(Entered {
            taker: at(0),
            maker: at(1),
            fee: at(2),
            units: at(3),
            price: at(4),
        })
    }
}

/// Accounts needed to invoke `program/kpi`'s `ClaimRing` or `RefundRing`.
pub struct PayAccounts<'a> {
    pub program: &'a AccountView,
    pub config: &'a AccountView,
    pub ring_pda: &'a AccountView,
    pub contract: &'a AccountView,
    pub escrow: &'a AccountView,
    pub till: &'a AccountView,
    pub maker: &'a AccountView,
    pub pool: &'a AccountView,
    pub token_program: &'a AccountView,
}

/// Return data from `program/kpi`'s `ClaimRing` or `RefundRing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaidOut {
    pub to_taker: i64,
    pub to_maker: i64,
}

impl PaidOut {
    pub fn parse(d: &[u8]) -> Result<Self, RingError> {
        if d.len() != PAID_LEN {
            return Err(RingError::UnexpectedFill);
        }
        let at = |i: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&d[i * 8..i * 8 + 8]);
            i64::from_le_bytes(b)
        };
        Ok(PaidOut {
            to_taker: at(0),
            to_maker: at(1),
        })
    }
}

pub fn pay_ring_data(side: u8, units: i64, taker_paid: i64, refund: bool) -> [u8; 18] {
    let mut d = [0u8; 18];
    d[0] = if refund { REFUND_RING } else { CLAIM_RING };
    d[1] = side;
    d[2..10].copy_from_slice(&units.to_le_bytes());
    d[10..18].copy_from_slice(&taker_paid.to_le_bytes());
    d
}

#[cfg(any(target_os = "solana", target_arch = "bpf"))]
#[inline(never)]
pub fn enter_ring(kpi: &EnterAccounts, authority: &AccountView, req: &EnterRequest) -> Result<Entered, ProgramError> {
    let (authority_address, bump) = Address::find_program_address(&[crate::AUTHORITY_SEED], &crate::ID);
    if !address_eq(authority.address(), &authority_address) {
        return Err(RingError::WrongAccount.into());
    }
    let metas = [
        InstructionAccount::readonly_signer(authority.address()),
        InstructionAccount::writable_signer(kpi.payer.address()),
        InstructionAccount::readonly(kpi.config.address()),
        InstructionAccount::readonly(kpi.ring_pda.address()),
        InstructionAccount::writable(kpi.contract.address()),
        InstructionAccount::writable(kpi.escrow.address()),
        InstructionAccount::readonly(kpi.maker.address()),
        InstructionAccount::writable(kpi.pool.address()),
        InstructionAccount::writable(kpi.used.address()),
        InstructionAccount::writable(kpi.till.address()),
        InstructionAccount::writable(kpi.treasury.address()),
        InstructionAccount::readonly(kpi.instructions_sysvar.address()),
        InstructionAccount::readonly(kpi.token_program.address()),
        InstructionAccount::readonly(kpi.system_program.address()),
    ];
    let data = req.data();
    let instruction = InstructionView {
        program_id: kpi.program.address(),
        accounts: &metas,
        data: &data,
    };
    let bump_seed = [bump];
    let seeds = [Seed::from(crate::AUTHORITY_SEED), Seed::from(&bump_seed)];
    let views = [
        authority,
        kpi.payer,
        kpi.config,
        kpi.ring_pda,
        kpi.contract,
        kpi.escrow,
        kpi.maker,
        kpi.pool,
        kpi.used,
        kpi.till,
        kpi.treasury,
        kpi.instructions_sysvar,
        kpi.token_program,
        kpi.system_program,
    ];
    invoke_signed_with_bounds::<14, _>(&instruction, &views, &[Signer::from(&seeds)])?;
    let returned = get_return_data().ok_or(RingError::UnexpectedFill)?;
    if !address_eq(returned.program_id(), kpi.program.address()) {
        return Err(RingError::UnexpectedFill.into());
    }
    Ok(Entered::parse(returned.as_slice())?)
}

#[cfg(not(any(target_os = "solana", target_arch = "bpf")))]
pub fn enter_ring(
    _kpi: &EnterAccounts,
    _authority: &AccountView,
    _req: &EnterRequest,
) -> Result<Entered, ProgramError> {
    Err(RingError::OffChain.into())
}

#[cfg(any(target_os = "solana", target_arch = "bpf"))]
#[inline(never)]
pub fn pay_ring(
    kpi: &PayAccounts,
    authority: &AccountView,
    side: u8,
    units: i64,
    taker_paid: i64,
    refund: bool,
) -> Result<PaidOut, ProgramError> {
    let (authority_address, bump) = Address::find_program_address(&[crate::AUTHORITY_SEED], &crate::ID);
    if !address_eq(authority.address(), &authority_address) {
        return Err(RingError::WrongAccount.into());
    }
    let metas = [
        InstructionAccount::readonly_signer(authority.address()),
        InstructionAccount::readonly(kpi.config.address()),
        InstructionAccount::readonly(kpi.ring_pda.address()),
        InstructionAccount::writable(kpi.contract.address()),
        InstructionAccount::writable(kpi.escrow.address()),
        InstructionAccount::writable(kpi.till.address()),
        InstructionAccount::readonly(kpi.maker.address()),
        InstructionAccount::writable(kpi.pool.address()),
        InstructionAccount::readonly(kpi.token_program.address()),
    ];
    let data = pay_ring_data(side, units, taker_paid, refund);
    let instruction = InstructionView {
        program_id: kpi.program.address(),
        accounts: &metas,
        data: &data,
    };
    let bump_seed = [bump];
    let seeds = [Seed::from(crate::AUTHORITY_SEED), Seed::from(&bump_seed)];
    let views = [
        authority,
        kpi.config,
        kpi.ring_pda,
        kpi.contract,
        kpi.escrow,
        kpi.till,
        kpi.maker,
        kpi.pool,
        kpi.token_program,
    ];
    invoke_signed_with_bounds::<9, _>(&instruction, &views, &[Signer::from(&seeds)])?;
    let returned = get_return_data().ok_or(RingError::UnexpectedFill)?;
    if !address_eq(returned.program_id(), kpi.program.address()) {
        return Err(RingError::UnexpectedFill.into());
    }
    Ok(PaidOut::parse(returned.as_slice())?)
}

#[cfg(not(any(target_os = "solana", target_arch = "bpf")))]
pub fn pay_ring(
    _kpi: &PayAccounts,
    _authority: &AccountView,
    _side: u8,
    _units: i64,
    _taker_paid: i64,
    _refund: bool,
) -> Result<PaidOut, ProgramError> {
    Err(RingError::OffChain.into())
}
