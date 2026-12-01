//! Collateral, margin, the mark, liquidation, a maker's cover, funding and the insurance fund,
//! in whole numbers.
//!
//! This is package 1 of `docs/collateral_and_makers_spec.md`, whose section 4 has the rules. It
//! holds no money and has no chain in it: every function takes whole numbers and returns whole
//! numbers. `wat/collateral.py` is the reference, and the two must agree exactly, case by case
//! (`tests/collateral.rs`, against `tests/fixtures/collateral_cases.json`).
//!
//! Scales, as the fill rule has them:
//!
//! - a price, and a funding index, is a signed whole number of millionths of the market's unit;
//! - a size is a whole number of thousandths of a lot, signed from the trader's side where it is
//!   a position: a long is positive;
//! - a multiple or a share is in thousandths;
//! - money is raw USDC, six decimals.
//!
//! A point value is the raw USDC one lot pays per one unit of price. So a price difference times
//! a size times a point value is raw USDC times [`VALUE_ONE`].
//!
//! Every amount rounds against the trader: a profit down, a loss up, a margin requirement up.
//!
//! Money moves between five places, and every function that moves it returns [`Flows`], which
//! always balance ([`Flows::balances`]): the position's margin, the trader, the maker's pool, a
//! keeper, and the insurance fund.
//!
//! Section 20 of the specification opens a maker's pool to depositors. Its rules are below the
//! insurance fund's: what the pool is worth ([`pool_value`]), the shares a deposit buys
//! ([`vault_deposit`]) and what selling them back pays ([`vault_withdraw`]). They round against
//! the one who acts.
//!
//! Nothing here changes the fill rule. Where a rule needs the curve (a liquidation's exit, a
//! maker that may only reduce), it calls [`Market`] as any trade does.

use crate::{Filled, Market, Order, Side, LOT_ONE, MAX_PRICE, PRICE_ONE, RATIO_ONE};

/// A price difference times a size times a point value, over raw USDC.
pub const VALUE_ONE: i128 = PRICE_ONE as i128 * LOT_ONE as i128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Terms, a multiple or a setting that no market could have.
    BadTerms,
    /// A size or an amount that is zero, negative, the wrong side, or more than there is.
    BadSize,
    /// The position is at or above its maintenance margin: it cannot be liquidated.
    Healthy,
    /// The position is below what the rule needs it to hold.
    Undercollateralised,
    /// Funding has already been applied for this day.
    NotDue,
    /// Only a winning position is closed against a maker whose pool has fallen short.
    NotWinner,
    /// A number left the range the program works in.
    Overflow,
    /// A share of the maker's pool is worth nothing, or less: none is sold and none bought back.
    VaultEmpty,
    /// The amount buys no share, or the shares pay nothing.
    TooSmall,
    /// The tier has no room for the deposit.
    TierFull,
    /// Paying this would leave the maker's pool with less than it must hold.
    PoolShort,
}

fn mul(a: i128, b: i128) -> Result<i128, Error> {
    a.checked_mul(b).ok_or(Error::Overflow)
}

/// a / b rounded down. `b` is more than zero.
fn floor(a: i128, b: i128) -> i128 {
    a.div_euclid(b)
}

/// a / b rounded up. `b` is more than zero.
fn ceil(a: i128, b: i128) -> i128 {
    -((-a).div_euclid(b))
}

/// a / b to the nearest whole number, ties away from zero. `b` is more than zero.
fn nearest(a: i128, b: i128) -> i128 {
    if a >= 0 {
        (a + b / 2) / b
    } else {
        -((-a + b / 2) / b)
    }
}

fn amount(value: i128) -> Result<i64, Error> {
    i64::try_from(value).map_err(|_| Error::Overflow)
}

/// What the platform publishes for one market and tenor (section 4.2), and its liquidation
/// settings (section 4.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Terms {
    /// Raw USDC one lot pays per one unit of price.
    pub point_value: i64,
    /// Raw USDC a lot posts to open.
    pub initial_per_lot: i64,
    /// Raw USDC a lot must hold to stay open.
    pub maintenance_per_lot: i64,
    /// Raw USDC a liquidated lot pays.
    pub penalty_per_lot: i64,
    /// The least share of a position one liquidation closes, in thousandths.
    pub min_close_share: i64,
    /// The least size a liquidation leaves open, in thousandths of a lot.
    pub min_left: i64,
}

