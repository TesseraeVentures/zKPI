//! The weather perps program's rules, in whole numbers.
//!
//! This is contract two of `docs/maker_stack_spec.md` (section 3) as plain
//! Rust: the state kept per market and tenor, and what `publish_update`,
//! `trade` and `set_paused` do to it. It has no chain in it, no I/O and no
//! floating point, so the same code runs inside the Solana program, inside the
//! maker's stubbed chain for the hosted demo, and inside the simulator.
//!
//! Scales:
//!
//! - a price is a signed whole number of millionths of the market's unit
//!   ([`PRICE_ONE`]);
//! - a size is a whole number of thousandths of a lot ([`LOT_ONE`]);
//! - the curve's two numbers, `half_spread` and `slope`, are in billionths of
//!   the unit ([`CURVE_ONE`]). They multiply sizes of up to tens of lots, so at
//!   millionths their rounding alone would move a fill by more than the two
//!   millionths the conformance test allows;
//! - `surge` and a widening are in thousandths ([`RATIO_ONE`]).
//!
//! The fill rule is `wat/impact.py`'s and needs only add, multiply, divide and
//! a cube. The logarithm and square root of the quoting rule stay off chain,
//! inside the two numbers the house publishes.
//!
//! A market whose index cannot go below a floor holds its curve at that floor:
//! the house never values a lot at less than the index can ever be worth,
//! however long it is. A fill pays the mean of the curve where it is above the
//! floor and of the floor where it is not. Without that the shade carried the
//! curve below the floor, and a trader could sell to the house at the floor
//! and buy back below it (`docs/formal_verification.md`, section 2.1).
//!
//! A market whose index cannot pass a cap holds its curve at that cap too, by the same rule in
//! a mirror: the house never values a lot at more than the index can ever be worth, however
//! short it is. No weather market has a cap. The markets on an index held inside a collar do
//! (`docs/zkpi_program.md`, part A), and such a market is priced only while its fair value is
//! inside the collar.
//!
//! A trade is signed from the trader's side: a buy lowers the house's
//! inventory, which is signed from the house's side.
//!
//! [`collateral`] has the rules of `docs/collateral_and_makers_spec.md`:
//! margin, the mark, liquidation, a maker's cover, funding and the insurance
//! fund. It adds to this file and changes nothing in it.
//!
//! [`kpi`] has the rules of an index on chain and of the contracts that settle on one
//! (`docs/zkpi_program.md`, part B). It shares nothing with the fill rule.

#![no_std]
#![forbid(unsafe_code)]

pub mod collateral;
pub mod kpi;
pub mod tranches;
pub mod vault;

#[cfg(kani)]
mod proofs;

/// One unit of the market, as a price.
pub const PRICE_ONE: i64 = 1_000_000;
/// One lot, as a size.
pub const LOT_ONE: i64 = 1_000;
/// One unit of the market, as a half spread or a slope.
pub const CURVE_ONE: i64 = 1_000_000_000;
/// One, as a surge or a widening.
pub const RATIO_ONE: i64 = 1_000;

/// The half spread is multiplied by this at a scheduled forecast release,
/// easing to one over the release window (`wat.quoting.release_widening`).
pub const RELEASE_PEAK: u64 = 3;
/// Once the price is this many refresh intervals old, a trade that adds to the
/// house's exposure is refused. A trade that reduces it still fills.
pub const STALE_REFUSE_MULTIPLE: u64 = 4;

/// The largest size any setting or trade may name: 10,000 lots.
pub const MAX_LOTS: i64 = 10_000 * LOT_ONE;
/// The largest half spread or slope: 10,000 units.
pub const MAX_CURVE: i64 = 10_000 * CURVE_ONE;
/// The largest price, either side of zero: a million units.
pub const MAX_PRICE: i64 = 1_000_000 * PRICE_ONE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A setting is zero, negative or beyond its limit.
    BadSettings,
    /// An update's entry is beyond a limit or has a negative curve number.
    BadEntry,
    /// The update's sequence is not exactly one more than the last.
    BadSequence,
    /// The size is zero, negative or beyond the limit.
    BadSize,
    /// No update has been published for this market yet.
    NotPublished,
    /// The trade named a sequence and it is not the one in force.
    WrongSequence,
    /// Nothing can fill: the slot cap or the inventory limit is reached, the
    /// market is paused, or the price is too stale to add exposure.
    Refused,
    /// The average price is worse than the trade's limit.
    LimitPrice,
    /// A number left the range the program works in.
    Overflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Buy,
    Sell,
}

