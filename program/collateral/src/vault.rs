//! A maker's pool opened to depositors (`docs/collateral_and_makers_spec.md`, section 20).
//!
//! Until a maker opens a vault, its pool is its own: it pays in and takes out. Once it has, the
//! pool is held in shares. The maker holds the shares its pool was worth on the day, and a
//! depositor buys more at the pool's value and sells them back at it. Nothing else of the
//! program changes: the fill rule, margin, liquidation, the insurance fund and the rule for a
//! pool that falls short read the same pool, and depositors stand where the maker stood.
//!
//! - **What a share is worth.** The pool's value is what it holds, less what its traders are up
//!   at the marks, funding they have not settled included. A share is that over the shares in
//!   issue. What the traders are up is a running total in the maker's own account, which
//!   OpenVault grows to hold it and the instructions that change it keep current.
//! - **Two steps.** A deposit and a withdrawal are each a request and, no sooner than the
//!   vault's wait later, a claim at the value then. Whoever asks cannot know the price they
//!   will get, so a mark that lags the news cannot be traded against. A deposit's money waits
//!   in a token account of the vault's own. Anyone may send the claim.
//! - **A request is not taken back.** A deposit that cannot buy shares when it is claimed comes
//!   back whole: deposits closed, the maker or the depositor no longer admitted, the tier full,
//!   or a share worth nothing. A withdrawal that the pool cannot pay yet waits.
//! - **The maker's own shares** are a receipt like any other, in a tier of its own with no cap,
//!   no lockup and the whole of a gain.
//!
//! Every amount comes from `whether-program-core`: this file is the accounts and the transfers.

use crate::error::{money, PerpsError};
use crate::instruction::{self, TIER_LEN};
use crate::processor::{
    bad, check_own, check_token_program, check_vault, create_pda, create_vault, derived, first,
    load_config, load_for_maker, load_for_platform, load_maker, load_maker_market, load_position,
    load_terms, log, overflow, signer, time, writable, SYSTEM_PROGRAM_ID,
};
use crate::state::{
    self, DepositorEntry, Maker, Pending, Receipt, Tier, Tracking, VaultAccount, VaultBounds,
    BOUNDS_SEED, BUMP, DEPOSITOR_SEED, KIND_BOUNDS, KIND_DEPOSITOR, KIND_RECEIPT, KIND_VAULT,
    MAKER_SEED, MAKER_TIER, MAX_TIERS, POOL_SEED, RECEIPT_SEED, TREASURY_SEED, VAULT_SEED,
    WAITING_SEED,
};
use crate::token;
use pinocchio::cpi::{invoke_signed, Seed, Signer};
use pinocchio::error::ProgramError;
use pinocchio::instruction::{InstructionAccount, InstructionView};
use pinocchio::sysvars::{rent::Rent, Sysvar};
use pinocchio::{AccountView, Address, ProgramResult};
use whether_program_core::collateral::{self, Error as Refused};
use whether_program_core::RATIO_ONE;

// ─── accounts ────────────────────────────────────────────────────────────────

fn load_bounds(program_id: &Address, a: &AccountView) -> Result<VaultBounds, ProgramError> {
    check_own(program_id, a, KIND_BOUNDS, VaultBounds::LEN, |d| {
        derived(&[BOUNDS_SEED, &[d[BUMP]]], program_id)
    })?;
    Ok(VaultBounds::load(&a.try_borrow()?))
}

/// The vault of this maker.
fn load_vault(
    program_id: &Address,
    a: &AccountView,
    maker: &Maker,
) -> Result<VaultAccount, ProgramError> {
    check_own(program_id, a, KIND_VAULT, VaultAccount::LEN, |d| {
        derived(&[VAULT_SEED, &d[8..40], &[d[BUMP]]], program_id)
    })?;
    let vault = VaultAccount::load(&a.try_borrow()?);
    if vault.maker != maker.key {
        return Err(bad());
    }
    Ok(vault)
}

/// A receipt in this maker's vault.
fn load_receipt(
    program_id: &Address,
    a: &AccountView,
    maker: &Maker,
) -> Result<Receipt, ProgramError> {
    check_own(program_id, a, KIND_RECEIPT, Receipt::LEN, |d| {
        derived(
            &[RECEIPT_SEED, &d[8..40], &d[40..72], &d[3..4], &[d[BUMP]]],
            program_id,
        )
    })?;
    let receipt = Receipt::load(&a.try_borrow()?);
    if receipt.maker != maker.key {
        return Err(bad());
    }
    Ok(receipt)
}

