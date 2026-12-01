//! The vault program's instructions: the accounts each takes, in order, and what it does
//! (s: signer, w: writable).
//!
//!  0 Initialize     upgrade authority (s, w: pays), config (w), the program's ProgramData,
//!                   system program
//!  1 Create         platform (s, w: pays), config, vault (w), authority (w), cash (w),
//!                   waiting (w), the mint, token program, system program, the perps
//!                   program's config, the maker's account there, then each market's terms
//!                   there, in the markets' order
//!  2 AskDeposit     depositor (s, w: pays for a first holding), vault (w), holding (w), the
//!                   depositor's tokens (w), waiting (w), token program, system program
//!  3 CancelDeposit  depositor (s), vault (w), holding (w), authority, waiting (w), the
//!                   depositor's tokens (w), token program
//!  4 AskWithdraw    depositor (s), vault (w), holding (w)
//!  5 Settle         vault (w), cash, then for each market its terms and the vault's
//!                   position, in the markets' order
//!  6 Rebalance      vault (w), authority (w), cash (w), the perps program, its config, the
//!                   market's terms (w), the maker (w), the maker market (w), the vault's
//!                   position (w), the maker's pool (w), its margin vault (w), the insurance
//!                   fund (w), the treasury (w), token program, system program, the maker's
//!                   tag on the authority, its limits in the market (w)
//!  7 Pay            vault (w), holding (w), authority, cash (w), waiting (w), the owner's
//!                   tokens (w), token program
//!  8 Collect        vault, authority, cash (w), a token account the authority holds (w),
//!                   token program
//!
//! Settle, Rebalance, Pay and Collect need no signature: anyone sends them, and each does
//! only what the vault's rule and its last settlement give.
//!
//! Collect is there because the perps program pays a trader into any token account the
//! trader holds, and whoever liquidates a position, or closes a winner against a maker whose
//! pool is short, names that account. For a vault it should be the cash. Had it been another
//! account of the authority's, the money would count for nothing and could never leave:
//! Collect moves it into the cash. From the waiting account it moves only what is there
//! beyond the deposits that wait.
//!
//! The index of a market is the reference fair value of its terms in the perps program, the
//! number the platform last published for it (`TermsAccount::published.reference_fair`). It
//! is never the mark: the mark is a median with the makers' own fair values, held to a
//! largest move, so a maker could lean on it and a jump reaches it late. A vault is valued
//! and its trades are limited from the reference alone.
//!
//! Each event is logged (`sol_log_data`) under its name: "init", "vault", "asked", "cancelled",
//! "marked", "settled", "rebalanced", "paid" and "collected".

use crate::error::{rule, VaultError};
use crate::instruction::{Instruction, Made};
use crate::state::{
    is_kind, Config, Holding, Record, Slot, Vault, AUTHORITY_SEED, CASH_SEED, CONFIG_SEED,
    HOLDING_SEED, KIND_CONFIG, KIND_HOLDING, KIND_VAULT, VAULT_SEED, WAITING_SEED,
};
use pinocchio::cpi::{invoke_signed, Seed, Signer};
use pinocchio::error::ProgramError;
use pinocchio::instruction::{InstructionAccount, InstructionView};
use pinocchio::sysvars::{clock::Clock, rent::Rent, Sysvar};
use pinocchio::{AccountView, Address, ProgramResult};
use whether_perps_collateral::state::{
    self as perps_state, Config as PerpsConfig, Maker, PositionAccount, TermsAccount,
    CONFIG_SEED as PERPS_CONFIG_SEED, KIND_POSITION, MAKER_SEED, POSITION_SEED, TERMS_SEED,
};
use whether_perps_collateral::token;
use whether_program_core::collateral::{self, Position};
use whether_program_core::vault::{self as rules, Rule, MAX_MARKETS};
use whether_program_core::Side;

/// The system program ("11111111111111111111111111111111").
pub const SYSTEM_PROGRAM_ID: Address = Address::new_from_array([0; 32]);
/// The upgradeable BPF loader ("BPFLoaderUpgradeab1e11111111111111111111111"), which holds a
/// deployed program's ProgramData and so its upgrade authority.
pub const BPF_LOADER_UPGRADEABLE_ID: Address = Address::new_from_array([
    0x02, 0xa8, 0xf6, 0x91, 0x4e, 0x88, 0xa1, 0xb0, 0xe2, 0x10, 0x15, 0x3e, 0xf7, 0x63, 0xae, 0x2b,
    0x00, 0xc2, 0xb9, 0x3d, 0x16, 0xc1, 0x24, 0xd2, 0xc0, 0x53, 0x7a, 0x10, 0x04, 0x80, 0x00, 0x00,
]);

fn bad() -> ProgramError {
    VaultError::BadAccount.into()
}

fn overflow() -> ProgramError {
    VaultError::Overflow.into()
}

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
        Err(bad())
    }
}

fn derived(seeds: &[&[u8]], program_id: &Address) -> Result<Address, ProgramError> {
    Address::create_program_address(seeds, program_id).map_err(|_| bad())
}

fn log(parts: &[&[u8]]) {
    #[cfg(target_os = "solana")]
    // SAFETY: `parts` is a slice of byte slices, laid out as the (address, length) pairs the syscall reads.
    unsafe {
        pinocchio::syscalls::sol_log_data(parts.as_ptr() as *const u8, parts.len() as u64)
    };
    #[cfg(not(target_os = "solana"))]
    let _ = parts;
}

/// Lamports from a signer of the transaction to any address, through the system program.
fn transfer_lamports(from: &AccountView, to: &AccountView, lamports: u64) -> ProgramResult {
    let mut data = [0u8; 12];
    data[..4].copy_from_slice(&2u32.to_le_bytes());
    data[4..12].copy_from_slice(&lamports.to_le_bytes());
    let accounts = [
        InstructionAccount::writable_signer(from.address()),
        InstructionAccount::writable(to.address()),
    ];
    let ix = InstructionView {
        program_id: &SYSTEM_PROGRAM_ID,
        data: &data,
        accounts: &accounts,
    };
    invoke_signed(&ix, &[from, to], &[])
}