impl Side {
    /// +1 for a buy and -1 for a sell.
    pub fn sign(self) -> i64 {
        match self {
            Side::Buy => 1,
            Side::Sell => -1,
        }
    }
}

/// The fill rule's settings for one market and tenor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Lots of inventory at which the shade has doubled.
    pub convex_inventory: i64,
    /// Most lots of new exposure the house takes in one slot.
    pub slot_cap: i64,
    /// Surge charge when the slot's flow is at the cap, in half spreads.
    pub surge: i64,
    /// The house stops adding to a position beyond this many lots.
    pub max_inventory: i64,
    /// A sale is never priced below this: zero for wind, sunlight, rain and
    /// degree days, nothing for temperature.
    pub floor: Option<i64>,
    /// A buy is never priced above this: the most the market's index can be, for an index
    /// held inside a collar. Nothing for every weather market.
    pub cap: Option<i64>,
}

impl Settings {
    pub fn validate(&self) -> Result<(), Error> {
        let sizes = [self.convex_inventory, self.slot_cap, self.max_inventory];
        if sizes.iter().any(|size| *size <= 0 || *size > MAX_LOTS)
            || self.surge < 0
            || self.surge > 1_000 * RATIO_ONE
            || self
                .floor
                .is_some_and(|floor| floor.unsigned_abs() > MAX_PRICE as u64)
            || self
                .cap
                .is_some_and(|cap| cap.unsigned_abs() > MAX_PRICE as u64)
            // a collar has room in it: the cap is above the floor
            || matches!((self.floor, self.cap), (Some(floor), Some(cap)) if cap <= floor)
        {
            return Err(Error::BadSettings);
        }
        Ok(())
    }

    /// Whether a market with these settings may be priced at `fair`. A market with a cap is
    /// priced only at a fair value inside its collar: at or below the cap, and at or above
    /// the floor if it has one. A market with no cap is priced at any fair value, as it
    /// always was.
    pub fn holds(&self, fair: i64) -> bool {
        match self.cap {
            None => true,
            Some(cap) => fair <= cap && !self.floor.is_some_and(|floor| fair < floor),
        }
    }
}

/// What the house publishes for one market and tenor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub fair: i64,
    pub half_spread: i64,
    pub slope: i64,
    /// The slot of the next scheduled forecast release.
    pub release_slot: u64,
    /// How many slots the release widening lasts. Zero turns it off.
    pub release_window_slots: u64,
    /// How many slots a price stays fresh. Zero turns staleness off.
    pub stale_after_slots: u64,
}

impl Entry {
    pub fn validate(&self) -> Result<(), Error> {
        if self.fair.unsigned_abs() > MAX_PRICE as u64
            || !(0..=MAX_CURVE).contains(&self.half_spread)
            || !(0..=MAX_CURVE).contains(&self.slope)
            // the widening multiplies the window by the release peak
            || self.release_window_slots > u64::MAX / RELEASE_PEAK
        {
            return Err(Error::BadEntry);
        }
        Ok(())
    }
}

/// The state of one market at one tenor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Market {
    pub settings: Settings,
    pub fair: i64,
    pub half_spread: i64,
    pub slope: i64,
    /// The update in force here. Zero until the first one lands.
    pub sequence: u64,
    pub updated_slot: u64,
    pub release_slot: u64,
    pub release_window_slots: u64,
    pub stale_after_slots: u64,
    /// The house's position, signed from the house's side.
    pub inventory: i64,
    /// The slot the three accumulators below belong to.
    pub slot: u64,
    /// Net lots traders have bought (positive) or sold in that slot.
    pub slot_flow: i64,
    /// New exposure the house has taken in that slot.
    pub slot_exposure: i64,
    pub open_long: i64,
    pub open_short: i64,
    /// While set, no trade that adds to the house's exposure fills.
    pub paused: bool,
}

