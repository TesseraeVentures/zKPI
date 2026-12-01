//! OpenPosition and ClosePosition: a member opens a position, from flat, out of their account
//! note, against a maker's curve in the perps program with collateral, and closes the whole of
//! it back into the account note (`docs/collateral_and_makers_spec.md`, sections 14 and 16).
//!
//! AdjustMargin adds margin to a position from the account note, or takes margin out of it.
//!
//! # OpenPosition
//!
//! Accounts: config, the perps program, its config, the market's terms (writable), the maker
//! (writable), the maker market (writable), the maker's pool, the till (writable), the insurance
//! fund (writable), the treasury (writable), the token program, the authority, then the ring
//! transaction's accounts as the pool takes them, with the accounts of its one withdrawal: the
//! taker fee, paid to the till.
//! Data: the proof, the side, the size, the member's limit price, the update the quote was made
//! on, the funding index the position enters at, its margin, its commitment and its note's
//! blinding, then the pool's transaction.
//!
//! The member's account note goes in. The position and the account note come out: the position
//! holds the margin and is the authority's, and the account note's list has taken the position's
//! commitment. The proof says so (`circuits/account`, `OpenPosition`), for the market, the maker,
//! the funding index and the margin per lot the program reads from the perps program's own
//! accounts, so a proof made for one trade verifies for no other.
//!
//! The instruction states the position's note whole (section 17): with the maker and the market,
//! which are its accounts, the data names every term of the position, its margin, its commitment
//! and the note's blinding. The proof holds the commitment and the blinding to the note, and the
//! program holds the funding index and the margin to the market's terms. So anyone can open the
//! note from the chain, and no position exists that a keeper cannot liquidate.
//!
//! The order is the one of section 16.2 for money the notes owe. The pool's transaction runs
//! first and pays the fee to the till. The perps program then fills the whole size at the
//! member's limit or better, takes the fee from the till, and counts the member in the maker's
//! cover. The till must end holding what it held before, so the transaction paid it exactly the
//! fee.
//!
//! The member signs nothing on Solana: their key signs the pool transaction inside the pool's
//! proof, and anyone sends it. The member trades at their limit: the proof is made before the
//! perps program fills, and when the maker's curve fills better the maker keeps the difference.
//!
//! # ClosePosition
//!
//! Accounts: as OpenPosition, with the maker's pool writable, and the ring transaction's accounts
//! with those of its one public amount, to or from the till, when there is one.
//! Data: the proof, the position as its note says it (its side, its size, its entry, its funding
//! index and its margin), the member's limit price for the close, the update the quote was made
//! on, then the pool's transaction.
//!
//! The account note and the position go in, and the account note comes out with the position
//! off its list. Only the member can make the proof: it opens the position's commitment with
//! the account's own owner and the position's closing secret (`circuits/account`,
//! `ClosePosition`). The member's key also signs the pool's transaction.
//!
//! The position's terms are in the clear. They were public when it opened. The program works
//! out what the close moves with the rules' own function, and the perps program does the same
//! and moves it: the profit from the maker's pool into the till, or the loss and the fee out of
//! it. What the two worked out must agree, and the till must end as it began. The order is the
//! one of section 16.2: when the notes owe, the pool's transaction pays the till first, and
//! when the notes are owed, the perps program does.

use pinocchio::{error::ProgramError, AccountView, ProgramResult};
use spr_interface::instruction::{instruction_data::transact::TransactIxData, tag::RING_TRANSACT};
use wincode::{SchemaRead, SchemaWrite};

use crate::{
    error::RingError,
    instructions::{
        perps::{
            check_margin, close_ring, held_by, open_ring, read_maker, read_terms, requirement, settle, Closing,
            Opening, PerpsAccounts,
        },
        ring::{invoke_spp, ring_field, Signs, TRANSACT_SPP_INDEX},
        shared::{
            asset_field, check_deadline, checked_lots, market_field, price_field, public_input, right_align,
            side_field, verify, Proof, Stated,
        },
    },
    state::read_config,
    verifying_keys, AUTHORITY_OWNER,
};

#[derive(Clone, Debug, PartialEq, Eq, SchemaRead, SchemaWrite)]
pub struct OpenPositionIxData {
    pub proof: Proof,
    /// False for a buy (the member goes long), true for a sell.
    pub sell: bool,
    /// Thousandths of a lot.
    pub lots: u64,
    /// The member's limit, in millionths of the market's unit: the price the position is
    /// entered at, whatever better price the maker's curve fills.
    pub limit: i64,
    /// The maker's update the quote was made on.
    pub sequence: u64,
    /// The market's funding index the position enters at.
    pub funding_entry: i64,
    /// The position's margin, raw USDC: the amount of the note written.
    pub margin: u64,
    /// The position's commitment and its note's blinding.
    pub note: Stated,
    pub transact: TransactIxData,
}

