//! A maker's own guards on its book, kept by the program: the traders it will not add to, the
//! most one trader may hold against it in a market, and the most it may lose in a market in a
//! UTC day. Ben approved both on 26 November 2026, for devnet (contract two,
//! `docs/maker_stack_spec.md`).
//!
//! - **Tag**, seeds ["tag", maker (32), trader (32)]: the maker's tag on one trader. While it is
//!   set, a trade by that trader against that maker may only reduce what the trader holds. The
//!   maker sets and clears it (`SetTagged`); the account is made at the first tag, paid for by
//!   the maker, and kept after. The house's tags are its flow adapter's toxic list
//!   (`wat/flow.py`), which the relayer also refuses before a trade reaches the chain.
//! - **Limits**, seeds ["limits", maker (32), market (2), days (2)]: in one market and tenor, the
//!   most lots one trader may hold against the maker, and the most the maker may lose there in
//!   a UTC day, in the mint's smallest unit; zero is no limit. It keeps the day it is counting,
//!   the money the maker took or paid on its fills that day, and its inventory and the mark when
//!   the day's first fill came. The maker sets it (`SetLimits`).
//!
//! A maker's loss in a market on a day is what its fills that day took in, plus its inventory
//! now at the mark now, less its inventory at the day's first fill at the mark then. Once it is
//! more than the limit, a trade that adds to the maker's exposure there is refused until the
//! day turns, and one that reduces it is not. A trade that would take one trader past the most
//! they may hold is refused; one that reduces what they hold is not.
//!
//! `Trade` takes both accounts after its own thirteen, at their addresses, whether or not they
//! were ever made: an address not yet made is no tag and no limits. A ring member's trade
//! (`TradeRing`) names no trader the program can see, so neither applies to it.

use crate::error::PerpsError;
use crate::processor::{
    bad, create_pda, first, load_for_maker, load_maker_market, log, overflow, time, writable,
};
use crate::state::{is_kind, KIND_LIMITS, KIND_TAG, LAYOUT_VERSION};
use pinocchio::cpi::Seed;
use pinocchio::error::ProgramError;
use pinocchio::{AccountView, Address, ProgramResult};

pub const TAG_SEED: &[u8] = b"tag";
pub const LIMITS_SEED: &[u8] = b"limits";
const DAY_SECS: i64 = 86_400;
/// A lot is counted in thousandths, a price in millionths of the market's unit.
const LOT_ONE: i128 = 1_000;
const PRICE_ONE: i128 = 1_000_000;

fn i64_at(d: &[u8], at: usize) -> i64 {
    i64::from_le_bytes(d[at..at + 8].try_into().expect("8 bytes"))
}
fn head(d: &mut [u8], kind: u8, bump: u8) {
    d.fill(0);
    d[0] = kind;
    d[1] = LAYOUT_VERSION;
    d[2] = bump;
}

/// The maker's tag on one trader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tag {
    pub bump: u8,
    pub tagged: bool,
    pub maker: [u8; 32],
    pub trader: [u8; 32],
    /// When it was last set or cleared, in seconds since 1970.
    pub since: i64,
}

impl Tag {
    pub const LEN: usize = 80;

    pub fn load(d: &[u8]) -> Self {
        Tag {
            bump: d[2],
            tagged: d[3] == 1,
            maker: d[8..40].try_into().expect("32 bytes"),
            trader: d[40..72].try_into().expect("32 bytes"),
            since: i64_at(d, 72),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_TAG, self.bump);
        d[3] = u8::from(self.tagged);
        d[8..40].copy_from_slice(&self.maker);
        d[40..72].copy_from_slice(&self.trader);
        d[72..80].copy_from_slice(&self.since.to_le_bytes());
    }
}