/// A trade as the `trade` instruction carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Order {
    pub side: Side,
    /// Lots asked for, more than zero.
    pub lots: i64,
    /// A buy fails above this average price, a sell below it.
    pub limit_price: Option<i64>,
    /// If given, the trade fails unless this update is the one in force.
    pub expected_sequence: Option<u64>,
    /// The trader's own position before the trade, signed from the trader's
    /// side. Open interest is kept from it.
    pub position: i64,
}

/// What a trade did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filled {
    /// Lots filled, more than zero.
    pub lots: i64,
    /// Lots asked for and not filled.
    pub refused: i64,
    /// The average price per lot. Rounded against the trader to a millionth.
    pub price: i64,
    /// The update the trade filled against.
    pub sequence: u64,
    /// What the half spread was multiplied by, in thousandths.
    pub widening: i64,
    /// The trader's position after the trade.
    pub position: i64,
}

/// What multiplies the half spread at a slot, and whether the price is too
/// stale to add exposure against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Widening {
    pub numerator: u64,
    pub denominator: u64,
    pub refuse_adding: bool,
}

impl Widening {
    pub const NONE: Widening = Widening {
        numerator: 1,
        denominator: 1,
        refuse_adding: false,
    };

    /// In thousandths, rounded up.
    pub fn ratio(&self) -> i64 {
        let scaled = self.numerator as u128 * RATIO_ONE as u128;
        scaled
            .div_ceil(self.denominator as u128)
            .min(i64::MAX as u128) as i64
    }
}

/// `sequence` must be exactly one more than the last update's.
pub fn check_sequence(last: u64, sequence: u64) -> Result<(), Error> {
    if last.checked_add(1) == Some(sequence) {
        Ok(())
    } else {
        Err(Error::BadSequence)
    }
}

/// Lots of new exposure a trade gives the house: how far it carries the
/// house's inventory away from zero.
pub fn exposure_added(inventory: i64, signed_lots: i64) -> i64 {
    ((inventory - signed_lots).abs() - inventory.abs()).max(0)
}

fn mul(a: i128, b: i128) -> Result<i128, Error> {
    a.checked_mul(b).ok_or(Error::Overflow)
}

/// a / b to the nearest whole number, ties away from zero. `b` is not zero. Refused when `a`
/// is so near the end of the range that the half of `b` added before dividing would leave it.
fn div_nearest(a: i128, b: i128) -> Result<i128, Error> {
    let size = a.checked_abs().ok_or(Error::Overflow)?;
    let by = b.checked_abs().ok_or(Error::Overflow)?;
    let quotient = size.checked_add(by / 2).ok_or(Error::Overflow)? / by;
    Ok(if (a < 0) == (b < 0) {
        quotient
    } else {
        -quotient
    })
}

fn cube(x: i64) -> Result<i128, Error> {
    let x = (x as i128).abs();
    mul(mul(x, x)?, x)
}

/// The most halvings the search for where a curve meets its floor takes. A fill moves the
/// inventory by at most [`MAX_LOTS`], which is below two to the 24th.
const HALVINGS: u32 = 24;

/// How far the curve is above its floor at inventory `x`, times `c * 1000`, and below
/// nothing where the curve is below the floor. The curve there is
/// `fair - slope * x * (c + |x|) / (c * 1000)`, and `room` is the fair value less the floor,
/// times `c * 1000`.
fn over_floor(slope: i64, convex: i128, room: i128, x: i64) -> Result<i128, Error> {
    let x = x as i128;
    room.checked_sub(mul(mul(slope as i128, x)?, convex + x.abs())?)
        .ok_or(Error::Overflow)
}