pub fn open(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    if accounts.len() < 12 {
        return Err(ProgramError::NotEnoughAccountKeys);
    }
    let (ours, spp_accounts) = accounts.split_at_mut(12);
    let [cfg, perps_program, perps_config, terms, maker, market, pool, till, insurance, treasury, token_program, authority] =
        ours
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let OpenPositionIxData {
        proof,
        sell,
        lots,
        limit,
        sequence,
        funding_entry,
        margin: stated_margin,
        note,
        transact,
    } = wincode::deserialize_exact(data).map_err(|_| RingError::InvalidInstructionData)?;

    let config = read_config(cfg)?;
    if perps_program.address() != &config.perps {
        return Err(RingError::WrongAccount.into());
    }
    let listed = read_terms(&config.perps, terms)?;
    let maker_key = read_maker(&config.perps, maker)?;
    check_deadline(transact.expiry_unix_ts)?;
    let size = checked_lots(lots)?;
    let margin_per_lot = u64::try_from(listed.rules.initial_per_lot).map_err(|_| RingError::RuleFailed)?;
    let margin = requirement(listed.rules.initial_per_lot, size)?;
    let fee = requirement(listed.fee_per_lot, size)?;
    // what the instruction states of the note is what the market's terms give it
    if funding_entry != listed.funding_index || stated_margin != margin {
        return Err(RingError::NoteMisstated.into());
    }

    // the position's terms are hashed on their own first, as the circuit does
    let named = public_input(&[
        &asset_field(&maker_key)?,
        &market_field(listed.market, listed.days),
        &side_field(sell),
        &right_align(u128::from(lots)),
        &price_field(limit),
        &price_field(listed.funding_index),
    ])?;
    let input = public_input(&[
        &transact.private_tx_hash,
        &ring_field()?,
        &config.usdc_asset,
        &AUTHORITY_OWNER,
        &named,
        &right_align(u128::from(margin_per_lot)),
        &right_align(u128::from(transact.expiry_unix_ts)),
        &note.field()?,
    ])?;
    verify(&proof, input, &verifying_keys::open_position::VERIFYINGKEY)?;

    let held = held_by(till)?;
    let transact_bytes = transact.serialize().map_err(|_| RingError::InvalidInstructionData)?;
    invoke_spp(
        spp_accounts,
        TRANSACT_SPP_INDEX,
        RING_TRANSACT,
        &transact_bytes,
        Signs::RingAndAuthority,
    )?;

    let asked = Opening {
        sell,
        lots,
        limit,
        sequence,
    };
    let opened = open_ring(
        &PerpsAccounts {
            program: perps_program,
            config: perps_config,
            terms,
            maker,
            market,
            pool,
            till,
            insurance,
            treasury,
            token_program,
        },
        authority,
        &asked,
    )?;
    opened.check(&asked, fee, margin, listed.funding_index)?;
    if held_by(till)? != held {
        return Err(RingError::TillNotSettled.into());
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, SchemaRead, SchemaWrite)]
pub struct ClosePositionIxData {
    pub proof: Proof,
    /// The position's own side: false for a long, true for a short.
    pub sell: bool,
    /// Thousandths of a lot.
    pub lots: u64,
    /// The position's entry price and the funding index it was last settled at.
    pub entry: i64,
    pub funding_entry: i64,
    /// The position's margin, raw USDC: its note's amount.
    pub margin: u64,
    /// The member's limit for the close, in millionths of the market's unit: the price the
    /// position is closed at, whatever better price the maker's curve fills.
    pub limit: i64,
    /// The maker's update the quote was made on.
    pub sequence: u64,
    pub transact: TransactIxData,
}

pub fn close(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    if accounts.len() < 12 {
        return Err(ProgramError::NotEnoughAccountKeys);
    }
    let (ours, spp_accounts) = accounts.split_at_mut(12);
    let [cfg, perps_program, perps_config, terms, maker, market, pool, till, insurance, treasury, token_program, authority] =
        ours
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let ClosePositionIxData {
        proof,
        sell,
        lots,
        entry,
        funding_entry,
        margin,
        limit,
        sequence,
        transact,
    } = wincode::deserialize_exact(data).map_err(|_| RingError::InvalidInstructionData)?;

    let config = read_config(cfg)?;
    if perps_program.address() != &config.perps {
        return Err(RingError::WrongAccount.into());
    }
    let listed = read_terms(&config.perps, terms)?;
    let maker_key = read_maker(&config.perps, maker)?;
    check_deadline(transact.expiry_unix_ts)?;
    let size = checked_lots(lots)?;

    let input = public_input(&[
        &transact.private_tx_hash,
        &ring_field()?,
        &config.usdc_asset,
        &AUTHORITY_OWNER,
        &asset_field(&maker_key)?,
        &market_field(listed.market, listed.days),
        &side_field(sell),
        &right_align(u128::from(lots)),
        &price_field(entry),
        &price_field(funding_entry),
        &right_align(u128::from(margin)),
        &right_align(u128::from(transact.expiry_unix_ts)),
    ])?;
    verify(&proof, input, &verifying_keys::close_position::VERIFYINGKEY)?;

    let asked = Closing {
        held: whether_program_core::collateral::Position {
            lots: if sell { -size } else { size },
            entry,
            margin: i64::try_from(margin).map_err(|_| RingError::RuleFailed)?,
            funding_entry,
        },
        limit,
        sequence,
    };
    let settled = settle(&asked.held, limit, &listed, held_by(insurance)?)?;
    let perps = PerpsAccounts {
        program: perps_program,
        config: perps_config,
        terms,
        maker,
        market,
        pool,
        till,
        insurance,
        treasury,
        token_program,
    };
    let held = held_by(till)?;
    let transact_bytes = transact.serialize().map_err(|_| RingError::InvalidInstructionData)?;
    let closed = if settled.out_of_the_notes > 0 {
        // the notes owe: they pay the till, and the perps program takes it from there
        invoke_spp(
            spp_accounts,
            TRANSACT_SPP_INDEX,
            RING_TRANSACT,
            &transact_bytes,
            Signs::RingAndAuthority,
        )?;
        close_ring(&perps, authority, &asked)?
    } else {
        // the notes are owed, or nothing crosses: the perps program pays the till, and the
        // pool's transaction takes it in
        let closed = close_ring(&perps, authority, &asked)?;
        invoke_spp(
            spp_accounts,
            TRANSACT_SPP_INDEX,
            RING_TRANSACT,
            &transact_bytes,
            Signs::RingAndAuthority,
        )?;
        closed
    };
    closed.check(&asked, &settled)?;
    if held_by(till)? != held {
        return Err(RingError::TillNotSettled.into());
    }
    Ok(())
}