/// A maker's limits in one market and tenor, and the day it is counting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub bump: u8,
    pub market: u16,
    pub days: u16,
    pub maker: [u8; 32],
    /// The most lots one trader may hold against the maker here, in thousandths. Zero: none.
    pub max_position: i64,
    /// The most the maker may lose here in a UTC day. Zero: none.
    pub daily_loss_limit: i64,
    /// The UTC day being counted, in days since 1970.
    pub day: i64,
    /// What the maker's fills took in that day: positive when it sold above what it bought.
    pub day_cash: i64,
    /// The maker's inventory and the mark at the day's first fill.
    pub start_inventory: i64,
    pub start_mark: i64,
}

impl Limits {
    pub const LEN: usize = 96;

    pub fn load(d: &[u8]) -> Self {
        Limits {
            bump: d[2],
            market: u16::from_le_bytes([d[4], d[5]]),
            days: u16::from_le_bytes([d[6], d[7]]),
            maker: d[8..40].try_into().expect("32 bytes"),
            max_position: i64_at(d, 40),
            daily_loss_limit: i64_at(d, 48),
            day: i64_at(d, 56),
            day_cash: i64_at(d, 64),
            start_inventory: i64_at(d, 72),
            start_mark: i64_at(d, 80),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_LIMITS, self.bump);
        d[4..6].copy_from_slice(&self.market.to_le_bytes());
        d[6..8].copy_from_slice(&self.days.to_le_bytes());
        d[8..40].copy_from_slice(&self.maker);
        d[40..48].copy_from_slice(&self.max_position.to_le_bytes());
        d[48..56].copy_from_slice(&self.daily_loss_limit.to_le_bytes());
        d[56..64].copy_from_slice(&self.day.to_le_bytes());
        d[64..72].copy_from_slice(&self.day_cash.to_le_bytes());
        d[72..80].copy_from_slice(&self.start_inventory.to_le_bytes());
        d[80..88].copy_from_slice(&self.start_mark.to_le_bytes());
    }

    /// The money `lots` (thousandths) are worth at `price` (millionths), at a point value.
    fn value(lots: i64, price: i64, point_value: i64) -> Result<i128, ProgramError> {
        (lots as i128)
            .checked_mul(price as i128)
            .and_then(|v| v.checked_mul(point_value as i128))
            .map(|v| v / (LOT_ONE * PRICE_ONE))
            .ok_or_else(overflow)
    }

    /// Counts a fill of `signed` lots (the trader's side times the lots) at `price`, on `day`.
    /// A new day starts from the maker's inventory before the fill and the mark then.
    pub fn count(
        &mut self,
        day: i64,
        inventory_before: i64,
        mark: i64,
        signed: i64,
        price: i64,
        point_value: i64,
    ) -> Result<(), ProgramError> {
        if self.day != day {
            self.day = day;
            self.day_cash = 0;
            self.start_inventory = inventory_before;
            self.start_mark = mark;
        }
        // the trader buys what the maker sells: the maker takes in the price of each lot
        let took = Self::value(signed, price, point_value)?;
        self.day_cash = i64::try_from(
            (self.day_cash as i128)
                .checked_add(took)
                .ok_or_else(overflow)?,
        )
        .map_err(|_| overflow())?;
        Ok(())
    }

    /// The maker's result in this market today, at the mark: positive is a gain.
    pub fn day_result(
        &self,
        inventory: i64,
        mark: i64,
        point_value: i64,
    ) -> Result<i128, ProgramError> {
        let now = Self::value(inventory, mark, point_value)?;
        let then = Self::value(self.start_inventory, self.start_mark, point_value)?;
        (self.day_cash as i128)
            .checked_add(now)
            .and_then(|v| v.checked_sub(then))
            .ok_or_else(overflow)
    }
}

/// The UTC day of a time in seconds since 1970.
pub fn day_of(secs: i64) -> i64 {
    secs.div_euclid(DAY_SECS)
}

fn tag_address(program_id: &Address, maker: &[u8; 32], trader: &[u8; 32]) -> (Address, u8) {
    Address::find_program_address(&[TAG_SEED, maker, trader], program_id)
}