/// Makes a receipt's account at its own address, paid by `payer`, holding nothing yet.
fn new_receipt(
    program_id: &Address,
    payer: &AccountView,
    target: &AccountView,
    system: &AccountView,
    maker: &[u8; 32],
    depositor: &[u8; 32],
    tier: u8,
) -> Result<Receipt, ProgramError> {
    let t = [tier];
    let (address, bump) =
        Address::find_program_address(&[RECEIPT_SEED, maker, depositor, &t], program_id);
    if target.address() != &address {
        return Err(bad());
    }
    let b = [bump];
    let seeds = [
        Seed::from(RECEIPT_SEED),
        Seed::from(maker.as_slice()),
        Seed::from(depositor.as_slice()),
        Seed::from(&t),
        Seed::from(&b),
    ];
    create_pda(program_id, payer, target, system, &seeds, Receipt::LEN)?;
    Ok(Receipt {
        bump,
        tier,
        pending: Pending::Nothing,
        maker: *maker,
        depositor: *depositor,
        shares: 0,
        cost: 0,
        unlock: 0,
        pending_amount: 0,
        ready_at: 0,
    })
}

/// Whether the platform has this depositor on the maker's list. `entry` must be the account at
/// the address the list keeps for the pair, there or not: so no one can leave a depositor off
/// by naming another account.
fn on_the_list(
    program_id: &Address,
    entry: &AccountView,
    maker: &[u8; 32],
    depositor: &[u8; 32],
) -> Result<bool, ProgramError> {
    let (address, _) =
        Address::find_program_address(&[DEPOSITOR_SEED, maker, depositor], program_id);
    if entry.address() != &address {
        return Err(bad());
    }
    if !entry.owned_by(program_id) {
        return Ok(false);
    }
    let d = entry.try_borrow()?;
    Ok(
        state::is_kind(&d, KIND_DEPOSITOR, DepositorEntry::LEN)
            && DepositorEntry::load(&d).admitted,
    )
}

/// Moves tokens out of the maker's pool or its waiting account, signed for as the maker's
/// account, which holds both.
fn pay_as_maker(
    token_program: &AccountView,
    maker_account: &AccountView,
    maker: &Maker,
    source: &AccountView,
    destination: &AccountView,
    amount: i64,
) -> ProgramResult {
    let bump = [maker.bump];
    let seeds = [
        Seed::from(MAKER_SEED),
        Seed::from(maker.key.as_slice()),
        Seed::from(&bump),
    ];
    token::transfer(
        token_program,
        source,
        destination,
        maker_account,
        amount,
        &[Signer::from(&seeds)],
    )
}

fn plus(a: i64, b: i64) -> Result<i64, ProgramError> {
    a.checked_add(b).ok_or_else(overflow)
}

fn less(a: i64, b: i64) -> Result<i64, ProgramError> {
    a.checked_sub(b).ok_or_else(overflow)
}

// ─── the platform ────────────────────────────────────────────────────────────

/// What every vault is held to: the least wait between a request and its claim, the most of a
/// gain a tier may leave its depositor, the longest lockup, and whether a vault must keep a
/// list. They bind a vault when its maker next sets its tiers. A tier that already holds
/// deposits keeps the terms it took them on.
pub fn set_bounds(
    program_id: &Address,
    accounts: &[AccountView],
    min_wait: i64,
    max_share: i64,
    max_lockup: i64,
    list_required: bool,
) -> ProgramResult {
    let [platform, cfg, target, system] = first::<4>(accounts)?;
    load_for_platform(program_id, cfg, platform)?;
    writable(target)?;
    if min_wait < 0 || !(0..=RATIO_ONE).contains(&max_share) || max_lockup < 0 {
        return Err(PerpsError::BadTerms.into());
    }
    let bump = if target.owned_by(program_id) {
        load_bounds(program_id, target)?.bump
    } else {
        writable(platform)?;
        let (address, bump) = Address::find_program_address(&[BOUNDS_SEED], program_id);
        if target.address() != &address {
            return Err(bad());
        }
        let b = [bump];
        create_pda(
            program_id,
            platform,
            target,
            system,
            &[Seed::from(BOUNDS_SEED), Seed::from(&b)],
            VaultBounds::LEN,
        )?;
        bump
    };
    VaultBounds {
        bump,
        list_required,
        min_wait,
        max_share,
        max_lockup,
    }
    .store(&mut target.try_borrow_mut()?);
    log(&[
        b"vault_bounds",
        &min_wait.to_le_bytes(),
        &max_share.to_le_bytes(),
        &max_lockup.to_le_bytes(),
        &[u8::from(list_required)],
    ]);
    Ok(())
}