fn above_floor(slope: i64, convex: i128, room: i128, x: i64) -> Result<bool, Error> {
    Ok(over_floor(slope, convex, room, x)? >= 0)
}

/// Where a curve stops being above its floor on the way from `low` to `high`: the last
/// inventory of the stretch at which it is at or above the floor, or `low` when it is below
/// the floor all the way. The curve only falls as the inventory rises, so one such point
/// divides the stretch, and it is found by halving. A stretch too long to halve in
/// [`HALVINGS`] steps is refused: no fill is that long.
fn held_until(slope: i64, convex: i128, room: i128, low: i64, high: i64) -> Result<i64, Error> {
    if above_floor(slope, convex, room, high)? {
        return Ok(high);
    }
    if !above_floor(slope, convex, room, low)? {
        return Ok(low);
    }
    // above the floor at `above` and below it at `below`, all the way down
    let (mut above, mut below) = (low, high);
    for _ in 0..HALVINGS {
        if below - above <= 1 {
            break;
        }
        (above, below) = halve(slope, convex, room, above, below)?;
    }
    if below - above > 1 {
        return Err(Error::Overflow);
    }
    Ok(above)
}

/// One halving of a stretch that is above the floor at `above` and below it at `below`: the
/// half that still has the curve meeting the floor inside it.
fn halve(
    slope: i64,
    convex: i128,
    room: i128,
    above: i64,
    below: i64,
) -> Result<(i64, i64), Error> {
    let middle = above + (below - above) / 2;
    Ok(if above_floor(slope, convex, room, middle)? {
        (middle, below)
    } else {
        (above, middle)
    })
}

impl Market {
    /// A market with nothing published yet.
    pub fn new(settings: Settings) -> Result<Self, Error> {
        settings.validate()?;
        Ok(Market {
            settings,
            fair: 0,
            half_spread: 0,
            slope: 0,
            sequence: 0,
            updated_slot: 0,
            release_slot: 0,
            release_window_slots: 0,
            stale_after_slots: 0,
            inventory: 0,
            slot: 0,
            slot_flow: 0,
            slot_exposure: 0,
            open_long: 0,
            open_short: 0,
            paused: false,
        })
    }

