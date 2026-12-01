//! The instructions: the accounts each takes, in order, and what it does. `s` is a signer and
//! `w` an account that is written.
//!
//!  0 Initialize           upgrade authority (s, w: pays), config (w), the program's
//!                         ProgramData, mint, treasury (w), token program, system program
//!  1 SetAttestors         platform (s), config (w)
//!  2 SetPaused            platform (s), config (w)
//!  3 ListIndex            platform (s, w: pays), config, index (w), system program
//!  4 PostObservation      attestor (s), config, index (w)
//!  5 ReplaceObservation   config, index (w), then the attestors that replace it (s), as many
//!                         as must agree
//!  6 FinalizeObservation  config, index (w)
//!  7 ListContract         platform (s, w: pays), config, index, contract (w), escrow (w), mint,
//!                         token program, system program. The same for either length of
//!                         its data
//!  8 AdmitMaker           platform (s, w: pays), config, maker (w), pool (w), mint, token
//!                         program, system program
//!  9 SetQuoter            the maker's key (s), maker (w)
//! 10 FundPool             payer (s), config, maker, pool (w), the payer's tokens (w), token
//!                         program
//! 11 WithdrawPool         the maker's key (s), config, maker, pool (w), where to (w), token
//!                         program
//! 12 Enter                taker (s), who pays the rent (s, w: the taker, or a relayer for
//!                         them), config, contract (w), escrow (w), maker, pool (w), stake (w),
//!                         used (w), the taker's tokens (w), treasury (w), the instructions
//!                         sysvar, token program, system program
//! 13 Settle               index, contract (w)
//! 14 Claim                config, contract (w), escrow (w), stake (w), who paid its rent (w),
//!                         the taker's tokens (w), maker, pool (w), token program
//! 15 Refund               the same
//! 16 WithdrawTreasury     platform (s), config, treasury (w), where to (w), token program
//! 17 CloseUsed            used (w), whoever paid for it (w)
//! 18 SetRing              platform (s, w: pays), config, ring (w), system program
//! 19 EnterRing            ring authority (s), payer (s, w), config, ring, contract (w),
//!                         escrow (w), maker, pool (w), used (w), till (w), treasury (w),
//!                         instructions sysvar, token program, system program
//! 20 ClaimRing            ring authority (s), config, ring, contract (w), escrow (w),
//!                         till (w), maker, pool (w), token program
//! 21 RefundRing           the same
//!
//! A quote is checked by Solana's own Ed25519 program. `Enter` reads the instruction before
//! it in the transaction and takes the quote only if that instruction is the Ed25519 program's
//! check of one signature, by the maker's quoting key, over exactly this quote's bytes, with
//! the key, the signature and the bytes all inside that one instruction at their usual places.
//! The runtime fails the whole transaction if the signature is wrong, so reaching `Enter` with
//! that instruction before it means the key signed these bytes.

use crate::error::{rule, KpiError};
use crate::instruction::{Attestors, Instruction, Quote, QUOTE_LEN};
use crate::state::{
    self, check_attestors, Config, ContractAccount, ContractSeeds, IndexAccount, Maker, Ring,
    StakeAccount, Used, BUMP, CONFIG_SEED, ESCROW_SEED, INDEX_SEED, KIND_CONFIG, KIND_CONTRACT,
    KIND_INDEX, KIND_MAKER, KIND_RING, KIND_STAKE, KIND_USED, MAKER_SEED, POOL_SEED, RING_SEED,
    STAKE_SEED, TREASURY_SEED, USED_SEED,
};
use pinocchio::cpi::{invoke_signed, Seed, Signer};
use pinocchio::error::ProgramError;
use pinocchio::instruction::{InstructionAccount, InstructionView};
use pinocchio::sysvars::instructions::Instructions;
use pinocchio::sysvars::{clock::Clock, rent::Rent, Sysvar};
use pinocchio::{AccountView, Address, ProgramResult};
use whether_perps_collateral::token;
use whether_program_core::kpi::{
    Contract, Final, Index, Kept, Kind, Paid, Posted, Stake, Vote, MAX_FEE_BPS, MAX_LEVELS, PAYOUT,
};

pub const SYSTEM_PROGRAM_ID: Address = Address::new_from_array([0; 32]);
/// The upgradeable BPF loader ("BPFLoaderUpgradeab1e11111111111111111111111"), which holds a
/// deployed program's ProgramData and so its upgrade authority.
pub const BPF_LOADER_UPGRADEABLE_ID: Address = Address::new_from_array([
    0x02, 0xa8, 0xf6, 0x91, 0x4e, 0x88, 0xa1, 0xb0, 0xe2, 0x10, 0x15, 0x3e, 0xf7, 0x63, 0xae, 0x2b,
    0x00, 0xc2, 0xb9, 0x3d, 0x16, 0xc1, 0x24, 0xd2, 0xc0, 0x53, 0x7a, 0x10, 0x04, 0x80, 0x00, 0x00,
]);
/// Solana's Ed25519 program ("Ed25519SigVerify111111111111111111111111111"), which checks a
/// signature in an instruction of its own.
pub const ED25519_PROGRAM_ID: Address = Address::new_from_array([
    0x03, 0x7d, 0x46, 0xd6, 0x7c, 0x93, 0xfb, 0xbe, 0x12, 0xf9, 0x42, 0x8f, 0x83, 0x8d, 0x40, 0xff,
    0x05, 0x70, 0x74, 0x49, 0x27, 0xf4, 0x8a, 0x64, 0xfc, 0xca, 0x70, 0x44, 0x80, 0x00, 0x00, 0x00,
]);

/// Where the Ed25519 program's instruction keeps one signature's parts when it is made the
/// usual way: two bytes of count, fourteen of offsets, then the key, the signature and the
/// message.
const SIGNED_KEY_AT: usize = 16;
const SIGNED_SIGNATURE_AT: usize = 48;
const SIGNED_MESSAGE_AT: usize = 112;
/// "This instruction", where the Ed25519 program is told which instruction holds a part.
const THIS_INSTRUCTION: u16 = u16::MAX;