impl Terms {
    pub fn validate(&self) -> Result<(), Error> {
        if self.point_value <= 0
            || self.maintenance_per_lot <= 0
            || self.initial_per_lot < self.maintenance_per_lot
            || !(0..self.initial_per_lot).contains(&self.penalty_per_lot)
            || !(1..=RATIO_ONE).contains(&self.min_close_share)
            || self.min_left < 0
        {
            return Err(Error::BadTerms);
        }
        Ok(())
    }
}

/// A margin or a penalty per lot: a multiple of the market's daily move, in raw USDC, rounded
/// up. `multiple` is in thousandths and `daily_move` is a price.
pub fn per_lot(multiple: i64, daily_move: i64, point_value: i64) -> Result<i64, Error> {
    if multiple < 0 || daily_move < 0 || point_value <= 0 {
        return Err(Error::BadTerms);
    }
    let product = mul(
        mul(multiple as i128, daily_move as i128)?,
        point_value as i128,
    )?;
    amount(ceil(product, RATIO_ONE as i128 * PRICE_ONE as i128))
}

/// What a size must post or hold at an amount per lot, rounded up.
pub fn requirement(per_lot: i64, lots: i64) -> Result<i64, Error> {
    amount(ceil(
        mul(per_lot as i128, (lots as i128).abs())?,
        LOT_ONE as i128,
    ))
}

/// One trader's position against one maker in one market and tenor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// Signed from the trader's side, never zero.
    pub lots: i64,
    /// The average entry price.
    pub entry: i64,
    /// Raw USDC that belongs to this position and to nothing else.
    pub margin: i64,
    /// The market's funding index when the position was last settled.
    pub funding_entry: i64,
}

/// Where money moved, in raw USDC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Flows {
    pub from_trader: i64,
    pub to_trader: i64,
    /// Signed: negative when the maker's pool pays.
    pub to_pool: i64,
    pub to_keeper: i64,
    pub to_insurance: i64,
    pub from_insurance: i64,
    /// What a position owed its maker and no one paid.
    pub maker_bears: i64,
    /// What a maker owed a trader and no one paid.
    pub unpaid: i64,
}

impl Flows {
    /// What went in is what came out.
    pub fn balances(&self, margin_before: i64, margin_after: i64) -> bool {
        margin_before as i128 + self.from_trader as i128 + self.from_insurance as i128
            == margin_after as i128
                + self.to_trader as i128
                + self.to_pool as i128
                + self.to_keeper as i128
                + self.to_insurance as i128
    }
}

/// What `lots` have made at `price`, funding included, rounded down.
fn pnl_wide(
    lots: i64,
    entry: i64,
    funding_entry: i64,
    price: i64,
    funding_now: i64,
    point_value: i64,
) -> Result<i128, Error> {
    let moved = (price as i128 - entry as i128) - (funding_now as i128 - funding_entry as i128);
    Ok(floor(
        mul(mul(lots as i128, moved)?, point_value as i128)?,
        VALUE_ONE,
    ))
}

/// What `lots` have made at `price`, funding included, rounded down.
pub fn pnl(
    lots: i64,
    entry: i64,
    funding_entry: i64,
    price: i64,
    funding_now: i64,
    point_value: i64,
) -> Result<i64, Error> {
    amount(pnl_wide(
        lots,
        entry,
        funding_entry,
        price,
        funding_now,
        point_value,
    )?)
}

fn equity_wide(
    position: &Position,
    mark: i64,
    funding_now: i64,
    terms: &Terms,
) -> Result<i128, Error> {
    Ok(position.margin as i128
        + pnl_wide(
            position.lots,
            position.entry,
            position.funding_entry,
            mark,
            funding_now,
            terms.point_value,
        )?)
}

/// Section 4.4: the margin, plus what the position has made at the mark, less its funding.
pub fn equity(
    position: &Position,
    mark: i64,
    funding_now: i64,
    terms: &Terms,
) -> Result<i64, Error> {
    amount(equity_wide(position, mark, funding_now, terms)?)
}

/// Whether the position's equity is below its maintenance margin at the current terms.
pub fn liquidatable(
    position: &Position,
    mark: i64,
    funding_now: i64,
    terms: &Terms,
) -> Result<bool, Error> {
    Ok(equity_wide(position, mark, funding_now, terms)?
        < requirement(terms.maintenance_per_lot, position.lots)? as i128)
}

// ─── the mark ────────────────────────────────────────────────────────────────

/// The most the mark may move in one update: a multiple of the daily move.
pub fn mark_move(multiple: i64, daily_move: i64) -> Result<i64, Error> {
    if multiple < 0 || daily_move < 0 {
        return Err(Error::BadTerms);
    }
    amount(floor(
        mul(multiple as i128, daily_move as i128)?,
        RATIO_ONE as i128,
    ))
}

