//! The perps program with collateral, as the ring calls it and reads it
//! (`docs/collateral_and_makers_spec.md`, section 16).
//!
//! That program runs the rules for a member's position as it does for a position it holds
//! itself. The ring names the position, and what crosses between the ring's notes and that
//! program's accounts passes through the till: a token account the authority holds, which is
//! empty between instructions.

#[cfg(any(target_os = "solana", target_arch = "bpf"))]
use pinocchio::{
    address::address_eq,
    cpi::{get_return_data, invoke_signed_with_bounds, Seed, Signer},
    instruction::{InstructionAccount, InstructionView},
};
use pinocchio::{error::ProgramError, AccountView, Address};
use whether_program_core::collateral::{self, Flows, Position, Terms};

use crate::error::RingError;

/// `TradeRing`'s tag in the perps program with collateral.
pub const TRADE_RING: u8 = 19;
/// What `TradeRing` hands back: eight 8-byte numbers.
pub const OPENED_LEN: usize = 64;
/// `CloseRing`'s tag.
pub const CLOSE_RING: u8 = 21;
/// What `CloseRing` hands back: ten 8-byte numbers.
pub const CLOSED_LEN: usize = 80;
/// `LiquidateRing`'s tag.
pub const LIQUIDATE_RING: u8 = 22;
/// What `LiquidateRing` hands back: ten 8-byte numbers.
pub const LIQUIDATED_LEN: usize = 80;
/// `ReduceRing`'s tag.
pub const REDUCE_RING: u8 = 23;
/// What `ReduceRing` hands back: six 8-byte numbers.
pub const REDUCED_LEN: usize = 48;

/// The perps program's accounts a ring entry point takes after the authority, in its order: its
/// config, the market's terms, the maker, the maker market, the maker's pool, the till, the
/// insurance fund, the treasury and the token program.
pub struct PerpsAccounts<'a> {
    pub program: &'a AccountView,
    pub config: &'a AccountView,
    pub terms: &'a AccountView,
    pub maker: &'a AccountView,
    pub market: &'a AccountView,
    pub pool: &'a AccountView,
    pub till: &'a AccountView,
    pub insurance: &'a AccountView,
    pub treasury: &'a AccountView,
    pub token_program: &'a AccountView,
}

/// Where the perps program with collateral keeps what the ring reads of its accounts, at its
/// layout version 1 (`whether-perps-collateral`'s `state` module; the tests check every offset
/// against it).
pub mod layout {
    pub const LAYOUT_VERSION: u8 = 1;

    pub const KIND_TERMS: u8 = 2;
    pub const TERMS_LEN: usize = 200;
    /// The terms of a market with a cap on its price: the same fields where they were, and the
    /// cap after them. The ring does not read the cap: the perps program holds every fill and
    /// the mark to it, and the ring takes the price that program gives.
    pub const TERMS_CAPPED_LEN: usize = 208;
    pub const TERMS_MARKET: usize = 4;
    pub const TERMS_DAYS: usize = 6;
    pub const TERMS_POINT_VALUE: usize = 16;
    pub const TERMS_INITIAL_PER_LOT: usize = 48;
    pub const TERMS_MAINTENANCE_PER_LOT: usize = 56;
    pub const TERMS_PENALTY_PER_LOT: usize = 64;
    pub const TERMS_MIN_CLOSE_SHARE: usize = 72;
    pub const TERMS_MIN_LEFT: usize = 80;
    pub const TERMS_FEE_PER_LOT: usize = 128;
    pub const TERMS_HAS_MARK: usize = 8;
    pub const TERMS_MARK: usize = 152;
    pub const TERMS_FUNDING_INDEX: usize = 168;

    pub const KIND_MAKER: u8 = 3;
    pub const MAKER_LEN: usize = 80;
    /// A maker's account once it has opened its pool to depositors: the same fields where they
    /// were, and a running total after them that the ring does not read.
    pub const MAKER_GROWN_LEN: usize = 136;
    pub const MAKER_KEY: usize = 8;
    pub const MAKER_FLOOR_TOTAL: usize = 64;
    pub const MAKER_OWED_TOTAL: usize = 72;
}

/// What the ring reads of a market's terms: the market and its tenor, the terms the rules take,
/// the taker fee a lot in raw USDC, and the funding index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed {
    pub market: u16,
    pub days: u16,
    pub rules: Terms,
    pub fee_per_lot: i64,
    /// The market's mark, once it has one.
    pub mark: Option<i64>,
    pub funding_index: i64,
}

fn i64_at(d: &[u8], at: usize) -> i64 {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&d[at..at + 8]);
    i64::from_le_bytes(bytes)
}

/// A market's terms from the bytes of the perps program's account, if they are one.
pub fn listed_of(d: &[u8]) -> Option<Listed> {
    let sized = d.len() == layout::TERMS_LEN || d.len() == layout::TERMS_CAPPED_LEN;
    if !sized || d[0] != layout::KIND_TERMS || d[1] != layout::LAYOUT_VERSION {
        return None;
    }
    Some(Listed {
        market: u16::from_le_bytes([d[layout::TERMS_MARKET], d[layout::TERMS_MARKET + 1]]),
        days: u16::from_le_bytes([d[layout::TERMS_DAYS], d[layout::TERMS_DAYS + 1]]),
        rules: Terms {
            point_value: i64_at(d, layout::TERMS_POINT_VALUE),
            initial_per_lot: i64_at(d, layout::TERMS_INITIAL_PER_LOT),
            maintenance_per_lot: i64_at(d, layout::TERMS_MAINTENANCE_PER_LOT),
            penalty_per_lot: i64_at(d, layout::TERMS_PENALTY_PER_LOT),
            min_close_share: i64_at(d, layout::TERMS_MIN_CLOSE_SHARE),
            min_left: i64_at(d, layout::TERMS_MIN_LEFT),
        },
        fee_per_lot: i64_at(d, layout::TERMS_FEE_PER_LOT),
        mark: (d[layout::TERMS_HAS_MARK] == 1).then(|| i64_at(d, layout::TERMS_MARK)),
        funding_index: i64_at(d, layout::TERMS_FUNDING_INDEX),
    })
}