fn limits_address(program_id: &Address, maker: &[u8; 32], market: u16, days: u16) -> (Address, u8) {
    Address::find_program_address(
        &[
            LIMITS_SEED,
            maker,
            &market.to_le_bytes(),
            &days.to_le_bytes(),
        ],
        program_id,
    )
}

/// Whether `trader` is tagged by `maker`, from the account at the tag's address.
pub fn is_tagged(
    program_id: &Address,
    account: &AccountView,
    maker: &[u8; 32],
    trader: &[u8; 32],
) -> Result<bool, ProgramError> {
    if account.address() != &tag_address(program_id, maker, trader).0 {
        return Err(bad());
    }
    if !account.owned_by(program_id) {
        return Ok(false);
    }
    let d = account.try_borrow()?;
    if !is_kind(&d, KIND_TAG, Tag::LEN) {
        return Err(bad());
    }
    Ok(Tag::load(&d).tagged)
}

/// The maker's limits in a market and tenor, from the account at their address, if made.
pub fn limits_of(
    program_id: &Address,
    account: &AccountView,
    maker: &[u8; 32],
    market: u16,
    days: u16,
) -> Result<Option<Limits>, ProgramError> {
    if account.address() != &limits_address(program_id, maker, market, days).0 {
        return Err(bad());
    }
    if !account.owned_by(program_id) {
        return Ok(None);
    }
    let d = account.try_borrow()?;
    if !is_kind(&d, KIND_LIMITS, Limits::LEN) {
        return Err(bad());
    }
    Ok(Some(Limits::load(&d)))
}

/// Writes the limits back after a trade counted a fill in them.
pub fn store_limits(account: &AccountView, limits: &Limits) -> ProgramResult {
    writable(account)?;
    limits.store(&mut account.try_borrow_mut()?);
    Ok(())
}

/// What a trade by `trader` may not do: add to a tagged trader's position, take a trader past
/// the most they may hold, or add to the maker's exposure past its day's loss limit. `before`
/// and `after` are the trader's lots, signed; `inventory_before` and `inventory_after` the
/// maker's.
#[allow(clippy::too_many_arguments)]
pub fn check(
    tagged: bool,
    limits: Option<&Limits>,
    before: i64,
    after: i64,
    inventory_before: i64,
    inventory_after: i64,
    mark: i64,
    point_value: i64,
) -> ProgramResult {
    let adds_to_trader = after.unsigned_abs() > before.unsigned_abs()
        || (before != 0 && (after > 0) != (before > 0) && after != 0);
    if tagged && adds_to_trader {
        return Err(PerpsError::TraderTagged.into());
    }
    let Some(limits) = limits else {
        return Ok(());
    };
    if limits.max_position > 0
        && adds_to_trader
        && after.unsigned_abs() > limits.max_position.unsigned_abs()
    {
        return Err(PerpsError::PositionCap.into());
    }
    let adds_to_maker = inventory_after.unsigned_abs() > inventory_before.unsigned_abs();
    if limits.daily_loss_limit > 0
        && adds_to_maker
        && limits.day_result(inventory_after, mark, point_value)?
            < -(limits.daily_loss_limit as i128)
    {
        return Err(PerpsError::DailyLossLimit.into());
    }
    Ok(())
}

