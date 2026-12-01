//! The program's instructions, run. Every account is checked for what the instruction needs of
//! it: the program's own accounts by owner, kind and program-derived address, token accounts by
//! their program, mint and holder, signers and writable accounts as marked. Each instruction's
//! accounts, in order (s: signer, w: writable):
//!
//!  0 Initialize        upgrade authority (s, w: pays), config (w), the program's ProgramData,
//!                      the mint, the insurance fund (w), the treasury (w), token program, system
//!                      program
//!  1 ListMarket        platform (s, w: pays), config, terms (w), system program
//!  2 PublishTerms      platform (s), config, terms (w), then for every maker in the market its
//!                      maker market (w) and its maker (w), in the order of the maker markets'
//!                      addresses
//!  3 AdmitMaker        the platform, or the maker itself while admission is open and the
//!                      platform has not taken its admission away (s, w: pays), config,
//!                      maker (w), its pool (w), its margin vault (w), the mint, token program,
//!                      system program
//!  4 SetAdmissionOpen  platform (s), config (w)
//!  5 SetRing           platform (s), config (w)
//!  6 FundPool          payer (s), config, maker, its pool (w), the payer's tokens (w), token
//!                      program
//!  7 WithdrawPool      the maker's key (s), config, maker, its pool (w), the maker's tokens (w),
//!                      token program
//!  8 OpenMarket        the maker's key (s, w: pays), config, terms (w), maker (w), the maker
//!                      market (w), system program
//!  9 PublishUpdate     the maker's key (s), maker (w), then one maker market (w) per entry, in
//!                      the entries' order
//! 10 SetPaused         the maker's key (s), maker, the maker market (w)
//! 11 Trade             trader (s, w: pays for a first position), config, terms (w), maker (w),
//!                      the maker market (w), the trader's position (w), the trader's tokens (w),
//!                      the maker's pool (w), its margin vault (w), the insurance fund (w), the
//!                      treasury (w), token program, system program
//! 12 AddMargin         trader (s), config, maker, the position (w), the trader's tokens (w), the
//!                      margin vault (w), token program
//! 13 RemoveMargin      trader (s), config, terms, maker, the position (w), the trader's
//!                      tokens (w), the margin vault (w), token program
//! 14 UpdateMark        terms (w), then every maker in the market as for PublishTerms
//! 16 Liquidate         keeper (s), config, terms (w), maker (w), the maker market (w), the
//!                      position (w), its trader's tokens (w), the keeper's tokens (w), the
//!                      maker's pool (w), its margin vault (w), the insurance fund (w), token
//!                      program
//! 17 ReduceMaker       keeper (s), config, terms (w), maker (w), the maker market (w), the
//!                      position (w), its trader's tokens (w), the maker's pool (w), its margin
//!                      vault (w), the insurance fund (w), token program
//! 18 FundInsurance     payer (s), config, the insurance fund (w), the payer's tokens (w), token
//!                      program
//! 19 TradeRing         the ring (s), config, terms (w), maker (w), the maker market (w), the
//!                      maker's pool, the ring's till (w), the insurance fund (w), the
//!                      treasury (w), token program
//! 20 WithdrawTreasury  platform (s), config, the treasury (w), the tokens it is paid to (w),
//!                      token program
//! 21 CloseRing         the ring (s), config, terms (w), maker (w), the maker market (w), the
//!                      maker's pool (w), the ring's till (w), the insurance fund (w), the
//!                      treasury (w), token program
//! 22 LiquidateRing     as CloseRing, then the keeper's tokens (w)
//! 23 ReduceRing        as CloseRing
//! 25 SetVaultBounds    platform (s, w: pays the first time), config, the vault bounds (w),
//!                      system program
//! 26 OpenVault         the maker's key (s, w: pays), config, maker (w), its vault (w), its
//!                      waiting account (w), the maker's own receipt (w), the vault bounds, the
//!                      mint, token program, system program
//! 27 SetTiers          the maker's key (s), config, maker (w), its vault (w), the vault bounds,
//!                      its pool, the maker's own receipt (w)
//! 28 AdmitDepositor    platform (s, w: pays), config, maker, the depositor's entry (w), system
//!                      program
//! 29 Deposit           depositor (s, w: pays for a first receipt), config, maker, its vault (w),
//!                      the receipt (w), the depositor's entry, the depositor's tokens (w), the
//!                      waiting account (w), token program, system program
//! 30 Withdraw          depositor (s), maker, its vault, the receipt (w)
//! 31 Claim             config, maker, its vault (w), the receipt (w), its depositor's entry,
//!                      the maker's pool (w), the waiting account (w), the depositor's
//!                      tokens (w), the treasury (w), token program
//! 32 CountMarkets      the maker's key (s), maker (w), then for each market its maker market
//!                      and, where positions are open in it, its terms and every one of them, the
//!                      markets and each market's positions in the order of their addresses
//!
//! Section 20 of the specification opens a maker's pool to depositors: instructions 25 to 32, in
//! `vault.rs`. A share's value needs what the maker's traders are up at the marks, over every
//! market it has. That is kept as a running total in the maker's own account, which OpenVault
//! grows to hold it, and the nine instructions that already write that account move it by what
//! each changed (`track`): a trade, a liquidation or a reduction by the position after it less
//! the position before, and a new mark or a day's funding by the traders' net lots times the
//! move. A maker with no vault keeps its account as it was and no total.
//!
//! Funding goes with the roll. A market's window moves on a day when the issue date of its
//! terms does, and the price moves with it. So the PublishTerms that brings a later issue day
//! first adds a day's funding to the market's index, at the roll and the skew published for
//! the day that is ending, and then sets the new terms and the mark. Funding and the price it
//! cancels arrive in one instruction, and no clock decides either.
//!
//! A trade pays the taker fee the platform published for the market, on every lot filled. The
//! insurance fund takes its share of it while it is below its target, and the treasury the rest.
//! A member of the ring pays it too, out of the ring's till. No other instruction charges it: a
//! liquidation pays its penalty, and a position closed against a short pool did not ask to trade.
//!
//! What a maker's pool must hold is kept as running totals in its maker account. A market's part
//! of them is computed again by every instruction that changes what it depends on: a trade, a
//! liquidation or a reduction in that market, and any change of the market's terms or mark,
//! which is why PublishTerms and UpdateMark take every maker in the market. So the totals are
//! always the sum of the parts at the current terms, marks and positions.
//!
//! TradeRing and CloseRing are a trade for a member the chain is not told about
//! (`docs/collateral_and_makers_spec.md`, section 16). Only the one ring the platform registered
//! may call them. A member's position is a note in the ring, which this program cannot see, so
//! the ring names it: its size, its entry, its margin and its funding index. The same rules run
//! on it as on a position this program holds, and the member is in their maker's net lots and
//! basis like any trader.
//!
//! A member trades at their limit: the position is entered and closed at the limit the member
//! signed, the curve must fill the whole size at that price or better, and the maker keeps what
//! it filled better by. The margin stays in the ring. What crosses between the ring's notes and
//! this program's accounts passes through the ring's till, a token account the ring's address
//! holds: a close's profit is paid into it from the maker's pool, and a loss and the taker fee
//! are taken out of it, on the ring's signature. Each hands back what it did as return data, in
//! 8-byte numbers. TradeRing: lots filled, lots refused, the fill's price, the update, the
//! slot, the fee, the margin the position posts, the funding index it enters at. CloseRing: the
//! first six of those, then what the member is paid, what goes to the pool (negative when the
//! pool pays), what the insurance fund paid the pool, and what the maker bears.
//!
//! LiquidateRing is a liquidation of a member's position, which any keeper may bring through
//! the ring. It runs the rule of section 4.5 with one difference, which section 16.4 has: the
//! part closed leaves at the mark and the maker takes it, whatever its curve would fill. The
//! ring's notes are written before the instruction runs, and the mark is known then, where a
//! fill on the curve is not. The penalty comes out of the till, half to the keeper's tokens and
//! half to the insurance fund. It hands back the size closed, the mark, the size and the margin
//! left open, what the member is left when the whole position closed, what goes to the pool,
//! the keeper's and the insurance fund's halves of the penalty, what the insurance fund paid the
//! pool, and what the maker bears.
//!
//! ReduceRing closes a member's winning position against a maker whose pool is below its floor
//! (section 4.7), as ReduceMaker does for a position this program holds, and any keeper may
//! bring it through the ring. The position closes whole at the mark and its maker takes the
//! other side. The margin is in the ring's notes already, so only the profit crosses: the pool
//! pays the till what it can, and the insurance fund pays the till the rest of what the rule
//! gives. No fee and no penalty is charged. It hands back the size closed, the mark, what the
//! member is paid with their margin, what the pool paid (negative), what the insurance fund
//! paid, and what stays unpaid.
//!
//! Each event is logged (`sol_log_data`) under its name: "fill", "ring_fill", "ring_close",
//! "ring_liquidated", "ring_reduced", "liquidated",
//! "reduced", "mark", "funding", "terms", "update", "paused" and the rest.

use crate::error::{money, rule, PerpsError};
use crate::instruction::{self, Instruction, MakerSettings, ENTRY_LEN};
use crate::state::{
    self, Config, Maker, MakerMarket, PositionAccount, Published, QuoterEntry, TermsAccount, BUMP,
    CONFIG_SEED, INSURANCE_SEED, KIND_CONFIG, KIND_MAKER, KIND_MARKET, KIND_POSITION, KIND_TERMS,
    MAKER_SEED, MARGIN_SEED, MARKET_SEED, POOL_SEED, POSITION_SEED, QUOTER_SEED, TERMS_SEED,
    TREASURY_SEED,
};
use crate::token;
use crate::vault;
use pinocchio::cpi::{invoke_signed, Seed, Signer};
use pinocchio::error::ProgramError;
use pinocchio::instruction::{InstructionAccount, InstructionView};
use pinocchio::sysvars::{clock::Clock, rent::Rent, Sysvar};
use pinocchio::{AccountView, Address, ProgramResult};
use whether_program_core::collateral::{self, Cover, Flows, Position};
use whether_program_core::{
    check_sequence, exposure_added, Market, Order, Settings, Side, MAX_PRICE,
};

/// The system program ("11111111111111111111111111111111").
pub const SYSTEM_PROGRAM_ID: Address = Address::new_from_array([0; 32]);
/// The upgradeable BPF loader ("BPFLoaderUpgradeab1e11111111111111111111111"), which holds a
/// deployed program's ProgramData and so its upgrade authority.
pub const BPF_LOADER_UPGRADEABLE_ID: Address = Address::new_from_array([
    0x02, 0xa8, 0xf6, 0x91, 0x4e, 0x88, 0xa1, 0xb0, 0xe2, 0x10, 0x15, 0x3e, 0xf7, 0x63, 0xae, 0x2b,
    0x00, 0xc2, 0xb9, 0x3d, 0x16, 0xc1, 0x24, 0xd2, 0xc0, 0x53, 0x7a, 0x10, 0x04, 0x80, 0x00, 0x00,
]);
/// The most makers one market and tenor may have: the mark reads every one of them in one
/// instruction.
pub const MAX_MAKERS: usize = 12;