pub fn process(program_id: &Address, accounts: &[AccountView], data: &[u8]) -> ProgramResult {
    match Instruction::parse(data)? {
        Instruction::Initialize {
            platform,
            attestors,
            window,
            fee_bps,
        } => initialize(program_id, accounts, &platform, &attestors, window, fee_bps),
        Instruction::SetAttestors { attestors } => set_attestors(program_id, accounts, &attestors),
        Instruction::SetPaused { paused } => set_paused(program_id, accounts, paused),
        Instruction::ListIndex {
            id,
            card,
            floor,
            cap,
            steps,
            average,
            epoch,
        } => list_index(
            program_id,
            accounts,
            id,
            &card,
            (floor, cap, steps),
            average,
            epoch,
        ),
        Instruction::PostObservation { vote } => post_observation(program_id, accounts, vote),
        Instruction::ReplaceObservation { vote } => replace_observation(program_id, accounts, vote),
        Instruction::FinalizeObservation => finalize_observation(program_id, accounts),
        Instruction::ListContract {
            first_epoch,
            epochs,
            level_count,
            levels,
            close_slot,
            timeout_slot,
        } => {
            // the listing of 42 bytes: a contract by levels with number 0, as it always was
            let window = (first_epoch, epochs, close_slot, timeout_slot);
            let made = contract_named(Kind::Levels.byte(), window, level_count, &levels)?;
            list_contract(program_id, accounts, made, 0)
        }
        Instruction::ListContractAs {
            first_epoch,
            epochs,
            level_count,
            levels,
            close_slot,
            timeout_slot,
            kind,
            number,
        } => {
            let window = (first_epoch, epochs, close_slot, timeout_slot);
            let made = contract_named(kind, window, level_count, &levels)?;
            list_contract(program_id, accounts, made, number)
        }
        Instruction::AdmitMaker { maker, admitted } => {
            admit_maker(program_id, accounts, &maker, admitted)
        }
        Instruction::SetQuoter { quoter } => set_quoter(program_id, accounts, &quoter),
        Instruction::FundPool { amount } => fund_pool(program_id, accounts, amount),
        Instruction::WithdrawPool { amount } => withdraw_pool(program_id, accounts, amount),
        Instruction::Enter { units, quote } => enter(program_id, accounts, units, &quote),
        Instruction::Settle => settle(program_id, accounts),
        Instruction::Claim => pay(program_id, accounts, false),
        Instruction::Refund => pay(program_id, accounts, true),
        Instruction::WithdrawTreasury { amount } => withdraw_treasury(program_id, accounts, amount),
        Instruction::CloseUsed => close_used(program_id, accounts),
        Instruction::SetRing { ring } => set_ring(program_id, accounts, ring),
        Instruction::EnterRing { units, quote } => enter_ring(program_id, accounts, units, &quote),
        Instruction::ClaimRing {
            side,
            units,
            taker_paid,
        } => pay_ring(program_id, accounts, side, units, taker_paid, false),
        Instruction::RefundRing {
            side,
            units,
            taker_paid,
        } => pay_ring(program_id, accounts, side, units, taker_paid, true),
    }
}

// ─── accounts ────────────────────────────────────────────────────────────────

fn first<const N: usize>(accounts: &[AccountView]) -> Result<&[AccountView; N], ProgramError> {
    accounts
        .get(..N)
        .and_then(|head| head.try_into().ok())
        .ok_or(ProgramError::NotEnoughAccountKeys)
}

fn signer(a: &AccountView) -> ProgramResult {
    if a.is_signer() {
        Ok(())
    } else {
        Err(ProgramError::MissingRequiredSignature)
    }
}

fn writable(a: &AccountView) -> ProgramResult {
    if a.is_writable() {
        Ok(())
    } else {
        Err(ProgramError::Immutable)
    }
}

fn bad() -> ProgramError {
    KpiError::BadAccount.into()
}

fn slot() -> Result<u64, ProgramError> {
    Ok(Clock::get()?.slot)
}

fn derived(seeds: &[&[u8]], program_id: &Address) -> Result<Address, ProgramError> {
    Address::create_program_address(seeds, program_id).map_err(|_| bad())
}

/// Logs an event: its name, then its fields.
fn log(parts: &[&[u8]]) {
    #[cfg(target_os = "solana")]
    // SAFETY: `parts` is a slice of byte slices, laid out as the (address, length) pairs the syscall reads.
    unsafe {
        pinocchio::syscalls::sol_log_data(parts.as_ptr() as *const u8, parts.len() as u64)
    };
    #[cfg(not(target_os = "solana"))]
    let _ = parts;
}

/// One of the program's own accounts: its owner, its kind and size, and its address, which the
/// seeds its own data names must derive.
fn check_own(
    program_id: &Address,
    a: &AccountView,
    kind: u8,
    len: usize,
    derive: impl FnOnce(&[u8]) -> Result<Address, ProgramError>,
) -> ProgramResult {
    if !a.owned_by(program_id) {
        return Err(bad());
    }
    let d = a.try_borrow()?;
    if !state::is_kind(&d, kind, len) {
        return Err(bad());
    }
    if a.address() != &derive(&d)? {
        return Err(bad());
    }
    Ok(())
}

fn load_config(program_id: &Address, a: &AccountView) -> Result<Config, ProgramError> {
    check_own(program_id, a, KIND_CONFIG, Config::LEN, |d| {
        derived(&[CONFIG_SEED, &[d[BUMP]]], program_id)
    })?;
    Ok(Config::load(&a.try_borrow()?))
}

/// The config, and the platform's signature against it.
fn load_for_platform(
    program_id: &Address,
    cfg: &AccountView,
    platform: &AccountView,
) -> Result<Config, ProgramError> {
    let config = load_config(program_id, cfg)?;
    signer(platform)?;
    if platform.address().as_array() != &config.platform {
        return Err(KpiError::NotPlatform.into());
    }
    Ok(config)
}

fn load_index(program_id: &Address, a: &AccountView) -> Result<IndexAccount, ProgramError> {
    check_own(program_id, a, KIND_INDEX, IndexAccount::LEN, |d| {
        derived(&[INDEX_SEED, &d[4..6], &[d[BUMP]]], program_id)
    })?;
    Ok(IndexAccount::load(&a.try_borrow()?))
}

/// A contract as a listing names it: a kind there is, as many levels as it says, and what the
/// rules ask of its window, its levels and its two slots.
fn contract_named(
    kind: u8,
    (first_epoch, epochs, close_slot, timeout_slot): (u64, u8, u64, u64),
    level_count: u8,
    levels: &[i64; MAX_LEVELS],
) -> Result<Contract, ProgramError> {
    let kind = Kind::of(kind).ok_or(KpiError::BadKind)?;
    let levels = levels
        .get(..level_count as usize)
        .ok_or(KpiError::BadContract)?;
    Contract::of(kind, first_epoch, epochs, levels, close_slot, timeout_slot).map_err(rule)
}

fn load_contract(program_id: &Address, a: &AccountView) -> Result<ContractAccount, ProgramError> {
    if !a.owned_by(program_id) {
        return Err(bad());
    }
    let held = {
        let d = a.try_borrow()?;
        if !state::is_kind(&d, KIND_CONTRACT, ContractAccount::LEN)
            || !ContractAccount::kind_known(&d)
        {
            return Err(bad());
        }
        ContractAccount::load(&d)
    };
    // the seeds its own data names, with its bump after them, must make its address
    let named = held.seeds();
    let (seeds, count) = named.seeds();
    let bump = [held.bump];
    let mut with_bump: [&[u8]; ContractSeeds::MOST + 1] = [&[]; ContractSeeds::MOST + 1];
    with_bump[..count].copy_from_slice(&seeds[..count]);
    with_bump[count] = &bump;
    if a.address() != &derived(&with_bump[..=count], program_id)? {
        return Err(bad());
    }
    Ok(held)
}