    /// Put one entry of an update in force. The caller has already held the
    /// update's sequence to [`check_sequence`] against the last update of all.
    pub fn apply_update(&mut self, sequence: u64, slot: u64, entry: &Entry) -> Result<(), Error> {
        entry.validate()?;
        // a market with a cap takes no fair value outside its collar
        if !self.settings.holds(entry.fair) {
            return Err(Error::BadEntry);
        }
        if sequence <= self.sequence {
            return Err(Error::BadSequence);
        }
        self.fair = entry.fair;
        self.half_spread = entry.half_spread;
        self.slope = entry.slope;
        self.release_slot = entry.release_slot;
        self.release_window_slots = entry.release_window_slots;
        self.stale_after_slots = entry.stale_after_slots;
        self.sequence = sequence;
        self.updated_slot = slot;
        Ok(())
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// What multiplies the half spread at `slot`
    /// (`docs/execution_design.md`, section 4).
    ///
    /// - From a scheduled release until the update for it lands, the release
    ///   widening: [`RELEASE_PEAK`] at the release, easing to one at the end
    ///   of the window.
    /// - Once the price is older than `stale_after_slots`, its age in refresh
    ///   intervals.
    ///
    /// The larger of the two applies: both say the same thing, that the price
    /// may be out of date.
    pub fn widening(&self, slot: u64) -> Widening {
        let mut out = Widening::NONE;
        let window = self.release_window_slots;
        if window > 0 && slot >= self.release_slot && self.updated_slot < self.release_slot {
            let since = slot - self.release_slot;
            if since < window {
                out.numerator = RELEASE_PEAK * window - (RELEASE_PEAK - 1) * since;
                out.denominator = window;
            }
        }
        let refresh = self.stale_after_slots;
        let age = slot.saturating_sub(self.updated_slot);
        if refresh > 0 && age > refresh {
            // age / refresh against numerator / denominator
            if age as u128 * out.denominator as u128 > out.numerator as u128 * refresh as u128 {
                out.numerator = age;
                out.denominator = refresh;
            }
            out.refuse_adding = age / refresh >= STALE_REFUSE_MULTIPLE;
        }
        out
    }

    /// The slot accumulators as a trade at `slot` sees them: reset when the
    /// slot has changed.
    fn accumulators(&self, slot: u64) -> (i64, i64) {
        if slot == self.slot {
            (self.slot_flow, self.slot_exposure)
        } else {
            (0, 0)
        }
    }

    /// Price an order at `slot` without changing anything.
    pub fn quote(&self, slot: u64, order: &Order) -> Result<Filled, Error> {
        if order.lots <= 0
            || order.lots > MAX_LOTS
            || order.position.unsigned_abs() > (MAX_LOTS * 1_000) as u64
        {
            return Err(Error::BadSize);
        }
        if self.sequence == 0 {
            return Err(Error::NotPublished);
        }
        if order
            .expected_sequence
            .is_some_and(|expected| expected != self.sequence)
        {
            return Err(Error::WrongSequence);
        }
        // A market with a cap is priced only while its fair value is inside its collar. The
        // curve then meets the cap only where the house is short and the floor only where it
        // is long, which is what `held` rests on.
        if !self.settings.holds(self.fair) {
            return Err(Error::BadEntry);
        }
        let side = order.side.sign();
        let (slot_flow, slot_exposure) = self.accumulators(slot);
        let widening = self.widening(slot);
        let settings = &self.settings;

        // how much of the trade the limits allow
        let reducing = order.lots.min(side * self.inventory).max(0);
        let room = if self.paused || widening.refuse_adding {
            0
        } else {
            (settings.slot_cap - slot_exposure)
                .min(settings.max_inventory - (-side * self.inventory).max(0))
                .max(0)
        };
        let allowed = order.lots.min(reducing + room);
        if allowed <= 0 {
            return Err(Error::Refused);
        }

        let start = self.inventory;
        let end = start - side * allowed;
        let mid = self.held(start, end)?;

        // the surge: flow already in the slot, plus half of this trade, pushing the same
        // way. Sizes are doubled so the half stays a whole number.
        let adds = exposure_added(start, side * allowed) > 0;
        let cap2 = 2 * settings.slot_cap as i128;
        let same_way2 = 2 * (side * slot_flow).max(0) as i128 + allowed as i128;
        let base = cap2 * cap2 * (RATIO_ONE as i128);
        let surged = if adds {
            base + (settings.surge as i128) * same_way2 * same_way2
        } else {
            base
        };
        // half spread * widening * (1 + surge * (same way / cap)^2)
        let spread = div_nearest(
            mul(
                mul(self.half_spread as i128, widening.numerator as i128)?,
                surged,
            )?,
            mul(widening.denominator as i128, base)?,
        )?;

        // to a millionth, against the trader
        let step = (CURVE_ONE / PRICE_ONE) as i128;
        let exact = mid + (side as i128) * spread;
        let mut price = match order.side {
            Side::Buy => exact.div_euclid(step) + i128::from(exact.rem_euclid(step) != 0),
            Side::Sell => exact.div_euclid(step),
        };
        // No fill is below the floor. A sale meets it when the half spread would carry its
        // price lower. A buy is above it already, since the curve is held at the floor, and
        // is held to it here all the same, whatever the arithmetic above has done.
        if let Some(floor) = settings.floor {
            price = price.max(floor as i128);
        }
        // No fill is above the cap, by the same rule in a mirror: a buy meets it when the half
        // spread would carry its price higher, and a sale is below it already.
        if let Some(cap) = settings.cap {
            price = price.min(cap as i128);
        }
        if price.abs() > 2 * MAX_PRICE as i128 {
            return Err(Error::Overflow);
        }
        let price = price as i64;
        match (order.side, order.limit_price) {
            (Side::Buy, Some(limit)) if price > limit => return Err(Error::LimitPrice),
            (Side::Sell, Some(limit)) if price < limit => return Err(Error::LimitPrice),
            _ => {}
        }
        Ok(Filled {
            lots: allowed,
            refused: order.lots - allowed,
            price,
            sequence: self.sequence,
            widening: widening.ratio(),
            position: order.position + side * allowed,
        })
    }

    /// The mean of the reservation price as inventory moves from `start` to `end`, which are
    /// not the same, in the curve's units:
    ///   fair - slope * (area(end) - area(start)) / (end - start)
    /// with area(x) = x^2 / 2 + |x|^3 / (3 c), sizes in lots. In thousandths of a lot
    /// (S, E, C) the fraction is
    ///   (3 C (E^2 - S^2) + 2 (|E|^3 - |S|^3)) / (6 C 1000 (E - S)).
    fn mean(&self, start: i64, end: i64) -> Result<i128, Error> {
        let convex = self.settings.convex_inventory as i128;
        let squares = (end as i128) * (end as i128) - (start as i128) * (start as i128);
        let cubes = cube(end)? - cube(start)?;
        let numerator = mul(3 * convex, squares)? + 2 * cubes;
        let denominator = 6 * convex * (LOT_ONE as i128) * ((end - start) as i128);
        let shade = div_nearest(mul(self.slope as i128, numerator)?, denominator)?;
        Ok((self.fair as i128) * ((CURVE_ONE / PRICE_ONE) as i128) - shade)
    }

    /// [`Market::mean`] for a curve held at `floor`: the mean of the reservation price where
    /// it is above the floor and of the floor where it is not. From the low end of the
    /// stretch, L, to the last thousandth of a lot at which the curve is above the floor, M,
    /// it is the curve, and from there to the high end, H, the floor:
    ///   (fair (M - L) + floor (H - M) - slope (area(M) - area(L)) + sliver) / (H - L).
    /// The curve meets the floor between M and the next thousandth, and the sliver is what
    /// it holds above the floor on the way: a triangle, with the curve taken as a straight
    /// line across that one thousandth. Where the curve stays above the floor this is
    /// [`Market::mean`] to the last digit.
    fn mean_above(&self, floor: i64, start: i64, end: i64) -> Result<i128, Error> {
        let step = (CURVE_ONE / PRICE_ONE) as i128;
        let convex = self.settings.convex_inventory as i128;
        let (low, high) = (start.min(end), start.max(end));
        let (fair, floor) = (self.fair as i128 * step, floor as i128 * step);
        let room = mul(fair - floor, convex * LOT_ONE as i128)?;
        let meets = held_until(self.slope, convex, room, low, high)?;
        if meets == high {
            return self.mean(start, end);
        }
        // how far above the floor the curve is at M, and how far below it one thousandth on
        let over = over_floor(self.slope, convex, room, meets)?;
        if over < 0 {
            return Ok(floor);
        }
        let under = over_floor(self.slope, convex, room, meets + 1)?
            .checked_neg()
            .ok_or(Error::Overflow)?;
        let scale = 6 * convex * LOT_ONE as i128;
        // The triangle is over^2 / (2 (over + under)) in the units of `over`, which are
        // `scale / 6` to one of `total`'s. A triangle too large to square is left out: the
        // curve is then held a little lower across that one thousandth, for every fill alike.
        let tripled = over
            .checked_mul(over)
            .and_then(|square| square.checked_mul(3));
        let fall = over.checked_add(under).filter(|fall| *fall > 0);
        let sliver = match (tripled, fall) {
            (Some(tripled), Some(fall)) => div_nearest(tripled, fall).unwrap_or(0),
            _ => 0,
        };
        let squares = (meets as i128) * (meets as i128) - (low as i128) * (low as i128);
        let cubes = cube(meets)? - cube(low)?;
        let area = mul(3 * convex, squares)?
            .checked_add(mul(2, cubes)?)
            .ok_or(Error::Overflow)?;
        let level = mul(fair, (meets - low) as i128)?
            .checked_add(mul(floor, (high - meets) as i128)?)
            .ok_or(Error::Overflow)?;
        let total = mul(level, scale)?
            .checked_sub(mul(self.slope as i128, area)?)
            .and_then(|total| total.checked_add(sliver))
            .ok_or(Error::Overflow)?;
        div_nearest(total, mul(scale, (high - low) as i128)?)
    }

    /// [`Market::mean`] for a curve held at `cap`: the mean of the reservation price where it
    /// is below the cap and of the cap where it is not. It is the floor's rule in a mirror.
    /// Turn the inventory and every price over, and a curve held at a cap is the same curve
    /// held at a floor of minus the cap (`proofs/cap.smt2`). So this prices the mirrored
    /// stretch of the mirrored market with [`Market::mean_above`] and turns the answer back
    /// over: no search, sliver or rounding of its own.
    fn mean_below(&self, cap: i64, start: i64, end: i64) -> Result<i128, Error> {
        let over = |value: i64| value.checked_neg().ok_or(Error::Overflow);
        let mirror = Market {
            fair: over(self.fair)?,
            ..*self
        };
        mirror
            .mean_above(over(cap)?, over(start)?, over(end)?)?
            .checked_neg()
            .ok_or(Error::Overflow)
    }

    /// How far the curve is above `bound` at inventory `x`, times `c * 1000`, and below
    /// nothing where the curve is below the bound: [`over_floor`] against a floor or a cap.
    fn over(&self, bound: i64, x: i64) -> Result<i128, Error> {
        let step = (CURVE_ONE / PRICE_ONE) as i128;
        let convex = self.settings.convex_inventory as i128;
        let room = mul(
            (self.fair as i128 - bound as i128) * step,
            convex * LOT_ONE as i128,
        )?;
        over_floor(self.slope, convex, room, x)
    }

    /// The mean of the reservation price as inventory moves from `start` to `end`, which are
    /// not the same, with the curve held inside the market's floor and its cap.
    ///
    /// A market with no cap is priced exactly as it was before there were caps: by
    /// [`Market::mean`], or by [`Market::mean_above`] if it has a floor.
    ///
    /// A market with both has its fair value inside the collar ([`Settings::holds`]), so its
    /// curve is above the cap only where the house is short and below the floor only where it
    /// is long (`proofs/cap.smt2`). The curve only falls as the inventory rises, so it meets
    /// the cap on a stretch exactly when it is above the cap at the stretch's low end, and
    /// the floor exactly when it is below the floor at the high end. A stretch that meets one
    /// of the two is priced against that one alone, and one that meets neither by
    /// [`Market::mean`], through [`Market::mean_above`]. A stretch that meets both crosses
    /// zero inventory, where the curve is the fair value: it is priced in two parts, split
    /// there, and the mean is the two parts' means weighted by their lengths.
    fn held(&self, start: i64, end: i64) -> Result<i128, Error> {
        let (floor, cap) = match (self.settings.floor, self.settings.cap) {
            (None, None) => return self.mean(start, end),
            (Some(floor), None) => return self.mean_above(floor, start, end),
            (None, Some(cap)) => return self.mean_below(cap, start, end),
            (Some(floor), Some(cap)) => (floor, cap),
        };
        let (low, high) = (start.min(end), start.max(end));
        if self.over(cap, low)? <= 0 {
            return self.mean_above(floor, start, end);
        }
        if self.over(floor, high)? >= 0 {
            return self.mean_below(cap, start, end);
        }
        if low >= 0 || high <= 0 {
            // above the cap while long, or below the floor while short: the fair value is
            // outside the collar, which `quote` has refused already
            return Err(Error::BadEntry);
        }
        let short = self.mean_below(cap, low, 0)?;
        let long = self.mean_above(floor, 0, high)?;
        let total = mul(short, -(low as i128))?
            .checked_add(mul(long, high as i128)?)
            .ok_or(Error::Overflow)?;
        // a weighted mean lies between its two parts, and is held there whatever the
        // arithmetic above has done
        Ok(div_nearest(total, high as i128 - low as i128)?
            .max(short.min(long))
            .min(short.max(long)))
    }

    /// Fill an order at `slot`: price it as [`Market::quote`] does and move the
    /// inventory, the slot accumulators and the open interest.
    pub fn trade(&mut self, slot: u64, order: &Order) -> Result<Filled, Error> {
        let filled = self.quote(slot, order)?;
        let signed = order.side.sign() * filled.lots;
        let (slot_flow, slot_exposure) = self.accumulators(slot);
        self.slot = slot;
        self.slot_flow = slot_flow + signed;
        self.slot_exposure = slot_exposure + exposure_added(self.inventory, signed);
        self.inventory -= signed;
        self.open_long += filled.position.max(0) - order.position.max(0);
        self.open_short += (-filled.position).max(0) - (-order.position).max(0);
        Ok(filled)
    }

    /// The quote at zero size: the reservation price at the house's inventory,
    /// less and plus the half spread as it is widened at `slot`. A side the
    /// house will not add to is `None`.
    pub fn touch(&self, slot: u64) -> Result<(Option<i64>, Option<i64>), Error> {
        if self.sequence == 0 {
            return Err(Error::NotPublished);
        }
        if !self.settings.holds(self.fair) {
            return Err(Error::BadEntry);
        }
        let widening = self.widening(slot);
        let step = (CURVE_ONE / PRICE_ONE) as i128;
        let (inventory, convex) = (
            self.inventory as i128,
            self.settings.convex_inventory as i128,
        );
        // slope * x * (1 + |x| / c), sizes in thousandths
        let shade = div_nearest(
            mul(
                mul(self.slope as i128, inventory)?,
                convex + inventory.abs(),
            )?,
            convex * LOT_ONE as i128,
        )?;
        // a curve with a floor is held at it, and one with a cap at that
        let mid = ((self.fair as i128) * step - shade)
            .max(
                self.settings
                    .floor
                    .map_or(i128::MIN, |floor| floor as i128 * step),
            )
            .min(
                self.settings
                    .cap
                    .map_or(i128::MAX, |cap| cap as i128 * step),
            );
        let spread = div_nearest(
            mul(self.half_spread as i128, widening.numerator as i128)?,
            widening.denominator as i128,
        )?;
        let closed = self.paused || widening.refuse_adding;
        let limit = self.settings.max_inventory;
        // the house buys at the bid, which adds to a long position
        let bid = if self.inventory >= limit || (closed && self.inventory >= 0) {
            None
        } else {
            let price = (mid - spread).div_euclid(step);
            Some(
                self.settings
                    .floor
                    .map_or(price, |floor| price.max(floor as i128)) as i64,
            )
        };
        let ask = if self.inventory <= -limit || (closed && self.inventory <= 0) {
            None
        } else {
            let exact = mid + spread;
            let price = exact.div_euclid(step) + i128::from(exact.rem_euclid(step) != 0);
            Some(
                self.settings
                    .cap
                    .map_or(price, |cap| price.min(cap as i128)) as i64,
            )
        };
        Ok((bid, ask))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_to_the_nearest_answers_or_refuses() {
        // ties away from zero, whatever the two signs
        assert_eq!(div_nearest(7, 2), Ok(4));
        assert_eq!(div_nearest(-7, 2), Ok(-4));
        assert_eq!(div_nearest(7, -2), Ok(-4));
        assert_eq!(div_nearest(-7, -2), Ok(4));
        assert_eq!(div_nearest(6, 4), Ok(2));
        assert_eq!(div_nearest(5, 4), Ok(1));
        assert_eq!(div_nearest(0, -3), Ok(0));
        // At the ends of the range it refuses. It once added half the divisor unchecked, and
        // wrapped (docs/formal_verification.md).
        assert_eq!(div_nearest(i128::MAX, 1), Ok(i128::MAX));
        assert_eq!(div_nearest(i128::MAX, 2), Err(Error::Overflow));
        assert_eq!(div_nearest(i128::MIN, 1), Err(Error::Overflow));
        assert_eq!(div_nearest(1, i128::MIN), Err(Error::Overflow));
    }
}