/// The maker tags a trader, or clears the tag. Data: trader (32), tagged (1).
pub fn set_tagged(
    program_id: &Address,
    accounts: &[AccountView],
    trader: &[u8; 32],
    tagged: bool,
) -> ProgramResult {
    let [key, maker_account, target, system] = first::<4>(accounts)?;
    let maker = load_for_maker(program_id, maker_account, key)?;
    writable(target)?;
    let (address, bump) = tag_address(program_id, &maker.key, trader);
    if target.address() != &address {
        return Err(bad());
    }
    if target.owned_by(program_id) {
        if !is_kind(&target.try_borrow()?, KIND_TAG, Tag::LEN) {
            return Err(bad());
        }
    } else {
        writable(key)?;
        let b = [bump];
        let seeds = [
            Seed::from(TAG_SEED),
            Seed::from(maker.key.as_slice()),
            Seed::from(trader.as_slice()),
            Seed::from(&b),
        ];
        create_pda(program_id, key, target, system, &seeds, Tag::LEN)?;
    }
    Tag {
        bump,
        tagged,
        maker: maker.key,
        trader: *trader,
        since: time()?,
    }
    .store(&mut target.try_borrow_mut()?);
    log(&[b"tagged", &maker.key, trader, &[u8::from(tagged)]]);
    Ok(())
}