/// Section 4.3: the median of the platform's reference fair value and each maker's fair value
/// that is not stale, held to `max_move` from the last mark. The caller leaves stale makers out
/// ([`fresh`]). With an even count the median is the mean of the middle two, rounded down.
/// `maker_fairs` is sorted in place.
pub fn mark(
    reference: i64,
    maker_fairs: &mut [i64],
    previous: Option<i64>,
    max_move: i64,
) -> Result<i64, Error> {
    if max_move < 0 {
        return Err(Error::BadTerms);
    }
    maker_fairs.sort_unstable();
    // the reference's place among the makers, and so every value's place among them all
    let place = maker_fairs.partition_point(|fair| *fair < reference);
    let at = |index: usize| match index.cmp(&place) {
        core::cmp::Ordering::Less => maker_fairs[index],
        core::cmp::Ordering::Equal => reference,
        core::cmp::Ordering::Greater => maker_fairs[index - 1],
    };
    let count = maker_fairs.len() + 1;
    let middle = count / 2;
    let median = if count % 2 == 1 {
        at(middle)
    } else {
        amount(floor(at(middle - 1) as i128 + at(middle) as i128, 2))?
    };
    Ok(match previous {
        None => median,
        Some(last) => median
            .min(last.saturating_add(max_move))
            .max(last.saturating_sub(max_move)),
    })
}

/// Section 18.3: the mark carried over a roll. When a market's window moves on a day, funding
/// charges the roll the platform published, so the mark first moves by that roll and its limit
/// is on what is left. No mark yet is no mark still, and a mark stays a price the program can
/// hold.
pub fn mark_over_roll(previous: Option<i64>, roll: i64) -> Option<i64> {
    previous.map(|mark| mark.saturating_add(roll).clamp(-MAX_PRICE, MAX_PRICE))
}

/// Whether a maker's fair value counts toward the mark at `slot`: it has published, and its
/// price is no older than its own refresh interval.
pub fn fresh(market: &Market, slot: u64) -> bool {
    market.sequence != 0
        && (market.stale_after_slots == 0
            || slot.saturating_sub(market.updated_slot) <= market.stale_after_slots)
}

// ─── a position ──────────────────────────────────────────────────────────────

/// Open a position, or add to one, by a fill of `lots` (signed) at `price`. The added size posts
/// its initial margin at the current terms. A position below maintenance cannot be added to.
pub fn increase(
    position: Option<&Position>,
    lots: i64,
    price: i64,
    mark: i64,
    funding_now: i64,
    terms: &Terms,
) -> Result<(Position, Flows), Error> {
    terms.validate()?;
    if lots == 0 || position.is_some_and(|held| (held.lots > 0) != (lots > 0)) {
        return Err(Error::BadSize);
    }
    let posted = requirement(terms.initial_per_lot, lots)?;
    let Some(held) = position else {
        let opened = Position {
            lots,
            entry: price,
            margin: posted,
            funding_entry: funding_now,
        };
        let flows = Flows {
            from_trader: posted,
            ..Flows::default()
        };
        return Ok((opened, flows));
    };
    if liquidatable(held, mark, funding_now, terms)? {
        return Err(Error::Undercollateralised);
    }
    // funding so far is settled against the margin before the size changes
    let funding = pnl_wide(
        held.lots,
        held.entry,
        held.funding_entry,
        held.entry,
        funding_now,
        terms.point_value,
    )?;
    let margin = held.margin as i128 + funding;
    if margin < 0 {
        return Err(Error::Undercollateralised);
    }
    let (size, added) = ((held.lots as i128).abs(), (lots as i128).abs());
    let cost = mul(size, held.entry as i128)? + mul(added, price as i128)?;
    let entry = if lots > 0 {
        ceil(cost, size + added)
    } else {
        floor(cost, size + added)
    };
    let added_to = Position {
        lots: held.lots.checked_add(lots).ok_or(Error::Overflow)?,
        entry: amount(entry)?,
        margin: amount(margin + posted as i128)?,
        funding_entry: funding_now,
    };
    let flows = Flows {
        from_trader: posted,
        to_pool: amount(-funding)?,
        ..Flows::default()
    };
    Ok((added_to, flows))
}