pub fn process(program_id: &Address, accounts: &[AccountView], data: &[u8]) -> ProgramResult {
    match Instruction::parse(data)? {
        Instruction::Initialize {
            platform,
            fund_target,
            fund_share,
        } => initialize(program_id, accounts, &platform, fund_target, fund_share),
        Instruction::ListMarket {
            market,
            days,
            point_value,
            floor,
            cap,
            bound_max_inventory,
            bound_slot_cap,
        } => list_market(
            program_id,
            accounts,
            (market, days),
            point_value,
            (floor, cap),
            (bound_max_inventory, bound_slot_cap),
        ),
        Instruction::PublishTerms { published } => publish_terms(program_id, accounts, &published),
        Instruction::AdmitMaker { maker, admitted } => {
            admit_maker(program_id, accounts, &maker, admitted)
        }
        Instruction::SetAdmissionOpen { open } => set_admission_open(program_id, accounts, open),
        Instruction::SetRing { ring } => set_ring(program_id, accounts, ring.as_ref()),
        Instruction::FundPool { amount } => fund_pool(program_id, accounts, amount),
        Instruction::WithdrawPool { amount } => withdraw_pool(program_id, accounts, amount),
        Instruction::OpenMarket { settings } => open_market(program_id, accounts, &settings),
        Instruction::PublishUpdate { sequence, entries } => {
            publish_update(program_id, accounts, sequence, entries)
        }
        Instruction::SetPaused { paused } => set_paused(program_id, accounts, paused),
        Instruction::SetQuoter { quoter } => set_quoter(program_id, accounts, &quoter),
        Instruction::PublishQuoted { sequence, entries } => {
            publish_quoted(program_id, accounts, sequence, entries)
        }
        Instruction::SetPausedQuoted { paused } => set_paused_quoted(program_id, accounts, paused),
        Instruction::SetAttestation { settings } => {
            crate::attest::set_attestation(program_id, accounts, &settings)
        }
        Instruction::RegisterAttestedQuoter {
            quoter,
            bounds,
            expires_slot,
            proof,
        } => crate::attest::register(program_id, accounts, &quoter, &bounds, expires_slot, &proof),
        Instruction::SetTagged { trader, tagged } => {
            crate::limits::set_tagged(program_id, accounts, &trader, tagged)
        }
        Instruction::SetLimits {
            max_position,
            daily_loss_limit,
        } => crate::limits::set_limits(program_id, accounts, max_position, daily_loss_limit),
        Instruction::Trade {
            side,
            lots,
            limit_price,
            expected_sequence,
        } => trade(
            program_id,
            accounts,
            side,
            lots,
            limit_price,
            expected_sequence,
        ),
        Instruction::AddMargin { amount } => add_margin(program_id, accounts, amount),
        Instruction::RemoveMargin { amount } => remove_margin(program_id, accounts, amount),
        Instruction::UpdateMark => update_mark(program_id, accounts),
        Instruction::Liquidate => liquidate(program_id, accounts),
        Instruction::ReduceMaker => reduce_maker(program_id, accounts),
        Instruction::FundInsurance { amount } => fund_insurance(program_id, accounts, amount),
        Instruction::TradeRing {
            side,
            lots,
            limit_price,
            expected_sequence,
        } => trade_ring(
            program_id,
            accounts,
            side,
            lots,
            limit_price,
            expected_sequence,
        ),
        Instruction::CloseRing {
            lots,
            entry,
            margin,
            funding_entry,
            limit_price,
            expected_sequence,
        } => close_ring(
            program_id,
            accounts,
            &Position {
                lots,
                entry,
                margin,
                funding_entry,
            },
            limit_price,
            expected_sequence,
        ),
        Instruction::LiquidateRing {
            lots,
            entry,
            margin,
            funding_entry,
        } => liquidate_ring(
            program_id,
            accounts,
            &Position {
                lots,
                entry,
                margin,
                funding_entry,
            },
        ),
        Instruction::ReduceRing {
            lots,
            entry,
            margin,
            funding_entry,
        } => reduce_ring(
            program_id,
            accounts,
            &Position {
                lots,
                entry,
                margin,
                funding_entry,
            },
        ),
        Instruction::WithdrawTreasury { amount } => withdraw_treasury(program_id, accounts, amount),
        Instruction::SetFund {
            fund_target,
            fund_share,
            fund_share_above,
        } => set_fund(
            program_id,
            accounts,
            fund_target,
            fund_share,
            fund_share_above,
        ),
        Instruction::SetVaultBounds {
            min_wait,
            max_share,
            max_lockup,
            list_required,
        } => vault::set_bounds(
            program_id,
            accounts,
            min_wait,
            max_share,
            max_lockup,
            list_required,
        ),
        Instruction::OpenVault => vault::open(program_id, accounts),
        Instruction::SetTiers {
            open,
            listed,
            wait,
            tiers,
        } => vault::set_tiers(program_id, accounts, open, listed, wait, tiers),
        Instruction::AdmitDepositor {
            depositor,
            admitted,
        } => vault::admit_depositor(program_id, accounts, &depositor, admitted),
        Instruction::Deposit { tier, amount } => vault::deposit(program_id, accounts, tier, amount),
        Instruction::Withdraw { shares } => vault::withdraw(program_id, accounts, shares),
        Instruction::Claim => vault::claim(program_id, accounts),
        Instruction::CountMarkets { restart, positions } => {
            vault::count_markets(program_id, accounts, restart, positions)
        }
    }
}

// ─── accounts ────────────────────────────────────────────────────────────────

pub(crate) fn first<const N: usize>(
    accounts: &[AccountView],
) -> Result<&[AccountView; N], ProgramError> {
    accounts
        .get(..N)
        .and_then(|a| a.try_into().ok())
        .ok_or(ProgramError::NotEnoughAccountKeys)
}

pub(crate) fn signer(a: &AccountView) -> ProgramResult {
    if a.is_signer() {
        Ok(())
    } else {
        Err(ProgramError::MissingRequiredSignature)
    }
}

pub(crate) fn writable(a: &AccountView) -> ProgramResult {
    if a.is_writable() {
        Ok(())
    } else {
        Err(ProgramError::Immutable)
    }
}

pub(crate) fn bad() -> ProgramError {
    PerpsError::BadAccount.into()
}

