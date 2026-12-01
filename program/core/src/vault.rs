//! The rules of a strategy vault (`docs/zkpi_vaults.md`), in whole numbers.
//!
//! A vault holds test USDC for its depositors and runs one published rule on the perps
//! program. Its depositors hold shares. Money comes in and goes out only at a settlement, which
//! values the vault once and deals every waiting request at that one value:
//!
//! - **A deposit** taken in mints `amount * shares / value` shares, rounded down. A vault with
//!   no shares mints its first at one raw USDC each.
//! - **A withdrawal** pays `shares * value / shares in issue`, rounded down.
//! - **The gate.** One settlement pays out at most a quarter of the vault's value. When the
//!   shares asked back are worth more, each request is paid in the same proportion and the
//!   rest of it waits for the next settlement.
//! - **The cap.** Deposits are taken only while the vault's value is below its cap. When those
//!   waiting would pass it, each is taken in the same proportion and the rest goes back.
//!
//! Every division rounds against the one who is dealing, so neither a deposit nor a
//! withdrawal lowers the value of a share for the holders who remain. Withdrawals are dealt
//! before deposits, which makes room under the cap.
//!
//! A settlement is worked out once for the whole vault ([`settle`]) and then for each
//! depositor from the same numbers ([`deposit`], [`withdrawal`]), so the program never has to
//! read every depositor in one instruction. What the depositors are paid in all is never more
//! than the settlement set aside, because each payment is held to what is left of it.
//!
//! The rest is what a rule trades: the lots a value buys at 1x ([`lots_at_1x`]), a rule's
//! target ([`target`]), how far a standing target is followed ([`within_means`]), the step a
//! rebalance may take toward it ([`step`]), the limit it trades at ([`limit`]) and the margin
//! it keeps ([`margin_move`]).
//!
//! Scales are the collateral rules': money is raw USDC, a size is thousandths of a lot, signed
//! from the vault's side, and a price is millionths of the market's unit.

use crate::collateral::{requirement, Error, VALUE_ONE};
use crate::MAX_LOTS;

/// One share's value, as [`value_per_share`] says it: millionths of a raw USDC a share.
pub const SHARE_ONE: i64 = 1_000_000;
/// One settlement pays out at most the vault's value over this.
pub const GATE_DIVISOR: i64 = 4;
/// A rebalance fills no further from the index than the index over this: one part in a hundred.
pub const BAND_DIVISOR: i64 = 100;
/// The most markets one rule trades.
pub const MAX_MARKETS: usize = 3;

/// The product of two 64-bit numbers, which always fits: the refusal is never met, and is
/// there so no step is taken on trust.
fn mul(a: i64, b: i64) -> Result<i128, Error> {
    (a as i128).checked_mul(b as i128).ok_or(Error::Overflow)
}

/// a / b rounded down. `a` is nothing or more and `b` is one or more.
fn floor(a: i128, b: i128) -> i128 {
    a.div_euclid(b)
}

fn amount(value: i128) -> Result<i64, Error> {
    i64::try_from(value).map_err(|_| Error::Overflow)
}

/// `whole * part / of`, rounded down and never more than `whole`: a share `part / of` of it,
/// where `part` is at most `of` and `of` is one or more.
fn share(whole: i64, part: i64, of: i64) -> Result<i64, Error> {
    Ok(amount(floor(mul(whole, part)?, of as i128))?.min(whole))
}

/// What one share is worth, in millionths of a raw USDC, rounded down: what a page shows. No
/// deal is priced from it. Each is priced from the value and the shares themselves, so its
/// rounding moves no money. A vault with no shares says one raw USDC a share, its first price,
/// and a worth too large to say is said as the largest number there is.
pub fn value_per_share(value: i64, shares: i64) -> Result<i64, Error> {
    if value < 0 || shares < 0 {
        return Err(Error::BadSize);
    }
    if shares == 0 {
        return Ok(SHARE_ONE);
    }
    let each = floor(value as i128 * SHARE_ONE as i128, shares as i128);
    Ok(i64::try_from(each).unwrap_or(i64::MAX))
}

/// The shares `taken` raw USDC mints in a vault worth `value` with `shares` in issue, rounded
/// down. A vault with no shares mints one a raw USDC, whatever it holds: no holder is there to
/// lose by it. One with shares and no value mints none.
pub fn shares_minted(taken: i64, value: i64, shares: i64) -> Result<i64, Error> {
    if taken < 0 || value < 0 || shares < 0 {
        return Err(Error::BadSize);
    }
    if shares == 0 {
        return Ok(taken);
    }
    if value == 0 {
        return Ok(0);
    }
    amount(floor(mul(taken, shares)?, value as i128))
}

/// What `burned` shares, one or more, pay in a vault worth `value` with `shares` in issue,
/// rounded down.
pub fn shares_paid(burned: i64, value: i64, shares: i64) -> Result<i64, Error> {
    if burned <= 0 || burned > shares || value < 0 {
        return Err(Error::BadSize);
    }
    amount(floor(mul(burned, value)?, shares as i128))
}