/// Creates a program-derived account of `space` bytes owned by `owner`, rent-exempt, paid by
/// `payer`. An address someone sent lamports to first is topped up, allocated and assigned.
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
    writable(target)?;
    let rent = Rent::get()?.try_minimum_balance(space)?;
    let signers = [Signer::from(seeds)];
    let held = target.lamports();
    if held < rent {
        transfer_lamports(payer, target, rent - held)?;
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

/// A token account of `mint` at `seeds`, its tokens held by `holder`.
fn create_token_account(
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

// ─── the program's own accounts ──────────────────────────────────────────────

fn load_config(program_id: &Address, a: &AccountView) -> Result<Config, ProgramError> {
    if !a.owned_by(program_id) {
        return Err(bad());
    }
    let d = a.try_borrow()?;
    if !is_kind(&d, KIND_CONFIG, Config::LEN) {
        return Err(bad());
    }
    let config = Config::load(&d);
    if a.address() != &derived(&[CONFIG_SEED, &[config.bump]], program_id)? {
        return Err(bad());
    }
    Ok(config)
}

fn load_vault(program_id: &Address, a: &AccountView) -> Result<Vault, ProgramError> {
    if !a.owned_by(program_id) {
        return Err(bad());
    }
    let d = a.try_borrow()?;
    if !is_kind(&d, KIND_VAULT, Vault::LEN) {
        return Err(bad());
    }
    let vault = Vault::load(&d);
    let expected = derived(
        &[VAULT_SEED, &vault.number.to_le_bytes(), &[vault.bump]],
        program_id,
    )?;
    if a.address() != &expected {
        return Err(bad());
    }
    Ok(vault)
}

/// A holding of this vault, at its own address.
fn load_holding(
    program_id: &Address,
    a: &AccountView,
    vault_key: &Address,
) -> Result<Holding, ProgramError> {
    if !a.owned_by(program_id) {
        return Err(bad());
    }
    let d = a.try_borrow()?;
    if !is_kind(&d, KIND_HOLDING, Holding::LEN) {
        return Err(bad());
    }
    let holding = Holding::load(&d);
    let expected = derived(
        &[
            HOLDING_SEED,
            vault_key.as_ref(),
            &holding.owner,
            &[holding.bump],
        ],
        program_id,
    )?;
    if &holding.vault != vault_key.as_array() || a.address() != &expected {
        return Err(bad());
    }
    Ok(holding)
}

/// The vault's three addresses with no account of this program's kind behind them: its
/// authority, its cash and its waiting account.
struct Keys {
    authority: Address,
    cash: Address,
    waiting: Address,
}

fn keys_of(program_id: &Address, vault_key: &Address, vault: &Vault) -> Result<Keys, ProgramError> {
    let of = |seed: &[u8], bump: u8| derived(&[seed, vault_key.as_ref(), &[bump]], program_id);
    Ok(Keys {
        authority: of(AUTHORITY_SEED, vault.authority_bump)?,
        cash: of(CASH_SEED, vault.cash_bump)?,
        waiting: of(WAITING_SEED, vault.waiting_bump)?,
    })
}

fn check_token_program(vault: &Vault, token_program: &AccountView) -> ProgramResult {
    if token_program.address().as_array() != &vault.token_program {
        return Err(ProgramError::IncorrectProgramId);
    }
    Ok(())
}

/// Moves the vault's own tokens, signed for as its authority.
fn pay_from(
    vault: &Vault,
    vault_key: &Address,
    token_program: &AccountView,
    source: &AccountView,
    destination: &AccountView,
    authority: &AccountView,
    amount: i64,
) -> ProgramResult {
    let bump = [vault.authority_bump];
    let seeds = [
        Seed::from(AUTHORITY_SEED),
        Seed::from(vault_key.as_ref()),
        Seed::from(&bump),
    ];
    token::transfer(
        token_program,
        source,
        destination,
        authority,
        amount,
        &[Signer::from(&seeds)],
    )
}

// ─── what a vault holds in the perps program ─────────────────────────────────

/// A market's terms in the perps program, at the address the vault keeps for it: published,
/// and no older than the vault takes.
fn read_terms(
    vault: &Vault,
    slot: &Slot,
    a: &AccountView,
    now: u64,
) -> Result<TermsAccount, ProgramError> {
    if a.address().as_array() != &slot.terms || !a.owned_by(&Address::new_from_array(vault.perps)) {
        return Err(bad());
    }
    let terms = {
        let d = a.try_borrow()?;
        if !perps_state::is_terms(&d) {
            return Err(bad());
        }
        TermsAccount::load(&d)
    };
    if terms.market != slot.market || terms.days != slot.days {
        return Err(bad());
    }
    if terms.terms_slot == 0 {
        return Err(VaultError::NoIndex.into());
    }
    if vault.max_age_slots != 0 && now.saturating_sub(terms.terms_slot) > vault.max_age_slots {
        return Err(VaultError::StaleIndex.into());
    }
    Ok(terms)
}

/// The vault's position in a market, at the address the vault keeps for it, or nothing while
/// no trade has made the account or the position is flat.
fn read_position(
    vault: &Vault,
    authority: &Address,
    slot: &Slot,
    a: &AccountView,
) -> Result<Option<Position>, ProgramError> {
    if a.address().as_array() != &slot.position {
        return Err(bad());
    }
    if !a.owned_by(&Address::new_from_array(vault.perps)) {
        // not made yet: the address is the vault's own, so nothing is hidden behind it
        return Ok(None);
    }
    let d = a.try_borrow()?;
    if !is_kind(&d, KIND_POSITION, PositionAccount::LEN) {
        return Err(bad());
    }
    let position = PositionAccount::load(&d);
    if &position.trader != authority.as_array()
        || position.maker != vault.maker
        || position.market != slot.market
        || position.days != slot.days
    {
        return Err(bad());
    }
    Ok(position.held())
}

/// What a position holds at the index: its margin and what it has made there, funding
/// included, and never less than nothing, since a position loses no more than its margin.
fn equity_at(held: Option<&Position>, terms: &TermsAccount) -> Result<i64, ProgramError> {
    let Some(position) = held else {
        return Ok(0);
    };
    let equity = collateral::equity(
        position,
        terms.published.reference_fair,
        terms.funding_index,
        &terms.terms(),
    )
    .map_err(rule)?;
    Ok(equity.max(0))
}

// ─── instructions ────────────────────────────────────────────────────────────

pub fn process(program_id: &Address, accounts: &[AccountView], data: &[u8]) -> ProgramResult {
    match Instruction::parse(data)? {
        Instruction::Initialize { platform, perps } => {
            initialize(program_id, accounts, &platform, &perps)
        }
        Instruction::Create(made) => create(program_id, accounts, &made),
        Instruction::AskDeposit { amount } => ask_deposit(program_id, accounts, amount),
        Instruction::CancelDeposit => cancel_deposit(program_id, accounts),
        Instruction::AskWithdraw { shares } => ask_withdraw(program_id, accounts, shares),
        Instruction::Settle => settle(program_id, accounts),
        Instruction::Rebalance { place, side, lots } => {
            rebalance(program_id, accounts, place, side, lots)
        }
        Instruction::Pay => pay(program_id, accounts),
        Instruction::Collect => collect(program_id, accounts),
    }
}

/// The program's upgrade authority names the platform and the perps program, once.
fn initialize(
    program_id: &Address,
    accounts: &[AccountView],
    platform: &[u8; 32],
    perps: &[u8; 32],
) -> ProgramResult {
    let [authority, cfg, program_data, system] = first::<4>(accounts)?;
    signer(authority)?;
    writable(authority)?;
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
            return Err(VaultError::NotUpgradeAuthority.into());
        }
    }
    if *platform == [0u8; 32] || *perps == [0u8; 32] || perps == program_id.as_array() {
        return Err(VaultError::BadTerms.into());
    }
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
    Config {
        bump,
        platform: *platform,
        perps: *perps,
    }
    .store(&mut cfg.try_borrow_mut()?);
    log(&[b"init", platform, perps]);
    Ok(())
}