/// One of the program's own accounts: its owner, its kind and size, and its address, which the
/// seeds its own data names must derive. `seeds` is given the data and returns them.
pub(crate) fn check_own(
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

pub(crate) fn derived(seeds: &[&[u8]], program_id: &Address) -> Result<Address, ProgramError> {
    Address::create_program_address(seeds, program_id).map_err(|_| bad())
}

pub(crate) fn load_config(program_id: &Address, a: &AccountView) -> Result<Config, ProgramError> {
    check_own(program_id, a, KIND_CONFIG, Config::LEN, |d| {
        derived(&[CONFIG_SEED, &[d[BUMP]]], program_id)
    })?;
    Ok(Config::load(&a.try_borrow()?))
}

/// The config, and the platform's signature against it.
pub(crate) fn load_for_platform(
    program_id: &Address,
    cfg: &AccountView,
    platform: &AccountView,
) -> Result<Config, ProgramError> {
    let config = load_config(program_id, cfg)?;
    signer(platform)?;
    if platform.address().as_array() != &config.platform {
        return Err(PerpsError::NotPlatform.into());
    }
    Ok(config)
}

pub(crate) fn load_terms(
    program_id: &Address,
    a: &AccountView,
) -> Result<TermsAccount, ProgramError> {
    // a market's terms are one of two sizes: with no cap, and eight bytes longer with one
    let len = if a.data_len() == TermsAccount::CAPPED {
        TermsAccount::CAPPED
    } else {
        TermsAccount::LEN
    };
    check_own(program_id, a, KIND_TERMS, len, |d| {
        derived(&[TERMS_SEED, &d[4..6], &d[6..8], &[d[BUMP]]], program_id)
    })?;
    Ok(TermsAccount::load(&a.try_borrow()?))
}

pub(crate) fn load_maker(program_id: &Address, a: &AccountView) -> Result<Maker, ProgramError> {
    // a maker's account is one of two sizes: as it is made, and grown, once the maker has
    // opened its pool to depositors
    let len = if a.data_len() == Maker::GROWN {
        Maker::GROWN
    } else {
        Maker::LEN
    };
    check_own(program_id, a, KIND_MAKER, len, |d| {
        derived(&[MAKER_SEED, &d[8..40], &[d[BUMP]]], program_id)
    })?;
    Ok(Maker::load(&a.try_borrow()?))
}

pub(crate) fn load_maker_market(
    program_id: &Address,
    a: &AccountView,
) -> Result<MakerMarket, ProgramError> {
    check_own(program_id, a, KIND_MARKET, MakerMarket::LEN, |d| {
        derived(
            &[MARKET_SEED, &d[168..200], &d[4..6], &d[6..8], &[d[BUMP]]],
            program_id,
        )
    })?;
    Ok(MakerMarket::load(&a.try_borrow()?))
}

pub(crate) fn load_position(
    program_id: &Address,
    a: &AccountView,
) -> Result<PositionAccount, ProgramError> {
    check_own(program_id, a, KIND_POSITION, PositionAccount::LEN, |d| {
        derived(
            &[
                POSITION_SEED,
                &d[8..40],
                &d[40..72],
                &d[4..6],
                &d[6..8],
                &[d[BUMP]],
            ],
            program_id,
        )
    })?;
    Ok(PositionAccount::load(&a.try_borrow()?))
}

/// The maker's signature, against its account.
pub(crate) fn load_for_maker(
    program_id: &Address,
    maker: &AccountView,
    key: &AccountView,
) -> Result<Maker, ProgramError> {
    let loaded = load_maker(program_id, maker)?;
    signer(key)?;
    if key.address().as_array() != &loaded.key {
        return Err(PerpsError::NotMaker.into());
    }
    Ok(loaded)
}

/// The maker whose quoting key signs: the key must sign, and be the one the maker's quoter
/// account names. A maker that has named none, or taken its key away, has no quoter. With it,
/// the key's attestation, if it has one (docs/zk_tee.md).
fn load_for_quoter(
    program_id: &Address,
    quoter_account: &AccountView,
    maker_account: &AccountView,
    key: &AccountView,
) -> Result<(Maker, crate::state::Attested), ProgramError> {
    signer(key)?;
    let (entry, attested) = crate::attest::load_quoter(program_id, quoter_account)?;
    let maker = load_maker(program_id, maker_account)?;
    if entry.maker != maker.key
        || entry.quoter == [0u8; 32]
        || key.address().as_array() != &entry.quoter
    {
        return Err(PerpsError::NotMaker.into());
    }
    Ok((maker, attested))
}

/// A maker market of this maker in this market and tenor, as a fill prices against it: with
/// the market's cap, which is kept in the terms and in no maker's account. Every fill loads
/// its market here, so a maker's curve is held at the market's cap whatever the maker's own
/// account says, and a curve whose fair value is outside the collar fills nothing.
fn load_market_of(
    program_id: &Address,
    a: &AccountView,
    maker: &Maker,
    terms: &TermsAccount,
) -> Result<MakerMarket, ProgramError> {
    let mut mm = load_maker_market(program_id, a)?;
    if mm.maker != maker.key || mm.market != terms.market || mm.days != terms.days {
        return Err(bad());
    }
    mm.state = mm.priced(terms);
    Ok(mm)
}

pub(crate) fn check_token_program(config: &Config, token_program: &AccountView) -> ProgramResult {
    if token_program.address().as_array() != &config.token_program {
        return Err(ProgramError::IncorrectProgramId);
    }
    Ok(())
}

/// The maker's pool, its margin vault, the insurance fund and the treasury: each at its own
/// address.
pub(crate) fn check_vault(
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

/// Creates a program-derived account of `space` bytes owned by `owner`, rent-exempt, paid by
/// `payer`. An address someone sent lamports to first is topped up, allocated and assigned
/// instead, so no one can block an account by funding its address.
pub(crate) fn create_pda(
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
    if held == 0 {
        let mut data = [0u8; 52];
        data[4..12].copy_from_slice(&rent.to_le_bytes());
        data[12..20].copy_from_slice(&(space as u64).to_le_bytes());
        data[20..52].copy_from_slice(owner.as_ref());
        let accounts = [
            InstructionAccount::writable_signer(payer.address()),
            InstructionAccount::writable_signer(target.address()),
        ];
        let ix = InstructionView {
            program_id: &SYSTEM_PROGRAM_ID,
            data: &data,
            accounts: &accounts,
        };
        return invoke_signed(&ix, &[payer, target], &signers);
    }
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

/// Creates one of the program's token accounts at `seeds`, holding the mint's tokens for
/// `holder`, which is one of the program's own accounts.
pub(crate) fn create_vault(
    payer: &AccountView,
    target: &AccountView,
    mint: &AccountView,
    token_program: &AccountView,
    system: &AccountView,
    seeds: &[Seed],
    holder: &Address,
) -> ProgramResult {
    writable(target)?;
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

/// Logs an event: its name, then its fields.
pub(crate) fn log(parts: &[&[u8]]) {
    #[cfg(target_os = "solana")]
    // SAFETY: `parts` is a slice of byte slices, laid out as the (address, length) pairs the syscall reads.
    unsafe {
        pinocchio::syscalls::sol_log_data(parts.as_ptr() as *const u8, parts.len() as u64)
    };
    #[cfg(not(target_os = "solana"))]
    let _ = parts;
}

fn slot() -> Result<u64, ProgramError> {
    Ok(Clock::get()?.slot)
}

/// The cluster's time, in seconds since 1970: what a lockup and a request's wait are counted in.
pub(crate) fn time() -> Result<i64, ProgramError> {
    Ok(Clock::get()?.unix_timestamp)
}

pub(crate) fn overflow() -> ProgramError {
    PerpsError::MoneyOverflow.into()
}

// ─── money ───────────────────────────────────────────────────────────────────

/// The token accounts a position's money moves between, and the two accounts of the program
/// that hold their tokens: the maker's, for its pool and its margin vault, and the config's, for
/// the insurance fund.
struct Vaults<'a> {
    token_program: &'a AccountView,
    config: &'a AccountView,
    config_bump: u8,
    maker: &'a AccountView,
    maker_key: [u8; 32],
    maker_bump: u8,
    pool: &'a AccountView,
    margin: &'a AccountView,
    insurance: &'a AccountView,
}

impl<'a> Vaults<'a> {
    /// The accounts, each checked: the token program is the config's, and each vault is at its
    /// own address.
    #[allow(clippy::too_many_arguments)]
    fn check(
        program_id: &Address,
        config: &Config,
        config_account: &'a AccountView,
        maker: &Maker,
        maker_account: &'a AccountView,
        token_program: &'a AccountView,
        pool: &'a AccountView,
        margin: &'a AccountView,
        insurance: &'a AccountView,
    ) -> Result<Self, ProgramError> {
        check_token_program(config, token_program)?;
        for vault in [pool, margin, insurance] {
            writable(vault)?;
        }
        check_vault(program_id, pool, POOL_SEED, &maker.key, maker.pool_bump)?;
        check_vault(
            program_id,
            margin,
            MARGIN_SEED,
            &maker.key,
            maker.margin_bump,
        )?;
        check_vault(
            program_id,
            insurance,
            INSURANCE_SEED,
            &[],
            config.insurance_bump,
        )?;
        Ok(Vaults {
            token_program,
            config: config_account,
            config_bump: config.bump,
            maker: maker_account,
            maker_key: maker.key,
            maker_bump: maker.bump,
            pool,
            margin,
            insurance,
        })
    }

    /// Moves from one of the maker's two vaults, signed for as the maker's account.
    fn pay_from_maker(
        &self,
        source: &AccountView,
        destination: &AccountView,
        amount: i64,
    ) -> ProgramResult {
        let bump = [self.maker_bump];
        let seeds = [
            Seed::from(MAKER_SEED),
            Seed::from(self.maker_key.as_slice()),
            Seed::from(&bump),
        ];
        token::transfer(
            self.token_program,
            source,
            destination,
            self.maker,
            amount,
            &[Signer::from(&seeds)],
        )
    }

    fn pay_from_insurance(&self, destination: &AccountView, amount: i64) -> ProgramResult {
        let bump = [self.config_bump];
        let seeds = [Seed::from(CONFIG_SEED), Seed::from(&bump)];
        token::transfer(
            self.token_program,
            self.insurance,
            destination,
            self.config,
            amount,
            &[Signer::from(&seeds)],
        )
    }

    /// Carries out what the rules decided. Money comes into the margin vault first (from the
    /// trader, from the insurance fund, from the pool when it pays) and leaves it after (to the
    /// pool, the trader, the keeper, the insurance fund), so the vault ends holding exactly the
    /// position's new margin in place of its old one. `trader` signs for what the trader pays.
    fn pay(
        &self,
        config: &Config,
        flows: &Flows,
        trader_tokens: &AccountView,
        trader: Option<&AccountView>,
        keeper_tokens: Option<&AccountView>,
    ) -> ProgramResult {
        if flows.from_trader > 0 {
            let trader = trader.ok_or(ProgramError::MissingRequiredSignature)?;
            token::transfer(
                self.token_program,
                trader_tokens,
                self.margin,
                trader,
                flows.from_trader,
                &[],
            )?;
        }
        self.pay_from_insurance(self.margin, flows.from_insurance)?;
        if flows.to_pool < 0 {
            let owed = flows.to_pool.checked_neg().ok_or_else(overflow)?;
            // a profit is paid from the maker's pool: if the pool cannot pay it, the close waits
            // for the pool to be funded or for `reduce_maker`
            if token::balance(self.pool, &config.token_program, &config.mint)? < owed {
                return Err(PerpsError::PoolShort.into());
            }
            self.pay_from_maker(self.pool, self.margin, owed)?;
        } else {
            self.pay_from_maker(self.margin, self.pool, flows.to_pool)?;
        }
        self.pay_from_maker(self.margin, trader_tokens, flows.to_trader)?;
        if flows.to_keeper > 0 {
            let keeper = keeper_tokens.ok_or_else(bad)?;
            self.pay_from_maker(self.margin, keeper, flows.to_keeper)?;
        }
        self.pay_from_maker(self.margin, self.insurance, flows.to_insurance)
    }
}

/// Computes this market's part of what its maker's pool must hold, at the current terms, mark
/// and positions, and moves the maker's totals by the change.
fn refresh(mm: &mut MakerMarket, maker: &mut Maker, terms: &TermsAccount) -> ProgramResult {
    let (required, floor, owed) = match terms.mark {
        // nothing has traded in a market with no mark
        None => (0, 0, 0),
        Some(mark) => {
            let rules = terms.terms();
            let mut part = Cover::default();
            part.add(mm.state.inventory, mm.net_lots, mm.basis, mark, &rules)
                .map_err(money)?;
            let owed =
                collateral::owed(mm.net_lots, mm.basis, mark, rules.point_value).map_err(money)?;
            (part.required, part.floor, owed)
        }
    };
    let moved = |total: i64, was: i64, now: i64| -> Result<i64, ProgramError> {
        total
            .checked_sub(was)
            .and_then(|t| t.checked_add(now))
            .ok_or_else(overflow)
    };
    maker.required_total = moved(maker.required_total, mm.required_part, required)?;
    maker.floor_total = moved(maker.floor_total, mm.floor_part, floor)?;
    maker.owed_total = moved(maker.owed_total, mm.owed_part, owed)?;
    mm.required_part = required;
    mm.floor_part = floor;
    mm.owed_part = owed;
    Ok(())
}

/// Section 20.3: moves a maker's running total of what its traders are up by `change`, where
/// the maker has opened its pool to depositors and its count has reached this market. A maker
/// with no vault keeps no total, and a market not yet counted is added whole when it is.
fn track(
    maker: &mut Maker,
    market: &Address,
    change: Result<i128, collateral::Error>,
) -> ProgramResult {
    let Some(tracking) = maker.tracking.as_mut() else {
        return Ok(());
    };
    if tracking.counts(market.as_array()) {
        tracking.ahead = tracking
            .ahead
            .checked_add(change.map_err(money)?)
            .ok_or_else(overflow)?;
    }
    Ok(())
}

/// Section 4.3: the mark from the platform's reference and every maker's fair value that is not
/// stale, and then every maker market's part of its maker's totals at the new mark. `makers` is
/// every maker in the market: its maker market and its maker, in the order of the maker markets'
/// addresses, so none is left out and none counted twice. `was` is the mark and the funding index
/// before the instruction touched either: a maker's running total moves by its traders' net lots
/// times what the two moved by, and at a roll the two cancel.
fn remark(
    program_id: &Address,
    terms: &mut TermsAccount,
    makers: &[AccountView],
    now: u64,
    was: (Option<i64>, i64),
) -> ProgramResult {
    if makers.len() != 2 * terms.makers as usize {
        return Err(PerpsError::BadMakers.into());
    }
    let mut fairs = [0i64; MAX_MAKERS];
    let mut count = 0;
    let mut last: Option<&Address> = None;
    for pair in makers.as_chunks::<2>().0 {
        let address = pair[0].address();
        if last.is_some_and(|before| address.as_array() <= before.as_array()) {
            return Err(PerpsError::BadMakers.into());
        }
        last = Some(address);
        let mm = load_maker_market(program_id, &pair[0])?;
        if mm.market != terms.market || mm.days != terms.days {
            return Err(PerpsError::BadMakers.into());
        }
        if collateral::fresh(&mm.state, now) {
            fairs[count] = mm.state.fair;
            count += 1;
        }
    }
    let mark = collateral::mark(
        terms.published.reference_fair,
        &mut fairs[..count],
        terms.mark,
        terms.published.mark_max_move,
    )
    .map_err(money)?;
    // A maker's update does not name its markets' terms, so it is not held to a cap when it
    // lands: a fair value outside the collar fills nothing (`load_market_of`), and the mark of
    // a market with a cap is held inside its collar here, whatever the makers published.
    let mark = terms.held(mark);
    terms.mark = Some(mark);
    terms.mark_slot = now;
    for pair in makers.as_chunks::<2>().0 {
        writable(&pair[0])?;
        writable(&pair[1])?;
        let mut mm = load_maker_market(program_id, &pair[0])?;
        let mut maker = load_maker(program_id, &pair[1])?;
        if maker.key != mm.maker {
            return Err(PerpsError::BadMakers.into());
        }
        refresh(&mut mm, &mut maker, terms)?;
        track(
            &mut maker,
            pair[0].address(),
            collateral::ahead_moved(
                mm.net_lots,
                was.0.unwrap_or(mark),
                mark,
                was.1,
                terms.funding_index,
                terms.point_value,
            ),
        )?;
        mm.store(&mut pair[0].try_borrow_mut()?);
        maker.store(&mut pair[1].try_borrow_mut()?);
    }
    log(&[
        b"mark",
        &terms.market.to_le_bytes(),
        &terms.days.to_le_bytes(),
        &mark.to_le_bytes(),
        &now.to_le_bytes(),
    ]);
    Ok(())
}

// ─── the platform ────────────────────────────────────────────────────────────

fn initialize(
    program_id: &Address,
    accounts: &[AccountView],
    platform: &[u8; 32],
    fund_target: i64,
    fund_share: i64,
) -> ProgramResult {
    let [authority, cfg, program_data, mint, insurance, treasury, token_program, system] =
        first::<8>(accounts)?;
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
            return Err(PerpsError::NotUpgradeAuthority.into());
        }
    }
    if *platform == [0u8; 32] {
        return Err(PerpsError::ZeroPlatform.into());
    }
    // the share that `revenue_share` takes: checked here, where it is set
    collateral::revenue_share(0, 0, fund_target, fund_share, 0).map_err(money)?;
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
    let (vault, insurance_bump) = Address::find_program_address(&[INSURANCE_SEED], program_id);
    if insurance.address() != &vault {
        return Err(bad());
    }
    let ib = [insurance_bump];
    create_vault(
        authority,
        insurance,
        mint,
        token_program,
        system,
        &[Seed::from(INSURANCE_SEED), Seed::from(&ib)],
        cfg.address(),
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
    Config {
        bump,
        admission_open: false,
        insurance_bump,
        treasury_bump,
        platform: *platform,
        mint: *mint.address().as_array(),
        token_program: *token_program.address().as_array(),
        ring: None,
        fund_target,
        fund_share,
        // nothing above the target until the platform sets a share (`set_fund`)
        fund_share_above: 0,
    }
    .store(&mut cfg.try_borrow_mut()?);
    log(&[b"init", platform, mint.address().as_ref()]);
    Ok(())
}

fn list_market(
    program_id: &Address,
    accounts: &[AccountView],
    (number, days): (u16, u16),
    point_value: i64,
    (floor, cap): (Option<i64>, Option<i64>),
    (bound_max_inventory, bound_slot_cap): (i64, i64),
) -> ProgramResult {
    let [platform, cfg, target, system] = first::<4>(accounts)?;
    load_for_platform(program_id, cfg, platform)?;
    writable(platform)?;
    writable(target)?;
    // the bounds, the floor and the cap are held to the fill rule's own limits, as the
    // settings of a maker inside them will be: a cap is above its floor
    let widest = Settings {
        convex_inventory: bound_max_inventory,
        slot_cap: bound_slot_cap,
        surge: 0,
        max_inventory: bound_max_inventory,
        floor,
        cap,
    };
    if days == 0 || point_value <= 0 || widest.validate().is_err() {
        return Err(PerpsError::BadSettings.into());
    }
    let (number_bytes, days_bytes) = (number.to_le_bytes(), days.to_le_bytes());
    let (address, bump) =
        Address::find_program_address(&[TERMS_SEED, &number_bytes, &days_bytes], program_id);
    if target.address() != &address {
        return Err(bad());
    }
    let b = [bump];
    let seeds = [
        Seed::from(TERMS_SEED),
        Seed::from(&number_bytes),
        Seed::from(&days_bytes),
        Seed::from(&b),
    ];
    create_pda(
        program_id,
        platform,
        target,
        system,
        &seeds,
        TermsAccount::len_for(cap),
    )?;
    TermsAccount {
        bump,
        market: number,
        days,
        floor,
        cap,
        point_value,
        bound_max_inventory,
        bound_slot_cap,
        published: Published::default(),
        terms_slot: 0,
        mark: None,
        mark_slot: 0,
        funding_index: 0,
        funding_day: 0,
        net_open: 0,
        makers: 0,
    }
    .store(&mut target.try_borrow_mut()?);
    log(&[
        b"listed",
        &number_bytes,
        &days_bytes,
        &point_value.to_le_bytes(),
    ]);
    Ok(())
}

fn publish_terms(
    program_id: &Address,
    accounts: &[AccountView],
    published: &Published,
) -> ProgramResult {
    let [platform, cfg, target] = first::<3>(accounts)?;
    load_for_platform(program_id, cfg, platform)?;
    writable(target)?;
    let mut terms = load_terms(program_id, target)?;
    let was = (terms.mark, terms.funding_index);
    // section 4.8: funding goes with the roll. A later issue day says the window has moved on:
    // a day's funding is added first, at the roll and the skew published for the day that is
    // ending. The same issue day again adds none, and an earlier one is refused.
    let issue = u64::try_from(published.issue_day).map_err(|_| PerpsError::BadTerms)?;
    let mut funded = None;
    if terms.terms_slot == 0 {
        terms.funding_day = issue; // the first terms: nothing was open to fund
    } else if issue != terms.funding_day {
        let (index, applied) = collateral::apply_funding(
            terms.funding_index,
            terms.funding_day,
            issue,
            terms.published.roll_per_day,
            terms.net_open,
            terms.published.skew_scale,
            terms.published.skew_cap,
        )
        .map_err(money)?;
        (terms.funding_index, terms.funding_day) = (index, applied);
        funded = Some(index);
        // section 18.3: the window has moved on a day, and funding has just charged the roll
        // published for the day that is ending. The mark is carried over by that same roll, so
        // the limit below is on what the roll did not say, and a position is never valued on
        // part of a move it has paid for.
        terms.mark = collateral::mark_over_roll(terms.mark, terms.published.roll_per_day);
    }
    terms.published = *published;
    terms.terms().validate().map_err(money)?;
    // the skew's two numbers as `skew` takes them, and a mark that can be published
    collateral::skew(0, published.skew_scale, published.skew_cap).map_err(money)?;
    // a fee is never negative, and never more than the margin the lot posts to open. The
    // reference is measured without a sign: the most negative number has no absolute value
    if published.mark_max_move < 0
        || published.reference_fair.unsigned_abs() > MAX_PRICE as u64
        || !(0..=published.initial_per_lot).contains(&published.fee_per_lot)
        // the reference of a market with a cap is inside its collar, as the index it follows is
        || !terms.holds(published.reference_fair)
    {
        return Err(PerpsError::BadTerms.into());
    }
    let now = slot()?;
    terms.terms_slot = now;
    remark(program_id, &mut terms, &accounts[3..], now, was)?;
    terms.store(&mut target.try_borrow_mut()?);
    log(&[
        b"terms",
        &terms.market.to_le_bytes(),
        &terms.days.to_le_bytes(),
        &published.initial_per_lot.to_le_bytes(),
        &published.maintenance_per_lot.to_le_bytes(),
        &published.reference_fair.to_le_bytes(),
        &published.fee_per_lot.to_le_bytes(),
        &published.issue_day.to_le_bytes(),
    ]);
    if let Some(index) = funded {
        log(&[
            b"funding",
            &terms.market.to_le_bytes(),
            &terms.days.to_le_bytes(),
            &index.to_le_bytes(),
            &terms.funding_day.to_le_bytes(),
        ]);
    }
    Ok(())
}

fn admit_maker(
    program_id: &Address,
    accounts: &[AccountView],
    key: &[u8; 32],
    admitted: bool,
) -> ProgramResult {
    let [who, cfg, target, pool, margin, mint, token_program, system] = first::<8>(accounts)?;
    let config = load_config(program_id, cfg)?;
    signer(who)?;
    // the platform admits and takes admission away. While admission is open, a maker may also
    // admit itself, unless the platform took its admission away: then only the platform admits
    // it again.
    let by_platform = who.address().as_array() == &config.platform;
    let by_itself = config.admission_open && admitted && who.address().as_array() == key;
    if !by_platform && !by_itself {
        return Err(PerpsError::NotPlatform.into());
    }
    writable(target)?;
    if *key == [0u8; 32] {
        return Err(PerpsError::NotMaker.into());
    }
    if target.owned_by(program_id) {
        let mut maker = load_maker(program_id, target)?;
        if &maker.key != key {
            return Err(bad());
        }
        if by_platform {
            maker.barred = !admitted;
        } else if maker.barred {
            return Err(PerpsError::Barred.into());
        }
        maker.admitted = admitted;
        maker.store(&mut target.try_borrow_mut()?);
    } else {
        writable(who)?;
        check_token_program(&config, token_program)?;
        if mint.address().as_array() != &config.mint {
            return Err(PerpsError::BadMint.into());
        }
        let (address, bump) = Address::find_program_address(&[MAKER_SEED, key], program_id);
        let (pool_address, pool_bump) =
            Address::find_program_address(&[POOL_SEED, key], program_id);
        let (margin_address, margin_bump) =
            Address::find_program_address(&[MARGIN_SEED, key], program_id);
        if target.address() != &address
            || pool.address() != &pool_address
            || margin.address() != &margin_address
        {
            return Err(bad());
        }
        let b = [bump];
        let seeds = [
            Seed::from(MAKER_SEED),
            Seed::from(key.as_slice()),
            Seed::from(&b),
        ];
        create_pda(program_id, who, target, system, &seeds, Maker::LEN)?;
        for (vault, seed, vault_bump) in [
            (pool, POOL_SEED, pool_bump),
            (margin, MARGIN_SEED, margin_bump),
        ] {
            let vb = [vault_bump];
            let seeds = [
                Seed::from(seed),
                Seed::from(key.as_slice()),
                Seed::from(&vb),
            ];
            create_vault(
                who,
                vault,
                mint,
                token_program,
                system,
                &seeds,
                target.address(),
            )?;
        }
        Maker {
            bump,
            admitted,
            barred: !admitted,
            pool_bump,
            margin_bump,
            key: *key,
            sequence: 0,
            markets: 0,
            required_total: 0,
            floor_total: 0,
            owed_total: 0,
            tracking: None,
        }
        .store(&mut target.try_borrow_mut()?);
    }
    log(&[b"maker", key, &[u8::from(admitted)]]);
    Ok(())
}

fn set_admission_open(program_id: &Address, accounts: &[AccountView], open: bool) -> ProgramResult {
    let [platform, cfg] = first::<2>(accounts)?;
    let mut config = load_for_platform(program_id, cfg, platform)?;
    writable(cfg)?;
    config.admission_open = open;
    config.store(&mut cfg.try_borrow_mut()?);
    log(&[b"admission", &[u8::from(open)]]);
    Ok(())
}

/// Section 18.2: the platform sets the insurance fund's target and its two shares of the
/// protocol's revenue, below the target and from it up. So the target can follow open interest,
/// which the platform reads from the makers' markets. It moves no money: nothing leaves the
/// fund but what sections 4.5 and 4.7 pay out of it.
fn set_fund(
    program_id: &Address,
    accounts: &[AccountView],
    fund_target: i64,
    fund_share: i64,
    fund_share_above: i64,
) -> ProgramResult {
    let [platform, cfg] = first::<2>(accounts)?;
    let mut config = load_for_platform(program_id, cfg, platform)?;
    writable(cfg)?;
    // what `revenue_share` takes: checked here, where it is set
    collateral::revenue_share(0, 0, fund_target, fund_share, fund_share_above).map_err(money)?;
    config.fund_target = fund_target;
    config.fund_share = fund_share;
    config.fund_share_above = fund_share_above;
    config.store(&mut cfg.try_borrow_mut()?);
    log(&[
        b"fund",
        &fund_target.to_le_bytes(),
        &fund_share.to_le_bytes(),
        &fund_share_above.to_le_bytes(),
    ]);
    Ok(())
}

fn set_ring(
    program_id: &Address,
    accounts: &[AccountView],
    ring: Option<&[u8; 32]>,
) -> ProgramResult {
    let [platform, cfg] = first::<2>(accounts)?;
    let mut config = load_for_platform(program_id, cfg, platform)?;
    writable(cfg)?;
    if ring == Some(&[0u8; 32]) {
        return Err(PerpsError::NotRing.into());
    }
    config.ring = ring.copied();
    config.store(&mut cfg.try_borrow_mut()?);
    log(&[b"ring", ring.map_or(&[][..], |r| &r[..])]);
    Ok(())
}

fn fund_insurance(program_id: &Address, accounts: &[AccountView], amount: i64) -> ProgramResult {
    let [payer, cfg, insurance, source, token_program] = first::<5>(accounts)?;
    let config = load_config(program_id, cfg)?;
    signer(payer)?;
    check_token_program(&config, token_program)?;
    writable(insurance)?;
    check_vault(
        program_id,
        insurance,
        INSURANCE_SEED,
        &[],
        config.insurance_bump,
    )?;
    if amount <= 0 {
        return Err(PerpsError::BadAmount.into());
    }
    token::transfer(token_program, source, insurance, payer, amount, &[])?;
    log(&[b"insured", &amount.to_le_bytes()]);
    Ok(())
}

/// The platform takes what the protocol has earned out of the treasury. It cannot take anything
/// out of the insurance fund.
fn withdraw_treasury(program_id: &Address, accounts: &[AccountView], amount: i64) -> ProgramResult {
    let [platform, cfg, treasury, destination, token_program] = first::<5>(accounts)?;
    let config = load_for_platform(program_id, cfg, platform)?;
    check_token_program(&config, token_program)?;
    writable(treasury)?;
    check_vault(
        program_id,
        treasury,
        TREASURY_SEED,
        &[],
        config.treasury_bump,
    )?;
    if amount <= 0 {
        return Err(PerpsError::BadAmount.into());
    }
    let bump = [config.bump];
    let seeds = [Seed::from(CONFIG_SEED), Seed::from(&bump)];
    token::transfer(
        token_program,
        treasury,
        destination,
        cfg,
        amount,
        &[Signer::from(&seeds)],
    )?;
    log(&[b"earned", &amount.to_le_bytes()]);
    Ok(())
}

// ─── a maker ─────────────────────────────────────────────────────────────────

fn fund_pool(program_id: &Address, accounts: &[AccountView], amount: i64) -> ProgramResult {
    let [payer, cfg, target, pool, source, token_program] = first::<6>(accounts)?;
    let config = load_config(program_id, cfg)?;
    signer(payer)?;
    check_token_program(&config, token_program)?;
    let maker = load_maker(program_id, target)?;
    writable(pool)?;
    check_vault(program_id, pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    if amount <= 0 {
        return Err(PerpsError::BadAmount.into());
    }
    token::transfer(token_program, source, pool, payer, amount, &[])?;
    log(&[b"funded", &maker.key, &amount.to_le_bytes()]);
    Ok(())
}

fn withdraw_pool(program_id: &Address, accounts: &[AccountView], amount: i64) -> ProgramResult {
    let [key, cfg, target, pool, destination, token_program] = first::<6>(accounts)?;
    let config = load_config(program_id, cfg)?;
    let maker = load_for_maker(program_id, target, key)?;
    // section 20.4: once the pool has shares in issue it is not the maker's alone, and the
    // maker takes money out as any holder does, by selling its own shares back
    if maker.tracking.is_some_and(|tracking| tracking.shared) {
        return Err(PerpsError::PoolShared.into());
    }
    check_token_program(&config, token_program)?;
    writable(pool)?;
    check_vault(program_id, pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    token::check_owned_by(destination, &config.token_program, &config.mint, &maker.key)?;
    let held = token::balance(pool, &config.token_program, &config.mint)?;
    let cover = Cover {
        required: maker.required_total,
        floor: maker.floor_total,
    };
    if amount <= 0 {
        return Err(PerpsError::BadAmount.into());
    }
    // section 4.6: only while what stays is at least what the pool must hold
    if !cover.may_withdraw(held, amount) {
        return Err(PerpsError::PoolShort.into());
    }
    let bump = [maker.bump];
    let seeds = [
        Seed::from(MAKER_SEED),
        Seed::from(maker.key.as_slice()),
        Seed::from(&bump),
    ];
    token::transfer(
        token_program,
        pool,
        destination,
        target,
        amount,
        &[Signer::from(&seeds)],
    )?;
    log(&[b"withdrawn", &maker.key, &amount.to_le_bytes()]);
    Ok(())
}

fn open_market(
    program_id: &Address,
    accounts: &[AccountView],
    chosen: &MakerSettings,
) -> ProgramResult {
    let [key, cfg, terms_account, maker_account, target, system] = first::<6>(accounts)?;
    load_config(program_id, cfg)?;
    let mut maker = load_for_maker(program_id, maker_account, key)?;
    if !maker.admitted {
        return Err(PerpsError::NotAdmitted.into());
    }
    writable(key)?;
    writable(terms_account)?;
    writable(maker_account)?;
    writable(target)?;
    let mut terms = load_terms(program_id, terms_account)?;
    // the maker's own settings, inside the platform's bounds, with the market's floor
    if chosen.max_inventory > terms.bound_max_inventory || chosen.slot_cap > terms.bound_slot_cap {
        return Err(PerpsError::OutOfBounds.into());
    }
    if terms.makers as usize >= MAX_MAKERS {
        return Err(PerpsError::BadMakers.into());
    }
    let state = Market::new(Settings {
        convex_inventory: chosen.convex_inventory,
        slot_cap: chosen.slot_cap,
        surge: chosen.surge,
        max_inventory: chosen.max_inventory,
        floor: terms.floor,
        // the market's cap is the terms' alone: each fill takes it from there
        cap: None,
    })
    .map_err(rule)?;
    let (number_bytes, days_bytes) = (terms.market.to_le_bytes(), terms.days.to_le_bytes());
    let (address, bump) = Address::find_program_address(
        &[MARKET_SEED, &maker.key, &number_bytes, &days_bytes],
        program_id,
    );
    if target.address() != &address {
        return Err(bad());
    }
    let b = [bump];
    let seeds = [
        Seed::from(MARKET_SEED),
        Seed::from(maker.key.as_slice()),
        Seed::from(&number_bytes),
        Seed::from(&days_bytes),
        Seed::from(&b),
    ];
    create_pda(program_id, key, target, system, &seeds, MakerMarket::LEN)?;
    MakerMarket {
        bump,
        market: terms.market,
        days: terms.days,
        maker: maker.key,
        state,
        basis: 0,
        net_lots: 0,
        required_part: 0,
        floor_part: 0,
        owed_part: 0,
    }
    .store(&mut target.try_borrow_mut()?);
    terms.makers += 1;
    maker.markets += 1;
    // a new market has nothing open: where the count has passed its address it is in the
    // running total already, at nothing
    if let Some(tracking) = maker.tracking.as_mut() {
        if tracking.counts(target.address().as_array()) {
            tracking.counted += 1;
        }
    }
    terms.store(&mut terms_account.try_borrow_mut()?);
    maker.store(&mut maker_account.try_borrow_mut()?);
    log(&[b"opened", &maker.key, &number_bytes, &days_bytes]);
    Ok(())
}

fn publish_update(
    program_id: &Address,
    accounts: &[AccountView],
    sequence: u64,
    entries: &[u8],
) -> ProgramResult {
    let [key, maker_account] = first::<2>(accounts)?;
    let maker = load_for_maker(program_id, maker_account, key)?;
    publish_for(
        program_id,
        maker,
        maker_account,
        &accounts[2..],
        sequence,
        entries,
        None,
    )
}

/// The same, signed by the maker's quoting key: the quoter's account names the maker and the
/// key, and nothing else of the maker's is touched.
fn publish_quoted(
    program_id: &Address,
    accounts: &[AccountView],
    sequence: u64,
    entries: &[u8],
) -> ProgramResult {
    let [key, quoter_account, maker_account] = first::<3>(accounts)?;
    let (maker, attested) = load_for_quoter(program_id, quoter_account, maker_account, key)?;
    // an attested key publishes until its expiry, and within the bounds it was registered with
    crate::attest::check_live(&attested)?;
    publish_for(
        program_id,
        maker,
        maker_account,
        &accounts[3..],
        sequence,
        entries,
        attested.live.then_some(attested.bounds),
    )
}

/// An update applied to the maker's markets, once whoever signed it has been found to speak
/// for the maker.
fn publish_for(
    program_id: &Address,
    mut maker: Maker,
    maker_account: &AccountView,
    markets: &[AccountView],
    sequence: u64,
    entries: &[u8],
    bounds: Option<crate::state::AttestBounds>,
) -> ProgramResult {
    writable(maker_account)?;
    let count = entries.len() / ENTRY_LEN;
    if markets.len() != count {
        return Err(PerpsError::BadEntries.into());
    }
    // exactly one more than this maker's last update: it can be neither replayed nor skipped
    check_sequence(maker.sequence, sequence).map_err(rule)?;
    let now = slot()?;
    for (account, bytes) in markets.iter().zip(entries.as_chunks::<ENTRY_LEN>().0) {
        writable(account)?;
        let mut mm = load_maker_market(program_id, account)?;
        if mm.maker != maker.key {
            return Err(PerpsError::NotMaker.into());
        }
        let update = instruction::entry(bytes);
        if let Some(bounds) = &bounds {
            crate::attest::check_update(bounds, &mm.state, &update)?;
        }
        // a market named twice in one update is refused here: its sequence is already this one
        mm.state
            .apply_update(sequence, now, &update)
            .map_err(rule)?;
        mm.store(&mut account.try_borrow_mut()?);
    }
    maker.sequence = sequence;
    maker.store(&mut maker_account.try_borrow_mut()?);
    log(&[
        b"update",
        &maker.key,
        &sequence.to_le_bytes(),
        &now.to_le_bytes(),
        &[count as u8],
    ]);
    Ok(())
}

fn set_paused(program_id: &Address, accounts: &[AccountView], paused: bool) -> ProgramResult {
    let [key, maker_account, target] = first::<3>(accounts)?;
    let maker = load_for_maker(program_id, maker_account, key)?;
    pause_for(program_id, &maker, target, paused)
}

/// The same, signed by the maker's quoting key.
fn set_paused_quoted(
    program_id: &Address,
    accounts: &[AccountView],
    paused: bool,
) -> ProgramResult {
    let [key, quoter_account, maker_account, target] = first::<4>(accounts)?;
    let (maker, attested) = load_for_quoter(program_id, quoter_account, maker_account, key)?;
    // pausing only ever stops exposure, so an attested key may pause past its expiry; it may
    // resume only while it is live
    if !paused {
        crate::attest::check_live(&attested)?;
    }
    pause_for(program_id, &maker, target, paused)
}

/// A maker names the key that may publish its curves and pause its markets, or with all zeros
/// takes it away. Only the maker's own key does this. The quoter's account is made at the
/// first, paid for by the maker, and kept after. While the platform requires attested quoting
/// keys, a key is named only with `RegisterAttestedQuoter`, and this only takes one away.
fn set_quoter(program_id: &Address, accounts: &[AccountView], quoter: &[u8; 32]) -> ProgramResult {
    let [key, maker_account, target, system, settings] = first::<5>(accounts)?;
    let maker = load_for_maker(program_id, maker_account, key)?;
    writable(target)?;
    let required = crate::attest::settings_if_set(program_id, settings)?
        .is_some_and(|settings| settings.required);
    if required && quoter != &[0u8; 32] {
        return Err(PerpsError::NotAttested.into());
    }
    // the maker's own key needs no second name, and is never one that can only quote
    if quoter == &maker.key {
        return Err(bad());
    }
    let (address, bump) = Address::find_program_address(&[QUOTER_SEED, &maker.key], program_id);
    if target.address() != &address {
        return Err(bad());
    }
    let mut attested = crate::state::Attested::default();
    if target.owned_by(program_id) {
        attested = crate::attest::load_quoter(program_id, target)?.1;
    } else {
        writable(key)?;
        let b = [bump];
        let seeds = [
            Seed::from(QUOTER_SEED),
            Seed::from(maker.key.as_slice()),
            Seed::from(&b),
        ];
        create_pda(program_id, key, target, system, &seeds, QuoterEntry::LEN)?;
    }
    // a plain key, or none, is not the attested one: the nonce stays for the next registration
    attested.live = false;
    crate::attest::store_quoter(
        target,
        &QuoterEntry {
            bump,
            maker: maker.key,
            quoter: *quoter,
        },
        &attested,
    )?;
    log(&[b"quoter", &maker.key, quoter]);
    Ok(())
}

fn pause_for(
    program_id: &Address,
    maker: &Maker,
    target: &AccountView,
    paused: bool,
) -> ProgramResult {
    writable(target)?;
    let mut mm = load_maker_market(program_id, target)?;
    if mm.maker != maker.key {
        return Err(PerpsError::NotMaker.into());
    }
    mm.state.set_paused(paused);
    mm.store(&mut target.try_borrow_mut()?);
    log(&[
        b"paused",
        &maker.key,
        &mm.market.to_le_bytes(),
        &mm.days.to_le_bytes(),
        &[u8::from(paused)],
    ]);
    Ok(())
}

// ─── a trader ────────────────────────────────────────────────────────────────

/// Whether a maker's curve may only reduce its exposure now: it is no longer admitted, or its
/// pool holds less than it must (sections 4.6 and 4.7).
fn reduce_only(maker: &Maker, pool: i64) -> bool {
    let cover = Cover {
        required: maker.required_total,
        floor: maker.floor_total,
    };
    !maker.admitted || !cover.may_add_exposure(pool)
}

fn trade(
    program_id: &Address,
    accounts: &[AccountView],
    side: Side,
    lots: i64,
    limit_price: Option<i64>,
    expected_sequence: Option<u64>,
) -> ProgramResult {
    let [trader, cfg, terms_account, maker_account, target, held, trader_tokens, pool, margin, insurance, treasury, token_program, system, tag_account, limits_account] =
        first::<15>(accounts)?;
    signer(trader)?;
    for account in [
        terms_account,
        maker_account,
        target,
        held,
        trader_tokens,
        treasury,
    ] {
        writable(account)?;
    }
    let config = load_config(program_id, cfg)?;
    check_vault(
        program_id,
        treasury,
        TREASURY_SEED,
        &[],
        config.treasury_bump,
    )?;
    let mut terms = load_terms(program_id, terms_account)?;
    let mark = terms.mark.ok_or(PerpsError::NoMark)?;
    let mut maker = load_maker(program_id, maker_account)?;
    let mut mm = load_market_of(program_id, target, &maker, &terms)?;
    let vaults = Vaults::check(
        program_id,
        &config,
        cfg,
        &maker,
        maker_account,
        token_program,
        pool,
        margin,
        insurance,
    )?;
    let who = trader.address().as_array();
    token::check_owned_by(trader_tokens, &config.token_program, &config.mint, who)?;
    let (number_bytes, days_bytes) = (terms.market.to_le_bytes(), terms.days.to_le_bytes());
    // the maker's guards on its book: its tag on this trader, and its limits in this market
    let tagged = crate::limits::is_tagged(program_id, tag_account, &maker.key, who)?;
    let mut limits = crate::limits::limits_of(
        program_id,
        limits_account,
        &maker.key,
        terms.market,
        terms.days,
    )?;

    // the trader's position: opened at their cost on a first trade, checked on every later one
    let mut position = if held.owned_by(program_id) {
        let position = load_position(program_id, held)?;
        if &position.trader != who
            || position.maker != maker.key
            || position.market != terms.market
            || position.days != terms.days
        {
            return Err(bad());
        }
        position
    } else {
        writable(trader)?;
        let (address, bump) = Address::find_program_address(
            &[POSITION_SEED, who, &maker.key, &number_bytes, &days_bytes],
            program_id,
        );
        if held.address() != &address {
            return Err(bad());
        }
        let b = [bump];
        let seeds = [
            Seed::from(POSITION_SEED),
            Seed::from(who.as_slice()),
            Seed::from(maker.key.as_slice()),
            Seed::from(&number_bytes),
            Seed::from(&days_bytes),
            Seed::from(&b),
        ];
        create_pda(
            program_id,
            trader,
            held,
            system,
            &seeds,
            PositionAccount::LEN,
        )?;
        PositionAccount {
            bump,
            market: terms.market,
            days: terms.days,
            trader: *who,
            maker: maker.key,
            lots: 0,
            entry: 0,
            margin: 0,
            funding_entry: 0,
            last_sequence: 0,
        }
    };

    let now = slot()?;
    let pool_before = token::balance(pool, &config.token_program, &config.mint)?;
    let fund = token::balance(insurance, &config.token_program, &config.mint)?;
    let order = Order {
        side,
        lots,
        limit_price,
        expected_sequence,
        position: position.lots,
    };
    let inventory_before = mm.state.inventory;
    let open_before = mm.state.open_long - mm.state.open_short;
    let filled = collateral::fill(&mut mm.state, now, &order, reduce_only(&maker, pool_before))
        .map_err(rule)?;
    let signed = side.sign() * filled.lots;
    let rules = terms.terms();

    // the part of the fill that closes what the trader held, then the part that opens
    let before = position.held();
    let mut current = before;
    let mut opening = filled.lots;
    if let Some(open) = current.filter(|open| (open.lots > 0) != (signed > 0)) {
        let closed = opening.min(open.lots.abs());
        let (rest, flows) = collateral::decrease(
            &open,
            closed,
            filled.price,
            terms.funding_index,
            &rules,
            fund,
        )
        .map_err(money)?;
        vaults.pay(&config, &flows, trader_tokens, Some(trader), None)?;
        current = rest;
        opening -= closed;
    }
    if opening > 0 {
        let (after, flows) = collateral::increase(
            current.as_ref(),
            side.sign() * opening,
            filled.price,
            mark,
            terms.funding_index,
            &rules,
        )
        .map_err(money)?;
        vaults.pay(&config, &flows, trader_tokens, Some(trader), None)?;
        current = Some(after);
    }

    mm.basis = mm
        .basis
        .checked_add(collateral::basis_change(before.as_ref(), current.as_ref()))
        .ok_or_else(overflow)?;
    mm.net_lots = mm.net_lots.checked_add(signed).ok_or_else(overflow)?;
    terms.net_open += (mm.state.open_long - mm.state.open_short) - open_before;
    position.set(current.as_ref());
    position.last_sequence = filled.sequence;
    refresh(&mut mm, &mut maker, &terms)?;
    track(
        &mut maker,
        target.address(),
        collateral::ahead_change(
            before.as_ref(),
            current.as_ref(),
            mark,
            terms.funding_index,
            terms.point_value,
        ),
    )?;
    if let Some(limits) = limits.as_mut() {
        limits.count(
            crate::limits::day_of(time()?),
            inventory_before,
            mark,
            signed,
            filled.price,
            terms.point_value,
        )?;
    }
    crate::limits::check(
        tagged,
        limits.as_ref(),
        before.map_or(0, |open| open.lots),
        current.map_or(0, |open| open.lots),
        inventory_before,
        mm.state.inventory,
        mark,
        terms.point_value,
    )?;
    if let Some(limits) = limits.as_ref() {
        crate::limits::store_limits(limits_account, limits)?;
    }
    // section 4.6: a trade that adds to the maker's exposure fills only while its pool holds
    // what it must after the trade
    if exposure_added(inventory_before, signed) > 0
        && token::balance(pool, &config.token_program, &config.mint)? < maker.required_total
    {
        return Err(PerpsError::PoolShort.into());
    }

    // section 4.9: the taker fee, on every lot filled, after the position's own money has moved.
    // The insurance fund takes its share, one below its target and another from it up (section
    // 18.2), and the treasury the rest.
    let fee = collateral::requirement(terms.published.fee_per_lot, filled.lots).map_err(money)?;
    let fund = token::balance(insurance, &config.token_program, &config.mint)?;
    let to_fund = collateral::revenue_share(
        fee,
        fund,
        config.fund_target,
        config.fund_share,
        config.fund_share_above,
    )
    .map_err(money)?;
    token::transfer(
        token_program,
        trader_tokens,
        insurance,
        trader,
        to_fund,
        &[],
    )?;
    token::transfer(
        token_program,
        trader_tokens,
        treasury,
        trader,
        fee - to_fund,
        &[],
    )?;

    position.store(&mut held.try_borrow_mut()?);
    mm.store(&mut target.try_borrow_mut()?);
    maker.store(&mut maker_account.try_borrow_mut()?);
    terms.store(&mut terms_account.try_borrow_mut()?);
    log(&[
        b"fill",
        &maker.key,
        &number_bytes,
        &days_bytes,
        &[u8::from(side == Side::Sell)],
        &filled.lots.to_le_bytes(),
        &filled.refused.to_le_bytes(),
        &filled.price.to_le_bytes(),
        who,
        &filled.sequence.to_le_bytes(),
        &now.to_le_bytes(),
        &fee.to_le_bytes(),
    ]);
    Ok(())
}

/// The trader's own position, and their signature.
fn load_for_trader(
    program_id: &Address,
    held: &AccountView,
    trader: &AccountView,
    maker: &Maker,
) -> Result<PositionAccount, ProgramError> {
    signer(trader)?;
    writable(held)?;
    let position = load_position(program_id, held)?;
    if &position.trader != trader.address().as_array() || position.maker != maker.key {
        return Err(bad());
    }
    Ok(position)
}

fn add_margin(program_id: &Address, accounts: &[AccountView], amount: i64) -> ProgramResult {
    let [trader, cfg, maker_account, held, trader_tokens, margin, token_program] =
        first::<7>(accounts)?;
    let config = load_config(program_id, cfg)?;
    check_token_program(&config, token_program)?;
    let maker = load_maker(program_id, maker_account)?;
    let mut position = load_for_trader(program_id, held, trader, &maker)?;
    writable(margin)?;
    check_vault(
        program_id,
        margin,
        MARGIN_SEED,
        &maker.key,
        maker.margin_bump,
    )?;
    let open = position.held().ok_or(PerpsError::NoPosition)?;
    let (after, flows) = collateral::add_margin(&open, amount).map_err(money)?;
    token::transfer(
        token_program,
        trader_tokens,
        margin,
        trader,
        flows.from_trader,
        &[],
    )?;
    position.set(Some(&after));
    position.store(&mut held.try_borrow_mut()?);
    log(&[b"margin", &position.trader, &amount.to_le_bytes()]);
    Ok(())
}

fn remove_margin(program_id: &Address, accounts: &[AccountView], amount: i64) -> ProgramResult {
    let [trader, cfg, terms_account, maker_account, held, trader_tokens, margin, token_program] =
        first::<8>(accounts)?;
    let config = load_config(program_id, cfg)?;
    check_token_program(&config, token_program)?;
    let terms = load_terms(program_id, terms_account)?;
    let maker = load_maker(program_id, maker_account)?;
    let mut position = load_for_trader(program_id, held, trader, &maker)?;
    if position.market != terms.market || position.days != terms.days {
        return Err(bad());
    }
    writable(margin)?;
    check_vault(
        program_id,
        margin,
        MARGIN_SEED,
        &maker.key,
        maker.margin_bump,
    )?;
    token::check_owned_by(
        trader_tokens,
        &config.token_program,
        &config.mint,
        &position.trader,
    )?;
    let open = position.held().ok_or(PerpsError::NoPosition)?;
    let mark = terms.mark.ok_or(PerpsError::NoMark)?;
    let (after, flows) =
        collateral::remove_margin(&open, amount, mark, terms.funding_index, &terms.terms())
            .map_err(money)?;
    let bump = [maker.bump];
    let seeds = [
        Seed::from(MAKER_SEED),
        Seed::from(maker.key.as_slice()),
        Seed::from(&bump),
    ];
    token::transfer(
        token_program,
        margin,
        trader_tokens,
        maker_account,
        flows.to_trader,
        &[Signer::from(&seeds)],
    )?;
    position.set(Some(&after));
    position.store(&mut held.try_borrow_mut()?);
    log(&[
        b"margin",
        &position.trader,
        &amount.checked_neg().ok_or_else(overflow)?.to_le_bytes(),
    ]);
    Ok(())
}

// ─── a keeper ────────────────────────────────────────────────────────────────

fn update_mark(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [target] = first::<1>(accounts)?;
    writable(target)?;
    let mut terms = load_terms(program_id, target)?;
    if terms.terms_slot == 0 {
        return Err(PerpsError::NoMark.into());
    }
    let now = slot()?;
    let was = (terms.mark, terms.funding_index);
    remark(program_id, &mut terms, &accounts[1..], now, was)?;
    terms.store(&mut target.try_borrow_mut()?);
    Ok(())
}

/// What a liquidation and a reduction share: the keeper, the market, the position and its
/// trader's tokens, all checked, and the money accounts.
struct Closing<'a> {
    config: Config,
    terms: TermsAccount,
    maker: Maker,
    mm: MakerMarket,
    position: PositionAccount,
    vaults: Vaults<'a>,
}

#[allow(clippy::too_many_arguments)]
fn closing<'a>(
    program_id: &Address,
    keeper: &AccountView,
    cfg: &'a AccountView,
    terms_account: &AccountView,
    maker_account: &'a AccountView,
    target: &AccountView,
    held: &AccountView,
    trader_tokens: &AccountView,
    pool: &'a AccountView,
    margin: &'a AccountView,
    insurance: &'a AccountView,
    token_program: &'a AccountView,
) -> Result<Closing<'a>, ProgramError> {
    signer(keeper)?;
    for account in [terms_account, maker_account, target, held, trader_tokens] {
        writable(account)?;
    }
    let config = load_config(program_id, cfg)?;
    let terms = load_terms(program_id, terms_account)?;
    let maker = load_maker(program_id, maker_account)?;
    let mm = load_market_of(program_id, target, &maker, &terms)?;
    let position = load_position(program_id, held)?;
    if position.maker != maker.key || position.market != terms.market || position.days != terms.days
    {
        return Err(bad());
    }
    // what is left goes to the position's own trader, wherever the keeper would send it
    token::check_owned_by(
        trader_tokens,
        &config.token_program,
        &config.mint,
        &position.trader,
    )?;
    let vaults = Vaults::check(
        program_id,
        &config,
        cfg,
        &maker,
        maker_account,
        token_program,
        pool,
        margin,
        insurance,
    )?;
    Ok(Closing {
        config,
        terms,
        maker,
        mm,
        position,
        vaults,
    })
}

fn liquidate(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [keeper, cfg, terms_account, maker_account, target, held, trader_tokens, keeper_tokens, pool, margin, insurance, token_program] =
        first::<12>(accounts)?;
    let Closing {
        config,
        mut terms,
        mut maker,
        mut mm,
        mut position,
        vaults,
    } = closing(
        program_id,
        keeper,
        cfg,
        terms_account,
        maker_account,
        target,
        held,
        trader_tokens,
        pool,
        margin,
        insurance,
        token_program,
    )?;
    writable(keeper_tokens)?;
    token::check_owned_by(
        keeper_tokens,
        &config.token_program,
        &config.mint,
        keeper.address().as_array(),
    )?;
    let open = position.held().ok_or(PerpsError::NoPosition)?;
    let mark = terms.mark.ok_or(PerpsError::NoMark)?;
    let rules = terms.terms();
    let now = slot()?;
    let pool_before = token::balance(pool, &config.token_program, &config.mint)?;
    let fund = token::balance(insurance, &config.token_program, &config.mint)?;

    // the size comes from the mark: refused here if the position is healthy
    let closed =
        collateral::size_to_close(&open, mark, terms.funding_index, &rules).map_err(money)?;
    // the part closed fills against the maker's curve, like any trade, and at the mark when the
    // curve refuses. A maker whose curve may only reduce is priced as a paused one.
    let open_before = mm.state.open_long - mm.state.open_short;
    let paused = mm.state.paused;
    mm.state.paused = paused || reduce_only(&maker, pool_before);
    let exit = collateral::exit_on_market(&mut mm.state, now, open.lots, closed, mark);
    mm.state.paused = paused;
    let exit = exit.map_err(money)?;
    let (rest, flows, closed) =
        collateral::liquidate(&open, mark, exit, terms.funding_index, &rules, fund)
            .map_err(money)?;
    vaults.pay(&config, &flows, trader_tokens, None, Some(keeper_tokens))?;

    mm.basis = mm
        .basis
        .checked_add(collateral::basis_change(Some(&open), rest.as_ref()))
        .ok_or_else(overflow)?;
    mm.net_lots = mm
        .net_lots
        .checked_add(-open.lots.signum() * closed)
        .ok_or_else(overflow)?;
    terms.net_open += (mm.state.open_long - mm.state.open_short) - open_before;
    position.set(rest.as_ref());
    refresh(&mut mm, &mut maker, &terms)?;
    track(
        &mut maker,
        target.address(),
        collateral::ahead_change(
            Some(&open),
            rest.as_ref(),
            mark,
            terms.funding_index,
            terms.point_value,
        ),
    )?;

    position.store(&mut held.try_borrow_mut()?);
    mm.store(&mut target.try_borrow_mut()?);
    maker.store(&mut maker_account.try_borrow_mut()?);
    terms.store(&mut terms_account.try_borrow_mut()?);
    log(&[
        b"liquidated",
        &maker.key,
        &terms.market.to_le_bytes(),
        &terms.days.to_le_bytes(),
        &position.trader,
        // the part of the position closed, signed as the position was: a long is positive
        &(open.lots.signum() * closed).to_le_bytes(),
        &exit.to_le_bytes(),
        &flows.to_keeper.to_le_bytes(),
        &flows.to_insurance.to_le_bytes(),
        &flows.from_insurance.to_le_bytes(),
        &flows.maker_bears.to_le_bytes(),
    ]);
    Ok(())
}

fn reduce_maker(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [keeper, cfg, terms_account, maker_account, target, held, trader_tokens, pool, margin, insurance, token_program] =
        first::<11>(accounts)?;
    let Closing {
        config,
        mut terms,
        mut maker,
        mut mm,
        mut position,
        vaults,
    } = closing(
        program_id,
        keeper,
        cfg,
        terms_account,
        maker_account,
        target,
        held,
        trader_tokens,
        pool,
        margin,
        insurance,
        token_program,
    )?;
    let open = position.held().ok_or(PerpsError::NoPosition)?;
    let mark = terms.mark.ok_or(PerpsError::NoMark)?;
    let pool_before = token::balance(pool, &config.token_program, &config.mint)?;
    let fund = token::balance(insurance, &config.token_program, &config.mint)?;
    // section 4.7: only while the maker's pool is below its floor
    let cover = Cover {
        required: maker.required_total,
        floor: maker.floor_total,
    };
    if !cover.reduce_only(pool_before) {
        return Err(PerpsError::PoolCovered.into());
    }
    let flows = collateral::reduce(
        &open,
        mark,
        terms.funding_index,
        &terms.terms(),
        pool_before,
        fund,
        maker.owed_total,
    )
    .map_err(money)?;
    // the position closes whole at the mark, and its maker takes the other side
    let open_before = mm.state.open_long - mm.state.open_short;
    collateral::take_at_mark(&mut mm.state, -open.lots, open.lots).map_err(money)?;
    vaults.pay(&config, &flows, trader_tokens, None, None)?;

    mm.basis = mm
        .basis
        .checked_add(collateral::basis_change(Some(&open), None))
        .ok_or_else(overflow)?;
    mm.net_lots = mm.net_lots.checked_sub(open.lots).ok_or_else(overflow)?;
    terms.net_open += (mm.state.open_long - mm.state.open_short) - open_before;
    position.set(None);
    refresh(&mut mm, &mut maker, &terms)?;
    track(
        &mut maker,
        target.address(),
        collateral::ahead_change(
            Some(&open),
            None,
            mark,
            terms.funding_index,
            terms.point_value,
        ),
    )?;

    position.store(&mut held.try_borrow_mut()?);
    mm.store(&mut target.try_borrow_mut()?);
    maker.store(&mut maker_account.try_borrow_mut()?);
    terms.store(&mut terms_account.try_borrow_mut()?);
    log(&[
        b"reduced",
        &maker.key,
        &terms.market.to_le_bytes(),
        &terms.days.to_le_bytes(),
        &position.trader,
        &open.lots.to_le_bytes(),
        &mark.to_le_bytes(),
        &flows.to_trader.to_le_bytes(),
        &flows.from_insurance.to_le_bytes(),
        &flows.unpaid.to_le_bytes(),
    ]);
    Ok(())
}

// ─── the ring ────────────────────────────────────────────────────────────────

/// Hands what an entry point did back to the program that called: the ring holds its proof to it.
fn hand_back(values: &[i64]) {
    let mut data = [0u8; 80];
    let len = values.len() * 8;
    for (chunk, value) in data.as_chunks_mut::<8>().0.iter_mut().zip(values) {
        chunk.copy_from_slice(&value.to_le_bytes());
    }
    #[cfg(target_os = "solana")]
    // SAFETY: `data` is 80 initialized bytes, alive for the call, and `len` is at most 80.
    unsafe {
        pinocchio::syscalls::sol_set_return_data(data.as_ptr(), len as u64)
    };
    #[cfg(not(target_os = "solana"))]
    let _ = (data, len);
}

/// The accounts every ring entry point takes, each checked: the caller is the one ring the
/// platform registered and it signed, the vaults are at their own addresses, and the till is a
/// token account of the mint that the ring's address holds.
struct RingAccounts<'a> {
    ring: &'a AccountView,
    config_account: &'a AccountView,
    config: Config,
    terms_account: &'a AccountView,
    maker_account: &'a AccountView,
    target: &'a AccountView,
    pool: &'a AccountView,
    till: &'a AccountView,
    insurance: &'a AccountView,
    treasury: &'a AccountView,
    token_program: &'a AccountView,
}