/// What `burned` shares pay, and nothing for none.
fn paid_for(burned: i64, value: i64, shares: i64) -> Result<i64, Error> {
    if burned == 0 {
        return Ok(0);
    }
    shares_paid(burned, value, shares)
}

/// The gate: of `asked` shares asked back, how many one settlement burns and what it pays for
/// them in all. They are all burned while they are worth a quarter of the vault's value or
/// less. When they are worth more, the settlement burns the shares a quarter of the value
/// pays for, rounded down, and the rest wait. What is paid is never more than that quarter.
pub fn gate(value: i64, shares: i64, asked: i64) -> Result<(i64, i64), Error> {
    if value < 0 || asked < 0 || asked > shares {
        return Err(Error::BadSize);
    }
    if asked == 0 || value == 0 {
        return Ok((0, 0));
    }
    let most = value / GATE_DIVISOR;
    let worth = paid_for(asked, value, shares)?;
    if worth <= most {
        return Ok((asked, worth));
    }
    let burn = amount(floor(mul(most, shares)?, value as i128))?.min(asked);
    Ok((burn, paid_for(burn, value, shares)?.min(most)))
}

/// One settlement, for the whole vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Settlement {
    /// The shares it burns, of those asked back.
    pub burn: i64,
    /// What it sets aside to pay for them: the most their holders are paid in all.
    pub out: i64,
    /// The deposits it takes in, of those waiting.
    pub take: i64,
    /// The vault's value once both have happened.
    pub value_after: i64,
}

/// A settlement of a vault worth `value` with `shares` in issue, `waiting` raw USDC of
/// deposits waiting and `asked` shares asked back, under a cap of `cap`. Withdrawals first,
/// through the gate. Then deposits, up to the cap: a vault whose value is at its cap or above
/// takes none, and a vault with shares and no value takes none, since no number of shares
/// would be their price.
pub fn settle(
    value: i64,
    shares: i64,
    waiting: i64,
    asked: i64,
    cap: i64,
) -> Result<Settlement, Error> {
    if waiting < 0 || shares < 0 || cap <= 0 {
        return Err(Error::BadSize);
    }
    let (burn, out) = gate(value, shares, asked)?;
    let left = value - out;
    let room = (cap as i128 - left as i128).max(0);
    let take = if shares > 0 && value == 0 {
        0
    } else {
        amount((waiting as i128).min(room))?
    };
    Ok(Settlement {
        burn,
        out,
        take,
        value_after: left.checked_add(take).ok_or(Error::Overflow)?,
    })
}

/// One depositor's part of a settlement's withdrawals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Withdrawal {
    /// The shares of theirs it burns. The rest of what they asked back still waits.
    pub burned: i64,
    /// What they are paid for them.
    pub paid: i64,
}

/// One depositor's part of a settlement that burned `burn_total` of the `asked_total` shares
/// asked back, in a vault then worth `value` with `shares` in issue: their `asked` shares
/// burned in that proportion, rounded down, and paid at the settlement's value, rounded down.
/// `reserve` is what is left of what the settlement set aside, and no one is paid more than
/// it holds.
pub fn withdrawal(
    asked: i64,
    asked_total: i64,
    burn_total: i64,
    value: i64,
    shares: i64,
    reserve: i64,
) -> Result<Withdrawal, Error> {
    if asked < 0
        || asked > asked_total
        || burn_total < 0
        || burn_total > asked_total
        || asked_total > shares
        || reserve < 0
    {
        return Err(Error::BadSize);
    }
    if asked == 0 || burn_total == 0 {
        return Ok(Withdrawal::default());
    }
    let burned = share(asked, burn_total, asked_total)?;
    let paid = paid_for(burned, value, shares)?.min(reserve);
    Ok(Withdrawal { burned, paid })
}

/// One depositor's part of a settlement's deposits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Deposit {
    /// What the vault takes of what they had waiting.
    pub taken: i64,
    /// What goes back to them.
    pub back: i64,
    /// The shares they are given for what was taken.
    pub minted: i64,
}

/// One depositor's part of a settlement that took `take_total` of the `waiting_total` raw USDC
/// waiting, in a vault then worth `value` with `shares` in issue: their `waiting` taken in
/// that proportion, rounded down, and the rest sent back. A part too small to mint one share
/// goes back whole, so no one pays for nothing. So does a part whose shares the vault could
/// not count: `in_issue` is the shares in issue now, as the depositors dealt before this one
/// left them, and a vault whose value has all but gone would mint more than a 64-bit number
/// holds. A settlement that was made is therefore always dealt, to every depositor.
pub fn deposit(
    waiting: i64,
    waiting_total: i64,
    take_total: i64,
    value: i64,
    shares: i64,
    in_issue: i64,
) -> Result<Deposit, Error> {
    if waiting < 0
        || waiting > waiting_total
        || take_total < 0
        || take_total > waiting_total
        || value < 0
        || shares < 0
        || in_issue < 0
    {
        return Err(Error::BadSize);
    }
    let back_whole = Deposit {
        taken: 0,
        back: waiting,
        minted: 0,
    };
    if waiting == 0 || take_total == 0 {
        return Ok(back_whole);
    }
    let taken = share(waiting, take_total, waiting_total)?;
    let minted = match shares_minted(taken, value, shares) {
        Ok(minted) if minted > 0 && in_issue.checked_add(minted).is_some() => minted,
        _ => return Ok(back_whole),
    };
    Ok(Deposit {
        taken,
        back: waiting - taken,
        minted,
    })
}