/// The platform makes a vault: its rule, its markets, its cap, and the three addresses that
/// hold its money. The authority is given the lamports for the rent of every position it
/// will open in the perps program, and to stay rent-exempt itself.
fn create(program_id: &Address, accounts: &[AccountView], made: &Made) -> ProgramResult {
    let [platform, cfg, vault_account, authority, cash, waiting, mint, token_program, system, perps_cfg, maker_account] =
        first::<11>(accounts)?;
    let config = load_config(program_id, cfg)?;
    signer(platform)?;
    if platform.address().as_array() != &config.platform {
        return Err(VaultError::NotPlatform.into());
    }
    writable(platform)?;
    writable(authority)?;
    let count = made.count as usize;
    let markets = &made.markets[..count.min(MAX_MARKETS)];
    let known = Rule::from_code(made.rule).filter(|rule| rule.takes(count));
    let distinct = markets
        .iter()
        .enumerate()
        .all(|(index, market)| !markets[..index].contains(market));
    if known.is_none() || !distinct || made.cap <= 0 || made.period <= 0 || made.min_deposit <= 0 {
        return Err(VaultError::BadTerms.into());
    }
    let terms_accounts = accounts
        .get(11..11 + count)
        .ok_or(ProgramError::NotEnoughAccountKeys)?;

    // the perps program's own accounts: its config, which names the mint, and the maker
    let perps = Address::new_from_array(config.perps);
    if !perps_cfg.owned_by(&perps) || !maker_account.owned_by(&perps) {
        return Err(bad());
    }
    let perps_config = {
        let d = perps_cfg.try_borrow()?;
        if !perps_state::is_kind(&d, perps_state::KIND_CONFIG, PerpsConfig::LEN) {
            return Err(bad());
        }
        PerpsConfig::load(&d)
    };
    let maker = {
        let d = maker_account.try_borrow()?;
        if !perps_state::is_maker(&d) {
            return Err(bad());
        }
        Maker::load(&d)
    };
    if perps_cfg.address() != &derived(&[PERPS_CONFIG_SEED, &[perps_config.bump]], &perps)?
        || maker.key != made.maker
        || maker_account.address() != &derived(&[MAKER_SEED, &maker.key, &[maker.bump]], &perps)?
        || mint.address().as_array() != &perps_config.mint
        || token_program.address().as_array() != &perps_config.token_program
    {
        return Err(bad());
    }

    let number = made.number.to_le_bytes();
    let (vault_key, bump) = Address::find_program_address(&[VAULT_SEED, &number], program_id);
    let (authority_key, authority_bump) =
        Address::find_program_address(&[AUTHORITY_SEED, vault_key.as_ref()], program_id);
    let (cash_key, cash_bump) =
        Address::find_program_address(&[CASH_SEED, vault_key.as_ref()], program_id);
    let (waiting_key, waiting_bump) =
        Address::find_program_address(&[WAITING_SEED, vault_key.as_ref()], program_id);
    if vault_account.address() != &vault_key
        || authority.address() != &authority_key
        || cash.address() != &cash_key
        || waiting.address() != &waiting_key
    {
        return Err(bad());
    }

    // each market: its terms as the perps program made them, and where the vault's position
    // against the maker will be
    let mut slots = [Slot::default(); MAX_MARKETS];
    for (index, ((market, days), terms_account)) in markets.iter().zip(terms_accounts).enumerate() {
        let (market_bytes, days_bytes) = (market.to_le_bytes(), days.to_le_bytes());
        if !terms_account.owned_by(&perps) {
            return Err(bad());
        }
        let terms = {
            let d = terms_account.try_borrow()?;
            if !perps_state::is_terms(&d) {
                return Err(bad());
            }
            TermsAccount::load(&d)
        };
        let expected = derived(
            &[TERMS_SEED, &market_bytes, &days_bytes, &[terms.bump]],
            &perps,
        )?;
        if terms.market != *market || terms.days != *days || terms_account.address() != &expected {
            return Err(bad());
        }
        let (position, _) = Address::find_program_address(
            &[
                POSITION_SEED,
                authority_key.as_ref(),
                &maker.key,
                &market_bytes,
                &days_bytes,
            ],
            &perps,
        );
        slots[index] = Slot {
            market: *market,
            days: *days,
            terms: *terms_account.address().as_array(),
            position: *position.as_array(),
            target: 0,
        };
    }

    let b = [bump];
    create_pda(
        program_id,
        platform,
        vault_account,
        system,
        &[Seed::from(VAULT_SEED), Seed::from(&number), Seed::from(&b)],
        Vault::LEN,
    )?;
    for (target, seed, target_bump) in [
        (cash, CASH_SEED, cash_bump),
        (waiting, WAITING_SEED, waiting_bump),
    ] {
        let tb = [target_bump];
        let seeds = [
            Seed::from(seed),
            Seed::from(vault_key.as_ref()),
            Seed::from(&tb),
        ];
        create_token_account(
            platform,
            target,
            mint,
            token_program,
            system,
            &seeds,
            &authority_key,
        )?;
    }
    let rent = Rent::get()?;
    let lamports = rent
        .try_minimum_balance(PositionAccount::LEN)?
        .checked_mul(count as u64)
        .and_then(|positions| positions.checked_add(rent.try_minimum_balance(0).ok()?))
        .ok_or_else(overflow)?;
    transfer_lamports(platform, authority, lamports)?;

    let clock = Clock::get()?;
    Vault {
        bump,
        authority_bump,
        cash_bump,
        waiting_bump,
        rule: made.rule,
        count: made.count,
        number: made.number,
        perps: config.perps,
        mint: perps_config.mint,
        token_program: perps_config.token_program,
        maker: maker.key,
        cap: made.cap,
        period: made.period,
        max_age_slots: made.max_age_slots,
        min_deposit: made.min_deposit,
        shares: 0,
        value_per_share: rules::SHARE_ONE,
        // the epoch before this one: a vault may settle once in the epoch it is made in
        settled_epoch: rules::epoch(clock.unix_timestamp, made.period).map_err(rule)? - 1,
        settlements: 0,
        waiting_in: 0,
        asked_out: 0,
        owed_out: 0,
        requests: 0,
        unsettled: 0,
        record: Record::default(),
        value_after: 0,
        slots,
    }
    .store(&mut vault_account.try_borrow_mut()?);
    log(&[
        b"vault",
        vault_key.as_ref(),
        &number,
        &[made.rule],
        &made.cap.to_le_bytes(),
        &made.period.to_le_bytes(),
        &maker.key,
    ]);
    Ok(())
}