/// Closing `closed` lots of a position at `price`: the profit on the part closed, the funding
/// settled on the rest, and the margin with both.
fn settle(
    position: &Position,
    closed: i64,
    price: i64,
    funding_now: i64,
    terms: &Terms,
) -> Result<(i128, i128, i128), Error> {
    let size = position.lots.abs();
    let sign = position.lots.signum();
    let gained = pnl_wide(
        sign * closed,
        position.entry,
        position.funding_entry,
        price,
        funding_now,
        terms.point_value,
    )?;
    let funding = pnl_wide(
        sign * (size - closed),
        position.entry,
        position.funding_entry,
        position.entry,
        funding_now,
        terms.point_value,
    )?;
    Ok((gained, funding, position.margin as i128 + gained + funding))
}

/// What is left of a position once `closed` lots are gone, holding `margin`.
fn left(
    position: &Position,
    closed: i64,
    margin: i128,
    funding_now: i64,
) -> Result<Option<Position>, Error> {
    let size = position.lots.abs();
    if closed == size {
        return Ok(None);
    }
    Ok(Some(Position {
        lots: position.lots.signum() * (size - closed),
        entry: position.entry,
        margin: amount(margin)?,
        funding_entry: funding_now,
    }))
}

/// The margin is gone and the position still owes: the insurance fund pays the maker what it
/// can, and the maker bears the rest.
fn shortfall(
    position: &Position,
    closed: i64,
    total: i128,
    funding_now: i64,
    fund: i64,
) -> Result<(Option<Position>, Flows), Error> {
    let short = -total;
    let paid = short.min(fund as i128);
    let flows = Flows {
        to_pool: amount(position.margin as i128 + paid)?,
        from_insurance: amount(paid)?,
        maker_bears: amount(short - paid)?,
        ..Flows::default()
    };
    Ok((left(position, closed, 0, funding_now)?, flows))
}

/// Close `closed` lots (more than zero, at most the whole) at `price`. The part closed takes its
/// share of the margin and its profit or loss. Funding is settled on all of it.
pub fn decrease(
    position: &Position,
    closed: i64,
    price: i64,
    funding_now: i64,
    terms: &Terms,
    fund: i64,
) -> Result<(Option<Position>, Flows), Error> {
    terms.validate()?;
    let size = position.lots.abs();
    if closed <= 0 || closed > size || fund < 0 {
        return Err(Error::BadSize);
    }
    let (gained, funding, total) = settle(position, closed, price, funding_now, terms)?;
    if total < 0 {
        return shortfall(position, closed, total, funding_now, fund);
    }
    let margin = position.margin as i128;
    let released = if closed == size {
        margin
    } else {
        floor(mul(margin, closed as i128)?, size as i128)
    };
    let mut to_trader = released + gained;
    let mut rest = margin - released + funding;
    if to_trader < 0 {
        rest += to_trader;
        to_trader = 0;
    } else if rest < 0 {
        to_trader += rest;
        rest = 0;
    }
    let flows = Flows {
        to_trader: amount(to_trader)?,
        to_pool: amount(-(gained + funding))?,
        ..Flows::default()
    };
    Ok((left(position, closed, rest, funding_now)?, flows))
}

/// Add margin to a position: any amount, at any time.
pub fn add_margin(position: &Position, added: i64) -> Result<(Position, Flows), Error> {
    if added <= 0 {
        return Err(Error::BadSize);
    }
    let after = Position {
        margin: position.margin.checked_add(added).ok_or(Error::Overflow)?,
        ..*position
    };
    let flows = Flows {
        from_trader: added,
        ..Flows::default()
    };
    Ok((after, flows))
}

/// Section 4.2: take margin out. What stays must be at least the initial margin at the current
/// terms, both as margin and as equity: a losing position cannot take out what its loss has
/// already used.
pub fn remove_margin(
    position: &Position,
    removed: i64,
    mark: i64,
    funding_now: i64,
    terms: &Terms,
) -> Result<(Position, Flows), Error> {
    terms.validate()?;
    if removed <= 0 {
        return Err(Error::BadSize);
    }
    let needed = requirement(terms.initial_per_lot, position.lots)? as i128;
    let taken = removed as i128;
    if position.margin as i128 - taken < needed
        || equity_wide(position, mark, funding_now, terms)? - taken < needed
    {
        return Err(Error::Undercollateralised);
    }
    let after = Position {
        margin: position.margin - removed,
        ..*position
    };
    let flows = Flows {
        to_trader: removed,
        ..Flows::default()
    };
    Ok((after, flows))
}

// ─── liquidation ─────────────────────────────────────────────────────────────