/// The settlement epoch a moment is in: whole periods since 1970. A vault settles once in each.
pub fn epoch(now: i64, period: i64) -> Result<i64, Error> {
    if period <= 0 {
        return Err(Error::BadTerms);
    }
    Ok(now.div_euclid(period))
}

// ─── what a rule trades ──────────────────────────────────────────────────────

/// A vault's rule. The codes are what its account stores: 3 and 4 are kept for the two rules
/// on contracts, which are not built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// Short one market for as many lots as the vault's value buys at 1x, worked out again at
    /// every rebalance.
    YieldLock,
    /// Long up to three markets in equal parts, 1x in all, worked out at every settlement.
    Basket,
}

impl Rule {
    pub const YIELD_LOCK: u8 = 1;
    pub const BASKET: u8 = 2;
    /// Kept for a rule that writes options each week, and one that buys puts each month.
    pub const WRITE_OPTIONS: u8 = 3;
    pub const BUY_PUTS: u8 = 4;

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            Self::YIELD_LOCK => Some(Rule::YieldLock),
            Self::BASKET => Some(Rule::Basket),
            _ => None,
        }
    }

    pub fn code(self) -> u8 {
        match self {
            Rule::YieldLock => Self::YIELD_LOCK,
            Rule::Basket => Self::BASKET,
        }
    }

    /// Whether the rule trades this many markets: the yield lock one, the basket one to three.
    pub fn takes(self, markets: usize) -> bool {
        match self {
            Rule::YieldLock => markets == 1,
            Rule::Basket => (1..=MAX_MARKETS).contains(&markets),
        }
    }

    /// Whether the rule's target follows the vault's value at every rebalance, and not only
    /// at a settlement.
    pub fn follows_value(self) -> bool {
        self == Rule::YieldLock
    }
}

/// What `lots` are worth at `index`: the position's size at 1x, in raw USDC, rounded down.
/// Nothing at an index of zero or less.
pub fn notional(lots: i64, index: i64, point_value: i64) -> Result<i64, Error> {
    if point_value <= 0 {
        return Err(Error::BadTerms);
    }
    if index <= 0 {
        return Ok(0);
    }
    let product = (lots as i128)
        .abs()
        .checked_mul(mul(index, point_value)?)
        .ok_or(Error::Overflow)?;
    amount(floor(product, VALUE_ONE))
}

/// The lots `value` buys at 1x at `index`: the most whose worth there is no more than the
/// value, and never more than the most a position may be. None at an index of zero or less, or
/// for a value of nothing or less.
pub fn lots_at_1x(value: i64, index: i64, point_value: i64) -> Result<i64, Error> {
    if point_value <= 0 {
        return Err(Error::BadTerms);
    }
    if value <= 0 || index <= 0 {
        return Ok(0);
    }
    let lots = floor(value as i128 * VALUE_ONE, mul(index, point_value)?);
    amount(lots.min(MAX_LOTS as i128))
}

/// The position a rule gives one of its `markets` markets, signed from the vault's side, for
/// a vault worth `value` at that market's `index`.
pub fn target(
    rule: Rule,
    value: i64,
    markets: usize,
    index: i64,
    point_value: i64,
) -> Result<i64, Error> {
    if !rule.takes(markets) {
        return Err(Error::BadTerms);
    }
    match rule {
        Rule::YieldLock => Ok(-lots_at_1x(value, index, point_value)?),
        Rule::Basket => lots_at_1x(value.max(0) / markets as i64, index, point_value),
    }
}

/// The target a rebalance works to in a market whose target was set at a settlement and
/// stands until the next: that target, except that a position is never added to past the
/// lots its own equity and the vault's free cash buy at 1x now (`affordable`). The indices
/// move after a settlement, and without this a vault could buy more in all than it is worth.
/// A position at or past its target is brought back to it whatever is affordable, and one
/// already past what is affordable is not sold down for that alone.
pub fn within_means(target: i64, current: i64, affordable: i64) -> i64 {
    let (wanted, held) = (target.unsigned_abs(), current.unsigned_abs());
    if wanted <= held {
        return target;
    }
    // more than is held only as far as is affordable, which is a 64-bit number of lots
    let most = (affordable.max(0) as u64).max(held).min(wanted) as i64;
    if target < 0 {
        -most
    } else {
        most
    }
}

/// The limit a rebalance trades at: the index, and a hundredth of it further for a buy or
/// nearer for a sale. The perps program refuses a fill whose price is beyond it.
pub fn limit(index: i64, buying: bool) -> i64 {
    let band = (index.unsigned_abs() / BAND_DIVISOR as u64) as i64;
    if buying {
        index.saturating_add(band)
    } else {
        index.saturating_sub(band)
    }
}