/// Holds a change of a position's margin to the rules (section 4.2): margin is added at any
/// time, and taken out only while what stays is at least the initial margin at the market's
/// terms, and the position's equity at the mark is too.
pub fn check_margin(held: &Position, margin_after: i64, listed: &Listed) -> Result<(), RingError> {
    let moved = margin_after.checked_sub(held.margin).ok_or(RingError::RuleFailed)?;
    if moved == 0 {
        return Err(RingError::NoChange);
    }
    let after = if moved > 0 {
        collateral::add_margin(held, moved)
            .map_err(|_| RingError::RuleFailed)?
            .0
    } else {
        let mark = listed.mark.ok_or(RingError::MarginTooLow)?;
        collateral::remove_margin(held, -moved, mark, listed.funding_index, &listed.rules)
            .map_err(|_| RingError::MarginTooLow)?
            .0
    };
    if after.margin != margin_after {
        return Err(RingError::RuleFailed);
    }
    Ok(())
}

/// A maker's key from the bytes of the perps program's account, if they are one.
pub fn maker_of(d: &[u8]) -> Option<[u8; 32]> {
    let sized = d.len() == layout::MAKER_LEN || d.len() == layout::MAKER_GROWN_LEN;
    if !sized || d[0] != layout::KIND_MAKER || d[1] != layout::LAYOUT_VERSION {
        return None;
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&d[layout::MAKER_KEY..layout::MAKER_KEY + 32]);
    Some(key)
}

/// What the ring reads of a maker's running totals: the floor its pool is reduced below, and what
/// its open positions would be paid above their margins at the marks (section 4.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Totals {
    pub floor: i64,
    pub owed: i64,
}

/// A maker's totals from the bytes of the perps program's account, if they are one.
pub fn totals_of(d: &[u8]) -> Option<Totals> {
    maker_of(d).map(|_| Totals {
        floor: i64_at(d, layout::MAKER_FLOOR_TOTAL),
        owed: i64_at(d, layout::MAKER_OWED_TOTAL),
    })
}

/// A maker's totals, from the perps program's own account.
pub fn read_totals(perps: &Address, account: &AccountView) -> Result<Totals, RingError> {
    if !account.owned_by(perps) {
        return Err(RingError::WrongAccount);
    }
    let d = account.try_borrow().map_err(|_| RingError::WrongAccount)?;
    totals_of(&d).ok_or(RingError::WrongAccount)
}

/// A market's terms, from the perps program's own account. That program checks the account's
/// address when it is called with it, so its owner and its kind are enough here.
pub fn read_terms(perps: &Address, account: &AccountView) -> Result<Listed, RingError> {
    if !account.owned_by(perps) {
        return Err(RingError::WrongAccount);
    }
    let d = account.try_borrow().map_err(|_| RingError::WrongAccount)?;
    listed_of(&d).ok_or(RingError::WrongAccount)
}

/// A maker's key, from the perps program's own account.
pub fn read_maker(perps: &Address, account: &AccountView) -> Result<[u8; 32], RingError> {
    if !account.owned_by(perps) {
        return Err(RingError::WrongAccount);
    }
    let d = account.try_borrow().map_err(|_| RingError::WrongAccount)?;
    maker_of(&d).ok_or(RingError::WrongAccount)
}

/// What a token account holds: the amount of an SPL token account.
pub fn held_by(account: &AccountView) -> Result<u64, RingError> {
    let d = account.try_borrow().map_err(|_| RingError::WrongAccount)?;
    let amount = d.get(64..72).ok_or(RingError::WrongAccount)?;
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(amount);
    Ok(u64::from_le_bytes(bytes))
}

/// What `lots` post or pay at an amount per lot, by the rules' own function, rounded up.
pub fn requirement(per_lot: i64, lots: i64) -> Result<u64, RingError> {
    let amount = collateral::requirement(per_lot, lots).map_err(|_| RingError::RuleFailed)?;
    u64::try_from(amount).map_err(|_| RingError::RuleFailed)
}

/// What the ring asks the perps program to open: the whole size at the member's limit or better,
/// against the update the quote was made on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opening {
    pub sell: bool,
    pub lots: u64,
    pub limit: i64,
    pub sequence: u64,
}

impl Opening {
    /// `TradeRing`'s instruction data (`program/collateral/src/instruction.rs`).
    pub fn data(&self) -> [u8; 28] {
        let mut d = [0u8; 28];
        d[0] = TRADE_RING;
        d[1] = u8::from(self.sell);
        d[2..10].copy_from_slice(&self.lots.to_le_bytes());
        d[10] = 1;
        d[11..19].copy_from_slice(&self.limit.to_le_bytes());
        d[19] = 1;
        d[20..28].copy_from_slice(&self.sequence.to_le_bytes());
        d
    }
}

/// What `TradeRing` handed back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opened {
    pub lots: i64,
    pub refused: i64,
    pub price: i64,
    pub sequence: u64,
    pub slot: u64,
    pub fee: i64,
    pub margin: i64,
    pub funding_entry: i64,
}

impl Opened {
    pub fn parse(d: &[u8]) -> Result<Self, RingError> {
        if d.len() != OPENED_LEN {
            return Err(RingError::UnexpectedFill);
        }
        let at = |i: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&d[i * 8..i * 8 + 8]);
            i64::from_le_bytes(b)
        };
        Ok(Opened {
            lots: at(0),
            refused: at(1),
            price: at(2),
            sequence: at(3) as u64,
            slot: at(4) as u64,
            fee: at(5),
            margin: at(6),
            funding_entry: at(7),
        })
    }

    /// Holds what the perps program did to what the proof was made for: the whole size, on the
    /// quote's update, at the member's limit or better, at the fee, the margin and the funding
    /// index the ring worked out from the market's terms before it called.
    pub fn check(&self, asked: &Opening, fee: u64, margin: u64, funding_entry: i64) -> Result<(), RingError> {
        if self.refused != 0 || self.lots != asked.lots as i64 {
            return Err(RingError::PartialFill);
        }
        let worse = if asked.sell {
            self.price < asked.limit
        } else {
            self.price > asked.limit
        };
        if worse {
            return Err(RingError::WorseThanLimit);
        }
        if self.sequence != asked.sequence
            || self.fee != fee as i64
            || self.margin != margin as i64
            || self.funding_entry != funding_entry
        {
            return Err(RingError::UnexpectedFill);
        }
        Ok(())
    }
}