/// Section 4.5, steps 2 to 4: the smallest size whose closing leaves the rest with its initial
/// margin at the mark, after the penalty on the part closed; never less than the least share;
/// and the whole position when that is all of it, or when too little would be left.
pub fn size_to_close(
    position: &Position,
    mark: i64,
    funding_now: i64,
    terms: &Terms,
) -> Result<i64, Error> {
    terms.validate()?;
    if !liquidatable(position, mark, funding_now, terms)? {
        return Err(Error::Healthy);
    }
    let size = (position.lots as i128).abs();
    let short = mul(terms.initial_per_lot as i128, size)?
        - mul(
            equity_wide(position, mark, funding_now, terms)?,
            LOT_ONE as i128,
        )?;
    let by_margin = ceil(
        short,
        terms.initial_per_lot as i128 - terms.penalty_per_lot as i128,
    );
    let by_share = ceil(mul(size, terms.min_close_share as i128)?, RATIO_ONE as i128);
    let closed = by_margin.max(by_share);
    if closed >= size || size - closed < terms.min_left as i128 {
        return amount(size);
    }
    amount(closed)
}

/// Section 4.5. The size comes from the mark. The part closed fills at `exit_price`: its maker's
/// curve, or the mark when the curve refuses ([`exit_on_market`]). The penalty is charged on the
/// part closed, from what is left, half to the keeper and half to the insurance fund. A partial
/// liquidation returns nothing to the trader: what is left stays as the margin of the rest.
///
/// Returns what is left of the position, the flows, and the size closed.
pub fn liquidate(
    position: &Position,
    mark: i64,
    exit_price: i64,
    funding_now: i64,
    terms: &Terms,
    fund: i64,
) -> Result<(Option<Position>, Flows, i64), Error> {
    if fund < 0 {
        return Err(Error::BadSize);
    }
    let closed = size_to_close(position, mark, funding_now, terms)?;
    let (gained, funding, total) = settle(position, closed, exit_price, funding_now, terms)?;
    if total < 0 {
        let (rest, flows) = shortfall(position, closed, total, funding_now, fund)?;
        return Ok((rest, flows, closed));
    }
    let penalty = (requirement(terms.penalty_per_lot, closed)? as i128).min(total);
    let to_keeper = penalty / 2;
    let whole = closed == position.lots.abs();
    let remaining = total - penalty;
    let flows = Flows {
        to_trader: amount(if whole { remaining } else { 0 })?,
        to_pool: amount(-(gained + funding))?,
        to_keeper: amount(to_keeper)?,
        to_insurance: amount(penalty - to_keeper)?,
        ..Flows::default()
    };
    let rest = left(
        position,
        closed,
        if whole { 0 } else { remaining },
        funding_now,
    )?;
    Ok((rest, flows, closed))
}

// ─── a maker's pool ──────────────────────────────────────────────────────────

/// A position's part of its maker's basis: `side × lots × entry`.
pub fn basis(position: &Position) -> i128 {
    position.lots as i128 * position.entry as i128
}

/// How a trade moves its maker's basis: the position after it, less the position before.
pub fn basis_change(before: Option<&Position>, after: Option<&Position>) -> i128 {
    after.map_or(0, basis) - before.map_or(0, basis)
}

/// Section 4.6: what a maker's open positions in one market would be paid above their margins
/// if all closed at the mark. Rounded up.
pub fn owed(net_lots: i64, basis_total: i128, mark: i64, point_value: i64) -> Result<i64, Error> {
    let ahead = mul(net_lots as i128, mark as i128)?
        .checked_sub(basis_total)
        .ok_or(Error::Overflow)?;
    amount(ceil(mul(ahead, point_value as i128)?, VALUE_ONE).max(0))
}

/// What a maker's pool must hold, and the floor below which it is reduced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cover {
    /// A trade that adds to the maker's exposure fills only while the pool is at least this, and
    /// the maker takes money out only while what stays is.
    pub required: i64,
    /// Below this the maker's markets only reduce, and its winning positions may be closed.
    pub floor: i64,
}

impl Cover {
    /// Add one of the maker's markets: its inventory, its traders' net lots and basis, and the
    /// mark.
    pub fn add(
        &mut self,
        inventory: i64,
        net_lots: i64,
        basis_total: i128,
        mark: i64,
        terms: &Terms,
    ) -> Result<(), Error> {
        terms.validate()?;
        let due = owed(net_lots, basis_total, mark, terms.point_value)?;
        let add = |total: i64, per_lot: i64| -> Result<i64, Error> {
            total
                .checked_add(requirement(per_lot, inventory)?)
                .and_then(|sum| sum.checked_add(due))
                .ok_or(Error::Overflow)
        };
        self.required = add(self.required, terms.initial_per_lot)?;
        self.floor = add(self.floor, terms.maintenance_per_lot)?;
        Ok(())
    }