/// Puts a depositor on a maker's list, or takes them off it. A depositor taken off buys no more
/// shares, and keeps and sells back the ones they hold.
pub fn admit_depositor(
    program_id: &Address,
    accounts: &[AccountView],
    depositor: &[u8; 32],
    admitted: bool,
) -> ProgramResult {
    let [platform, cfg, maker_account, target, system] = first::<5>(accounts)?;
    load_for_platform(program_id, cfg, platform)?;
    let maker = load_maker(program_id, maker_account)?;
    writable(target)?;
    if *depositor == [0u8; 32] {
        return Err(bad());
    }
    let (address, bump) =
        Address::find_program_address(&[DEPOSITOR_SEED, &maker.key, depositor], program_id);
    if target.address() != &address {
        return Err(bad());
    }
    if !target.owned_by(program_id) {
        writable(platform)?;
        let b = [bump];
        let seeds = [
            Seed::from(DEPOSITOR_SEED),
            Seed::from(maker.key.as_slice()),
            Seed::from(depositor.as_slice()),
            Seed::from(&b),
        ];
        create_pda(
            program_id,
            platform,
            target,
            system,
            &seeds,
            DepositorEntry::LEN,
        )?;
    }
    DepositorEntry {
        bump,
        admitted,
        maker: maker.key,
        depositor: *depositor,
    }
    .store(&mut target.try_borrow_mut()?);
    log(&[b"depositor", &maker.key, depositor, &[u8::from(admitted)]]);
    Ok(())
}

// ─── the maker ───────────────────────────────────────────────────────────────

/// A maker opens a vault on its pool: the vault's account, the token account deposits wait in,
/// and the maker's own receipt, all holding nothing, and the maker's account grown to keep the
/// running total. No deposit is taken yet: the markets the maker already has are counted first
/// (`count_markets`), and deposits open with the tiers (`set_tiers`).
pub fn open(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [key, cfg, maker_account, target, waiting, own, bounds_account, mint, token_program, system] =
        first::<10>(accounts)?;
    let config = load_config(program_id, cfg)?;
    let mut maker = load_for_maker(program_id, maker_account, key)?;
    if !maker.admitted {
        return Err(PerpsError::NotAdmitted.into());
    }
    if maker.tracking.is_some() {
        return Err(PerpsError::NoVault.into());
    }
    for account in [key, maker_account, target, own] {
        writable(account)?;
    }
    let bounds = load_bounds(program_id, bounds_account)?;
    check_token_program(&config, token_program)?;
    if mint.address().as_array() != &config.mint {
        return Err(PerpsError::BadMint.into());
    }

    let (address, bump) = Address::find_program_address(&[VAULT_SEED, &maker.key], program_id);
    if target.address() != &address {
        return Err(bad());
    }
    let b = [bump];
    let seeds = [
        Seed::from(VAULT_SEED),
        Seed::from(maker.key.as_slice()),
        Seed::from(&b),
    ];
    create_pda(program_id, key, target, system, &seeds, VaultAccount::LEN)?;

    let (waiting_address, waiting_bump) =
        Address::find_program_address(&[WAITING_SEED, &maker.key], program_id);
    if waiting.address() != &waiting_address {
        return Err(bad());
    }
    let wb = [waiting_bump];
    let seeds = [
        Seed::from(WAITING_SEED),
        Seed::from(maker.key.as_slice()),
        Seed::from(&wb),
    ];
    create_vault(
        key,
        waiting,
        mint,
        token_program,
        system,
        &seeds,
        maker_account.address(),
    )?;

    new_receipt(
        program_id, key, own, system, &maker.key, &maker.key, MAKER_TIER,
    )?
    .store(&mut own.try_borrow_mut()?);

    // the maker's own account grows to hold the running total, at the maker's cost
    let rent = Rent::get()?.try_minimum_balance(Maker::GROWN)?;
    let held = maker_account.lamports();
    if held < rent {
        let mut data = [0u8; 12];
        data[..4].copy_from_slice(&2u32.to_le_bytes());
        data[4..12].copy_from_slice(&(rent - held).to_le_bytes());
        let metas = [
            InstructionAccount::writable_signer(key.address()),
            InstructionAccount::writable(maker_account.address()),
        ];
        let ix = InstructionView {
            program_id: &SYSTEM_PROGRAM_ID,
            data: &data,
            accounts: &metas,
        };
        invoke_signed(&ix, &[key, maker_account], &[])?;
    }
    maker_account.resize(Maker::GROWN)?;
    maker.tracking = Some(Tracking {
        ahead: 0,
        // a maker with no market yet has nothing to count: every market it opens is in
        cursor: if maker.markets == 0 {
            Tracking::ALL
        } else {
            [0u8; 32]
        },
        counted: 0,
        shared: false,
    });
    maker.store(&mut maker_account.try_borrow_mut()?);

    VaultAccount {
        bump,
        open: false,
        listed: bounds.list_required,
        started: false,
        waiting_bump,
        maker: maker.key,
        total_shares: 0,
        wait: bounds.min_wait,
        count: 0,
        tiers: [Tier::default(); MAX_TIERS],
    }
    .store(&mut target.try_borrow_mut()?);
    log(&[b"vault", &maker.key, &maker.markets.to_le_bytes()]);
    Ok(())
}