/// AdjustMargin's data: the proof, the position as its note says it, its margin now and the
/// margin it is to hold, then the pool's transaction.
#[derive(Clone, Debug, PartialEq, Eq, SchemaRead, SchemaWrite)]
pub struct AdjustMarginIxData {
    pub proof: Proof,
    /// The position's own side: false for a long, true for a short.
    pub sell: bool,
    /// Thousandths of a lot.
    pub lots: u64,
    pub entry: i64,
    pub funding_entry: i64,
    /// The position's margin, raw USDC: its note's amount now, and the amount of the note the
    /// transaction writes.
    pub margin_before: u64,
    pub margin_after: u64,
    /// The position's commitment and the blinding of the note written.
    pub note: Stated,
    pub transact: TransactIxData,
}

/// AdjustMargin: a member adds margin to a position from their account note, or takes margin
/// out of it into the account note (sections 4.2 and 14).
///
/// Accounts: config, the perps program's terms for the market, the maker, the authority, then
/// the ring transaction's accounts as the pool takes them.
///
/// The account note and the position go in, and both come out: the position with the same data
/// and the new margin, the account note with the same list. Nothing leaves the ring, so the
/// perps program is not called. The program holds the change to the rules itself, at the
/// market's terms and mark: margin is added at any time, and taken out only while what stays
/// is at least the initial margin. Only the member can make the proof, and their key signs the
/// pool's transaction.
///
/// The instruction states the note written whole (section 17): the position's terms and its new
/// margin, its commitment and the note's blinding, which the proof holds to the note.
pub fn adjust_margin(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    if accounts.len() < 4 {
        return Err(ProgramError::NotEnoughAccountKeys);
    }
    let (ours, spp_accounts) = accounts.split_at_mut(4);
    let [cfg, terms, maker, _authority] = ours else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let AdjustMarginIxData {
        proof,
        sell,
        lots,
        entry,
        funding_entry,
        margin_before,
        margin_after,
        note,
        transact,
    } = wincode::deserialize_exact(data).map_err(|_| RingError::InvalidInstructionData)?;

    let config = read_config(cfg)?;
    let listed = read_terms(&config.perps, terms)?;
    let maker_key = read_maker(&config.perps, maker)?;
    check_deadline(transact.expiry_unix_ts)?;
    let size = checked_lots(lots)?;
    let held = whether_program_core::collateral::Position {
        lots: if sell { -size } else { size },
        entry,
        margin: i64::try_from(margin_before).map_err(|_| RingError::RuleFailed)?,
        funding_entry,
    };
    check_margin(
        &held,
        i64::try_from(margin_after).map_err(|_| RingError::RuleFailed)?,
        &listed,
    )?;

    // the position's terms are hashed on their own first, as the circuit does
    let named = public_input(&[
        &asset_field(&maker_key)?,
        &market_field(listed.market, listed.days),
        &side_field(sell),
        &right_align(u128::from(lots)),
        &price_field(entry),
        &price_field(funding_entry),
    ])?;
    let input = public_input(&[
        &transact.private_tx_hash,
        &ring_field()?,
        &config.usdc_asset,
        &AUTHORITY_OWNER,
        &named,
        &right_align(u128::from(margin_before)),
        &right_align(u128::from(margin_after)),
        &right_align(u128::from(transact.expiry_unix_ts)),
        &note.field()?,
    ])?;
    verify(&proof, input, &verifying_keys::margin::VERIFYINGKEY)?;

    let transact_bytes = transact.serialize().map_err(|_| RingError::InvalidInstructionData)?;
    invoke_spp(
        spp_accounts,
        TRANSACT_SPP_INDEX,
        RING_TRANSACT,
        &transact_bytes,
        Signs::RingAndAuthority,
    )
}