/// Whether a rebalance may trade `lots` on one side, for a vault that holds `current` and
/// whose rule gives `target`: only toward the target, and never past it. A position is never
/// carried through nothing to the other side. Returns how many of the lots add to what is
/// held, which is what posts new margin: all of them or none.
pub fn step(current: i64, target: i64, buying: bool, lots: i64) -> Result<i64, Error> {
    if lots <= 0 || (current > 0 && target < 0) || (current < 0 && target > 0) {
        return Err(Error::BadSize);
    }
    let gap = target as i128 - current as i128;
    if gap == 0 || buying != (gap > 0) || lots as i128 > gap.abs() {
        return Err(Error::BadSize);
    }
    let adds = current == 0 || (current > 0) == (gap > 0);
    Ok(if adds { lots } else { 0 })
}

/// The cash a rebalance needs before it trades: the initial margin of the lots that add to
/// the position, and the taker fee on every lot.
pub fn cash_needed(
    opening: i64,
    lots: i64,
    initial_per_lot: i64,
    fee_per_lot: i64,
) -> Result<i64, Error> {
    requirement(initial_per_lot, opening)?
        .checked_add(requirement(fee_per_lot, lots)?)
        .ok_or(Error::Overflow)
}

/// What a rebalance moves between the vault's cash and a position's margin once it has
/// traded: more than nothing goes into the margin, less comes out of it. `free` is the cash
/// that is not set aside for withdrawals. While it is short, the margin gives up the
/// shortfall. Otherwise the position is brought to 1x: its `equity` at the index up to its
/// `notional` there, with as much of the free cash as that takes and no more than there is.
/// Margin above 1x stays where it is.
pub fn margin_move(free: i64, equity: i64, notional: i64) -> i64 {
    if free < 0 {
        return free;
    }
    let wanted = (notional as i128 - equity as i128).clamp(0, free as i128);
    // between nothing and `free`, so it is a 64-bit number
    wanted as i64
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::{LOT_ONE, PRICE_ONE};
    use std::vec::Vec;

    const USDC: i64 = 1_000_000;

    #[test]
    fn the_first_shares_cost_one_raw_unit_each_and_later_ones_the_value_of_a_share() {
        assert_eq!(shares_minted(500 * USDC, 0, 0).unwrap(), 500 * USDC);
        // a vault no one holds mints at one each whatever was left in it
        assert_eq!(shares_minted(500, 7, 0).unwrap(), 500);
        // worth 300 over 200 shares: 100 buys 66.67, rounded down
        assert_eq!(shares_minted(100, 300, 200).unwrap(), 66);
        assert_eq!(shares_paid(66, 300, 200).unwrap(), 99);
        // shares and no value: no number of shares is the price of a deposit
        assert_eq!(shares_minted(100, 0, 10).unwrap(), 0);
        assert_eq!(shares_paid(200, 300, 200).unwrap(), 300);
        assert_eq!(paid_for(0, 300, 200).unwrap(), 0);
        assert_eq!(paid_for(0, 0, 0).unwrap(), 0);
        assert!(shares_paid(0, 300, 200).is_err());
        assert!(shares_paid(201, 300, 200).is_err());
        assert!(shares_minted(-1, 300, 200).is_err());
        assert_eq!(value_per_share(300, 200).unwrap(), 1_500_000);
        assert_eq!(value_per_share(0, 0).unwrap(), SHARE_ONE);
        assert_eq!(value_per_share(1, 3).unwrap(), 333_333);
    }

    #[test]
    fn withdrawals_within_a_quarter_are_paid_whole() {
        // 1,000 worth over 800 shares: 200 shares are worth 250, exactly a quarter
        assert_eq!(gate(1_000, 800, 200).unwrap(), (200, 250));
        assert_eq!(gate(1_000, 800, 0).unwrap(), (0, 0));
        // a vault worth nothing pays nothing and burns nothing
        assert_eq!(gate(0, 800, 200).unwrap(), (0, 0));
        assert!(gate(1_000, 800, 801).is_err());
    }

    #[test]
    fn withdrawals_above_a_quarter_are_gated_and_the_rest_waits() {
        // 400 of 800 shares asked back: worth 500, a quarter is 250, which pays for 200
        assert_eq!(gate(1_000, 800, 400).unwrap(), (200, 250));
        // every share asked back: a quarter of the value still
        assert_eq!(gate(1_000, 800, 800).unwrap(), (200, 250));
        // rounding: 1,001 over 7 shares, a quarter is 250, which pays for one share at 143
        assert_eq!(gate(1_001, 7, 7).unwrap(), (1, 143));
        // too small a vault to pay a quarter of anything
        assert_eq!(gate(3, 3, 3).unwrap(), (0, 0));
    }

    #[test]
    fn a_settlement_deals_withdrawals_first_and_then_deposits_up_to_the_cap() {
        // nothing in it yet: the deposits come in whole
        assert_eq!(
            settle(0, 0, 300, 0, 1_000).unwrap(),
            Settlement {
                burn: 0,
                out: 0,
                take: 300,
                value_after: 300
            }
        );
        // worth 900 under a cap of 1,000: 100 of the 300 waiting come in
        assert_eq!(
            settle(900, 900, 300, 0, 1_000).unwrap(),
            Settlement {
                burn: 0,
                out: 0,
                take: 100,
                value_after: 1_000
            }
        );
        // the withdrawal makes room first: 225 out, so 325 of room
        assert_eq!(
            settle(900, 900, 400, 900, 1_000).unwrap(),
            Settlement {
                burn: 225,
                out: 225,
                take: 325,
                value_after: 1_000
            }
        );
        // a vault above its cap, by what it has made, takes none and loses none to it
        assert_eq!(
            settle(1_200, 900, 400, 0, 1_000).unwrap(),
            Settlement {
                burn: 0,
                out: 0,
                take: 0,
                value_after: 1_200
            }
        );
        // shares and no value: no deposit comes in
        assert_eq!(settle(0, 900, 400, 100, 1_000).unwrap().take, 0);
        assert!(settle(900, 900, -1, 0, 1_000).is_err());
        assert!(settle(900, 900, 0, 0, 0).is_err());
    }

    #[test]
    fn each_depositor_has_their_part_of_a_gated_settlement() {
        // 1,000 over 800 shares, 400 asked back by two depositors, 200 burned for 250
        let (burn, out) = gate(1_000, 800, 400).unwrap();
        let first = withdrawal(300, 400, burn, 1_000, 800, out).unwrap();
        assert_eq!(
            first,
            Withdrawal {
                burned: 150,
                paid: 187
            }
        );
        let second = withdrawal(100, 400, burn, 1_000, 800, out - first.paid).unwrap();
        assert_eq!(
            second,
            Withdrawal {
                burned: 50,
                paid: 62
            }
        );
        assert!(first.paid + second.paid <= out);
        // no one is paid past what the settlement set aside
        assert_eq!(withdrawal(300, 400, burn, 1_000, 800, 5).unwrap().paid, 5);
        assert!(withdrawal(401, 400, burn, 1_000, 800, out).is_err());
        assert!(withdrawal(1, 400, 401, 1_000, 800, out).is_err());
    }

    #[test]
    fn each_depositor_has_their_part_of_a_capped_settlement() {
        // 100 of 300 waiting are taken, in a vault worth 900 over 600 shares
        assert_eq!(
            deposit(150, 300, 100, 900, 600, 600).unwrap(),
            Deposit {
                taken: 50,
                back: 100,
                minted: 33
            }
        );
        // all of it taken, in a vault with no shares
        assert_eq!(
            deposit(150, 300, 300, 0, 0, 0).unwrap(),
            Deposit {
                taken: 150,
                back: 0,
                minted: 150
            }
        );
        // too small to mint a share: it goes back whole
        assert_eq!(
            deposit(1, 300, 300, 900, 600, 600).unwrap(),
            Deposit {
                taken: 0,
                back: 1,
                minted: 0
            }
        );
        assert_eq!(deposit(150, 300, 0, 900, 600, 600).unwrap().back, 150);
        // more shares than the vault could count: it goes back whole, and nothing is refused
        assert_eq!(
            deposit(1 << 40, 1 << 40, 1 << 40, 1, 1 << 40, 1 << 40).unwrap(),
            Deposit {
                taken: 0,
                back: 1 << 40,
                minted: 0
            }
        );
        assert_eq!(
            deposit(150, 300, 300, 900, 600, i64::MAX - 5).unwrap().back,
            150
        );
        assert!(deposit(301, 300, 100, 900, 600, 600).is_err());
    }

    #[test]
    fn a_vault_settles_once_in_each_period() {
        assert_eq!(epoch(604_800 * 3 + 5, 604_800).unwrap(), 3);
        assert_eq!(epoch(604_800 * 4 - 1, 604_800).unwrap(), 3);
        assert_eq!(epoch(-1, 604_800).unwrap(), -1);
        assert!(epoch(0, 0).is_err());
    }

    #[test]
    fn a_value_buys_its_lots_at_one_times() {
        // an index of 5.5 at a point value of 100 USDC: a lot is worth 550 USDC
        let (index, point) = (5_500_000, 100 * USDC);
        assert_eq!(notional(LOT_ONE, index, point).unwrap(), 550 * USDC);
        assert_eq!(notional(-LOT_ONE, index, point).unwrap(), 550 * USDC);
        assert_eq!(lots_at_1x(1_100 * USDC, index, point).unwrap(), 2 * LOT_ONE);
        // rounded down to the thousandth of a lot: 1,000 / 550 = 1.818
        assert_eq!(lots_at_1x(1_000 * USDC, index, point).unwrap(), 1_818);
        assert!(notional(1_818, index, point).unwrap() <= 1_000 * USDC);
        assert_eq!(lots_at_1x(0, index, point).unwrap(), 0);
        assert_eq!(lots_at_1x(-5, index, point).unwrap(), 0);
        assert_eq!(lots_at_1x(1_000 * USDC, 0, point).unwrap(), 0);
        assert_eq!(notional(LOT_ONE, -PRICE_ONE, point).unwrap(), 0);
        // never more than a position may be
        assert_eq!(lots_at_1x(i64::MAX, 1, 1).unwrap(), MAX_LOTS);
        assert!(lots_at_1x(1, 1, 0).is_err());
    }

    #[test]
    fn the_yield_lock_is_short_and_the_basket_long_in_equal_parts() {
        let (index, point) = (5_500_000, 100 * USDC);
        assert_eq!(
            target(Rule::YieldLock, 1_100 * USDC, 1, index, point).unwrap(),
            -2 * LOT_ONE
        );
        assert_eq!(
            target(Rule::Basket, 3_300 * USDC, 3, index, point).unwrap(),
            2 * LOT_ONE
        );
        assert_eq!(
            target(Rule::Basket, 1_100 * USDC, 1, index, point).unwrap(),
            2 * LOT_ONE
        );
        assert!(target(Rule::YieldLock, 1, 2, index, point).is_err());
        assert!(target(Rule::Basket, 1, 4, index, point).is_err());
        assert!(target(Rule::Basket, 1, 0, index, point).is_err());
        assert_eq!(Rule::from_code(1), Some(Rule::YieldLock));
        assert_eq!(Rule::from_code(2), Some(Rule::Basket));
        // the two rules on contracts have their codes and are not built
        assert_eq!(Rule::from_code(Rule::WRITE_OPTIONS), None);
        assert_eq!(Rule::from_code(Rule::BUY_PUTS), None);
        assert_eq!(Rule::from_code(0), None);
        assert_eq!(Rule::Basket.code(), 2);
        assert!(Rule::YieldLock.follows_value() && !Rule::Basket.follows_value());
    }

    #[test]
    fn a_standing_target_is_followed_only_as_far_as_the_vault_can_pay() {
        // 3 lots wanted, 1 held, and 9 affordable: the target stands
        assert_eq!(within_means(3_000, 1_000, 9_000), 3_000);
        // only 2.5 affordable: that far and no further
        assert_eq!(within_means(3_000, 1_000, 2_500), 2_500);
        // less affordable than is held: nothing is added, and nothing is sold for that
        assert_eq!(within_means(3_000, 1_000, 400), 1_000);
        assert_eq!(within_means(3_000, 0, 0), 0);
        assert_eq!(within_means(3_000, 0, -5), 0);
        // at or past the target: back to it, whatever is affordable
        assert_eq!(within_means(3_000, 3_000, 0), 3_000);
        assert_eq!(within_means(2_500, 3_000, 0), 2_500);
        assert_eq!(within_means(0, 3_000, 9_000), 0);
        // a short target, the same in a mirror
        assert_eq!(within_means(-3_000, -1_000, 2_500), -2_500);
        assert_eq!(within_means(-3_000, -1_000, 400), -1_000);
        assert_eq!(within_means(-3_000, -4_000, 0), -3_000);
        assert_eq!(within_means(i64::MIN, 0, i64::MAX), -i64::MAX);
        assert_eq!(within_means(i64::MIN, i64::MIN, 0), i64::MIN);
    }

    #[test]
    fn a_rebalance_trades_within_a_hundredth_of_the_index() {
        assert_eq!(limit(5_500_000, true), 5_555_000);
        assert_eq!(limit(5_500_000, false), 5_445_000);
        assert_eq!(limit(0, true), 0);
        assert_eq!(limit(-200, true), -198);
        assert_eq!(limit(-200, false), -202);
        assert_eq!(limit(i64::MAX, true), i64::MAX);
        assert_eq!(limit(i64::MIN, false), i64::MIN);
    }

    #[test]
    fn a_rebalance_steps_toward_its_target_and_never_past_it() {
        // short 2 wanted, nothing held: a sale of up to 2 opens
        assert_eq!(step(0, -2_000, false, 2_000).unwrap(), 2_000);
        assert_eq!(step(0, -2_000, false, 500).unwrap(), 500);
        assert!(step(0, -2_000, false, 2_001).is_err());
        assert!(step(0, -2_000, true, 500).is_err());
        // short 2 held, short 1.5 wanted: a buy of up to 0.5 closes, and opens nothing
        assert_eq!(step(-2_000, -1_500, true, 500).unwrap(), 0);
        assert!(step(-2_000, -1_500, false, 500).is_err());
        // short 2 held, short 3 wanted: a sale adds
        assert_eq!(step(-2_000, -3_000, false, 1_000).unwrap(), 1_000);
        // long basket
        assert_eq!(step(1_000, 4_000, true, 3_000).unwrap(), 3_000);
        assert_eq!(step(4_000, 0, false, 4_000).unwrap(), 0);
        // at the target, nothing
        assert!(step(-2_000, -2_000, true, 1).is_err());
        assert!(step(-2_000, -2_000, false, 0).is_err());
        // a position on the wrong side of its rule is never carried through nothing
        assert!(step(-2_000, 1_000, true, 500).is_err());
        assert!(step(2_000, -1_000, false, 500).is_err());
    }

    #[test]
    fn a_rebalance_needs_the_margin_of_what_it_opens_and_the_fee_on_all_of_it() {
        // 1.5 lots opened at 20 a lot and a fee of 0.4 a lot
        assert_eq!(
            cash_needed(1_500, 1_500, 20 * USDC, 400_000).unwrap(),
            30_600_000
        );
        // a close posts nothing and pays the fee
        assert_eq!(cash_needed(0, 1_500, 20 * USDC, 400_000).unwrap(), 600_000);
        assert_eq!(cash_needed(0, 1_500, 20 * USDC, 0).unwrap(), 0);
    }

    #[test]
    fn the_margin_is_brought_to_one_times_with_the_cash_there_is() {
        // 1,000 of notional, 30 of equity, 990 free: 970 goes in
        assert_eq!(margin_move(990, 30, 1_000), 970);
        // not enough cash: all there is
        assert_eq!(margin_move(500, 30, 1_000), 500);
        // already at 1x or above: nothing moves, and nothing comes back
        assert_eq!(margin_move(500, 1_000, 1_000), 0);
        assert_eq!(margin_move(500, 1_200, 1_000), 0);
        // cash short of what is set aside: the margin gives up the shortfall
        assert_eq!(margin_move(-40, 1_000, 1_000), -40);
        assert_eq!(margin_move(0, 30, 1_000), 0);
        assert_eq!(margin_move(i64::MAX, i64::MIN, i64::MAX), i64::MAX);
    }

    // ─── random cases ────────────────────────────────────────────────────────

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            // xorshift64*
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn range(&mut self, low: i64, high: i64) -> i64 {
            low + (self.next() % ((high - low + 1) as u64)) as i64
        }
        /// Money of any size a vault could hold, small amounts as likely as large ones.
        fn money(&mut self) -> i64 {
            let bits = self.range(0, 50);
            self.range(0, 1 << bits)
        }
    }

    fn cases() -> u64 {
        std::env::var("FUZZ_CASES")
            .ok()
            .and_then(|text| text.parse().ok())
            .unwrap_or(20_000)
    }

    fn seed() -> u64 {
        std::env::var("FUZZ_SEED")
            .ok()
            .and_then(|text| text.parse().ok())
            .unwrap_or(0x5EED_2026_1129)
    }

    /// A vault and its depositors, as the program keeps them: the totals, and each holding.
    struct Holder {
        shares: i64,
        waiting: i64,
        asked: i64,
    }

    /// Random settlements of a random vault, each dealt to every depositor: no deal lowers the
    /// value of a share, nothing is paid past the gate or past what was set aside, the cap
    /// holds, and the totals stay the sums of the holdings. The cases come from a seeded
    /// generator: a failure names its seed, and `FUZZ_SEED` makes it again.
    #[test]
    fn random_settlements_never_lower_a_share_and_never_pay_past_the_gate() {
        let mut rng = Rng(seed());
        for case in 0..cases() {
            let at = std::format!("case {case}, seed {}", seed());
            let cap = rng.money().max(1);
            let mut holders: Vec<Holder> = (0..rng.range(1, 6))
                .map(|_| Holder {
                    shares: 0,
                    waiting: 0,
                    asked: 0,
                })
                .collect();
            let mut shares = 0i64;
            // what the vault holds beyond what it owes its requests: its value
            let mut value = 0i64;
            for _round in 0..rng.range(1, 6) {
                // between settlements: the rule makes or loses money, and requests come in
                value = if rng.range(0, 3) == 0 {
                    rng.money()
                } else {
                    (value as i128 * rng.range(500, 1_500) as i128 / 1_000) as i64
                };
                for holder in holders.iter_mut() {
                    if rng.range(0, 1) == 0 {
                        holder.waiting += rng.money() / 8;
                    }
                    if rng.range(0, 1) == 0 {
                        holder.asked = rng.range(0, holder.shares);
                    }
                }
                let waiting: i64 = holders.iter().map(|holder| holder.waiting).sum();
                let asked: i64 = holders.iter().map(|holder| holder.asked).sum();
                let settled = settle(value, shares, waiting, asked, cap).expect(&at);

                // the gate: at most a quarter of the value, and never more shares than asked
                assert!(settled.out as i128 * 4 <= value as i128, "{at}");
                assert!((0..=asked).contains(&settled.burn), "{at}");
                // the clamp inside the gate changes nothing: the shares burned are worth no
                // more than what is set aside for them
                if shares > 0 {
                    assert_eq!(
                        settled.out as i128,
                        settled.burn as i128 * value as i128 / shares as i128,
                        "{at}"
                    );
                }
                // the cap: deposits come in only up to it
                assert!((0..=waiting).contains(&settled.take), "{at}");
                if settled.take > 0 {
                    assert!(settled.value_after <= cap, "{at}");
                }
                assert_eq!(
                    settled.value_after,
                    value - settled.out + settled.take,
                    "{at}"
                );

                let (mut reserve, mut paid_all, mut burned_all) = (settled.out, 0i64, 0i64);
                let (mut taken_all, mut minted_all) = (0i64, 0i64);
                for holder in holders.iter_mut() {
                    let out = withdrawal(holder.asked, asked, settled.burn, value, shares, reserve)
                        .expect(&at);
                    // the reserve never binds: each is paid the worth of what they burned
                    if shares > 0 {
                        assert_eq!(
                            out.paid as i128,
                            out.burned as i128 * value as i128 / shares as i128,
                            "{at}"
                        );
                    }
                    assert!(out.burned <= holder.asked && out.paid <= reserve, "{at}");
                    reserve -= out.paid;
                    paid_all += out.paid;
                    burned_all += out.burned;
                    holder.shares -= out.burned;
                    holder.asked -= out.burned;

                    let in_issue = shares - burned_all + minted_all;
                    let dealt = deposit(
                        holder.waiting,
                        waiting,
                        settled.take,
                        value,
                        shares,
                        in_issue,
                    )
                    .expect(&at);
                    assert_eq!(dealt.taken + dealt.back, holder.waiting, "{at}");
                    assert!(dealt.taken >= 0 && dealt.back >= 0 && dealt.minted >= 0);
                    assert_eq!(dealt.minted == 0, dealt.taken == 0, "{at}");
                    taken_all += dealt.taken;
                    minted_all += dealt.minted;
                    holder.shares += dealt.minted;
                    holder.waiting = 0;
                }
                assert!(
                    paid_all <= settled.out && burned_all <= settled.burn,
                    "{at}"
                );
                assert!(taken_all <= settled.take, "{at}");

                // no deal lowered the value of a share: value' * shares >= value * shares'
                let (value_after, shares_after) = (
                    value - paid_all + taken_all,
                    shares - burned_all + minted_all,
                );
                assert!(value_after >= 0 && shares_after >= 0, "{at}");
                if shares > 0 {
                    assert!(
                        value_after as i128 * shares as i128
                            >= value as i128 * shares_after as i128,
                        "{at}: a share lost value"
                    );
                }
                (value, shares) = (value_after, shares_after);
                assert_eq!(
                    shares,
                    holders.iter().map(|holder| holder.shares).sum::<i64>(),
                    "{at}"
                );
                assert!(holders.iter().all(|holder| holder.asked <= holder.shares));
            }
        }
    }

    /// Random rebalances: a step the rule gives lands between what is held and the target, a
    /// target is never worth more than the value it was sized for, and the margin never takes
    /// more cash than is free.
    #[test]
    fn random_rebalances_stay_between_the_position_and_its_target() {
        let mut rng = Rng(seed() ^ 0x9E37_79B9);
        for case in 0..cases() {
            let at = std::format!("case {case}, seed {}", seed());
            let value = rng.money();
            let index = rng.range(1, 20 * PRICE_ONE);
            let point = rng.range(1, 1_000 * USDC);
            let rule = if rng.range(0, 1) == 0 {
                Rule::YieldLock
            } else {
                Rule::Basket
            };
            let markets = if rule == Rule::YieldLock {
                1
            } else {
                rng.range(1, 3) as usize
            };
            let wanted = target(rule, value, markets, index, point).expect(&at);
            assert_eq!(wanted <= 0, rule == Rule::YieldLock || wanted == 0, "{at}");
            // 1x: the target is worth no more than the value behind it
            let worth = notional(wanted, index, point).expect(&at);
            assert!(worth <= value / markets as i64, "{at}");

            let sign = if rule == Rule::YieldLock { -1 } else { 1 };
            let current = sign * rng.range(0, 2 * wanted.abs() + 5);
            // a standing target within the vault's means: between what is held and the
            // target, and added to no further than is affordable
            let affordable = rng.range(-5, 2 * wanted.abs() + 5);
            let reach = within_means(wanted, current, affordable);
            assert!(
                (current.min(wanted)..=current.max(wanted)).contains(&reach),
                "{at}"
            );
            if reach.abs() > current.abs() {
                assert!(reach.abs() <= affordable, "{at}");
            }
            if affordable >= wanted.abs() || wanted.abs() <= current.abs() {
                assert_eq!(reach, wanted, "{at}");
            }
            let (buying, lots) = (rng.range(0, 1) == 0, rng.range(1, wanted.abs() + 10));
            if let Ok(opening) = step(current, wanted, buying, lots) {
                let after = current + if buying { lots } else { -lots };
                assert!(
                    (current.min(wanted)..=current.max(wanted)).contains(&after),
                    "{at}"
                );
                assert!(opening == 0 || opening == lots, "{at}");
                assert_eq!(opening == lots, after.abs() > current.abs(), "{at}");
            } else {
                let gap = wanted - current;
                assert!(gap == 0 || buying != (gap > 0) || lots > gap.abs(), "{at}");
            }

            let (free, equity) = (rng.money() - rng.money() / 4, rng.money());
            let moved = margin_move(free, equity, worth);
            if free < 0 {
                assert_eq!(moved, free, "{at}");
            } else {
                assert!((0..=free).contains(&moved), "{at}");
                assert!(equity + moved <= worth.max(equity), "{at}");
            }
        }
    }
}