/// The markets a maker already had when it opened its vault, added to its running total once.
/// The maker sends them in the order of their addresses, and none may be passed over: a market
/// behind the last one counted is taken to be in the total. A market with nothing open adds
/// nothing. One with positions open is given with its terms and every one of them, which the
/// market's own figures prove are all there. `restart` begins the count again from nothing,
/// while the pool has no shares in issue.
pub fn count_markets(
    program_id: &Address,
    accounts: &[AccountView],
    restart: bool,
    positions: &[u8],
) -> ProgramResult {
    let [key, maker_account] = first::<2>(accounts)?;
    let mut maker = load_for_maker(program_id, maker_account, key)?;
    writable(maker_account)?;
    let mut tracking = maker.tracking.ok_or(PerpsError::NoVault)?;
    if restart {
        if tracking.shared {
            return Err(PerpsError::PoolShared.into());
        }
        tracking = Tracking {
            ahead: 0,
            cursor: [0u8; 32],
            counted: 0,
            shared: false,
        };
    }
    let mut rest = &accounts[2..];
    for &count in positions {
        let (market_account, after) = rest
            .split_first()
            .ok_or(ProgramError::NotEnoughAccountKeys)?;
        rest = after;
        let mm = load_maker_market(program_id, market_account)?;
        if mm.maker != maker.key {
            return Err(PerpsError::NotMaker.into());
        }
        let address = market_account.address().as_array();
        // after the last one counted: none twice, and none once the count is whole
        if tracking.counts(address) {
            return Err(PerpsError::BadMakers.into());
        }
        let mut change: i128 = 0;
        if count == 0 {
            if mm.state.open_long != 0 || mm.state.open_short != 0 {
                return Err(PerpsError::NotFlat.into());
            }
        } else {
            let (terms_account, after) = rest
                .split_first()
                .ok_or(ProgramError::NotEnoughAccountKeys)?;
            let terms = load_terms(program_id, terms_account)?;
            if terms.market != mm.market || terms.days != mm.days {
                return Err(bad());
            }
            let mark = terms.mark.ok_or(PerpsError::NoMark)?;
            if after.len() < count as usize {
                return Err(ProgramError::NotEnoughAccountKeys);
            }
            let (held, after) = after.split_at(count as usize);
            rest = after;
            let (mut long, mut short, mut basis) = (0i64, 0i64, 0i128);
            let mut last: Option<&[u8; 32]> = None;
            for account in held {
                let at = account.address().as_array();
                if last.is_some_and(|before| at <= before) {
                    return Err(PerpsError::BadMakers.into());
                }
                last = Some(at);
                let position = load_position(program_id, account)?;
                if position.maker != maker.key
                    || position.market != mm.market
                    || position.days != mm.days
                {
                    return Err(bad());
                }
                let open = position.held().ok_or(PerpsError::NotFlat)?;
                long = plus(long, open.lots.max(0))?;
                short = plus(short, open.lots.checked_neg().ok_or_else(overflow)?.max(0))?;
                basis = basis
                    .checked_add(collateral::basis(&open))
                    .ok_or_else(overflow)?;
                change = change
                    .checked_add(
                        collateral::ahead(
                            Some(&open),
                            mark,
                            terms.funding_index,
                            terms.point_value,
                        )
                        .map_err(money)?,
                    )
                    .ok_or_else(overflow)?;
            }
            // every long and every short the market counts is among them, at the entries it
            // counts: so none was left out
            if long != mm.state.open_long || short != mm.state.open_short || basis != mm.basis {
                return Err(PerpsError::NotFlat.into());
            }
        }
        tracking.ahead = tracking.ahead.checked_add(change).ok_or_else(overflow)?;
        tracking.cursor = *address;
        tracking.counted = tracking.counted.checked_add(1).ok_or_else(overflow)?;
    }
    if !rest.is_empty() {
        return Err(PerpsError::BadMakers.into());
    }
    if tracking.counted == maker.markets {
        tracking.cursor = Tracking::ALL;
    }
    maker.tracking = Some(tracking);
    maker.store(&mut maker_account.try_borrow_mut()?);
    log(&[
        b"counted",
        &maker.key,
        &tracking.counted.to_le_bytes(),
        &maker.markets.to_le_bytes(),
    ]);
    Ok(())
}