/// Calls one of the perps program's ring entry points with `data`, signing as the authority (the
/// address the platform registered with `SetRing`, and the holder of the till). The maker's pool
/// is writable when the entry point may pay from it or into it. `keeper_tokens` is the one
/// account a liquidation takes after the others. Hands back the return data.
#[cfg(any(target_os = "solana", target_arch = "bpf"))]
#[inline(never)]
fn call<const N: usize>(
    perps: &PerpsAccounts,
    authority: &AccountView,
    data: &[u8],
    pool_writable: bool,
    keeper_tokens: Option<&AccountView>,
) -> Result<[u8; N], ProgramError> {
    let (authority_address, bump) = Address::find_program_address(&[crate::AUTHORITY_SEED], &crate::ID);
    if !address_eq(authority.address(), &authority_address) {
        return Err(RingError::WrongAccount.into());
    }
    let metas = [
        InstructionAccount::readonly_signer(authority.address()),
        InstructionAccount::readonly(perps.config.address()),
        InstructionAccount::writable(perps.terms.address()),
        InstructionAccount::writable(perps.maker.address()),
        InstructionAccount::writable(perps.market.address()),
        InstructionAccount::new(perps.pool.address(), pool_writable, false),
        InstructionAccount::writable(perps.till.address()),
        InstructionAccount::writable(perps.insurance.address()),
        InstructionAccount::writable(perps.treasury.address()),
        InstructionAccount::readonly(perps.token_program.address()),
        // the last is used only when there is a keeper to pay
        InstructionAccount::writable(keeper_tokens.unwrap_or(perps.till).address()),
    ];
    let taken = if keeper_tokens.is_some() { 11 } else { 10 };
    let instruction = InstructionView {
        program_id: perps.program.address(),
        accounts: &metas[..taken],
        data,
    };
    let bump = [bump];
    let seeds = [Seed::from(crate::AUTHORITY_SEED), Seed::from(&bump)];
    let views = [
        authority,
        perps.config,
        perps.terms,
        perps.maker,
        perps.market,
        perps.pool,
        perps.till,
        perps.insurance,
        perps.treasury,
        perps.token_program,
        keeper_tokens.unwrap_or(perps.till),
    ];
    invoke_signed_with_bounds::<11, _>(&instruction, &views[..taken], &[Signer::from(&seeds)])?;
    let returned = get_return_data().ok_or(RingError::UnexpectedFill)?;
    if !address_eq(returned.program_id(), perps.program.address()) {
        return Err(RingError::UnexpectedFill.into());
    }
    let mut handed_back = [0u8; N];
    if returned.as_slice().len() != N {
        return Err(RingError::UnexpectedFill.into());
    }
    handed_back.copy_from_slice(returned.as_slice());
    Ok(handed_back)
}

/// Calls the perps program's `TradeRing` and reads back what it did.
#[cfg(any(target_os = "solana", target_arch = "bpf"))]
pub fn open_ring(perps: &PerpsAccounts, authority: &AccountView, asked: &Opening) -> Result<Opened, ProgramError> {
    Ok(Opened::parse(&call::<OPENED_LEN>(
        perps,
        authority,
        &asked.data(),
        false,
        None,
    )?)?)
}

/// Calls the perps program's `CloseRing` and reads back what it did.
#[cfg(any(target_os = "solana", target_arch = "bpf"))]
pub fn close_ring(perps: &PerpsAccounts, authority: &AccountView, asked: &Closing) -> Result<Closed, ProgramError> {
    Ok(Closed::parse(&call::<CLOSED_LEN>(
        perps,
        authority,
        &asked.data(),
        true,
        None,
    )?)?)
}

/// Calls the perps program's `LiquidateRing`, the keeper's half of the penalty going to
/// `keeper_tokens`, and reads back what it did.
#[cfg(any(target_os = "solana", target_arch = "bpf"))]
pub fn liquidate_ring(
    perps: &PerpsAccounts,
    authority: &AccountView,
    keeper_tokens: &AccountView,
    held: &Position,
) -> Result<Liquidated, ProgramError> {
    Ok(Liquidated::parse(&call::<LIQUIDATED_LEN>(
        perps,
        authority,
        &liquidate_ring_data(held),
        true,
        Some(keeper_tokens),
    )?)?)
}

#[cfg(not(any(target_os = "solana", target_arch = "bpf")))]
pub fn liquidate_ring(
    _perps: &PerpsAccounts,
    _authority: &AccountView,
    _keeper_tokens: &AccountView,
    _held: &Position,
) -> Result<Liquidated, ProgramError> {
    Err(RingError::OffChain.into())
}

/// A position as the ring names it to the perps program, after an entry point's tag.
fn named(tag: u8, held: &Position) -> [u8; 33] {
    let mut d = [0u8; 33];
    d[0] = tag;
    d[1..9].copy_from_slice(&held.lots.to_le_bytes());
    d[9..17].copy_from_slice(&held.entry.to_le_bytes());
    d[17..25].copy_from_slice(&held.margin.to_le_bytes());
    d[25..33].copy_from_slice(&held.funding_entry.to_le_bytes());
    d
}

/// `LiquidateRing`'s instruction data (`program/collateral/src/instruction.rs`).
pub fn liquidate_ring_data(held: &Position) -> [u8; 33] {
    named(LIQUIDATE_RING, held)
}

/// `ReduceRing`'s instruction data (`program/collateral/src/instruction.rs`).
pub fn reduce_ring_data(held: &Position) -> [u8; 33] {
    named(REDUCE_RING, held)
}

/// Calls the perps program's `ReduceRing` and reads back what it did.
#[cfg(any(target_os = "solana", target_arch = "bpf"))]
pub fn reduce_ring(perps: &PerpsAccounts, authority: &AccountView, held: &Position) -> Result<Reduced, ProgramError> {
    Ok(Reduced::parse(&call::<REDUCED_LEN>(
        perps,
        authority,
        &reduce_ring_data(held),
        true,
        None,
    )?)?)
}

#[cfg(not(any(target_os = "solana", target_arch = "bpf")))]
pub fn reduce_ring(
    _perps: &PerpsAccounts,
    _authority: &AccountView,
    _held: &Position,
) -> Result<Reduced, ProgramError> {
    Err(RingError::OffChain.into())
}

/// What closing a winner against a short pool does, by the rules: the mark it closes at, the
/// money, and what that brings into the ring's notes through the till.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reduction {
    pub mark: i64,
    /// The market's funding index the position is settled to.
    pub funding: i64,
    pub flows: Flows,
    /// What the till pays the ring's notes: what the member is paid above their margin, which
    /// is in the notes already.
    pub into_the_notes: i64,
}