fn load_maker(program_id: &Address, a: &AccountView) -> Result<Maker, ProgramError> {
    check_own(program_id, a, KIND_MAKER, Maker::LEN, |d| {
        derived(&[MAKER_SEED, &d[8..40], &[d[BUMP]]], program_id)
    })?;
    Ok(Maker::load(&a.try_borrow()?))
}

fn load_stake(program_id: &Address, a: &AccountView) -> Result<StakeAccount, ProgramError> {
    check_own(program_id, a, KIND_STAKE, StakeAccount::LEN, |d| {
        derived(
            &[
                STAKE_SEED,
                &d[8..40],
                &d[40..72],
                &d[72..104],
                &d[3..4],
                &[d[BUMP]],
            ],
            program_id,
        )
    })?;
    Ok(StakeAccount::load(&a.try_borrow()?))
}

/// One of the program's token accounts, at its own address.
fn check_vault(
    program_id: &Address,
    a: &AccountView,
    seed: &[u8],
    key: &[u8],
    bump: u8,
) -> ProgramResult {
    let expected = if key.is_empty() {
        derived(&[seed, &[bump]], program_id)?
    } else {
        derived(&[seed, key, &[bump]], program_id)?
    };
    if a.address() != &expected {
        return Err(bad());
    }
    Ok(())
}

fn check_token_program(config: &Config, token_program: &AccountView) -> ProgramResult {
    if token_program.address().as_array() != &config.token_program {
        return Err(ProgramError::IncorrectProgramId);
    }
    Ok(())
}

/// Creates a program-derived account of `space` bytes owned by `owner`, rent-exempt, paid by
/// `payer`. An address someone sent lamports to first is topped up, allocated and assigned
/// instead, so no one can block an account by funding its address.
fn create_pda(
    owner: &Address,
    payer: &AccountView,
    target: &AccountView,
    system: &AccountView,
    seeds: &[Seed],
    space: usize,
) -> ProgramResult {
    if system.address() != &SYSTEM_PROGRAM_ID {
        return Err(ProgramError::IncorrectProgramId);
    }
    if !target.owned_by(&SYSTEM_PROGRAM_ID) || !target.is_data_empty() {
        return Err(ProgramError::AccountAlreadyInitialized);
    }
    let rent = Rent::get()?.try_minimum_balance(space)?;
    let signers = [Signer::from(seeds)];
    let held = target.lamports();
    if held < rent {
        let mut data = [0u8; 12];
        data[..4].copy_from_slice(&2u32.to_le_bytes());
        data[4..12].copy_from_slice(&(rent - held).to_le_bytes());
        let accounts = [
            InstructionAccount::writable_signer(payer.address()),
            InstructionAccount::writable(target.address()),
        ];
        let ix = InstructionView {
            program_id: &SYSTEM_PROGRAM_ID,
            data: &data,
            accounts: &accounts,
        };
        invoke_signed(&ix, &[payer, target], &[])?;
    }
    let accounts = [InstructionAccount::writable_signer(target.address())];
    let mut allocate = [0u8; 12];
    allocate[..4].copy_from_slice(&8u32.to_le_bytes());
    allocate[4..12].copy_from_slice(&(space as u64).to_le_bytes());
    let ix = InstructionView {
        program_id: &SYSTEM_PROGRAM_ID,
        data: &allocate,
        accounts: &accounts,
    };
    invoke_signed(&ix, &[target], &signers)?;
    let mut assign = [0u8; 36];
    assign[..4].copy_from_slice(&1u32.to_le_bytes());
    assign[4..36].copy_from_slice(owner.as_ref());
    let ix = InstructionView {
        program_id: &SYSTEM_PROGRAM_ID,
        data: &assign,
        accounts: &accounts,
    };
    invoke_signed(&ix, &[target], &signers)
}

/// A token account of the mint at one of the program's own addresses, whose tokens the config
/// holds.
fn create_vault(
    payer: &AccountView,
    target: &AccountView,
    mint: &AccountView,
    token_program: &AccountView,
    system: &AccountView,
    seeds: &[Seed],
    holder: &Address,
) -> ProgramResult {
    create_pda(
        token_program.address(),
        payer,
        target,
        system,
        seeds,
        token::ACCOUNT_LEN,
    )?;
    token::initialize(token_program, target, mint, holder)
}

/// Tokens out of one of the program's token accounts, signed for by the config that holds them.
fn pay_out(
    config: &Config,
    cfg: &AccountView,
    token_program: &AccountView,
    from: &AccountView,
    to: &AccountView,
    amount: i64,
) -> ProgramResult {
    let bump = [config.bump];
    let seeds = [Seed::from(CONFIG_SEED), Seed::from(&bump)];
    token::transfer(
        token_program,
        from,
        to,
        cfg,
        amount,
        &[Signer::from(&seeds)],
    )
}

/// Closes one of the program's own accounts and gives its lamports to `to`.
fn close(account: &AccountView, to: &AccountView) -> ProgramResult {
    let lamports = to
        .lamports()
        .checked_add(account.lamports())
        .ok_or(KpiError::Overflow)?;
    to.set_lamports(lamports);
    account.set_lamports(0);
    account.close()
}

fn attestors_of(attestors: &Attestors) -> Result<&[[u8; 32]], ProgramError> {
    let named = attestors
        .keys
        .get(..attestors.count as usize)
        .ok_or(KpiError::BadAttestors)?;
    if !check_attestors(named, attestors.needed) {
        return Err(KpiError::BadAttestors.into());
    }
    Ok(named)
}

// ─── the platform ────────────────────────────────────────────────────────────