/// Counts a holding's request in the vault as it comes and goes: `had` is whether anything
/// waited on the holding before the instruction changed it.
fn count_request(vault: &mut Vault, holding: &mut Holding, had: bool) -> ProgramResult {
    match (had, holding.has_request()) {
        (false, true) => {
            vault.requests = vault.requests.checked_add(1).ok_or_else(overflow)?;
            holding.round = vault.settlements.checked_add(1).ok_or_else(overflow)?;
        }
        (true, false) => {
            vault.requests = vault.requests.checked_sub(1).ok_or_else(overflow)?;
            holding.round = 0;
        }
        _ => {}
    }
    Ok(())
}

/// The depositor's own holding, not waiting on a settlement that has already dealt it.
fn load_for_owner(
    program_id: &Address,
    holding_account: &AccountView,
    vault_key: &Address,
    vault: &Vault,
    depositor: &AccountView,
) -> Result<Holding, ProgramError> {
    let holding = load_holding(program_id, holding_account, vault_key)?;
    if &holding.owner != depositor.address().as_array() {
        return Err(bad());
    }
    if holding.due(vault.settlements) {
        return Err(VaultError::Unsettled.into());
    }
    Ok(holding)
}

/// A depositor asks to come in: test USDC into the waiting account, to be taken in at the
/// next settlement. The first deposit makes the depositor's holding, at their cost.
fn ask_deposit(program_id: &Address, accounts: &[AccountView], amount: i64) -> ProgramResult {
    let [depositor, vault_account, holding_account, source, waiting, token_program, system] =
        first::<7>(accounts)?;
    signer(depositor)?;
    for account in [vault_account, holding_account, source, waiting] {
        writable(account)?;
    }
    let mut vault = load_vault(program_id, vault_account)?;
    let vault_key = Address::new_from_array(*vault_account.address().as_array());
    check_token_program(&vault, token_program)?;
    if waiting.address() != &keys_of(program_id, &vault_key, &vault)?.waiting {
        return Err(bad());
    }
    if amount <= 0 {
        return Err(VaultError::BadAmount.into());
    }
    let owner = depositor.address().as_array();
    let mut holding = if holding_account.owned_by(program_id) {
        load_for_owner(program_id, holding_account, &vault_key, &vault, depositor)?
    } else {
        writable(depositor)?;
        let (key, bump) =
            Address::find_program_address(&[HOLDING_SEED, vault_key.as_ref(), owner], program_id);
        if holding_account.address() != &key {
            return Err(bad());
        }
        let b = [bump];
        let seeds = [
            Seed::from(HOLDING_SEED),
            Seed::from(vault_key.as_ref()),
            Seed::from(owner.as_slice()),
            Seed::from(&b),
        ];
        create_pda(
            program_id,
            depositor,
            holding_account,
            system,
            &seeds,
            Holding::LEN,
        )?;
        Holding {
            bump,
            vault: *vault_key.as_array(),
            owner: *owner,
            shares: 0,
            waiting: 0,
            asked: 0,
            round: 0,
        }
    };
    let had = holding.has_request();
    holding.waiting = holding.waiting.checked_add(amount).ok_or_else(overflow)?;
    if holding.waiting < vault.min_deposit {
        return Err(VaultError::TooSmall.into());
    }
    vault.waiting_in = vault.waiting_in.checked_add(amount).ok_or_else(overflow)?;
    count_request(&mut vault, &mut holding, had)?;
    token::transfer(token_program, source, waiting, depositor, amount, &[])?;
    holding.store(&mut holding_account.try_borrow_mut()?);
    vault.store(&mut vault_account.try_borrow_mut()?);
    log(&[
        b"asked",
        vault_key.as_ref(),
        owner,
        &amount.to_le_bytes(),
        &holding.waiting.to_le_bytes(),
        &holding.round.to_le_bytes(),
    ]);
    Ok(())
}