impl<'a> RingAccounts<'a> {
    fn check(program_id: &Address, accounts: &'a [AccountView]) -> Result<Self, ProgramError> {
        let [ring, cfg, terms_account, maker_account, target, pool, till, insurance, treasury, token_program] =
            first::<10>(accounts)?;
        let config = load_config(program_id, cfg)?;
        signer(ring)?;
        // only the one ring the platform registered: its address is what vouches for the position
        // it names, which the program cannot see
        if config.ring.as_ref() != Some(ring.address().as_array()) {
            return Err(PerpsError::NotRing.into());
        }
        for account in [
            terms_account,
            maker_account,
            target,
            till,
            insurance,
            treasury,
        ] {
            writable(account)?;
        }
        check_token_program(&config, token_program)?;
        check_vault(
            program_id,
            insurance,
            INSURANCE_SEED,
            &[],
            config.insurance_bump,
        )?;
        check_vault(
            program_id,
            treasury,
            TREASURY_SEED,
            &[],
            config.treasury_bump,
        )?;
        token::check_owned_by(
            till,
            &config.token_program,
            &config.mint,
            ring.address().as_array(),
        )?;
        Ok(RingAccounts {
            ring,
            config_account: cfg,
            config,
            terms_account,
            maker_account,
            target,
            pool,
            till,
            insurance,
            treasury,
            token_program,
        })
    }