fn initialize(
    program_id: &Address,
    accounts: &[AccountView],
    platform: &[u8; 32],
    attestors: &Attestors,
    window: u64,
    fee_bps: u16,
) -> ProgramResult {
    let [authority, cfg, program_data, mint, treasury, token_program, system] =
        first::<7>(accounts)?;
    signer(authority)?;
    writable(authority)?;
    writable(cfg)?;
    // only the program's upgrade authority, as its ProgramData holds it: no one can take a
    // program deployed and not yet initialized
    let (expected, _) =
        Address::find_program_address(&[program_id.as_ref()], &BPF_LOADER_UPGRADEABLE_ID);
    if program_data.address() != &expected || !program_data.owned_by(&BPF_LOADER_UPGRADEABLE_ID) {
        return Err(bad());
    }
    {
        let d = program_data.try_borrow()?;
        let is_program_data = d.len() >= 45 && d[..4] == 3u32.to_le_bytes();
        if !is_program_data || d[12] != 1 || &d[13..45] != authority.address().as_ref() {
            return Err(KpiError::NotUpgradeAuthority.into());
        }
    }
    if *platform == [0u8; 32] {
        return Err(KpiError::ZeroKey.into());
    }
    let named = attestors_of(attestors)?;
    if fee_bps > MAX_FEE_BPS {
        return Err(KpiError::BadFee.into());
    }
    token::check_mint(mint, token_program)?;

    let (address, bump) = Address::find_program_address(&[CONFIG_SEED], program_id);
    if cfg.address() != &address {
        return Err(bad());
    }
    let b = [bump];
    create_pda(
        program_id,
        authority,
        cfg,
        system,
        &[Seed::from(CONFIG_SEED), Seed::from(&b)],
        Config::LEN,
    )?;
    let (vault, treasury_bump) = Address::find_program_address(&[TREASURY_SEED], program_id);
    if treasury.address() != &vault {
        return Err(bad());
    }
    let tb = [treasury_bump];
    create_vault(
        authority,
        treasury,
        mint,
        token_program,
        system,
        &[Seed::from(TREASURY_SEED), Seed::from(&tb)],
        cfg.address(),
    )?;
    let mut keys = [[0u8; 32]; 3];
    keys[..named.len()].copy_from_slice(named);
    Config {
        bump,
        paused: false,
        treasury_bump,
        attestor_count: attestors.count,
        needed: attestors.needed,
        fee_bps,
        window,
        platform: *platform,
        mint: *mint.address().as_array(),
        token_program: *token_program.address().as_array(),
        attestors: keys,
    }
    .store(&mut cfg.try_borrow_mut()?);
    log(&[b"init", platform, mint.address().as_ref()]);
    Ok(())
}

fn set_attestors(
    program_id: &Address,
    accounts: &[AccountView],
    attestors: &Attestors,
) -> ProgramResult {
    let [platform, cfg] = first::<2>(accounts)?;
    let mut config = load_for_platform(program_id, cfg, platform)?;
    writable(cfg)?;
    let named = attestors_of(attestors)?;
    let mut keys = [[0u8; 32]; 3];
    keys[..named.len()].copy_from_slice(named);
    (config.attestors, config.attestor_count, config.needed) =
        (keys, attestors.count, attestors.needed);
    config.store(&mut cfg.try_borrow_mut()?);
    log(&[b"attestors", &[attestors.count, attestors.needed]]);
    Ok(())
}

fn set_paused(program_id: &Address, accounts: &[AccountView], paused: bool) -> ProgramResult {
    let [platform, cfg] = first::<2>(accounts)?;
    let mut config = load_for_platform(program_id, cfg, platform)?;
    writable(cfg)?;
    config.paused = paused;
    config.store(&mut cfg.try_borrow_mut()?);
    log(&[b"paused", &[u8::from(paused)]]);
    Ok(())
}

fn list_index(
    program_id: &Address,
    accounts: &[AccountView],
    id: u16,
    card: &[u8; 32],
    (floor, cap, steps): (i64, i64, u16),
    average: Option<i64>,
    epoch: u64,
) -> ProgramResult {
    let [platform, cfg, target, system] = first::<4>(accounts)?;
    load_for_platform(program_id, cfg, platform)?;
    writable(platform)?;
    writable(target)?;
    let state = Index::new(floor, cap, steps, average, epoch).map_err(rule)?;
    let id_bytes = id.to_le_bytes();
    let (address, bump) = Address::find_program_address(&[INDEX_SEED, &id_bytes], program_id);
    if target.address() != &address {
        return Err(bad());
    }
    let b = [bump];
    let seeds = [
        Seed::from(INDEX_SEED),
        Seed::from(&id_bytes),
        Seed::from(&b),
    ];
    create_pda(
        program_id,
        platform,
        target,
        system,
        &seeds,
        IndexAccount::LEN,
    )?;
    IndexAccount {
        bump,
        id,
        card: *card,
        state,
        kept: Kept::EMPTY,
    }
    .store(&mut target.try_borrow_mut()?);
    log(&[
        b"index",
        &id_bytes,
        card,
        &floor.to_le_bytes(),
        &cap.to_le_bytes(),
        &steps.to_le_bytes(),
        &state.index.to_le_bytes(),
    ]);
    Ok(())
}

fn list_contract(
    program_id: &Address,
    accounts: &[AccountView],
    made: Contract,
    number: u8,
) -> ProgramResult {
    let [platform, cfg, index_account, target, escrow, mint, token_program, system] =
        first::<8>(accounts)?;
    let config = load_for_platform(program_id, cfg, platform)?;
    writable(platform)?;
    writable(target)?;
    writable(escrow)?;
    check_token_program(&config, token_program)?;
    if mint.address().as_array() != &config.mint {
        return Err(bad());
    }
    let index = load_index(program_id, index_account)?;
    // By levels with number 0 the contract is at the address it always was, of four seeds.
    // Any other has two seeds more, its kind and its number.
    let named = ContractSeeds::of(
        index.id,
        made.last_epoch(),
        made.level_count,
        made.kind,
        number,
    );
    let (seeds, count) = named.seeds();
    let (address, bump) = Address::find_program_address(&seeds[..count], program_id);
    if target.address() != &address {
        return Err(bad());
    }
    let b = [bump];
    // the address's seeds, then its bump: what is after the bump is not read
    let signed: [Seed; ContractSeeds::MOST + 1] =
        core::array::from_fn(|at| Seed::from(if at < count { seeds[at] } else { &b[..] }));
    create_pda(
        program_id,
        platform,
        target,
        system,
        &signed[..=count],
        ContractAccount::LEN,
    )?;
    let (vault, escrow_bump) =
        Address::find_program_address(&[ESCROW_SEED, address.as_ref()], program_id);
    if escrow.address() != &vault {
        return Err(bad());
    }
    let eb = [escrow_bump];
    create_vault(
        platform,
        escrow,
        mint,
        token_program,
        system,
        &[
            Seed::from(ESCROW_SEED),
            Seed::from(address.as_ref()),
            Seed::from(&eb),
        ],
        cfg.address(),
    )?;
    ContractAccount {
        bump,
        escrow_bump,
        index: index.id,
        number,
        state: made,
    }
    .store(&mut target.try_borrow_mut()?);
    log(&[
        b"contract",
        address.as_ref(),
        &index.id.to_le_bytes(),
        &made.first_epoch.to_le_bytes(),
        &[made.epochs, made.level_count],
        &made.levels[0].to_le_bytes(),
        &made.levels[1].to_le_bytes(),
        &made.close_slot.to_le_bytes(),
        &made.timeout_slot.to_le_bytes(),
        &[made.kind.byte(), number],
    ]);
    Ok(())
}