/// A depositor takes back the whole deposit they wait with, before a settlement deals it.
fn cancel_deposit(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [depositor, vault_account, holding_account, authority, waiting, destination, token_program] =
        first::<7>(accounts)?;
    signer(depositor)?;
    for account in [vault_account, holding_account, waiting, destination] {
        writable(account)?;
    }
    let mut vault = load_vault(program_id, vault_account)?;
    let vault_key = Address::new_from_array(*vault_account.address().as_array());
    check_token_program(&vault, token_program)?;
    let keys = keys_of(program_id, &vault_key, &vault)?;
    if authority.address() != &keys.authority || waiting.address() != &keys.waiting {
        return Err(bad());
    }
    let mut holding = load_for_owner(program_id, holding_account, &vault_key, &vault, depositor)?;
    if holding.waiting <= 0 {
        return Err(VaultError::NothingWaiting.into());
    }
    token::check_owned_by(
        destination,
        &vault.token_program,
        &vault.mint,
        &holding.owner,
    )?;
    let back = holding.waiting;
    holding.waiting = 0;
    vault.waiting_in = vault.waiting_in.checked_sub(back).ok_or_else(overflow)?;
    count_request(&mut vault, &mut holding, true)?;
    pay_from(
        &vault,
        &vault_key,
        token_program,
        waiting,
        destination,
        authority,
        back,
    )?;
    holding.store(&mut holding_account.try_borrow_mut()?);
    vault.store(&mut vault_account.try_borrow_mut()?);
    log(&[
        b"cancelled",
        vault_key.as_ref(),
        &holding.owner,
        &back.to_le_bytes(),
    ]);
    Ok(())
}

/// A depositor marks shares to be paid out at the next settlement, in place of any they had
/// marked: none takes the mark away. The shares stay theirs, and share in what the vault
/// makes, until a settlement burns them.
fn ask_withdraw(program_id: &Address, accounts: &[AccountView], shares: i64) -> ProgramResult {
    let [depositor, vault_account, holding_account] = first::<3>(accounts)?;
    signer(depositor)?;
    writable(vault_account)?;
    writable(holding_account)?;
    let mut vault = load_vault(program_id, vault_account)?;
    let vault_key = Address::new_from_array(*vault_account.address().as_array());
    let mut holding = load_for_owner(program_id, holding_account, &vault_key, &vault, depositor)?;
    if !(0..=holding.shares).contains(&shares) {
        return Err(VaultError::BadAmount.into());
    }
    let had = holding.has_request();
    vault.asked_out = vault
        .asked_out
        .checked_sub(holding.asked)
        .and_then(|rest| rest.checked_add(shares))
        .ok_or_else(overflow)?;
    holding.asked = shares;
    count_request(&mut vault, &mut holding, had)?;
    holding.store(&mut holding_account.try_borrow_mut()?);
    vault.store(&mut vault_account.try_borrow_mut()?);
    log(&[
        b"marked",
        vault_key.as_ref(),
        &holding.owner,
        &shares.to_le_bytes(),
        &holding.round.to_le_bytes(),
    ]);
    Ok(())
}