/// What closing `held` against its maker's short pool does at the market's terms, mark and
/// funding index, with `pool` in the maker's pool and `fund` in the insurance fund, by the rules'
/// own function (section 4.7). It is refused while the pool is at or above the maker's floor,
/// and for a position that is not winning.
pub fn reduction(
    held: &Position,
    listed: &Listed,
    totals: &Totals,
    pool: u64,
    fund: u64,
) -> Result<Reduction, RingError> {
    let mark = listed.mark.ok_or(RingError::NotReducible)?;
    let pool = i64::try_from(pool).map_err(|_| RingError::RuleFailed)?;
    let fund = i64::try_from(fund).map_err(|_| RingError::RuleFailed)?;
    if pool >= totals.floor {
        return Err(RingError::NotReducible);
    }
    let flows = collateral::reduce(held, mark, listed.funding_index, &listed.rules, pool, fund, totals.owed).map_err(
        |error| match error {
            collateral::Error::NotWinner => RingError::NotReducible,
            _ => RingError::RuleFailed,
        },
    )?;
    let into_the_notes = flows.to_trader.checked_sub(held.margin).ok_or(RingError::RuleFailed)?;
    if into_the_notes < 0 {
        return Err(RingError::RuleFailed);
    }
    Ok(Reduction {
        mark,
        funding: listed.funding_index,
        flows,
        into_the_notes,
    })
}

/// What `ReduceRing` handed back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reduced {
    pub lots: i64,
    pub mark: i64,
    pub to_trader: i64,
    pub to_pool: i64,
    pub from_insurance: i64,
    pub unpaid: i64,
}

impl Reduced {
    pub fn parse(d: &[u8]) -> Result<Self, RingError> {
        if d.len() != REDUCED_LEN {
            return Err(RingError::UnexpectedFill);
        }
        let at = |i: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&d[i * 8..i * 8 + 8]);
            i64::from_le_bytes(b)
        };
        Ok(Reduced {
            lots: at(0),
            mark: at(1),
            to_trader: at(2),
            to_pool: at(3),
            from_insurance: at(4),
            unpaid: at(5),
        })
    }

    /// Holds what the perps program did to what the ring worked out before it called: the whole
    /// of `held` at the mark, and the same money.
    pub fn check(&self, held: &Position, worked_out: &Reduction) -> Result<(), RingError> {
        let flows = &worked_out.flows;
        let same = Some(self.lots) == held.lots.checked_abs()
            && self.mark == worked_out.mark
            && self.to_trader == flows.to_trader
            && self.to_pool == flows.to_pool
            && self.from_insurance == flows.from_insurance
            && self.unpaid == flows.unpaid;
        if same {
            Ok(())
        } else {
            Err(RingError::UnexpectedFill)
        }
    }
}

/// What a liquidation does, by the rules: the size closed at the mark, what is left open, the
/// money, and what that leaves to cross between the ring's notes and the perps program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Liquidation {
    pub closed: i64,
    pub mark: i64,
    /// The market's funding index the position is settled to.
    pub funding: i64,
    /// What stays open, if anything does.
    pub left: Option<Position>,
    pub flows: Flows,
    /// What leaves the ring's notes for the till: the loss on the part closed, less what the
    /// insurance fund pays towards it, and the penalty. Negative when the till pays the notes.
    pub out_of_the_notes: i64,
}

/// What liquidating `held` does at the market's terms, mark and funding index, with `fund` in the
/// insurance fund, by the rules' own function. The part closed leaves at the mark (section 16.4).
/// A position that is not below its maintenance margin is refused.
pub fn liquidation(held: &Position, listed: &Listed, fund: u64) -> Result<Liquidation, RingError> {
    let mark = listed.mark.ok_or(RingError::NotLiquidatable)?;
    let fund = i64::try_from(fund).map_err(|_| RingError::RuleFailed)?;
    let (left, flows, closed) = collateral::liquidate(held, mark, mark, listed.funding_index, &listed.rules, fund)
        .map_err(|error| match error {
            collateral::Error::Healthy => RingError::NotLiquidatable,
            _ => RingError::RuleFailed,
        })?;
    let out_of_the_notes = flows
        .to_pool
        .checked_sub(flows.from_insurance)
        .and_then(|crossing| crossing.checked_add(flows.to_keeper))
        .and_then(|crossing| crossing.checked_add(flows.to_insurance))
        .ok_or(RingError::RuleFailed)?;
    Ok(Liquidation {
        closed,
        mark,
        funding: listed.funding_index,
        left,
        flows,
        out_of_the_notes,
    })
}

/// What `LiquidateRing` handed back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Liquidated {
    pub closed: i64,
    pub mark: i64,
    pub lots_left: i64,
    pub margin_left: i64,
    pub to_trader: i64,
    pub to_pool: i64,
    pub to_keeper: i64,
    pub to_insurance: i64,
    pub from_insurance: i64,
    pub maker_bears: i64,
}

impl Liquidated {
    pub fn parse(d: &[u8]) -> Result<Self, RingError> {
        if d.len() != LIQUIDATED_LEN {
            return Err(RingError::UnexpectedFill);
        }
        let at = |i: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&d[i * 8..i * 8 + 8]);
            i64::from_le_bytes(b)
        };
        Ok(Liquidated {
            closed: at(0),
            mark: at(1),
            lots_left: at(2),
            margin_left: at(3),
            to_trader: at(4),
            to_pool: at(5),
            to_keeper: at(6),
            to_insurance: at(7),
            from_insurance: at(8),
            maker_bears: at(9),
        })
    }

    /// Holds what the perps program did to what the ring worked out before it called.
    pub fn check(&self, worked_out: &Liquidation) -> Result<(), RingError> {
        let flows = &worked_out.flows;
        let same = self.closed == worked_out.closed
            && self.mark == worked_out.mark
            && self.lots_left == worked_out.left.map_or(0, |left| left.lots)
            && self.margin_left == worked_out.left.map_or(0, |left| left.margin)
            && self.to_trader == flows.to_trader
            && self.to_pool == flows.to_pool
            && self.to_keeper == flows.to_keeper
            && self.to_insurance == flows.to_insurance
            && self.from_insurance == flows.from_insurance
            && self.maker_bears == flows.maker_bears;
        if same {
            Ok(())
        } else {
            Err(RingError::UnexpectedFill)
        }
    }
}

/// Off chain there is no runtime to invoke: the host build serves the SDK's types and the tests
/// of the rules.
#[cfg(not(any(target_os = "solana", target_arch = "bpf")))]
pub fn open_ring(_perps: &PerpsAccounts, _authority: &AccountView, _asked: &Opening) -> Result<Opened, ProgramError> {
    Err(RingError::OffChain.into())
}