fn admit_maker(
    program_id: &Address,
    accounts: &[AccountView],
    key: &[u8; 32],
    admitted: bool,
) -> ProgramResult {
    let [platform, cfg, target, pool, mint, token_program, system] = first::<7>(accounts)?;
    let config = load_for_platform(program_id, cfg, platform)?;
    writable(platform)?;
    writable(target)?;
    if *key == [0u8; 32] {
        return Err(KpiError::ZeroKey.into());
    }
    let (address, bump) = Address::find_program_address(&[MAKER_SEED, key], program_id);
    if target.address() != &address {
        return Err(bad());
    }
    if !target.is_data_empty() {
        // a maker that is there already: only its admission changes
        let mut maker = load_maker(program_id, target)?;
        maker.admitted = admitted;
        maker.store(&mut target.try_borrow_mut()?);
        log(&[b"maker", key, &[u8::from(admitted)]]);
        return Ok(());
    }
    writable(pool)?;
    check_token_program(&config, token_program)?;
    if mint.address().as_array() != &config.mint {
        return Err(bad());
    }
    let b = [bump];
    create_pda(
        program_id,
        platform,
        target,
        system,
        &[Seed::from(MAKER_SEED), Seed::from(key), Seed::from(&b)],
        Maker::LEN,
    )?;
    let (vault, pool_bump) = Address::find_program_address(&[POOL_SEED, key], program_id);
    if pool.address() != &vault {
        return Err(bad());
    }
    let pb = [pool_bump];
    create_vault(
        platform,
        pool,
        mint,
        token_program,
        system,
        &[Seed::from(POOL_SEED), Seed::from(key), Seed::from(&pb)],
        cfg.address(),
    )?;
    Maker {
        bump,
        pool_bump,
        admitted,
        key: *key,
        // until the maker names another, its own key signs its quotes
        quoter: *key,
    }
    .store(&mut target.try_borrow_mut()?);
    log(&[b"maker", key, &[u8::from(admitted)]]);
    Ok(())
}

fn withdraw_treasury(program_id: &Address, accounts: &[AccountView], amount: i64) -> ProgramResult {
    let [platform, cfg, treasury, destination, token_program] = first::<5>(accounts)?;
    let config = load_for_platform(program_id, cfg, platform)?;
    check_token_program(&config, token_program)?;
    check_vault(
        program_id,
        treasury,
        TREASURY_SEED,
        &[],
        config.treasury_bump,
    )?;
    let held = token::balance(treasury, &config.token_program, &config.mint)?;
    if amount <= 0 || amount > held {
        return Err(KpiError::BadAmount.into());
    }
    token::read(destination, &config.token_program, &config.mint)?;
    pay_out(&config, cfg, token_program, treasury, destination, amount)?;
    log(&[b"treasury", &amount.to_le_bytes()]);
    Ok(())
}

// ─── the attestors, and anyone ───────────────────────────────────────────────

fn post_observation(program_id: &Address, accounts: &[AccountView], vote: Vote) -> ProgramResult {
    let [attestor, cfg, target] = first::<3>(accounts)?;
    let config = load_config(program_id, cfg)?;
    signer(attestor)?;
    writable(target)?;
    let number = config
        .attestor(attestor.address().as_array())
        .ok_or(KpiError::NotAttestor)?;
    let mut index = load_index(program_id, target)?;
    let posted = index
        .state
        .post(number, vote, config.needed as usize, slot()?)
        .map_err(rule)?;
    index.store(&mut target.try_borrow_mut()?);
    if posted == Posted::Agreed {
        log_observation(b"observation", &index, &vote);
    }
    Ok(())
}

fn log_observation(name: &[u8], index: &IndexAccount, vote: &Vote) {
    log(&[
        name,
        &index.id.to_le_bytes(),
        &vote.epoch.to_le_bytes(),
        &vote.value.to_le_bytes(),
        &vote.inputs,
        &index.state.average.unwrap_or(0).to_le_bytes(),
        &index.state.index.to_le_bytes(),
    ]);
}

fn replace_observation(
    program_id: &Address,
    accounts: &[AccountView],
    vote: Vote,
) -> ProgramResult {
    let [cfg, target] = first::<2>(accounts)?;
    let config = load_config(program_id, cfg)?;
    writable(target)?;
    // as many attestors as an agreement takes, each a signer and each once
    let mut signed = [false; 3];
    for account in &accounts[2..] {
        if let Some(number) = config.attestor(account.address().as_array()) {
            signed[number] |= account.is_signer();
        }
    }
    if signed.iter().filter(|held| **held).count() < config.needed as usize {
        return Err(KpiError::NotAttestor.into());
    }
    let mut index = load_index(program_id, target)?;
    index
        .state
        .replace(vote, slot()?, config.window)
        .map_err(rule)?;
    index.store(&mut target.try_borrow_mut()?);
    log_observation(b"replaced", &index, &vote);
    Ok(())
}

fn finalize_observation(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [cfg, target] = first::<2>(accounts)?;
    let config = load_config(program_id, cfg)?;
    writable(target)?;
    let mut index = load_index(program_id, target)?;
    let made = index.state.finalize(slot()?, config.window).map_err(rule)?;
    index.kept.push(made);
    index.store(&mut target.try_borrow_mut()?);
    log(&[
        b"final",
        &index.id.to_le_bytes(),
        &made.epoch.to_le_bytes(),
        &made.value.to_le_bytes(),
    ]);
    Ok(())
}

fn settle(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [index_account, target] = first::<2>(accounts)?;
    writable(target)?;
    let index = load_index(program_id, index_account)?;
    let mut contract = load_contract(program_id, target)?;
    if contract.index != index.id {
        return Err(bad());
    }
    // every epoch of the window whose final observation the index holds, in order
    let now = slot()?;
    let mut counted = 0u8;
    while let Some(epoch) = contract.state.next_epoch() {
        let Some(value) = index.kept.of(epoch) else {
            break;
        };
        contract
            .state
            .count(Final { epoch, value }, now)
            .map_err(rule)?;
        counted += 1;
    }
    if counted == 0 {
        return Err(if contract.state.settled {
            KpiError::Closed.into()
        } else {
            KpiError::NothingToCount.into()
        });
    }
    contract.store(&mut target.try_borrow_mut()?);
    log(&[
        b"counted",
        target.address().as_ref(),
        &[
            contract.state.counted,
            u8::from(contract.state.settled),
            contract.state.outcome,
        ],
        &contract.state.sum.to_le_bytes(),
    ]);
    Ok(())
}

// ─── a maker ─────────────────────────────────────────────────────────────────

fn set_quoter(program_id: &Address, accounts: &[AccountView], quoter: &[u8; 32]) -> ProgramResult {
    let [key, target] = first::<2>(accounts)?;
    signer(key)?;
    writable(target)?;
    let mut maker = load_maker(program_id, target)?;
    if key.address().as_array() != &maker.key {
        return Err(KpiError::NotMaker.into());
    }
    if *quoter == [0u8; 32] {
        return Err(KpiError::ZeroKey.into());
    }
    maker.quoter = *quoter;
    maker.store(&mut target.try_borrow_mut()?);
    log(&[b"quoter", &maker.key, quoter]);
    Ok(())
}