/// Anyone settles the vault, once in a settlement epoch and only when every request of the
/// settlement before has been paid. It values the vault from its cash and each position at
/// its market's index, deals the shares asked back through the gate and the deposits under
/// the cap, and keeps the numbers `Pay` deals each holding from. It moves no token.
fn settle(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [vault_account, cash] = first::<2>(accounts)?;
    writable(vault_account)?;
    let mut vault = load_vault(program_id, vault_account)?;
    let vault_key = Address::new_from_array(*vault_account.address().as_array());
    let known = Rule::from_code(vault.rule).ok_or_else(bad)?;
    let clock = Clock::get()?;
    let epoch = rules::epoch(clock.unix_timestamp, vault.period).map_err(rule)?;
    if epoch <= vault.settled_epoch {
        return Err(VaultError::AlreadySettled.into());
    }
    if vault.unsettled != 0 {
        return Err(VaultError::Unsettled.into());
    }
    let keys = keys_of(program_id, &vault_key, &vault)?;
    if cash.address() != &keys.cash {
        return Err(bad());
    }
    let count = vault.markets().len();
    let legs = accounts
        .get(2..2 + 2 * count)
        .ok_or(ProgramError::NotEnoughAccountKeys)?;

    // every request of the settlement before is paid, so nothing in the cash is set aside
    let mut value = token::balance(cash, &vault.token_program, &vault.mint)? as i128;
    let mut indices = [(0i64, 0i64); MAX_MARKETS];
    for (index, slot) in vault.markets().iter().enumerate() {
        let terms = read_terms(&vault, slot, &legs[2 * index], clock.slot)?;
        let held = read_position(&vault, &keys.authority, slot, &legs[2 * index + 1])?;
        value += equity_at(held.as_ref(), &terms)? as i128;
        indices[index] = (terms.published.reference_fair, terms.point_value);
    }
    let value = i64::try_from(value).map_err(|_| overflow())?;
    let settled = rules::settle(
        value,
        vault.shares,
        vault.waiting_in,
        vault.asked_out,
        vault.cap,
    )
    .map_err(rule)?;

    vault.record = Record {
        value,
        shares: vault.shares,
        waiting: vault.waiting_in,
        take: settled.take,
        asked: vault.asked_out,
        burn: settled.burn,
    };
    vault.owed_out = settled.out;
    vault.unsettled = vault.requests;
    vault.settled_epoch = epoch;
    vault.settlements = vault.settlements.checked_add(1).ok_or_else(overflow)?;
    vault.value_per_share = rules::value_per_share(value, vault.shares).map_err(rule)?;
    vault.value_after = settled.value_after;
    for (slot, (index, point_value)) in vault.slots.iter_mut().zip(indices).take(count) {
        slot.target =
            rules::target(known, settled.value_after, count, index, point_value).map_err(rule)?;
    }
    vault.store(&mut vault_account.try_borrow_mut()?);
    log(&[
        b"settled",
        vault_key.as_ref(),
        &epoch.to_le_bytes(),
        &value.to_le_bytes(),
        &vault.record.shares.to_le_bytes(),
        &settled.burn.to_le_bytes(),
        &settled.out.to_le_bytes(),
        &settled.take.to_le_bytes(),
        &vault.value_per_share.to_le_bytes(),
    ]);
    Ok(())
}

/// Anyone pays one holding what the last settlement dealt it: the shares of the deposit it
/// took, with the part it did not take sent back, and the money for the shares it burned.
/// What stays marked to be paid out waits for the next settlement.
fn pay(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [vault_account, holding_account, authority, cash, waiting, destination, token_program] =
        first::<7>(accounts)?;
    for account in [vault_account, holding_account, cash, waiting, destination] {
        writable(account)?;
    }
    let mut vault = load_vault(program_id, vault_account)?;
    let vault_key = Address::new_from_array(*vault_account.address().as_array());
    check_token_program(&vault, token_program)?;
    let keys = keys_of(program_id, &vault_key, &vault)?;
    if authority.address() != &keys.authority
        || cash.address() != &keys.cash
        || waiting.address() != &keys.waiting
    {
        return Err(bad());
    }
    let mut holding = load_holding(program_id, holding_account, &vault_key)?;
    if !holding.due(vault.settlements) {
        return Err(VaultError::NothingDue.into());
    }
    token::check_owned_by(
        destination,
        &vault.token_program,
        &vault.mint,
        &holding.owner,
    )?;

    let record = vault.record;
    let out = rules::withdrawal(
        holding.asked,
        record.asked,
        record.burn,
        record.value,
        record.shares,
        vault.owed_out,
    )
    .map_err(rule)?;
    let in_issue = vault.shares.checked_sub(out.burned).ok_or_else(overflow)?;
    let dealt = rules::deposit(
        holding.waiting,
        record.waiting,
        record.take,
        record.value,
        record.shares,
        in_issue,
    )
    .map_err(rule)?;

    // the deposit first, so the cash it brings is there for what is paid out
    pay_from(
        &vault,
        &vault_key,
        token_program,
        waiting,
        cash,
        authority,
        dealt.taken,
    )?;
    pay_from(
        &vault,
        &vault_key,
        token_program,
        waiting,
        destination,
        authority,
        dealt.back,
    )?;
    if token::balance(cash, &vault.token_program, &vault.mint)? < out.paid {
        return Err(VaultError::CashShort.into());
    }
    pay_from(
        &vault,
        &vault_key,
        token_program,
        cash,
        destination,
        authority,
        out.paid,
    )?;

    vault.waiting_in = vault
        .waiting_in
        .checked_sub(holding.waiting)
        .ok_or_else(overflow)?;
    vault.asked_out = vault
        .asked_out
        .checked_sub(out.burned)
        .ok_or_else(overflow)?;
    vault.owed_out = vault.owed_out.checked_sub(out.paid).ok_or_else(overflow)?;
    vault.shares = in_issue.checked_add(dealt.minted).ok_or_else(overflow)?;
    holding.shares = holding
        .shares
        .checked_sub(out.burned)
        .and_then(|rest| rest.checked_add(dealt.minted))
        .ok_or_else(overflow)?;
    holding.asked -= out.burned;
    holding.waiting = 0;
    vault.unsettled = vault.unsettled.checked_sub(1).ok_or_else(overflow)?;
    if holding.has_request() {
        // what is still marked waits for the next settlement
        holding.round = vault.settlements.checked_add(1).ok_or_else(overflow)?;
    } else {
        count_request(&mut vault, &mut holding, true)?;
    }
    if vault.unsettled == 0 {
        // every holding is paid: what rounding left of the money set aside is the vault's
        vault.owed_out = 0;
    }
    holding.store(&mut holding_account.try_borrow_mut()?);
    vault.store(&mut vault_account.try_borrow_mut()?);
    log(&[
        b"paid",
        vault_key.as_ref(),
        &holding.owner,
        &dealt.taken.to_le_bytes(),
        &dealt.back.to_le_bytes(),
        &dealt.minted.to_le_bytes(),
        &out.burned.to_le_bytes(),
        &out.paid.to_le_bytes(),
    ]);
    Ok(())
}