#[cfg(not(any(target_os = "solana", target_arch = "bpf")))]
pub fn close_ring(_perps: &PerpsAccounts, _authority: &AccountView, _asked: &Closing) -> Result<Closed, ProgramError> {
    Err(RingError::OffChain.into())
}

/// What the ring asks the perps program to close: the whole of a position, as the ring names it,
/// at the member's limit or better, against the update the quote was made on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Closing {
    pub held: Position,
    pub limit: i64,
    pub sequence: u64,
}

impl Closing {
    /// `CloseRing`'s instruction data (`program/collateral/src/instruction.rs`).
    pub fn data(&self) -> [u8; 50] {
        let mut d = [0u8; 50];
        d[0] = CLOSE_RING;
        d[1..9].copy_from_slice(&self.held.lots.to_le_bytes());
        d[9..17].copy_from_slice(&self.held.entry.to_le_bytes());
        d[17..25].copy_from_slice(&self.held.margin.to_le_bytes());
        d[25..33].copy_from_slice(&self.held.funding_entry.to_le_bytes());
        d[33..41].copy_from_slice(&self.limit.to_le_bytes());
        d[41] = 1;
        d[42..50].copy_from_slice(&self.sequence.to_le_bytes());
        d
    }
}

/// What a close moves, by the rules: what the member is paid, what goes to the maker's pool
/// (negative when the pool pays), what the insurance fund pays the pool, the taker fee, and what
/// that leaves to cross between the ring's notes and the perps program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settled {
    pub flows: Flows,
    pub fee: u64,
    /// What leaves the ring's notes for the till. Negative when the till pays the notes.
    pub out_of_the_notes: i64,
}

/// What closing the whole of `held` at `limit` moves, by the rules' own function, at the market's
/// terms and funding index, with `fund` in the insurance fund.
pub fn settle(held: &Position, limit: i64, listed: &Listed, fund: u64) -> Result<Settled, RingError> {
    let size = held.lots.checked_abs().ok_or(RingError::RuleFailed)?;
    let fund = i64::try_from(fund).map_err(|_| RingError::RuleFailed)?;
    let (rest, flows) = collateral::decrease(held, size, limit, listed.funding_index, &listed.rules, fund)
        .map_err(|_| RingError::RuleFailed)?;
    if rest.is_some() {
        return Err(RingError::RuleFailed);
    }
    let fee = requirement(listed.fee_per_lot, size)?;
    // The margin is in the notes. What the pool takes, less what the insurance fund pays towards
    // it, comes out of them, and so does the fee.
    let out_of_the_notes = flows
        .to_pool
        .checked_sub(flows.from_insurance)
        .and_then(|crossing| crossing.checked_add(i64::try_from(fee).ok()?))
        .ok_or(RingError::RuleFailed)?;
    Ok(Settled {
        flows,
        fee,
        out_of_the_notes,
    })
}

/// What `CloseRing` handed back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Closed {
    pub lots: i64,
    pub refused: i64,
    pub price: i64,
    pub sequence: u64,
    pub slot: u64,
    pub fee: i64,
    pub to_trader: i64,
    pub to_pool: i64,
    pub from_insurance: i64,
    pub maker_bears: i64,
}