    pub fn may_add_exposure(&self, pool: i64) -> bool {
        pool >= self.required
    }

    pub fn may_withdraw(&self, pool: i64, taken: i64) -> bool {
        taken > 0 && taken <= pool && pool - taken >= self.required
    }

    /// Section 4.7, step 1.
    pub fn reduce_only(&self, pool: i64) -> bool {
        pool < self.floor
    }
}

/// Section 4.7, steps 2 to 4: close a winning position whole at the mark, against a maker whose
/// pool is below its floor. It is paid in full while the pool and the insurance fund together
/// hold what the maker owes in all (`owed_total`). When they do not, every winning position is
/// paid the same share of its profit: what they hold over what is owed.
pub fn reduce(
    position: &Position,
    mark: i64,
    funding_now: i64,
    terms: &Terms,
    pool: i64,
    fund: i64,
    owed_total: i64,
) -> Result<Flows, Error> {
    terms.validate()?;
    if pool < 0 || fund < 0 {
        return Err(Error::BadSize);
    }
    let gained = pnl_wide(
        position.lots,
        position.entry,
        position.funding_entry,
        mark,
        funding_now,
        terms.point_value,
    )?;
    if gained <= 0 {
        return Err(Error::NotWinner);
    }
    let have = pool as i128 + fund as i128;
    let payable = if have >= owed_total as i128 {
        gained
    } else {
        floor(mul(gained, have)?, owed_total as i128)
    }
    .min(have);
    let from_pool = payable.min(pool as i128);
    Ok(Flows {
        to_trader: amount(position.margin as i128 + payable)?,
        to_pool: amount(-from_pool)?,
        from_insurance: amount(payable - from_pool)?,
        unpaid: amount(gained - payable)?,
        ..Flows::default()
    })
}

// ─── funding ─────────────────────────────────────────────────────────────────

/// `wat.funding.skew_term` with a power of two, in whole numbers: the leaning side pays
/// `cap × (net / scale)²`, and no more than `cap`.
pub fn skew(net_lots: i64, scale: i64, cap: i64) -> Result<i64, Error> {
    if scale <= 0 || cap < 0 {
        return Err(Error::BadTerms);
    }
    let lean = (net_lots as i128).clamp(-(scale as i128), scale as i128);
    let charge = nearest(
        mul(cap as i128, mul(lean, lean)?)?,
        mul(scale as i128, scale as i128)?,
    );
    amount(if lean >= 0 { charge } else { -charge })
}

/// Section 4.8: once a day, add the day's rate to the market's funding index. Positive means
/// longs pay. A day that was missed is not made up. Returns the index and the day applied.
pub fn apply_funding(
    index: i64,
    last_day: u64,
    day: u64,
    roll: i64,
    net_lots: i64,
    scale: i64,
    cap: i64,
) -> Result<(i64, u64), Error> {
    if day <= last_day {
        return Err(Error::NotDue);
    }
    let rate = roll
        .checked_add(skew(net_lots, scale, cap)?)
        .ok_or(Error::Overflow)?;
    Ok((index.checked_add(rate).ok_or(Error::Overflow)?, day))
}

// ─── the insurance fund ──────────────────────────────────────────────────────

/// Sections 4.10 and 18.2: what the insurance fund takes of the protocol's revenue. Below its
/// target it takes `share`, and that never carries it past the target. It never takes less than
/// `share_above`, which is what it takes at its target and above it, and which may be nothing.
pub fn revenue_share(
    revenue: i64,
    fund: i64,
    target: i64,
    share: i64,
    share_above: i64,
) -> Result<i64, Error> {
    if revenue < 0
        || fund < 0
        || target < 0
        || !(0..=RATIO_ONE).contains(&share)
        || !(0..=RATIO_ONE).contains(&share_above)
    {
        return Err(Error::BadTerms);
    }
    let below = floor(mul(revenue as i128, share as i128)?, RATIO_ONE as i128)
        .min((target as i128 - fund as i128).max(0));
    let above = floor(
        mul(revenue as i128, share_above as i128)?,
        RATIO_ONE as i128,
    );
    amount(below.max(above))
}

// ─── a maker's pool opened to depositors ─────────────────────────────────────

/// Section 20.3: what a position is up at the mark, with the funding it has not settled yet,
/// before any rounding. It is raw USDC times [`VALUE_ONE`], and negative when the position is
/// down. A maker's running total is the sum of this over every position against it.
pub fn ahead(
    position: Option<&Position>,
    mark: i64,
    funding_now: i64,
    point_value: i64,
) -> Result<i128, Error> {
    let Some(held) = position else {
        return Ok(0);
    };
    let moved =
        (mark as i128 - held.entry as i128) - (funding_now as i128 - held.funding_entry as i128);
    mul(mul(held.lots as i128, moved)?, point_value as i128)
}