/// Anyone moves into the vault's cash what one of its authority's other token accounts
/// holds: all of it, or from the waiting account what is there beyond the deposits that
/// wait. Nothing to move is refused.
fn collect(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [vault_account, authority, cash, source, token_program] = first::<5>(accounts)?;
    writable(cash)?;
    writable(source)?;
    let vault = load_vault(program_id, vault_account)?;
    let vault_key = Address::new_from_array(*vault_account.address().as_array());
    check_token_program(&vault, token_program)?;
    let keys = keys_of(program_id, &vault_key, &vault)?;
    if authority.address() != &keys.authority
        || cash.address() != &keys.cash
        || source.address() == cash.address()
    {
        return Err(bad());
    }
    let (holder, held) = token::read(source, &vault.token_program, &vault.mint)?;
    if &holder != keys.authority.as_array() {
        return Err(bad());
    }
    let held = i64::try_from(held).map_err(|_| overflow())?;
    let stray = if source.address() == &keys.waiting {
        held.checked_sub(vault.waiting_in).ok_or_else(overflow)?
    } else {
        held
    };
    if stray <= 0 {
        return Err(VaultError::NothingToDo.into());
    }
    pay_from(
        &vault,
        &vault_key,
        token_program,
        source,
        cash,
        authority,
        stray,
    )?;
    log(&[
        b"collected",
        vault_key.as_ref(),
        source.address().as_ref(),
        &stray.to_le_bytes(),
    ]);
    Ok(())
}

/// The accounts of one market's trade in the perps program, and the vault's authority, which
/// signs for it through each call.
struct Desk<'a> {
    perps: &'a AccountView,
    authority: &'a AccountView,
    cash: &'a AccountView,
    cfg: &'a AccountView,
    terms: &'a AccountView,
    maker: &'a AccountView,
    market: &'a AccountView,
    position: &'a AccountView,
    pool: &'a AccountView,
    margin: &'a AccountView,
    insurance: &'a AccountView,
    treasury: &'a AccountView,
    token_program: &'a AccountView,
    system: &'a AccountView,
    tag: &'a AccountView,
    limits: &'a AccountView,
    vault_key: &'a Address,
    authority_bump: u8,
}

impl Desk<'_> {
    fn call<const N: usize>(
        &self,
        data: &[u8],
        metas: &[InstructionAccount; N],
        views: &[&AccountView; N],
    ) -> ProgramResult {
        let bump = [self.authority_bump];
        let seeds = [
            Seed::from(AUTHORITY_SEED),
            Seed::from(self.vault_key.as_ref()),
            Seed::from(&bump),
        ];
        let ix = InstructionView {
            program_id: self.perps.address(),
            data,
            accounts: metas,
        };
        invoke_signed(&ix, views, &[Signer::from(&seeds)])
    }

    /// The perps program's Trade, by the authority, at a limit: it pays for the position's
    /// account the first time, from the lamports it was given when the vault was made.
    fn trade(&self, side: Side, lots: i64, limit: i64) -> ProgramResult {
        let mut data = [0u8; 28];
        data[0] = 11;
        data[1] = u8::from(side == Side::Sell);
        data[2..10].copy_from_slice(&lots.to_le_bytes());
        data[10] = 1;
        data[11..19].copy_from_slice(&limit.to_le_bytes());
        let metas = [
            InstructionAccount::writable_signer(self.authority.address()),
            InstructionAccount::readonly(self.cfg.address()),
            InstructionAccount::writable(self.terms.address()),
            InstructionAccount::writable(self.maker.address()),
            InstructionAccount::writable(self.market.address()),
            InstructionAccount::writable(self.position.address()),
            InstructionAccount::writable(self.cash.address()),
            InstructionAccount::writable(self.pool.address()),
            InstructionAccount::writable(self.margin.address()),
            InstructionAccount::writable(self.insurance.address()),
            InstructionAccount::writable(self.treasury.address()),
            InstructionAccount::readonly(self.token_program.address()),
            InstructionAccount::readonly(self.system.address()),
            InstructionAccount::readonly(self.tag.address()),
            InstructionAccount::writable(self.limits.address()),
        ];
        self.call(
            &data,
            &metas,
            &[
                self.authority,
                self.cfg,
                self.terms,
                self.maker,
                self.market,
                self.position,
                self.cash,
                self.pool,
                self.margin,
                self.insurance,
                self.treasury,
                self.token_program,
                self.system,
                self.tag,
                self.limits,
            ],
        )
    }

    /// The perps program's AddMargin: from the vault's cash into the position's margin.
    fn add_margin(&self, amount: i64) -> ProgramResult {
        let mut data = [0u8; 9];
        data[0] = 12;
        data[1..9].copy_from_slice(&amount.to_le_bytes());
        let metas = [
            InstructionAccount::readonly_signer(self.authority.address()),
            InstructionAccount::readonly(self.cfg.address()),
            InstructionAccount::readonly(self.maker.address()),
            InstructionAccount::writable(self.position.address()),
            InstructionAccount::writable(self.cash.address()),
            InstructionAccount::writable(self.margin.address()),
            InstructionAccount::readonly(self.token_program.address()),
        ];
        self.call(
            &data,
            &metas,
            &[
                self.authority,
                self.cfg,
                self.maker,
                self.position,
                self.cash,
                self.margin,
                self.token_program,
            ],
        )
    }

    /// The perps program's RemoveMargin: from the position's margin back into the vault's
    /// cash. That program refuses to leave a position less than its initial margin.
    fn remove_margin(&self, amount: i64) -> ProgramResult {
        let mut data = [0u8; 9];
        data[0] = 13;
        data[1..9].copy_from_slice(&amount.to_le_bytes());
        let metas = [
            InstructionAccount::readonly_signer(self.authority.address()),
            InstructionAccount::readonly(self.cfg.address()),
            InstructionAccount::readonly(self.terms.address()),
            InstructionAccount::readonly(self.maker.address()),
            InstructionAccount::writable(self.position.address()),
            InstructionAccount::writable(self.cash.address()),
            InstructionAccount::writable(self.margin.address()),
            InstructionAccount::readonly(self.token_program.address()),
        ];
        self.call(
            &data,
            &metas,
            &[
                self.authority,
                self.cfg,
                self.terms,
                self.maker,
                self.position,
                self.cash,
                self.margin,
                self.token_program,
            ],
        )
    }
}