    fn balance(&self, account: &AccountView) -> Result<i64, ProgramError> {
        token::balance(account, &self.config.token_program, &self.config.mint)
    }

    /// Takes `amount` out of the till, on the ring's signature.
    fn take_from_till(&self, destination: &AccountView, amount: i64) -> ProgramResult {
        token::transfer(
            self.token_program,
            self.till,
            destination,
            self.ring,
            amount,
            &[],
        )
    }

    /// Carries what the rules moved between the ring's notes and the maker's pool. The margin is
    /// in the ring's notes. What the pool takes comes out of the till, with what the insurance
    /// fund pays towards it. What the pool pays goes into the till, and if the pool does not
    /// hold it the instruction waits for the pool to be funded or for the position to be closed
    /// against the short pool. `pool_before` is what the pool held when the instruction began.
    fn settle_with_pool(&self, maker: &Maker, flows: &Flows, pool_before: i64) -> ProgramResult {
        self.pay_from_insurance(self.pool, flows.from_insurance)?;
        if flows.to_pool < 0 {
            let owed = flows.to_pool.checked_neg().ok_or_else(overflow)?;
            if pool_before < owed {
                return Err(PerpsError::PoolShort.into());
            }
            self.pay_till_from_pool(maker, owed)
        } else {
            self.take_from_till(self.pool, flows.to_pool - flows.from_insurance)
        }
    }