/// How a trade, a liquidation or a reduction moves its maker's running total: the position after
/// it, less the position before.
pub fn ahead_change(
    before: Option<&Position>,
    after: Option<&Position>,
    mark: i64,
    funding_now: i64,
    point_value: i64,
) -> Result<i128, Error> {
    ahead(after, mark, funding_now, point_value)?
        .checked_sub(ahead(before, mark, funding_now, point_value)?)
        .ok_or(Error::Overflow)
}

/// How a new mark, or a day's funding, moves a maker's running total in one market: its traders'
/// net lots, times the mark's move less the funding index's. At a roll the two cancel, so the
/// total does not step.
pub fn ahead_moved(
    net_lots: i64,
    mark_before: i64,
    mark_after: i64,
    funding_before: i64,
    funding_after: i64,
    point_value: i64,
) -> Result<i128, Error> {
    let moved = (mark_after as i128 - mark_before as i128)
        - (funding_after as i128 - funding_before as i128);
    mul(mul(net_lots as i128, moved)?, point_value as i128)
}

/// Section 20.3: what a maker's pool is worth to those who hold its shares: what it holds, less
/// what its traders are up. Rounded against the one who acts: up for someone buying shares,
/// down for someone selling them.
pub fn pool_value(pool: i64, ahead_total: i128, buying: bool) -> Result<i64, Error> {
    let up = if buying {
        floor(ahead_total, VALUE_ONE)
    } else {
        ceil(ahead_total, VALUE_ONE)
    };
    amount((pool as i128).checked_sub(up).ok_or(Error::Overflow)?)
}

/// Whether a tier has room for a deposit that asks to come in: what it holds, what already
/// waits, and this, within the most it takes.
pub fn tier_takes(held: i64, waiting: i64, deposit: i64, cap: i64) -> bool {
    deposit > 0 && held as i128 + waiting as i128 + deposit as i128 <= cap as i128
}

/// Section 20.4: the shares the maker holds when its pool is first opened to depositors: one for
/// each raw USDC the pool is worth then. A pool worth nothing, or less, cannot be opened.
pub fn vault_open(pool: i64, ahead_total: i128) -> Result<i64, Error> {
    let value = pool_value(pool, ahead_total, false)?;
    if value <= 0 {
        return Err(Error::VaultEmpty);
    }
    Ok(value)
}

/// Section 20.5: the shares a deposit buys at the pool's value now, rounded down. It is refused
/// when its tier has no room for it, when a share is worth nothing or less, and when it would
/// buy no share at all. With no share in issue a share costs one raw USDC, unless the pool is
/// under water.
pub fn vault_deposit(
    deposit: i64,
    pool: i64,
    ahead_total: i128,
    total_shares: i64,
    tier_held: i64,
    tier_cap: i64,
) -> Result<i64, Error> {
    if deposit <= 0 || total_shares < 0 || tier_held < 0 {
        return Err(Error::BadSize);
    }
    if tier_held as i128 + deposit as i128 > tier_cap as i128 {
        return Err(Error::TierFull);
    }
    let value = pool_value(pool, ahead_total, true)?;
    if total_shares == 0 {
        if value < 0 {
            return Err(Error::VaultEmpty);
        }
        return Ok(deposit);
    }
    if value <= 0 {
        return Err(Error::VaultEmpty);
    }
    let shares = amount(floor(
        mul(deposit as i128, total_shares as i128)?,
        value as i128,
    ))?;
    if shares == 0 {
        return Err(Error::TooSmall);
    }
    Ok(shares)
}

/// What selling shares back moves, in raw USDC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Withdrawal {
    /// What leaves the pool.
    pub paid: i64,
    /// What the shares sold had cost, which leaves the receipt and its tier.
    pub cost: i64,
    pub to_depositor: i64,
    /// The protocol's share of the gain.
    pub to_treasury: i64,
}