/// Anyone moves the vault toward what its rule gives in one of its markets: a trade of
/// `lots` on `side`, only toward the rule's target and never past it, at a limit of the
/// index and a hundredth of it, and then the position's margin brought to 1x from the
/// vault's free cash. With no lots it only puts the margin right. The perps program checks
/// every other account it is handed, as it does for any trader.
fn rebalance(
    program_id: &Address,
    accounts: &[AccountView],
    place: u8,
    side: Side,
    lots: i64,
) -> ProgramResult {
    let [vault_account, authority, cash, perps, cfg, terms_account, maker, market, position, pool, margin, insurance, treasury, token_program, system, tag, limits] =
        first::<17>(accounts)?;
    writable(vault_account)?;
    let mut vault = load_vault(program_id, vault_account)?;
    let vault_key = Address::new_from_array(*vault_account.address().as_array());
    let known = Rule::from_code(vault.rule).ok_or_else(bad)?;
    let count = vault.markets().len();
    let slot = *vault
        .markets()
        .get(place as usize)
        .ok_or(VaultError::BadMarket)?;
    check_token_program(&vault, token_program)?;
    let keys = keys_of(program_id, &vault_key, &vault)?;
    if authority.address() != &keys.authority
        || cash.address() != &keys.cash
        || perps.address().as_array() != &vault.perps
    {
        return Err(bad());
    }
    {
        // the maker the vault names: the position it reads is against no other
        if !maker.owned_by(perps.address()) {
            return Err(bad());
        }
        let d = maker.try_borrow()?;
        if !perps_state::is_maker(&d) || Maker::load(&d).key != vault.maker {
            return Err(bad());
        }
    }
    if lots < 0 {
        return Err(VaultError::BadAmount.into());
    }
    let terms = read_terms(&vault, &slot, terms_account, Clock::get()?.slot)?;
    let (index, point_value) = (terms.published.reference_fair, terms.point_value);
    // the cash that is not set aside for the shares the last settlement burned
    let owed = vault.owed_out;
    let free_cash = || -> Result<i64, ProgramError> {
        token::balance(cash, &vault.token_program, &vault.mint)?
            .checked_sub(owed)
            .ok_or_else(overflow)
    };
    let desk = Desk {
        perps,
        authority,
        cash,
        cfg,
        terms: terms_account,
        maker,
        market,
        position,
        pool,
        margin,
        insurance,
        treasury,
        token_program,
        system,
        tag,
        limits,
        vault_key: &vault_key,
        authority_bump: vault.authority_bump,
    };

    let held = read_position(&vault, &keys.authority, &slot, position)?;
    let current = held.map_or(0, |open| open.lots);
    let free = free_cash()?;
    // what this market has behind it now: the vault's free cash and what the position holds
    // at the index
    let means = free.saturating_add(equity_at(held.as_ref(), &terms)?);
    let target = if known.follows_value() {
        // for a rule on one market that is the vault's whole value
        rules::target(known, means, count, index, point_value).map_err(rule)?
    } else {
        // the target stands since the settlement, and is followed as far as the means go
        let affordable = rules::lots_at_1x(means, index, point_value).map_err(rule)?;
        rules::within_means(slot.target, current, affordable)
    };
    let mut moved = false;

    if lots > 0 {
        let buying = side == Side::Buy;
        let opening = rules::step(current, target, buying, lots)
            .map_err(|_| ProgramError::from(VaultError::NotTheRule))?;
        // the cash the trade takes: the margin of what it opens, and the fee. A vault at 1x
        // keeps its money in its margin, so the margin gives up what the cash is short of
        let needed = rules::cash_needed(
            opening,
            lots,
            terms.published.initial_per_lot,
            terms.published.fee_per_lot,
        )
        .map_err(rule)?;
        let in_cash = token::balance(cash, &vault.token_program, &vault.mint)?;
        if in_cash < needed {
            if held.is_none() {
                return Err(VaultError::CashShort.into());
            }
            desk.remove_margin(needed - in_cash)?;
        }
        desk.trade(side, lots, rules::limit(index, buying))?;
        // the perps program filled toward the target, and not past it
        let after =
            read_position(&vault, &keys.authority, &slot, position)?.map_or(0, |open| open.lots);
        if after == current || !(current.min(target)..=current.max(target)).contains(&after) {
            return Err(VaultError::NotTheRule.into());
        }
        moved = true;
    }

    // the margin: what is set aside for withdrawals comes out of it while the cash is short,
    // and otherwise the position is brought to 1x at the index with the cash that is free
    if let Some(open) = read_position(&vault, &keys.authority, &slot, position)? {
        let step = rules::margin_move(
            free_cash()?,
            equity_at(Some(&open), &terms)?,
            rules::notional(open.lots, index, point_value).map_err(rule)?,
        );
        if step > 0 {
            desk.add_margin(step)?;
            moved = true;
        } else if step < 0 {
            desk.remove_margin(step.checked_neg().ok_or_else(overflow)?)?;
            moved = true;
        }
    }
    if !moved {
        return Err(VaultError::NothingToDo.into());
    }

    let after =
        read_position(&vault, &keys.authority, &slot, position)?.map_or(0, |open| open.lots);
    if known.follows_value() {
        // kept for a page to show: a standing target is the settlement's, and is not touched
        vault.slots[place as usize].target = target;
        vault.store(&mut vault_account.try_borrow_mut()?);
    }
    log(&[
        b"rebalanced",
        vault_key.as_ref(),
        &[place],
        &target.to_le_bytes(),
        &current.to_le_bytes(),
        &after.to_le_bytes(),
        &index.to_le_bytes(),
    ]);
    Ok(())
}