/// The maker sets its vault's tiers, its wait and its list, inside the platform's bounds, and
/// opens or closes deposits. A tier that holds deposits, or waits for one, keeps its share and
/// its lockup, and cannot be dropped: its cap may change. The first time deposits open, the
/// pool is turned into shares: the maker's own receipt takes one for each unit the pool is
/// worth, and from then on the maker takes money out only by selling them back.
pub fn set_tiers(
    program_id: &Address,
    accounts: &[AccountView],
    open: bool,
    listed: bool,
    wait: i64,
    tiers: &[u8],
) -> ProgramResult {
    let [key, cfg, maker_account, target, bounds_account, pool, own] = first::<7>(accounts)?;
    let config = load_config(program_id, cfg)?;
    let mut maker = load_for_maker(program_id, maker_account, key)?;
    writable(maker_account)?;
    writable(target)?;
    let mut vault = load_vault(program_id, target, &maker)?;
    let bounds = load_bounds(program_id, bounds_account)?;
    if wait < bounds.min_wait || (bounds.list_required && !listed) {
        return Err(PerpsError::OutOfBounds.into());
    }

    let had = vault.count as usize;
    let mut next = [Tier::default(); MAX_TIERS];
    let mut count = 0;
    for (index, bytes) in tiers.as_chunks::<TIER_LEN>().0.iter().enumerate() {
        let (cap, share, lockup) = instruction::tier(bytes);
        if cap < 0 || share < 0 || lockup < 0 {
            return Err(PerpsError::BadTerms.into());
        }
        let was = (index < had).then_some(vault.tiers[index]);
        let kept = was.is_some_and(|was| was.share == share && was.lockup == lockup);
        if was.is_some_and(|was| was.in_use()) && !kept {
            return Err(PerpsError::TierHeld.into());
        }
        // terms that are new are inside the bounds as they stand now
        if !kept && (share > bounds.max_share || lockup > bounds.max_lockup) {
            return Err(PerpsError::OutOfBounds.into());
        }
        next[index] = Tier {
            cap,
            share,
            lockup,
            held: was.map_or(0, |was| was.held),
            waiting: was.map_or(0, |was| was.waiting),
        };
        count = index + 1;
    }
    if vault.tiers[count.min(had)..had].iter().any(Tier::in_use) {
        return Err(PerpsError::TierHeld.into());
    }
    vault.tiers = next;
    vault.count = count as u8;
    vault.listed = listed;
    vault.wait = wait;

    if open {
        if !maker.admitted {
            return Err(PerpsError::NotAdmitted.into());
        }
        if !vault.started {
            if !maker.counted() {
                return Err(PerpsError::NotCounted.into());
            }
            let mut tracking = maker.tracking.ok_or(PerpsError::NoVault)?;
            check_vault(program_id, pool, POOL_SEED, &maker.key, maker.pool_bump)?;
            let held = token::balance(pool, &config.token_program, &config.mint)?;
            // section 20.4: the pool as it stands becomes the maker's shares
            let shares = collateral::vault_open(held, tracking.ahead).map_err(money)?;
            writable(own)?;
            let mut receipt = load_receipt(program_id, own, &maker)?;
            if receipt.depositor != maker.key || receipt.tier != MAKER_TIER {
                return Err(bad());
            }
            receipt.shares = shares;
            receipt.cost = shares;
            receipt.store(&mut own.try_borrow_mut()?);
            vault.total_shares = shares;
            vault.started = true;
            tracking.shared = true;
            maker.tracking = Some(tracking);
            maker.store(&mut maker_account.try_borrow_mut()?);
            log(&[b"shared", &maker.key, &shares.to_le_bytes()]);
        }
    }
    vault.open = open;
    vault.store(&mut target.try_borrow_mut()?);
    log(&[
        b"tiers",
        &maker.key,
        &[u8::from(open), u8::from(listed), vault.count],
        &wait.to_le_bytes(),
    ]);
    Ok(())
}