    /// Moves `amount` out of the insurance fund, signed for as the config.
    fn pay_from_insurance(&self, destination: &AccountView, amount: i64) -> ProgramResult {
        let bump = [self.config.bump];
        let seeds = [Seed::from(CONFIG_SEED), Seed::from(&bump)];
        token::transfer(
            self.token_program,
            self.insurance,
            destination,
            self.config_account,
            amount,
            &[Signer::from(&seeds)],
        )
    }

    /// Moves `amount` from the maker's pool into the till, signed for as the maker's account.
    fn pay_till_from_pool(&self, maker: &Maker, amount: i64) -> ProgramResult {
        let bump = [maker.bump];
        let seeds = [
            Seed::from(MAKER_SEED),
            Seed::from(maker.key.as_slice()),
            Seed::from(&bump),
        ];
        token::transfer(
            self.token_program,
            self.pool,
            self.till,
            self.maker_account,
            amount,
            &[Signer::from(&seeds)],
        )
    }

    /// Section 4.9: the taker fee on `lots` filled, out of the till. The insurance fund takes its
    /// share, one below its target and another from it up (section 18.2), and the treasury the
    /// rest.
    fn charge(&self, terms: &TermsAccount, lots: i64) -> Result<i64, ProgramError> {
        let fee = collateral::requirement(terms.published.fee_per_lot, lots).map_err(money)?;
        let fund = self.balance(self.insurance)?;
        let to_fund = collateral::revenue_share(
            fee,
            fund,
            self.config.fund_target,
            self.config.fund_share,
            self.config.fund_share_above,
        )
        .map_err(money)?;
        self.take_from_till(self.insurance, to_fund)?;
        self.take_from_till(self.treasury, fee - to_fund)?;
        Ok(fee)
    }
}