/// Section 20.6: sell `shares` of a receipt that holds `held_shares`, bought for `cost`, back to
/// the pool at its value now, rounded down. The gain is what they pay over their part of the
/// cost. The depositor keeps `depositor_share` of a gain, in thousandths, and the rest goes to
/// the treasury, rounded up. A loss is the depositor's whole. Nothing is paid while a share is
/// worth nothing, and nothing that would leave the pool with less than it must hold.
#[allow(clippy::too_many_arguments)]
pub fn vault_withdraw(
    shares: i64,
    held_shares: i64,
    cost: i64,
    pool: i64,
    ahead_total: i128,
    total_shares: i64,
    depositor_share: i64,
    required: i64,
) -> Result<Withdrawal, Error> {
    if shares <= 0
        || shares > held_shares
        || held_shares > total_shares
        || cost < 0
        || pool < 0
        || required < 0
    {
        return Err(Error::BadSize);
    }
    if !(0..=RATIO_ONE).contains(&depositor_share) {
        return Err(Error::BadTerms);
    }
    let value = pool_value(pool, ahead_total, false)?;
    if value <= 0 {
        return Err(Error::VaultEmpty);
    }
    let paid = amount(floor(
        mul(shares as i128, value as i128)?,
        total_shares as i128,
    ))?;
    if paid == 0 {
        return Err(Error::TooSmall);
    }
    let cover = Cover {
        required,
        floor: required,
    };
    if !cover.may_withdraw(pool, paid) {
        return Err(Error::PoolShort);
    }
    let cost_out = if shares == held_shares {
        cost
    } else {
        amount(floor(
            mul(cost as i128, shares as i128)?,
            held_shares as i128,
        ))?
    };
    let gain = paid as i128 - cost_out as i128;
    let to_treasury = if gain > 0 {
        amount(ceil(
            mul(gain, (RATIO_ONE - depositor_share) as i128)?,
            RATIO_ONE as i128,
        ))?
    } else {
        0
    };
    Ok(Withdrawal {
        paid,
        cost: cost_out,
        to_depositor: paid - to_treasury,
        to_treasury,
    })
}

/// When a receipt unlocks once shares are bought into it at `now`: the tier's lockup from now,
/// and never sooner than it already was. Times are seconds.
pub fn unlock_after(unlock: i64, now: i64, lockup: i64) -> Result<i64, Error> {
    if lockup < 0 {
        return Err(Error::BadTerms);
    }
    Ok(unlock.max(now.checked_add(lockup).ok_or(Error::Overflow)?))
}

/// Whether a receipt's shares may not be sold back yet. A lockup ends when the platform takes
/// the maker's admission away.
pub fn locked(unlock: i64, now: i64, maker_admitted: bool) -> bool {
    maker_admitted && now < unlock
}

// ─── with the maker's curve ──────────────────────────────────────────────────

/// A trade against a maker's curve. While the maker's pool is below its floor (`reduce_only`,
/// section 4.7, step 1) it fills only what reduces the maker's exposure, exactly as a paused
/// market does.
pub fn fill(
    market: &mut Market,
    slot: u64,
    order: &Order,
    reduce_only: bool,
) -> Result<Filled, crate::Error> {
    if !reduce_only {
        return market.trade(slot, order);
    }
    let paused = market.paused;
    market.paused = true;
    let filled = market.trade(slot, order);
    market.paused = paused;
    filled
}

/// Move a trader's position to its maker at a price the curve did not set: the maker takes the
/// other side of `lots` (signed from the trader's side) whatever its limits say. The slot's
/// accumulators are left alone: this is not flow the curve priced.
pub fn take_at_mark(market: &mut Market, lots: i64, position_before: i64) -> Result<(), Error> {
    let after = position_before.checked_add(lots).ok_or(Error::Overflow)?;
    market.inventory = market.inventory.checked_sub(lots).ok_or(Error::Overflow)?;
    market.open_long += after.max(0) - position_before.max(0);
    market.open_short += (-after).max(0) - (-position_before).max(0);
    Ok(())
}

/// Section 4.5, step 5: the price `closed` lots of a position leave at. They fill against the
/// maker's curve, like any trade. If the curve refuses the whole of it (paused, stale, at its
/// cap, or beyond what one trade may name), they close at the mark and the maker takes them.
pub fn exit_on_market(
    market: &mut Market,
    slot: u64,
    position_lots: i64,
    closed: i64,
    mark: i64,
) -> Result<i64, Error> {
    if closed <= 0 || closed > position_lots.abs() {
        return Err(Error::BadSize);
    }
    let order = Order {
        side: if position_lots > 0 {
            Side::Sell
        } else {
            Side::Buy
        },
        lots: closed,
        limit_price: None,
        expected_sequence: None,
        position: position_lots,
    };
    if market
        .quote(slot, &order)
        .is_ok_and(|filled| filled.refused == 0)
    {
        if let Ok(filled) = market.trade(slot, &order) {
            return Ok(filled.price);
        }
    }
    take_at_mark(market, -position_lots.signum() * closed, position_lots)?;
    Ok(mark)
}