// ─── a depositor ─────────────────────────────────────────────────────────────

/// A depositor asks to buy shares: the money leaves their tokens now and waits in the vault's
/// waiting account, and buys shares when the request is claimed, at the pool's value then.
pub fn deposit(
    program_id: &Address,
    accounts: &[AccountView],
    tier: u8,
    amount: i64,
) -> ProgramResult {
    let [depositor, cfg, maker_account, target, held, entry, source, waiting, token_program, system] =
        first::<10>(accounts)?;
    signer(depositor)?;
    let config = load_config(program_id, cfg)?;
    check_token_program(&config, token_program)?;
    let maker = load_maker(program_id, maker_account)?;
    for account in [target, held, waiting] {
        writable(account)?;
    }
    let mut vault = load_vault(program_id, target, &maker)?;
    if !vault.started || !vault.open {
        return Err(PerpsError::VaultClosed.into());
    }
    if !maker.admitted {
        return Err(PerpsError::NotAdmitted.into());
    }
    if amount <= 0 {
        return Err(PerpsError::BadAmount.into());
    }
    let who = depositor.address().as_array();
    if tier == MAKER_TIER {
        // the maker's own tier is the maker's alone
        if who != &maker.key {
            return Err(PerpsError::NotMaker.into());
        }
    } else {
        let chosen = *vault.tier(tier).ok_or(PerpsError::OutOfBounds)?;
        if vault.listed && !on_the_list(program_id, entry, &maker.key, who)? {
            return Err(PerpsError::NotListed.into());
        }
        if !collateral::tier_takes(chosen.held, chosen.waiting, amount, chosen.cap) {
            return Err(PerpsError::TierFull.into());
        }
    }
    check_vault(
        program_id,
        waiting,
        WAITING_SEED,
        &maker.key,
        vault.waiting_bump,
    )?;

    let mut receipt = if held.owned_by(program_id) {
        let receipt = load_receipt(program_id, held, &maker)?;
        if &receipt.depositor != who || receipt.tier != tier {
            return Err(bad());
        }
        receipt
    } else {
        writable(depositor)?;
        new_receipt(program_id, depositor, held, system, &maker.key, who, tier)?
    };
    if receipt.pending != Pending::Nothing {
        return Err(PerpsError::Waiting.into());
    }

    token::transfer(token_program, source, waiting, depositor, amount, &[])?;
    if tier != MAKER_TIER {
        let chosen = &mut vault.tiers[tier as usize];
        chosen.waiting = plus(chosen.waiting, amount)?;
    }
    receipt.pending = Pending::Deposit;
    receipt.pending_amount = amount;
    receipt.ready_at = plus(time()?, vault.wait)?;
    receipt.store(&mut held.try_borrow_mut()?);
    vault.store(&mut target.try_borrow_mut()?);
    log(&[
        b"deposit_asked",
        &maker.key,
        who,
        &[tier],
        &amount.to_le_bytes(),
        &receipt.ready_at.to_le_bytes(),
    ]);
    Ok(())
}