fn fund_pool(program_id: &Address, accounts: &[AccountView], amount: i64) -> ProgramResult {
    let [payer, cfg, maker_account, pool, source, token_program] = first::<6>(accounts)?;
    let config = load_config(program_id, cfg)?;
    signer(payer)?;
    check_token_program(&config, token_program)?;
    let maker = load_maker(program_id, maker_account)?;
    check_vault(program_id, pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    if amount <= 0 {
        return Err(KpiError::BadAmount.into());
    }
    token::transfer(token_program, source, pool, payer, amount, &[])?;
    log(&[b"pool", &maker.key, &amount.to_le_bytes()]);
    Ok(())
}

fn withdraw_pool(program_id: &Address, accounts: &[AccountView], amount: i64) -> ProgramResult {
    let [key, cfg, maker_account, pool, destination, token_program] = first::<6>(accounts)?;
    let config = load_config(program_id, cfg)?;
    signer(key)?;
    check_token_program(&config, token_program)?;
    let maker = load_maker(program_id, maker_account)?;
    if key.address().as_array() != &maker.key {
        return Err(KpiError::NotMaker.into());
    }
    check_vault(program_id, pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    // What a quote locks leaves the pool for the escrow when it is taken, so everything in
    // the pool is the maker's to take out.
    let held = token::balance(pool, &config.token_program, &config.mint)?;
    if amount <= 0 || amount > held {
        return Err(KpiError::BadAmount.into());
    }
    token::read(destination, &config.token_program, &config.mint)?;
    pay_out(&config, cfg, token_program, pool, destination, amount)?;
    log(&[b"pool_out", &maker.key, &amount.to_le_bytes()]);
    Ok(())
}

// ─── a taker ─────────────────────────────────────────────────────────────────

/// That the instruction before this one is the Ed25519 program's check of one signature by
/// `quoter` over exactly `message`, with every part inside that instruction at its usual
/// place. Anything else is not a check of this quote.
fn check_signed(sysvar: &AccountView, quoter: &[u8; 32], message: &[u8]) -> ProgramResult {
    let refused = || ProgramError::from(KpiError::BadQuote);
    let instructions = Instructions::try_from(sysvar).map_err(|_| refused())?;
    let before = instructions
        .get_instruction_relative(-1)
        .map_err(|_| refused())?;
    if before.get_program_id() != &ED25519_PROGRAM_ID {
        return Err(refused());
    }
    let data = before.get_instruction_data();
    if data.len() != SIGNED_MESSAGE_AT + message.len() {
        return Err(refused());
    }
    let word = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
    // one signature, whose three parts are all in this instruction, where they usually are
    let usual = data[0] == 1
        && word(2) as usize == SIGNED_SIGNATURE_AT
        && word(4) == THIS_INSTRUCTION
        && word(6) as usize == SIGNED_KEY_AT
        && word(8) == THIS_INSTRUCTION
        && word(10) as usize == SIGNED_MESSAGE_AT
        && word(12) as usize == message.len()
        && word(14) == THIS_INSTRUCTION;
    if !usual
        || &data[SIGNED_KEY_AT..SIGNED_SIGNATURE_AT] != quoter
        || &data[SIGNED_MESSAGE_AT..] != message
    {
        return Err(refused());
    }
    Ok(())
}

fn enter(
    program_id: &Address,
    accounts: &[AccountView],
    units: i64,
    quote: &Quote,
) -> ProgramResult {
    let [taker, payer, cfg, contract_account, escrow, maker_account, pool, stake_account, used_account, taker_tokens, treasury, sysvar, token_program, system] =
        first::<14>(accounts)?;
    let config = load_config(program_id, cfg)?;
    signer(taker)?;
    signer(payer)?;
    writable(payer)?;
    writable(contract_account)?;
    writable(stake_account)?;
    writable(used_account)?;
    check_token_program(&config, token_program)?;
    if config.paused {
        return Err(KpiError::Paused.into());
    }
    let maker = load_maker(program_id, maker_account)?;
    if !maker.admitted {
        return Err(KpiError::NotAdmitted.into());
    }
    let who = *taker.address().as_array();
    if who == maker.key {
        return Err(KpiError::OwnQuote.into());
    }
    let mut contract = load_contract(program_id, contract_account)?;
    let contract_key = *contract_account.address().as_array();
    check_vault(
        program_id,
        escrow,
        ESCROW_SEED,
        &contract_key,
        contract.escrow_bump,
    )?;
    check_vault(program_id, pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    check_vault(
        program_id,
        treasury,
        TREASURY_SEED,
        &[],
        config.treasury_bump,
    )?;

    // the quote: for this program, this maker, this taker and this contract, not yet past its
    // last slot, taken for no more than it names, signed by the maker's quoting key
    let now = slot()?;
    if now > quote.last_slot {
        return Err(KpiError::QuoteExpired.into());
    }
    if units > quote.units {
        return Err(KpiError::BeyondQuote.into());
    }
    let message = quote.bytes(program_id.as_array(), &maker.key, &who, &contract_key);
    debug_assert_eq!(message.len(), QUOTE_LEN);
    check_signed(sysvar, &maker.quoter, &message)?;

    // and taken once: its record is made here, and cannot be made twice
    let id_bytes = quote.id.to_le_bytes();
    let (used_address, used_bump) =
        Address::find_program_address(&[USED_SEED, &maker.key, &id_bytes], program_id);
    if used_account.address() != &used_address {
        return Err(bad());
    }
    if !used_account.is_data_empty() {
        return Err(KpiError::QuoteUsed.into());
    }
    let ub = [used_bump];
    create_pda(
        program_id,
        payer,
        used_account,
        system,
        &[
            Seed::from(USED_SEED),
            Seed::from(&maker.key),
            Seed::from(&id_bytes),
            Seed::from(&ub),
        ],
        Used::LEN,
    )?;
    Used {
        bump: used_bump,
        maker: maker.key,
        quote_id: quote.id,
        last_slot: quote.last_slot,
        payer: *payer.address().as_array(),
    }
    .store(&mut used_account.try_borrow_mut()?);

    // the taker's stake on this side against this maker: made now, or added to
    let side = [quote.side];
    let (stake_address, stake_bump) = Address::find_program_address(
        &[STAKE_SEED, &contract_key, &who, &maker.key, &side],
        program_id,
    );
    if stake_account.address() != &stake_address {
        return Err(bad());
    }
    let mut stake = if stake_account.is_data_empty() {
        let sb = [stake_bump];
        create_pda(
            program_id,
            payer,
            stake_account,
            system,
            &[
                Seed::from(STAKE_SEED),
                Seed::from(&contract_key),
                Seed::from(&who),
                Seed::from(&maker.key),
                Seed::from(&side),
                Seed::from(&sb),
            ],
            StakeAccount::LEN,
        )?;
        StakeAccount {
            bump: stake_bump,
            contract: contract_key,
            taker: who,
            maker: maker.key,
            payer: *payer.address().as_array(),
            state: Stake::empty(quote.side),
        }
    } else {
        load_stake(program_id, stake_account)?
    };

    let entry = contract
        .state
        .enter(&mut stake.state, units, quote.price, config.fee_bps, now)
        .map_err(rule)?;
    if token::balance(pool, &config.token_program, &config.mint)? < entry.maker {
        return Err(KpiError::PoolShort.into());
    }
    // one payout a unit into the escrow, from the two sides together, and the fee on top
    token::transfer(token_program, taker_tokens, escrow, taker, entry.taker, &[])?;
    pay_out(&config, cfg, token_program, pool, escrow, entry.maker)?;
    token::transfer(token_program, taker_tokens, treasury, taker, entry.fee, &[])?;
    contract.store(&mut contract_account.try_borrow_mut()?);
    stake.store(&mut stake_account.try_borrow_mut()?);
    log(&[
        b"entered",
        &contract_key,
        &who,
        &maker.key,
        &side,
        &units.to_le_bytes(),
        &quote.price.to_le_bytes(),
        &entry.taker.to_le_bytes(),
        &entry.maker.to_le_bytes(),
        &entry.fee.to_le_bytes(),
        &id_bytes,
    ]);
    Ok(())
}

/// Claim, after settlement: by levels the whole of a stake's escrow to whoever was right, and
/// on a slope the taker's side's part of it to the taker and the rest to the maker's pool.
/// Refund, after the time-out with the contract unsettled: to each side what it put in. Anyone
/// may send either, and the money goes only to the taker's own tokens and the maker's pool.
/// The stake's rent goes back to whoever paid it.
fn pay(program_id: &Address, accounts: &[AccountView], refund: bool) -> ProgramResult {
    let [cfg, contract_account, escrow, stake_account, payer, taker_tokens, maker_account, pool, token_program] =
        first::<9>(accounts)?;
    let config = load_config(program_id, cfg)?;
    writable(contract_account)?;
    writable(stake_account)?;
    writable(payer)?;
    check_token_program(&config, token_program)?;
    let mut contract = load_contract(program_id, contract_account)?;
    let contract_key = *contract_account.address().as_array();
    check_vault(
        program_id,
        escrow,
        ESCROW_SEED,
        &contract_key,
        contract.escrow_bump,
    )?;
    let stake = load_stake(program_id, stake_account)?;
    let maker = load_maker(program_id, maker_account)?;
    if stake.contract != contract_key
        || &stake.payer != payer.address().as_array()
        || stake.maker != maker.key
    {
        return Err(bad());
    }
    check_vault(program_id, pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    let Paid { to_taker, to_maker } = if refund {
        contract.state.refund(&stake.state, slot()?)
    } else {
        contract.state.claim(&stake.state)
    }
    .map_err(rule)?;
    // what is the taker's goes to tokens the taker holds, and to no one else's
    if to_taker > 0 {
        token::check_owned_by(
            taker_tokens,
            &config.token_program,
            &config.mint,
            &stake.taker,
        )?;
    }
    pay_out(&config, cfg, token_program, escrow, taker_tokens, to_taker)?;
    pay_out(&config, cfg, token_program, escrow, pool, to_maker)?;
    contract.store(&mut contract_account.try_borrow_mut()?);
    // the stake is closed, and its rent goes back to whoever paid it
    close(stake_account, payer)?;
    let name: &[u8] = if refund { b"refunded" } else { b"claimed" };
    log(&[
        name,
        &contract_key,
        &stake.taker,
        &stake.maker,
        &[stake.state.side],
        &stake.state.units.to_le_bytes(),
        &to_taker.to_le_bytes(),
        &to_maker.to_le_bytes(),
    ]);
    Ok(())
}

fn close_used(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [target, payer] = first::<2>(accounts)?;
    writable(target)?;
    writable(payer)?;
    check_own(program_id, target, KIND_USED, Used::LEN, |d| {
        derived(&[USED_SEED, &d[24..56], &d[8..16], &[d[BUMP]]], program_id)
    })?;
    let used = Used::load(&target.try_borrow()?);
    if payer.address().as_array() != &used.payer {
        return Err(bad());
    }
    // while the quote could still be taken, the record that it was stays
    if slot()? <= used.last_slot {
        return Err(KpiError::NotDue.into());
    }
    close(target, payer)
}

// ─── the privacy ring ────────────────────────────────────────────────────────

/// Hands what a ring entry point did back to the calling ring program via Solana return data.
fn hand_back(values: &[i64]) {
    let mut data = [0u8; 40];
    let len = values.len() * 8;
    for (chunk, value) in data.as_chunks_mut::<8>().0.iter_mut().zip(values) {
        chunk.copy_from_slice(&value.to_le_bytes());
    }
    #[cfg(target_os = "solana")]
    // SAFETY: `data` is 40 initialized bytes, alive for the call, and `len` is at most 40.
    unsafe {
        pinocchio::syscalls::sol_set_return_data(data.as_ptr(), len as u64)
    };
    #[cfg(not(target_os = "solana"))]
    let _ = (data, len);
}

fn load_ring(program_id: &Address, a: &AccountView) -> Result<Ring, ProgramError> {
    check_own(program_id, a, KIND_RING, Ring::LEN, |d| {
        derived(&[RING_SEED, &[d[BUMP]]], program_id)
    })?;
    Ok(Ring::load(&a.try_borrow()?))
}

fn check_ring(
    program_id: &Address,
    ring_signer: &AccountView,
    ring_account: &AccountView,
) -> ProgramResult {
    signer(ring_signer)?;
    let registered = load_ring(program_id, ring_account)?;
    if registered.authority.as_ref() != Some(ring_signer.address().as_array()) {
        return Err(KpiError::NotRing.into());
    }
    Ok(())
}

/// Registers, rotates or clears the privacy ring authority PDA allowed to call EnterRing,
/// ClaimRing and RefundRing. Creates the `["ring"]` PDA on first call.
fn set_ring(
    program_id: &Address,
    accounts: &[AccountView],
    authority: Option<[u8; 32]>,
) -> ProgramResult {
    let [platform, cfg, target, system] = first::<4>(accounts)?;
    let _config = load_for_platform(program_id, cfg, platform)?;
    writable(platform)?;
    writable(target)?;
    if authority == Some([0u8; 32]) {
        return Err(KpiError::ZeroKey.into());
    }
    let (address, bump) = Address::find_program_address(&[RING_SEED], program_id);
    if target.address() != &address {
        return Err(bad());
    }
    if target.is_data_empty() {
        let b = [bump];
        create_pda(
            program_id,
            platform,
            target,
            system,
            &[Seed::from(RING_SEED), Seed::from(&b)],
            Ring::LEN,
        )?;
    } else {
        load_ring(program_id, target)?;
    }
    Ring { bump, authority }.store(&mut target.try_borrow_mut()?);
    log(&[
        b"ring",
        &[u8::from(authority.is_some())],
        &authority.unwrap_or([0u8; 32]),
    ]);
    Ok(())
}

/// The registered privacy ring enters a contract for a shielded member. No per-member Stake
/// account is created: the ring holds the member's stake as a shielded ContractNote and passes
/// the taker cost + fee through its till token account.
fn enter_ring(
    program_id: &Address,
    accounts: &[AccountView],
    units: i64,
    quote: &Quote,
) -> ProgramResult {
    let [ring, payer, cfg, ring_account, contract_account, escrow, maker_account, pool, used_account, till, treasury, sysvar, token_program, system] =
        first::<14>(accounts)?;
    let config = load_config(program_id, cfg)?;
    check_ring(program_id, ring, ring_account)?;
    signer(payer)?;
    writable(payer)?;
    writable(contract_account)?;
    writable(used_account)?;
    check_token_program(&config, token_program)?;
    if config.paused {
        return Err(KpiError::Paused.into());
    }
    let maker = load_maker(program_id, maker_account)?;
    if !maker.admitted {
        return Err(KpiError::NotAdmitted.into());
    }
    let who = *ring.address().as_array();
    if who == maker.key {
        return Err(KpiError::OwnQuote.into());
    }
    token::check_owned_by(till, &config.token_program, &config.mint, &who)?;
    let mut contract = load_contract(program_id, contract_account)?;
    let contract_key = *contract_account.address().as_array();
    check_vault(
        program_id,
        escrow,
        ESCROW_SEED,
        &contract_key,
        contract.escrow_bump,
    )?;
    check_vault(program_id, pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    check_vault(
        program_id,
        treasury,
        TREASURY_SEED,
        &[],
        config.treasury_bump,
    )?;

    let now = slot()?;
    if now > quote.last_slot {
        return Err(KpiError::QuoteExpired.into());
    }
    if units > quote.units {
        return Err(KpiError::BeyondQuote.into());
    }
    let message = quote.bytes(program_id.as_array(), &maker.key, &who, &contract_key);
    debug_assert_eq!(message.len(), QUOTE_LEN);
    check_signed(sysvar, &maker.quoter, &message)?;

    let id_bytes = quote.id.to_le_bytes();
    let (used_address, used_bump) =
        Address::find_program_address(&[USED_SEED, &maker.key, &id_bytes], program_id);
    if used_account.address() != &used_address {
        return Err(bad());
    }
    if !used_account.is_data_empty() {
        return Err(KpiError::QuoteUsed.into());
    }
    let ub = [used_bump];
    create_pda(
        program_id,
        payer,
        used_account,
        system,
        &[
            Seed::from(USED_SEED),
            Seed::from(&maker.key),
            Seed::from(&id_bytes),
            Seed::from(&ub),
        ],
        Used::LEN,
    )?;
    Used {
        bump: used_bump,
        maker: maker.key,
        quote_id: quote.id,
        last_slot: quote.last_slot,
        payer: *payer.address().as_array(),
    }
    .store(&mut used_account.try_borrow_mut()?);

    let mut stake = Stake::empty(quote.side);
    let entry = contract
        .state
        .enter(&mut stake, units, quote.price, config.fee_bps, now)
        .map_err(rule)?;
    if token::balance(pool, &config.token_program, &config.mint)? < entry.maker {
        return Err(KpiError::PoolShort.into());
    }
    token::transfer(token_program, till, escrow, ring, entry.taker, &[])?;
    pay_out(&config, cfg, token_program, pool, escrow, entry.maker)?;
    token::transfer(token_program, till, treasury, ring, entry.fee, &[])?;
    contract.store(&mut contract_account.try_borrow_mut()?);
    hand_back(&[entry.taker, entry.maker, entry.fee, units, quote.price]);
    log(&[
        b"ring_entered",
        &contract_key,
        &maker.key,
        &[quote.side],
        &units.to_le_bytes(),
        &quote.price.to_le_bytes(),
        &entry.taker.to_le_bytes(),
        &entry.maker.to_le_bytes(),
        &entry.fee.to_le_bytes(),
        &id_bytes,
    ]);
    Ok(())
}

/// ClaimRing (after settlement) and RefundRing (after timeout): the registered privacy ring
/// proves and nullifies its shielded ContractNote, then calls this entry point to release the
/// taker share into its till and the maker share into the maker's pool.
fn pay_ring(
    program_id: &Address,
    accounts: &[AccountView],
    side: u8,
    units: i64,
    taker_paid: i64,
    refund: bool,
) -> ProgramResult {
    let [ring, cfg, ring_account, contract_account, escrow, till, maker_account, pool, token_program] =
        first::<9>(accounts)?;
    let config = load_config(program_id, cfg)?;
    check_ring(program_id, ring, ring_account)?;
    writable(contract_account)?;
    check_token_program(&config, token_program)?;
    let who = *ring.address().as_array();
    let mut contract = load_contract(program_id, contract_account)?;
    let contract_key = *contract_account.address().as_array();
    check_vault(
        program_id,
        escrow,
        ESCROW_SEED,
        &contract_key,
        contract.escrow_bump,
    )?;
    let maker = load_maker(program_id, maker_account)?;
    check_vault(program_id, pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    let total = units.checked_mul(PAYOUT).ok_or(KpiError::BadAmount)?;
    if units <= 0 || taker_paid <= 0 || taker_paid >= total {
        return Err(KpiError::BadAmount.into());
    }
    let stake = Stake {
        side,
        units,
        taker_paid,
        maker_locked: total - taker_paid,
    };
    let Paid { to_taker, to_maker } = if refund {
        contract.state.refund(&stake, slot()?)
    } else {
        contract.state.claim(&stake)
    }
    .map_err(rule)?;
    if to_taker > 0 {
        token::check_owned_by(till, &config.token_program, &config.mint, &who)?;
    }
    pay_out(&config, cfg, token_program, escrow, till, to_taker)?;
    pay_out(&config, cfg, token_program, escrow, pool, to_maker)?;
    contract.store(&mut contract_account.try_borrow_mut()?);
    hand_back(&[to_taker, to_maker]);
    let name: &[u8] = if refund {
        b"ring_refunded"
    } else {
        b"ring_claimed"
    };
    log(&[
        name,
        &contract_key,
        &maker.key,
        &[side],
        &units.to_le_bytes(),
        &to_taker.to_le_bytes(),
        &to_maker.to_le_bytes(),
    ]);
    Ok(())
}