impl Closed {
    pub fn parse(d: &[u8]) -> Result<Self, RingError> {
        if d.len() != CLOSED_LEN {
            return Err(RingError::UnexpectedFill);
        }
        let at = |i: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&d[i * 8..i * 8 + 8]);
            i64::from_le_bytes(b)
        };
        Ok(Closed {
            lots: at(0),
            refused: at(1),
            price: at(2),
            sequence: at(3) as u64,
            slot: at(4) as u64,
            fee: at(5),
            to_trader: at(6),
            to_pool: at(7),
            from_insurance: at(8),
            maker_bears: at(9),
        })
    }

    /// Holds what the perps program did to what the ring worked out before it called: the whole
    /// size, on the quote's update, at the member's limit or better, and the same money.
    pub fn check(&self, asked: &Closing, settled: &Settled) -> Result<(), RingError> {
        let size = asked.held.lots.checked_abs().ok_or(RingError::RuleFailed)?;
        if self.refused != 0 || self.lots != size {
            return Err(RingError::PartialFill);
        }
        // closing a long is a sale, which fills at the limit or above
        let worse = if asked.held.lots > 0 {
            self.price < asked.limit
        } else {
            self.price > asked.limit
        };
        if worse {
            return Err(RingError::WorseThanLimit);
        }
        if self.sequence != asked.sequence
            || self.fee != settled.fee as i64
            || self.to_trader != settled.flows.to_trader
            || self.to_pool != settled.flows.to_pool
            || self.from_insurance != settled.flows.from_insurance
            || self.maker_bears != settled.flows.maker_bears
        {
            return Err(RingError::UnexpectedFill);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handed_back(numbers: [i64; 8]) -> [u8; OPENED_LEN] {
        let mut bytes = [0u8; OPENED_LEN];
        for (i, number) in numbers.iter().enumerate() {
            bytes[i * 8..i * 8 + 8].copy_from_slice(&number.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn what_the_perps_program_opened_is_held_to_what_the_proof_was_made_for() {
        let asked = Opening {
            sell: false,
            lots: 3_000,
            limit: 18_512_345,
            sequence: 4,
        };
        let opened = Opened::parse(&handed_back([3_000, 0, 18_502_345, 4, 99, 300_000, 24_000_000, -7])).unwrap();
        assert_eq!(opened.check(&asked, 300_000, 24_000_000, -7), Ok(()));
        // part of the size, or a price past the limit
        assert_eq!(
            Opened {
                lots: 2_000,
                refused: 1_000,
                ..opened
            }
            .check(&asked, 300_000, 24_000_000, -7),
            Err(RingError::PartialFill)
        );
        assert_eq!(
            Opened {
                price: 18_512_346,
                ..opened
            }
            .check(&asked, 300_000, 24_000_000, -7),
            Err(RingError::WorseThanLimit)
        );
        // another update, another fee, another margin or another funding index than the ring
        // read from the terms
        assert_eq!(
            Opened { sequence: 5, ..opened }.check(&asked, 300_000, 24_000_000, -7),
            Err(RingError::UnexpectedFill)
        );
        assert_eq!(
            opened.check(&asked, 300_001, 24_000_000, -7),
            Err(RingError::UnexpectedFill)
        );
        assert_eq!(
            opened.check(&asked, 300_000, 24_000_001, -7),
            Err(RingError::UnexpectedFill)
        );
        assert_eq!(
            opened.check(&asked, 300_000, 24_000_000, -6),
            Err(RingError::UnexpectedFill)
        );
        // a sale is the other way round
        let sale = Opening { sell: true, ..asked };
        assert_eq!(
            Opened {
                price: 18_512_346,
                ..opened
            }
            .check(&sale, 300_000, 24_000_000, -7),
            Ok(())
        );
        assert_eq!(
            opened.check(&sale, 300_000, 24_000_000, -7),
            Err(RingError::WorseThanLimit)
        );
        assert_eq!(Opened::parse(&[0u8; 48]), Err(RingError::UnexpectedFill));
    }

    #[test]
    fn the_data_is_trade_rings_own() {
        let data = Opening {
            sell: true,
            lots: 1_250,
            limit: -2_250_000,
            sequence: 9,
        }
        .data();
        assert_eq!(data[0], 19);
        assert_eq!(
            whether_perps_collateral::instruction::Instruction::parse(&data)
                .map(|parsed| matches!(
                    parsed,
                    whether_perps_collateral::instruction::Instruction::TradeRing {
                        side: whether_program_core::Side::Sell,
                        lots: 1_250,
                        limit_price: Some(-2_250_000),
                        expected_sequence: Some(9),
                    }
                ))
                .ok(),
            Some(true)
        );
        assert_eq!(requirement(8_000_000, 3_000), Ok(24_000_000));
        assert_eq!(requirement(100_000, 1_001), Ok(100_100));
    }

    fn listed() -> Listed {
        Listed {
            market: 7,
            days: 30,
            rules: Terms {
                point_value: 1_000_000,
                initial_per_lot: 8_000_000,
                maintenance_per_lot: 4_000_000,
                penalty_per_lot: 1_000_000,
                min_close_share: 200,
                min_left: 100,
            },
            fee_per_lot: 100_000,
            mark: Some(100_000_000),
            funding_index: 0,
        }
    }

    #[test]
    fn margin_is_added_at_any_time_and_taken_out_down_to_the_initial_margin() {
        // long three lots from 100: the initial margin is 24
        let held = Position {
            lots: 3_000,
            entry: 100_000_000,
            margin: 30_000_000,
            funding_entry: 0,
        };
        assert_eq!(check_margin(&held, 31_000_000, &listed()), Ok(()));
        assert_eq!(check_margin(&held, 24_000_000, &listed()), Ok(()));
        assert_eq!(check_margin(&held, 23_999_999, &listed()), Err(RingError::MarginTooLow));
        assert_eq!(check_margin(&held, 30_000_000, &listed()), Err(RingError::NoChange));
        // with the mark two below the entry the position has lost six, so its equity is 24 and
        // nothing comes out, though the margin itself is above the initial margin
        let lower = Listed {
            mark: Some(98_000_000),
            ..listed()
        };
        assert_eq!(check_margin(&held, 29_999_999, &lower), Err(RingError::MarginTooLow));
        assert_eq!(check_margin(&held, 30_000_001, &lower), Ok(()));
        // a market with no mark lets nothing out
        let unmarked = Listed { mark: None, ..listed() };
        assert_eq!(check_margin(&held, 29_000_000, &unmarked), Err(RingError::MarginTooLow));
        assert_eq!(check_margin(&held, 31_000_000, &unmarked), Ok(()));
    }

    #[test]
    fn a_close_is_worked_out_by_the_rules_and_held_to_what_the_perps_program_did() {
        // long three lots from 100, with 24 of margin
        let held = Position {
            lots: 3_000,
            entry: 100_000_000,
            margin: 24_000_000,
            funding_entry: 0,
        };
        // a profit of 2 a lot: the pool pays 6, less the fee of 0.3 the notes are owed 5.7
        let up = settle(&held, 102_000_000, &listed(), 0).unwrap();
        assert_eq!(
            (up.flows.to_trader, up.flows.to_pool, up.fee, up.out_of_the_notes),
            (30_000_000, -6_000_000, 300_000, -5_700_000)
        );
        // a loss of 2 a lot: 6 and the fee leave the notes
        let down = settle(&held, 98_000_000, &listed(), 0).unwrap();
        assert_eq!(
            (down.flows.to_trader, down.flows.to_pool, down.out_of_the_notes),
            (18_000_000, 6_000_000, 6_300_000)
        );
        // a loss beyond the margin: the margin leaves the notes, and the fund pays what it has
        let wiped = settle(&held, 90_000_000, &listed(), 1_000_000).unwrap();
        assert_eq!(
            (
                wiped.flows.to_trader,
                wiped.flows.to_pool,
                wiped.flows.from_insurance,
                wiped.flows.maker_bears,
                wiped.out_of_the_notes
            ),
            (0, 25_000_000, 1_000_000, 5_000_000, 24_300_000)
        );
        // What crosses between the notes and the till is the same whatever the insurance fund
        // holds: the fund pays the maker's pool, never the member. A member's wallet relies on
        // this, because it signs the amount without knowing what the fund holds.
        for (limit, fund) in [
            (90_000_000, 0),
            (90_000_000, u64::MAX >> 2),
            (102_000_000, 7),
            (98_000_000, 7),
        ] {
            assert_eq!(
                settle(&held, limit, &listed(), fund).unwrap().out_of_the_notes,
                settle(&held, limit, &listed(), 1_000_000).unwrap().out_of_the_notes,
                "{limit} with {fund} in the fund"
            );
        }
        // a profit smaller than the fee: the notes still owe
        let thin = settle(&held, 100_050_000, &listed(), 0).unwrap();
        assert_eq!((thin.flows.to_pool, thin.out_of_the_notes), (-150_000, 150_000));

        let asked = Closing {
            held,
            limit: 102_000_000,
            sequence: 4,
        };
        let mut bytes = [0u8; CLOSED_LEN];
        for (i, number) in [3_000i64, 0, 102_010_000, 4, 99, 300_000, 30_000_000, -6_000_000, 0, 0]
            .iter()
            .enumerate()
        {
            bytes[i * 8..i * 8 + 8].copy_from_slice(&number.to_le_bytes());
        }
        let closed = Closed::parse(&bytes).unwrap();
        assert_eq!(closed.check(&asked, &up), Ok(()));
        // a sale filled below the limit, part of the size, another update, or other money
        assert_eq!(
            Closed {
                price: 101_999_999,
                ..closed
            }
            .check(&asked, &up),
            Err(RingError::WorseThanLimit)
        );
        assert_eq!(
            Closed {
                lots: 2_000,
                refused: 1_000,
                ..closed
            }
            .check(&asked, &up),
            Err(RingError::PartialFill)
        );
        assert_eq!(
            Closed { sequence: 5, ..closed }.check(&asked, &up),
            Err(RingError::UnexpectedFill)
        );
        assert_eq!(
            Closed {
                to_trader: 30_000_001,
                ..closed
            }
            .check(&asked, &up),
            Err(RingError::UnexpectedFill)
        );
        assert_eq!(closed.check(&asked, &down), Err(RingError::UnexpectedFill));
        // closing a short is a purchase, which fills at the limit or below
        let short = Closing {
            held: Position { lots: -3_000, ..held },
            ..asked
        };
        let bought = settle(&short.held, 102_000_000, &listed(), 0).unwrap();
        assert_eq!(
            Closed {
                price: 102_000_001,
                to_trader: bought.flows.to_trader,
                to_pool: bought.flows.to_pool,
                ..closed
            }
            .check(&short, &bought),
            Err(RingError::WorseThanLimit)
        );
        assert_eq!(Closed::parse(&bytes[..64]), Err(RingError::UnexpectedFill));

        // the data is CloseRing's own
        let data = asked.data();
        assert_eq!(data[0], 21);
        assert!(matches!(
            whether_perps_collateral::instruction::Instruction::parse(&data),
            Ok(whether_perps_collateral::instruction::Instruction::CloseRing {
                lots: 3_000,
                entry: 100_000_000,
                margin: 24_000_000,
                funding_entry: 0,
                limit_price: 102_000_000,
                expected_sequence: Some(4),
            })
        ));
    }

    #[test]
    fn a_liquidation_is_worked_out_by_the_rules_at_the_mark_and_held_to_what_the_perps_program_did() {
        // long three lots from 100 with 24 of margin: the maintenance margin is 12
        let held = Position {
            lots: 3_000,
            entry: 100_000_000,
            margin: 24_000_000,
            funding_entry: 0,
        };
        // at a mark of 96 its equity is 12, which is not below maintenance
        let at = |mark: i64| Listed {
            mark: Some(mark),
            ..listed()
        };
        assert_eq!(liquidation(&held, &at(96_000_000), 0), Err(RingError::NotLiquidatable));
        assert_eq!(
            liquidation(&held, &Listed { mark: None, ..listed() }, 0),
            Err(RingError::NotLiquidatable)
        );
        // at 95 its equity is 9. To bring the rest back to its initial margin, (24 - 9) / (8 - 1)
        // lots close, rounded up: 2.143. They lose 5 a lot, 10.715, and pay a penalty of 2.143,
        // half to the keeper. The rest keeps what is left of the margin.
        let part = liquidation(&held, &at(95_000_000), 0).unwrap();
        assert_eq!(part.closed, 2_143);
        let left = part.left.unwrap();
        assert_eq!((left.lots, left.entry, left.funding_entry), (857, 100_000_000, 0));
        assert_eq!(
            (
                part.flows.to_pool,
                part.flows.to_keeper,
                part.flows.to_insurance,
                part.flows.to_trader
            ),
            (10_715_000, 1_071_500, 1_071_500, 0)
        );
        assert_eq!(left.margin, 24_000_000 - 10_715_000 - 2_143_000);
        assert_eq!(part.out_of_the_notes, 10_715_000 + 2_143_000);
        // at 90 the loss is 30, beyond the margin: the whole position closes, the fund pays what
        // it has towards the 6 the margin does not cover, and the maker bears the rest
        let whole = liquidation(&held, &at(90_000_000), 1_000_000).unwrap();
        assert_eq!((whole.closed, whole.left), (3_000, None));
        assert_eq!(
            (
                whole.flows.to_trader,
                whole.flows.to_keeper,
                whole.flows.from_insurance,
                whole.flows.maker_bears,
                whole.out_of_the_notes
            ),
            (0, 0, 1_000_000, 5_000_000, 24_000_000)
        );

        let mut bytes = [0u8; LIQUIDATED_LEN];
        for (i, number) in [
            2_143i64,
            95_000_000,
            857,
            left.margin,
            0,
            10_715_000,
            1_071_500,
            1_071_500,
            0,
            0,
        ]
        .iter()
        .enumerate()
        {
            bytes[i * 8..i * 8 + 8].copy_from_slice(&number.to_le_bytes());
        }
        let done = Liquidated::parse(&bytes).unwrap();
        assert_eq!(done.check(&part), Ok(()));
        assert_eq!(
            Liquidated { closed: 2_144, ..done }.check(&part),
            Err(RingError::UnexpectedFill)
        );
        assert_eq!(
            Liquidated {
                to_keeper: 1_071_501,
                ..done
            }
            .check(&part),
            Err(RingError::UnexpectedFill)
        );
        assert_eq!(done.check(&whole), Err(RingError::UnexpectedFill));
        assert_eq!(Liquidated::parse(&bytes[..72]), Err(RingError::UnexpectedFill));

        // the data is LiquidateRing's own
        let data = liquidate_ring_data(&held);
        assert_eq!(data[0], 22);
        assert!(matches!(
            whether_perps_collateral::instruction::Instruction::parse(&data),
            Ok(whether_perps_collateral::instruction::Instruction::LiquidateRing {
                lots: 3_000,
                entry: 100_000_000,
                margin: 24_000_000,
                funding_entry: 0,
            })
        ));
    }

    #[test]
    fn a_winner_closed_against_a_short_pool_is_worked_out_by_the_rules_and_held_to_the_perps_program() {
        // long three lots from 100 with 24 of margin, and the mark at 104: it has won 12
        let held = Position {
            lots: 3_000,
            entry: 100_000_000,
            margin: 24_000_000,
            funding_entry: 0,
        };
        let market = Listed {
            mark: Some(104_000_000),
            ..listed()
        };
        let totals = Totals {
            floor: 30_000_000,
            owed: 12_000_000,
        };
        // a pool at its floor or above is not reduced, and a market with no mark closes no one
        assert_eq!(
            reduction(&held, &market, &totals, 30_000_000, 0),
            Err(RingError::NotReducible)
        );
        assert_eq!(
            reduction(&held, &Listed { mark: None, ..market }, &totals, 20_000_000, 0),
            Err(RingError::NotReducible)
        );
        // a loser is not closed this way
        assert_eq!(
            reduction(&Position { lots: -3_000, ..held }, &market, &totals, 20_000_000, 0),
            Err(RingError::NotReducible)
        );
        // the pool holds what is owed: the member is paid in full, and the profit comes in
        let full = reduction(&held, &market, &totals, 20_000_000, 0).unwrap();
        assert_eq!(
            (
                full.flows.to_trader,
                full.flows.to_pool,
                full.flows.from_insurance,
                full.flows.unpaid
            ),
            (36_000_000, -12_000_000, 0, 0)
        );
        assert_eq!((full.mark, full.into_the_notes), (104_000_000, 12_000_000));
        // the pool holds 5 and the fund 4: the fund pays what the pool cannot, and 3 stay unpaid
        let short = reduction(&held, &market, &totals, 5_000_000, 4_000_000).unwrap();
        assert_eq!(
            (
                short.flows.to_trader,
                short.flows.to_pool,
                short.flows.from_insurance,
                short.flows.unpaid,
                short.into_the_notes
            ),
            (33_000_000, -5_000_000, 4_000_000, 3_000_000, 9_000_000)
        );
        // nothing anywhere: the member keeps their margin and no more
        let none = reduction(&held, &market, &totals, 0, 0).unwrap();
        assert_eq!((none.flows.to_trader, none.into_the_notes), (24_000_000, 0));

        let mut bytes = [0u8; REDUCED_LEN];
        for (i, number) in [3_000i64, 104_000_000, 36_000_000, -12_000_000, 0, 0]
            .iter()
            .enumerate()
        {
            bytes[i * 8..i * 8 + 8].copy_from_slice(&number.to_le_bytes());
        }
        let done = Reduced::parse(&bytes).unwrap();
        assert_eq!(done.check(&held, &full), Ok(()));
        assert_eq!(
            Reduced { lots: 2_000, ..done }.check(&held, &full),
            Err(RingError::UnexpectedFill)
        );
        assert_eq!(
            Reduced {
                mark: 104_000_001,
                ..done
            }
            .check(&held, &full),
            Err(RingError::UnexpectedFill)
        );
        assert_eq!(done.check(&held, &short), Err(RingError::UnexpectedFill));
        assert_eq!(Reduced::parse(&bytes[..40]), Err(RingError::UnexpectedFill));

        // the data is ReduceRing's own
        let data = reduce_ring_data(&held);
        assert_eq!(data[0], 23);
        assert!(matches!(
            whether_perps_collateral::instruction::Instruction::parse(&data),
            Ok(whether_perps_collateral::instruction::Instruction::ReduceRing {
                lots: 3_000,
                entry: 100_000_000,
                margin: 24_000_000,
                funding_entry: 0,
            })
        ));
    }

    #[test]
    fn the_perps_programs_accounts_are_read_where_it_writes_them() {
        use whether_perps_collateral::state::{self as theirs, Maker, TermsAccount};
        assert_eq!(
            (layout::LAYOUT_VERSION, layout::KIND_TERMS, layout::KIND_MAKER),
            (theirs::LAYOUT_VERSION, theirs::KIND_TERMS, theirs::KIND_MAKER)
        );
        assert_eq!((layout::TERMS_LEN, layout::MAKER_LEN), (TermsAccount::LEN, Maker::LEN));
        assert_eq!(layout::MAKER_GROWN_LEN, Maker::GROWN);
        assert_eq!(layout::TERMS_CAPPED_LEN, TermsAccount::CAPPED);

        let mut d = [0u8; TermsAccount::LEN];
        let mut account = TermsAccount::load(&d);
        account.market = 0x0102;
        account.days = 0x0304;
        account.point_value = 1_000_003;
        account.published.initial_per_lot = 8_000_011;
        account.published.maintenance_per_lot = 4_000_007;
        account.published.penalty_per_lot = 1_000_009;
        account.published.min_close_share = 201;
        account.published.min_left = 101;
        account.published.fee_per_lot = 100_013;
        account.funding_index = -17;
        account.net_open = 99;
        account.store(&mut d);
        assert!(theirs::is_kind(&d, theirs::KIND_TERMS, TermsAccount::LEN));
        assert_eq!(
            listed_of(&d),
            Some(Listed {
                market: 0x0102,
                days: 0x0304,
                rules: account.terms(),
                fee_per_lot: 100_013,
                mark: None,
                funding_index: -17,
            })
        );
        account.mark = Some(-5_000_001);
        account.store(&mut d);
        assert_eq!(listed_of(&d).and_then(|listed| listed.mark), Some(-5_000_001));
        assert_eq!(account.terms().penalty_per_lot, 1_000_009);
        // a maker's account is not a market's terms, and the other way round
        let mut m = [0u8; Maker::LEN];
        let mut maker = Maker::load(&m);
        maker.key = [7; 32];
        maker.required_total = 41;
        maker.floor_total = 31;
        maker.owed_total = -23;
        maker.store(&mut m);
        assert!(theirs::is_kind(&m, theirs::KIND_MAKER, Maker::LEN));
        assert_eq!(maker_of(&m), Some([7; 32]));
        assert_eq!(totals_of(&m), Some(Totals { floor: 31, owed: -23 }));
        assert_eq!(totals_of(&d), None);
        assert_eq!(listed_of(&m), None);
        assert_eq!(maker_of(&d), None);
        // a maker that has opened its pool to depositors is read the same way
        let mut grown = [0u8; Maker::GROWN];
        maker.tracking = Some(theirs::Tracking {
            ahead: -5,
            cursor: [9; 32],
            counted: 2,
            shared: true,
        });
        maker.store(&mut grown);
        assert!(theirs::is_maker(&grown));
        assert_eq!(maker_of(&grown), Some([7; 32]));
        assert_eq!(totals_of(&grown), Some(Totals { floor: 31, owed: -23 }));
        assert_eq!(maker_of(&grown[..100]), None);
        // The terms of a market with a cap, as an index of a chain's own figures has, are read
        // the same way: every field the ring takes is where it was.
        let mut capped = [0u8; TermsAccount::CAPPED];
        account.floor = Some(4_100_000);
        account.cap = Some(7_200_000);
        account.store(&mut capped);
        assert!(theirs::is_terms(&capped));
        assert_eq!(TermsAccount::load(&capped).cap, Some(7_200_000));
        account.cap = None;
        account.store(&mut d);
        assert_eq!(listed_of(&capped), listed_of(&d));
        assert!(listed_of(&capped).is_some());
        assert_eq!(listed_of(&capped[..204]), None);
        assert_eq!(totals_of(&capped), None);
        d[1] = 2;
        assert_eq!(listed_of(&d), None);
    }
}