/// A depositor asks to sell shares back, once their lockup is over. They are sold when the
/// request is claimed, at the pool's value then. A lockup ends when the platform takes the
/// maker's admission away.
pub fn withdraw(program_id: &Address, accounts: &[AccountView], shares: i64) -> ProgramResult {
    let [depositor, maker_account, target, held] = first::<4>(accounts)?;
    signer(depositor)?;
    writable(held)?;
    let maker = load_maker(program_id, maker_account)?;
    let vault = load_vault(program_id, target, &maker)?;
    let mut receipt = load_receipt(program_id, held, &maker)?;
    if &receipt.depositor != depositor.address().as_array() {
        return Err(bad());
    }
    if receipt.pending != Pending::Nothing {
        return Err(PerpsError::Waiting.into());
    }
    if shares <= 0 || shares > receipt.shares {
        return Err(PerpsError::BadAmount.into());
    }
    let now = time()?;
    if collateral::locked(receipt.unlock, now, maker.admitted) {
        return Err(PerpsError::Locked.into());
    }
    receipt.pending = Pending::Withdrawal;
    receipt.pending_amount = shares;
    receipt.ready_at = plus(now, vault.wait)?;
    receipt.store(&mut held.try_borrow_mut()?);
    log(&[
        b"withdraw_asked",
        &maker.key,
        &receipt.depositor,
        &[receipt.tier],
        &shares.to_le_bytes(),
        &receipt.ready_at.to_le_bytes(),
    ]);
    Ok(())
}