/// A member of the ring opens a position, from flat, at their limit.
fn trade_ring(
    program_id: &Address,
    accounts: &[AccountView],
    side: Side,
    lots: i64,
    limit_price: Option<i64>,
    expected_sequence: Option<u64>,
) -> ProgramResult {
    let a = RingAccounts::check(program_id, accounts)?;
    // a member trades at their limit, so a trade for one names it
    let limit = limit_price.ok_or(PerpsError::BadInstruction)?;
    let mut terms = load_terms(program_id, a.terms_account)?;
    let mark = terms.mark.ok_or(PerpsError::NoMark)?;
    let mut maker = load_maker(program_id, a.maker_account)?;
    let mut mm = load_market_of(program_id, a.target, &maker, &terms)?;
    check_vault(program_id, a.pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    let held = a.balance(a.pool)?;
    let now = slot()?;
    let order = Order {
        side,
        lots,
        limit_price: Some(limit),
        expected_sequence,
        position: 0,
    };
    let inventory_before = mm.state.inventory;
    let open_before = mm.state.open_long - mm.state.open_short;
    let filled =
        collateral::fill(&mut mm.state, now, &order, reduce_only(&maker, held)).map_err(rule)?;
    // the ring's note is written for the whole size before the curve fills
    if filled.refused != 0 {
        return Err(PerpsError::Refused.into());
    }
    let signed = side.sign() * filled.lots;
    let (opened, _) = collateral::increase(
        None,
        signed,
        limit,
        mark,
        terms.funding_index,
        &terms.terms(),
    )
    .map_err(money)?;
    mm.basis = mm
        .basis
        .checked_add(collateral::basis_change(None, Some(&opened)))
        .ok_or_else(overflow)?;
    mm.net_lots = mm.net_lots.checked_add(signed).ok_or_else(overflow)?;
    terms.net_open += (mm.state.open_long - mm.state.open_short) - open_before;
    refresh(&mut mm, &mut maker, &terms)?;
    track(
        &mut maker,
        a.target.address(),
        collateral::ahead_change(
            None,
            Some(&opened),
            mark,
            terms.funding_index,
            terms.point_value,
        ),
    )?;
    if exposure_added(inventory_before, signed) > 0 && held < maker.required_total {
        return Err(PerpsError::PoolShort.into());
    }
    let fee = a.charge(&terms, filled.lots)?;

    mm.store(&mut a.target.try_borrow_mut()?);
    maker.store(&mut a.maker_account.try_borrow_mut()?);
    terms.store(&mut a.terms_account.try_borrow_mut()?);
    hand_back(&[
        filled.lots,
        filled.refused,
        filled.price,
        filled.sequence as i64,
        now as i64,
        fee,
        opened.margin,
        opened.funding_entry,
    ]);
    log(&[
        b"ring_fill",
        &maker.key,
        &terms.market.to_le_bytes(),
        &terms.days.to_le_bytes(),
        &[u8::from(side == Side::Sell)],
        &filled.lots.to_le_bytes(),
        &filled.refused.to_le_bytes(),
        &filled.price.to_le_bytes(),
        &filled.sequence.to_le_bytes(),
        &now.to_le_bytes(),
        &limit.to_le_bytes(),
        &fee.to_le_bytes(),
    ]);
    Ok(())
}

/// A member of the ring closes the whole of a position, at their limit. `held` is the position
/// as the ring names it.
fn close_ring(
    program_id: &Address,
    accounts: &[AccountView],
    held: &Position,
    limit: i64,
    expected_sequence: Option<u64>,
) -> ProgramResult {
    let a = RingAccounts::check(program_id, accounts)?;
    writable(a.pool)?;
    if held.lots == 0 || held.margin < 0 {
        return Err(PerpsError::BadSize.into());
    }
    let mut terms = load_terms(program_id, a.terms_account)?;
    let mark = terms.mark.ok_or(PerpsError::NoMark)?;
    let mut maker = load_maker(program_id, a.maker_account)?;
    let mut mm = load_market_of(program_id, a.target, &maker, &terms)?;
    check_vault(program_id, a.pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    let pool_before = a.balance(a.pool)?;
    let fund = a.balance(a.insurance)?;
    let now = slot()?;
    let side = if held.lots > 0 { Side::Sell } else { Side::Buy };
    let size = held.lots.checked_abs().ok_or_else(overflow)?;
    let order = Order {
        side,
        lots: size,
        limit_price: Some(limit),
        expected_sequence,
        position: held.lots,
    };
    let inventory_before = mm.state.inventory;
    let open_before = mm.state.open_long - mm.state.open_short;
    let filled = collateral::fill(&mut mm.state, now, &order, reduce_only(&maker, pool_before))
        .map_err(rule)?;
    if filled.refused != 0 {
        return Err(PerpsError::Refused.into());
    }
    let signed = side.sign() * filled.lots;
    let (_, flows) =
        collateral::decrease(held, size, limit, terms.funding_index, &terms.terms(), fund)
            .map_err(money)?;

    a.settle_with_pool(&maker, &flows, pool_before)?;

    mm.basis = mm
        .basis
        .checked_add(collateral::basis_change(Some(held), None))
        .ok_or_else(overflow)?;
    mm.net_lots = mm.net_lots.checked_add(signed).ok_or_else(overflow)?;
    terms.net_open += (mm.state.open_long - mm.state.open_short) - open_before;
    refresh(&mut mm, &mut maker, &terms)?;
    track(
        &mut maker,
        a.target.address(),
        collateral::ahead_change(
            Some(held),
            None,
            mark,
            terms.funding_index,
            terms.point_value,
        ),
    )?;
    if exposure_added(inventory_before, signed) > 0 && a.balance(a.pool)? < maker.required_total {
        return Err(PerpsError::PoolShort.into());
    }
    let fee = a.charge(&terms, filled.lots)?;

    mm.store(&mut a.target.try_borrow_mut()?);
    maker.store(&mut a.maker_account.try_borrow_mut()?);
    terms.store(&mut a.terms_account.try_borrow_mut()?);
    hand_back(&[
        filled.lots,
        filled.refused,
        filled.price,
        filled.sequence as i64,
        now as i64,
        fee,
        flows.to_trader,
        flows.to_pool,
        flows.from_insurance,
        flows.maker_bears,
    ]);
    log(&[
        b"ring_close",
        &maker.key,
        &terms.market.to_le_bytes(),
        &terms.days.to_le_bytes(),
        &[u8::from(side == Side::Sell)],
        &filled.lots.to_le_bytes(),
        &filled.price.to_le_bytes(),
        &filled.sequence.to_le_bytes(),
        &now.to_le_bytes(),
        &limit.to_le_bytes(),
        &flows.to_trader.to_le_bytes(),
        &flows.to_pool.to_le_bytes(),
        &flows.from_insurance.to_le_bytes(),
        &flows.maker_bears.to_le_bytes(),
        &fee.to_le_bytes(),
    ]);
    Ok(())
}

/// A keeper liquidates a member's position through the ring: part of it, or all (section 4.5,
/// at the mark as section 16.4 has it). `held` is the position as the ring names it.
fn liquidate_ring(
    program_id: &Address,
    accounts: &[AccountView],
    held: &Position,
) -> ProgramResult {
    let a = RingAccounts::check(program_id, accounts)?;
    writable(a.pool)?;
    let keeper_tokens = accounts.get(10).ok_or(ProgramError::NotEnoughAccountKeys)?;
    writable(keeper_tokens)?;
    // any keeper: the penalty's half goes to whichever token account of the mint is named
    token::read(keeper_tokens, &a.config.token_program, &a.config.mint)?;
    if held.lots == 0 || held.margin < 0 {
        return Err(PerpsError::BadSize.into());
    }
    let mut terms = load_terms(program_id, a.terms_account)?;
    let mark = terms.mark.ok_or(PerpsError::NoMark)?;
    let rules = terms.terms();
    let mut maker = load_maker(program_id, a.maker_account)?;
    let mut mm = load_market_of(program_id, a.target, &maker, &terms)?;
    check_vault(program_id, a.pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    let pool_before = a.balance(a.pool)?;
    let fund = a.balance(a.insurance)?;

    // the rules refuse a position that is not below its maintenance margin
    let (rest, flows, closed) =
        collateral::liquidate(held, mark, mark, terms.funding_index, &rules, fund)
            .map_err(money)?;
    let open_before = mm.state.open_long - mm.state.open_short;
    collateral::take_at_mark(&mut mm.state, -held.lots.signum() * closed, held.lots)
        .map_err(money)?;

    a.settle_with_pool(&maker, &flows, pool_before)?;
    a.take_from_till(keeper_tokens, flows.to_keeper)?;
    a.take_from_till(a.insurance, flows.to_insurance)?;

    mm.basis = mm
        .basis
        .checked_add(collateral::basis_change(Some(held), rest.as_ref()))
        .ok_or_else(overflow)?;
    mm.net_lots = mm
        .net_lots
        .checked_add(-held.lots.signum() * closed)
        .ok_or_else(overflow)?;
    terms.net_open += (mm.state.open_long - mm.state.open_short) - open_before;
    refresh(&mut mm, &mut maker, &terms)?;
    track(
        &mut maker,
        a.target.address(),
        collateral::ahead_change(
            Some(held),
            rest.as_ref(),
            mark,
            terms.funding_index,
            terms.point_value,
        ),
    )?;

    mm.store(&mut a.target.try_borrow_mut()?);
    maker.store(&mut a.maker_account.try_borrow_mut()?);
    terms.store(&mut a.terms_account.try_borrow_mut()?);
    hand_back(&[
        closed,
        mark,
        rest.map_or(0, |left| left.lots),
        rest.map_or(0, |left| left.margin),
        flows.to_trader,
        flows.to_pool,
        flows.to_keeper,
        flows.to_insurance,
        flows.from_insurance,
        flows.maker_bears,
    ]);
    log(&[
        b"ring_liquidated",
        &maker.key,
        &terms.market.to_le_bytes(),
        &terms.days.to_le_bytes(),
        &(held.lots.signum() * closed).to_le_bytes(),
        &mark.to_le_bytes(),
        &flows.to_trader.to_le_bytes(),
        &flows.to_pool.to_le_bytes(),
        &flows.to_keeper.to_le_bytes(),
        &flows.to_insurance.to_le_bytes(),
        &flows.from_insurance.to_le_bytes(),
        &flows.maker_bears.to_le_bytes(),
    ]);
    Ok(())
}

/// A keeper closes a member's winning position against a maker whose pool is below its floor,
/// through the ring (section 4.7, as `reduce_maker` does for a position this program holds).
/// `held` is the position as the ring names it. Its margin is in the ring's notes, so only what
/// the rule pays above it crosses, into the till.
fn reduce_ring(program_id: &Address, accounts: &[AccountView], held: &Position) -> ProgramResult {
    let a = RingAccounts::check(program_id, accounts)?;
    writable(a.pool)?;
    if held.lots == 0 || held.margin < 0 {
        return Err(PerpsError::BadSize.into());
    }
    let mut terms = load_terms(program_id, a.terms_account)?;
    let mark = terms.mark.ok_or(PerpsError::NoMark)?;
    let mut maker = load_maker(program_id, a.maker_account)?;
    let mut mm = load_market_of(program_id, a.target, &maker, &terms)?;
    check_vault(program_id, a.pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    let pool_before = a.balance(a.pool)?;
    let fund = a.balance(a.insurance)?;
    // section 4.7: only while the maker's pool is below its floor
    let cover = Cover {
        required: maker.required_total,
        floor: maker.floor_total,
    };
    if !cover.reduce_only(pool_before) {
        return Err(PerpsError::PoolCovered.into());
    }
    let flows = collateral::reduce(
        held,
        mark,
        terms.funding_index,
        &terms.terms(),
        pool_before,
        fund,
        maker.owed_total,
    )
    .map_err(money)?;
    // the position closes whole at the mark, and its maker takes the other side
    let open_before = mm.state.open_long - mm.state.open_short;
    collateral::take_at_mark(&mut mm.state, -held.lots, held.lots).map_err(money)?;
    a.pay_till_from_pool(&maker, flows.to_pool.checked_neg().ok_or_else(overflow)?)?;
    a.pay_from_insurance(a.till, flows.from_insurance)?;

    mm.basis = mm
        .basis
        .checked_add(collateral::basis_change(Some(held), None))
        .ok_or_else(overflow)?;
    mm.net_lots = mm.net_lots.checked_sub(held.lots).ok_or_else(overflow)?;
    terms.net_open += (mm.state.open_long - mm.state.open_short) - open_before;
    refresh(&mut mm, &mut maker, &terms)?;
    track(
        &mut maker,
        a.target.address(),
        collateral::ahead_change(
            Some(held),
            None,
            mark,
            terms.funding_index,
            terms.point_value,
        ),
    )?;

    mm.store(&mut a.target.try_borrow_mut()?);
    maker.store(&mut a.maker_account.try_borrow_mut()?);
    terms.store(&mut a.terms_account.try_borrow_mut()?);
    hand_back(&[
        held.lots.checked_abs().ok_or_else(overflow)?,
        mark,
        flows.to_trader,
        flows.to_pool,
        flows.from_insurance,
        flows.unpaid,
    ]);
    log(&[
        b"ring_reduced",
        &maker.key,
        &terms.market.to_le_bytes(),
        &terms.days.to_le_bytes(),
        &held.lots.to_le_bytes(),
        &mark.to_le_bytes(),
        &flows.to_trader.to_le_bytes(),
        &flows.from_insurance.to_le_bytes(),
        &flows.unpaid.to_le_bytes(),
    ]);
    Ok(())
}