/// The maker sets its limits in one of its markets. Data: the most one trader may hold, in
/// thousandths of a lot (8), the most it may lose there in a UTC day (8); zero is none.
pub fn set_limits(
    program_id: &Address,
    accounts: &[AccountView],
    max_position: i64,
    daily_loss_limit: i64,
) -> ProgramResult {
    let [key, maker_account, market_account, target, system] = first::<5>(accounts)?;
    let maker = load_for_maker(program_id, maker_account, key)?;
    let mm = load_maker_market(program_id, market_account)?;
    if mm.maker != maker.key {
        return Err(PerpsError::NotMaker.into());
    }
    if max_position < 0 || daily_loss_limit < 0 {
        return Err(PerpsError::BadInstruction.into());
    }
    writable(target)?;
    let (address, bump) = limits_address(program_id, &maker.key, mm.market, mm.days);
    if target.address() != &address {
        return Err(bad());
    }
    let mut limits = if target.owned_by(program_id) {
        let d = target.try_borrow()?;
        if !is_kind(&d, KIND_LIMITS, Limits::LEN) {
            return Err(bad());
        }
        Limits::load(&d)
    } else {
        writable(key)?;
        let (market, days) = (mm.market.to_le_bytes(), mm.days.to_le_bytes());
        let b = [bump];
        let seeds = [
            Seed::from(LIMITS_SEED),
            Seed::from(maker.key.as_slice()),
            Seed::from(&market),
            Seed::from(&days),
            Seed::from(&b),
        ];
        create_pda(program_id, key, target, system, &seeds, Limits::LEN)?;
        Limits {
            bump,
            market: mm.market,
            days: mm.days,
            maker: maker.key,
            max_position: 0,
            daily_loss_limit: 0,
            day: -1,
            day_cash: 0,
            start_inventory: 0,
            start_mark: 0,
        }
    };
    limits.max_position = max_position;
    limits.daily_loss_limit = daily_loss_limit;
    limits.store(&mut target.try_borrow_mut()?);
    log(&[
        b"limits",
        &maker.key,
        &mm.market.to_le_bytes(),
        &mm.days.to_le_bytes(),
        &max_position.to_le_bytes(),
        &daily_loss_limit.to_le_bytes(),
    ]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(cap: i64, loss: i64) -> Limits {
        Limits {
            bump: 0,
            market: 1,
            days: 1,
            maker: [0; 32],
            max_position: cap,
            daily_loss_limit: loss,
            day: -1,
            day_cash: 0,
            start_inventory: 0,
            start_mark: 0,
        }
    }

    #[test]
    fn a_tagged_trader_may_only_reduce() {
        assert!(check(true, None, 0, 1_000, 0, -1_000, 0, 1).is_err());
        assert!(check(true, None, 2_000, 3_000, 0, 0, 0, 1).is_err());
        // a flip through zero opens the other way: it adds
        assert!(check(true, None, 2_000, -1_000, 0, 0, 0, 1).is_err());
        assert!(check(true, None, 2_000, 1_000, 0, 0, 0, 1).is_ok());
        assert!(check(true, None, -2_000, 0, 0, 0, 0, 1).is_ok());
        assert!(check(false, None, 0, 5_000, 0, 0, 0, 1).is_ok());
    }

    #[test]
    fn a_trader_may_not_go_past_the_cap_and_may_come_back_under_it() {
        let set = limits(5_000, 0);
        assert!(check(false, Some(&set), 4_000, 6_000, 0, 0, 0, 1).is_err());
        assert!(check(false, Some(&set), 4_000, 5_000, 0, 0, 0, 1).is_ok());
        // already past it (the cap was lowered): reducing is allowed
        assert!(check(false, Some(&set), 8_000, 7_000, 0, 0, 0, 1).is_ok());
        assert!(check(false, Some(&limits(0, 0)), 0, 900_000, 0, 0, 0, 1).is_ok());
    }

    #[test]
    fn past_the_days_loss_only_what_reduces_the_makers_exposure_fills() {
        // a point value of 20 test USDC (raw 20_000_000) a unit, a limit of 100 test USDC
        let pv = 20_000_000;
        let mut set = limits(0, 100_000_000);
        // the day starts flat at a mark of 20.0; traders buy 5 lots at 20.0
        set.count(10, 0, 20_000_000, 5_000, 20_000_000, pv).unwrap();
        assert_eq!(set.day_cash, 5 * 20 * pv);
        // the maker is short 5 lots: the mark rises 2.0, a loss of 5 x 2 x 20 = 200 USDC
        assert_eq!(
            set.day_result(-5_000, 22_000_000, pv).unwrap(),
            -200_000_000
        );
        // a trader buys one more lot at the mark: the trade counts its fill, then is checked
        let mut more = set;
        more.count(10, -5_000, 20_000_000, 1_000, 22_000_000, pv)
            .unwrap();
        assert!(check(false, Some(&more), 0, 1_000, -5_000, -6_000, 22_000_000, pv).is_err());
        // one that sells back what the maker is short reduces its exposure, and fills
        let mut back = set;
        back.count(10, -5_000, 20_000_000, -1_000, 22_000_000, pv)
            .unwrap();
        assert!(check(false, Some(&back), 1_000, 0, -5_000, -4_000, 22_000_000, pv).is_ok());
        // at a mark of 21.0 one more lot leaves a loss of 100: at the limit, not past it
        let mut level = set;
        level
            .count(10, -5_000, 20_000_000, 1_000, 21_000_000, pv)
            .unwrap();
        assert_eq!(
            level.day_result(-6_000, 21_000_000, pv).unwrap(),
            -100_000_000
        );
        assert!(check(
            false,
            Some(&level),
            0,
            1_000,
            -5_000,
            -6_000,
            21_000_000,
            pv
        )
        .is_ok());
        // a new day starts again from the inventory and the mark then
        set.count(11, -5_000, 22_000_000, 0, 22_000_000, pv)
            .unwrap();
        assert_eq!(
            (set.day, set.day_cash, set.start_inventory),
            (11, 0, -5_000)
        );
        assert_eq!(set.day_result(-5_000, 22_000_000, pv).unwrap(), 0);
    }

    #[test]
    fn the_accounts_read_back_as_written() {
        let tag = Tag {
            bump: 7,
            tagged: true,
            maker: [1; 32],
            trader: [2; 32],
            since: 1_795_000_000,
        };
        let mut d = [0u8; Tag::LEN];
        tag.store(&mut d);
        assert_eq!(Tag::load(&d), tag);
        assert!(is_kind(&d, KIND_TAG, Tag::LEN));
        let mut set = limits(3_000, 9);
        set.day = 20_000;
        set.day_cash = -5;
        set.start_inventory = 12;
        set.start_mark = 13;
        let mut d = [0u8; Limits::LEN];
        set.store(&mut d);
        assert_eq!(Limits::load(&d), set);
        assert_eq!(day_of(86_399), 0);
        assert_eq!(day_of(86_400), 1);
        assert_eq!(day_of(-1), -1);
    }
}