/// Carries out the request that waits on a receipt, once it has waited the vault's wait. Anyone
/// may send it: it moves only what the request asked, to where the rules send it.
///
/// A deposit buys shares at the pool's value now, and its money joins the pool. It comes back
/// whole to the depositor instead when no share can be bought with it: deposits are closed, the
/// maker or the depositor is no longer admitted, the tier has no room, or a share is worth
/// nothing. A withdrawal sells the shares at the pool's value now: the depositor keeps their
/// tier's share of a gain and the treasury takes the rest. It is refused, and goes on waiting,
/// while a share is worth nothing or paying it would leave the pool with less than it must
/// hold. One that would pay nothing at all is dropped.
pub fn claim(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [cfg, maker_account, target, held, entry, pool, waiting, tokens, treasury, token_program] =
        first::<10>(accounts)?;
    let config = load_config(program_id, cfg)?;
    check_token_program(&config, token_program)?;
    let maker = load_maker(program_id, maker_account)?;
    for account in [target, held, pool, waiting, tokens, treasury] {
        writable(account)?;
    }
    let mut vault = load_vault(program_id, target, &maker)?;
    let mut receipt = load_receipt(program_id, held, &maker)?;
    if receipt.pending == Pending::Nothing {
        return Err(PerpsError::NothingWaiting.into());
    }
    let now = time()?;
    if now < receipt.ready_at {
        return Err(PerpsError::NotReady.into());
    }
    check_vault(program_id, pool, POOL_SEED, &maker.key, maker.pool_bump)?;
    check_vault(
        program_id,
        waiting,
        WAITING_SEED,
        &maker.key,
        vault.waiting_bump,
    )?;
    check_vault(
        program_id,
        treasury,
        TREASURY_SEED,
        &[],
        config.treasury_bump,
    )?;
    // what comes out goes to the receipt's own depositor, whoever sends the claim
    token::check_owned_by(
        tokens,
        &config.token_program,
        &config.mint,
        &receipt.depositor,
    )?;
    let tracking = maker.tracking.ok_or(PerpsError::NoVault)?;
    let in_pool = token::balance(pool, &config.token_program, &config.mint)?;
    let amount = receipt.pending_amount;
    let own = receipt.tier == MAKER_TIER;
    let tier = if own {
        None
    } else {
        Some(*vault.tier(receipt.tier).ok_or_else(bad)?)
    };
    let value =
        collateral::pool_value(in_pool, tracking.ahead, receipt.pending == Pending::Deposit)
            .map_err(money)?;

    match receipt.pending {
        Pending::Nothing => return Err(PerpsError::NothingWaiting.into()),
        Pending::Deposit => {
            let allowed = vault.open
                && maker.admitted
                && (own
                    || !vault.listed
                    || on_the_list(program_id, entry, &maker.key, &receipt.depositor)?);
            let (tier_held, tier_cap) = tier.map_or((0, i64::MAX), |tier| (tier.held, tier.cap));
            let bought = match collateral::vault_deposit(
                amount,
                in_pool,
                tracking.ahead,
                vault.total_shares,
                tier_held,
                tier_cap,
            ) {
                Ok(shares) if allowed => Some(shares),
                Ok(_) | Err(Refused::TierFull | Refused::VaultEmpty | Refused::TooSmall) => None,
                Err(other) => return Err(money(other)),
            };
            match bought {
                Some(shares) => {
                    pay_as_maker(token_program, maker_account, &maker, waiting, pool, amount)?;
                    receipt.shares = plus(receipt.shares, shares)?;
                    receipt.cost = plus(receipt.cost, amount)?;
                    receipt.unlock = collateral::unlock_after(
                        receipt.unlock,
                        now,
                        tier.map_or(0, |tier| tier.lockup),
                    )
                    .map_err(money)?;
                    vault.total_shares = plus(vault.total_shares, shares)?;
                    if !own {
                        let chosen = &mut vault.tiers[receipt.tier as usize];
                        chosen.held = plus(chosen.held, amount)?;
                    }
                    log(&[
                        b"bought",
                        &maker.key,
                        &receipt.depositor,
                        &[receipt.tier],
                        &amount.to_le_bytes(),
                        &shares.to_le_bytes(),
                        &value.to_le_bytes(),
                        &vault.total_shares.to_le_bytes(),
                    ]);
                }
                None => {
                    pay_as_maker(
                        token_program,
                        maker_account,
                        &maker,
                        waiting,
                        tokens,
                        amount,
                    )?;
                    log(&[
                        b"returned",
                        &maker.key,
                        &receipt.depositor,
                        &[receipt.tier],
                        &amount.to_le_bytes(),
                    ]);
                }
            }
            if !own {
                let chosen = &mut vault.tiers[receipt.tier as usize];
                chosen.waiting = less(chosen.waiting, amount)?;
            }
        }
        Pending::Withdrawal => {
            let share = tier.map_or(RATIO_ONE, |tier| tier.share);
            match collateral::vault_withdraw(
                amount,
                receipt.shares,
                receipt.cost,
                in_pool,
                tracking.ahead,
                vault.total_shares,
                share,
                maker.required_total,
            ) {
                Ok(out) => {
                    pay_as_maker(
                        token_program,
                        maker_account,
                        &maker,
                        pool,
                        tokens,
                        out.to_depositor,
                    )?;
                    pay_as_maker(
                        token_program,
                        maker_account,
                        &maker,
                        pool,
                        treasury,
                        out.to_treasury,
                    )?;
                    receipt.shares = less(receipt.shares, amount)?;
                    receipt.cost = less(receipt.cost, out.cost)?;
                    vault.total_shares = less(vault.total_shares, amount)?;
                    if !own {
                        let chosen = &mut vault.tiers[receipt.tier as usize];
                        chosen.held = less(chosen.held, out.cost)?;
                    }
                    log(&[
                        b"sold",
                        &maker.key,
                        &receipt.depositor,
                        &[receipt.tier],
                        &amount.to_le_bytes(),
                        &out.to_depositor.to_le_bytes(),
                        &out.to_treasury.to_le_bytes(),
                        &value.to_le_bytes(),
                        &vault.total_shares.to_le_bytes(),
                    ]);
                }
                // the shares would pay nothing: the request is dropped and the shares stay
                Err(Refused::TooSmall) => {
                    log(&[
                        b"dropped",
                        &maker.key,
                        &receipt.depositor,
                        &[receipt.tier],
                        &amount.to_le_bytes(),
                    ]);
                }
                Err(other) => return Err(money(other)),
            }
        }
    }
    receipt.pending = Pending::Nothing;
    receipt.pending_amount = 0;
    receipt.ready_at = 0;
    receipt.store(&mut held.try_borrow_mut()?);
    vault.store(&mut target.try_borrow_mut()?);
    Ok(())
}
