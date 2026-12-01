//! What a trade pays as a function of its size. A port of `wat/impact.py`.
//!
//! The price is a convex curve in the house's inventory, and a trade pays the
//! average of the curve along the stretch of inventory it moves the house
//! through. Flow the same way in one slot pays a surge, and the house takes a
//! capped amount of new exposure per slot.
//!
//! Two layers:
//!
//! - [`half_spread`] and [`inventory_slope`] turn how far a market's fair value
//!   moves in a day into the quote's two numbers. They need a logarithm, a
//!   power and a square root, so they stay off chain.
//! - [`fill_on_curve`] prices a trade from those two numbers with add, multiply
//!   and divide alone. That is the part the program runs.
//!
//! [`fill`] does both, as `wat.impact.fill` does. The tests check this crate
//! against trades priced by the Python implementation (`fill_cases.json`).
//!
//! A market whose index cannot go below a floor holds the curve at that floor
//! ([`Limits::floor`]): the house never values a lot at less than the index can
//! ever be worth, however long it is. Without that the shade carried the curve
//! below the floor, and a trader could sell to the house at the floor and buy
//! back below it (`docs/formal_verification.md`, section 2.1).
//!
//! A market whose index cannot pass a cap holds the curve at that cap as well
//! ([`Limits::cap`]), by the same rule in a mirror: turn the inventory and every
//! price over, and a curve held at a cap is the same curve held at a floor of
//! minus the cap. No weather market has a cap. A market with one is priced only
//! while its fair value is inside the collar (`docs/zkpi_program.md`, part A).
//!
//! Sizes are in lots, signed from the trader's side: a buy is positive. The
//! house's inventory is signed from the house's side, so a buy lowers it.
//!
//! The logarithm and the power come from the `libm` crate, not the platform's
//! C library, so the same input gives the same bits on every machine.

use serde::{Deserialize, Serialize};

/// The house quoting settings, in units of one daily move of fair value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quoting {
    pub risk_aversion: f64,
    pub fill_decay: f64,
    pub arrival: f64,
    pub min_half_spread_moves: f64,
    pub max_inventory: f64,
    pub convex_inventory: f64,
    pub slot_cap: f64,
    pub surge: f64,
}

impl Quoting {
    /// The limits a trade is priced under, without the settings the curve's
    /// two numbers already hold.
    pub fn limits(&self) -> Limits {
        Limits {
            max_inventory: self.max_inventory,
            convex_inventory: self.convex_inventory,
            slot_cap: self.slot_cap,
            surge: self.surge,
            floor: None,
            cap: None,
        }
    }
}

/// The fill rule's settings once the half spread and slope are known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// The house stops adding to a position beyond this many lots.
    pub max_inventory: f64,
    /// Lots of inventory at which the shade has doubled.
    pub convex_inventory: f64,
    /// Most lots of new exposure the house takes in one slot.
    pub slot_cap: f64,
    /// Surge charge, in half spreads, when the slot's flow is at the cap.
    pub surge: f64,
    /// The least the market's index can be: zero for wind, sunlight, rain and
    /// degree days, nothing for temperature. The curve is held at it.
    pub floor: Option<f64>,
    /// The most the market's index can be, for an index held inside a collar:
    /// nothing for every weather market. The curve is held at it.
    pub cap: Option<f64>,
}

impl Limits {
    /// These limits for a market whose index cannot go below `floor`.
    pub fn with_floor(self, floor: Option<f64>) -> Limits {
        Limits { floor, ..self }
    }

    /// These limits for a market whose index stays inside a collar.
    pub fn with_collar(self, floor: Option<f64>, cap: Option<f64>) -> Limits {
        Limits { floor, cap, ..self }
    }

    /// Whether a market with these limits may be priced at `fair`. One with a
    /// cap is priced only inside its collar. One with no cap is priced at any
    /// fair value.
    pub fn holds(&self, fair: f64) -> bool {
        match self.cap {
            None => true,
            Some(cap) => fair <= cap && !self.floor.is_some_and(|floor| fair < floor),
        }
    }
}

/// The result of pricing one trade.
#[derive(Debug, Clone, PartialEq)]
pub struct Fill {
    /// Lots filled, signed from the trader's side. Zero if nothing filled.
    pub size: f64,
    /// Average price per lot. Absent if nothing filled.
    pub price: Option<f64>,
    /// Lots asked for and not filled, unsigned.
    pub refused: f64,
}

/// How far one lot of inventory moves the house's reservation price.
pub fn inventory_slope(daily_move: f64, quoting: &Quoting) -> f64 {
    let ratio = quoting.risk_aversion / quoting.fill_decay;
    let growth = libm::pow(1.0 + ratio, 1.0 + 1.0 / ratio);
    daily_move
        * (quoting.risk_aversion / (2.0 * quoting.fill_decay * quoting.arrival) * growth).sqrt()
}

/// The half spread at zero inventory, for a market whose fair value moves
/// `daily_move` a day. `widening` multiplies it before the minimum is applied,
/// as `wat.quoting.make_quote` does, and must be at least 1.
pub fn half_spread_widened(daily_move: f64, quoting: &Quoting, widening: f64) -> f64 {
    let ratio = quoting.risk_aversion / quoting.fill_decay;
    let base = daily_move * libm::log1p(ratio) / quoting.risk_aversion;
    ((base + inventory_slope(daily_move, quoting) / 2.0) * widening)
        .max(quoting.min_half_spread_moves * daily_move)
}

/// The half spread at zero inventory, with no widening.
pub fn half_spread(daily_move: f64, quoting: &Quoting) -> f64 {
    half_spread_widened(daily_move, quoting, 1.0)
}

/// The integral of x * (1 + |x| / c) from 0 to x.
fn area(x: f64, convex_inventory: f64) -> f64 {
    x * x / 2.0 + x.abs().powi(3) / (3.0 * convex_inventory)
}

/// The price at which the house is indifferent to one more lot either way.
pub fn reservation(fair: f64, slope: f64, inventory: f64, convex_inventory: f64) -> f64 {
    fair - slope * inventory * (1.0 + inventory.abs() / convex_inventory)
}

/// The mean of the reservation price as inventory moves from `start` to `end`.
pub fn average_reservation(
    fair: f64,
    slope: f64,
    start: f64,
    end: f64,
    convex_inventory: f64,
) -> f64 {
    if start == end {
        return reservation(fair, slope, start, convex_inventory);
    }
    fair - slope * (area(end, convex_inventory) - area(start, convex_inventory)) / (end - start)
}

/// The house's inventory at which the curve meets `floor`. Longer than this,
/// the curve is held at the floor.
pub fn floor_crossing(fair: f64, slope: f64, floor: f64, convex_inventory: f64) -> f64 {
    let room = fair - floor;
    if slope <= 0.0 {
        return if room >= 0.0 {
            f64::INFINITY
        } else {
            f64::NEG_INFINITY
        };
    }
    let c = convex_inventory;
    let size = ((c * c + 4.0 * room.abs() * c / slope).sqrt() - c) / 2.0;
    if room >= 0.0 { size } else { -size }
}

/// [`average_reservation`] for a curve held at `floor`: the mean, as inventory
/// moves from `start` to `end`, of the reservation price where it is above the
/// floor and of the floor where it is not. With no floor, and where the curve
/// stays above it, this is [`average_reservation`] to the bit.
pub fn average_reservation_above(
    fair: f64,
    slope: f64,
    start: f64,
    end: f64,
    convex_inventory: f64,
    floor: Option<f64>,
) -> f64 {
    let Some(floor) = floor else {
        return average_reservation(fair, slope, start, end, convex_inventory);
    };
    if start == end {
        return reservation(fair, slope, start, convex_inventory).max(floor);
    }
    let (low, high) = (start.min(end), start.max(end));
    let meets = floor_crossing(fair, slope, floor, convex_inventory);
    if meets >= high {
        return average_reservation(fair, slope, start, end, convex_inventory);
    }
    // the curve from the low end to where it meets the floor, and the floor from there on
    let meets = meets.max(low);
    let above = fair * (meets - low)
        - slope * (area(meets, convex_inventory) - area(low, convex_inventory));
    (above + floor * (high - meets)) / (high - low)
}

/// [`average_reservation_above`] for a curve held at a cap as well: the mean,
/// as inventory moves from `start` to `end`, of the reservation price held at
/// or above `floor` and at or below `cap`. The fair value is inside the collar,
/// so the curve can meet the cap only where the house is short and the floor
/// only where it is long. With no cap this is [`average_reservation_above`] to
/// the bit.
///
/// The cap is the floor in a mirror: the mean against a cap is the mean of the
/// mirrored market (inventory and prices turned over) against a floor of minus
/// the cap, turned back over.
pub fn average_reservation_held(
    fair: f64,
    slope: f64,
    start: f64,
    end: f64,
    convex_inventory: f64,
    floor: Option<f64>,
    cap: Option<f64>,
) -> f64 {
    let Some(cap) = cap else {
        return average_reservation_above(fair, slope, start, end, convex_inventory, floor);
    };
    let below = |start: f64, end: f64| {
        -average_reservation_above(-fair, slope, -start, -end, convex_inventory, Some(-cap))
    };
    if start == end {
        let price = reservation(fair, slope, start, convex_inventory).min(cap);
        return floor.map_or(price, |floor| price.max(floor));
    }
    let (low, high) = (start.min(end), start.max(end));
    if floor.is_none() || high <= 0.0 {
        return below(start, end);
    }
    if low >= 0.0 {
        return average_reservation_above(fair, slope, start, end, convex_inventory, floor);
    }
    // the stretch crosses zero inventory, where the curve is the fair value: the short
    // part can meet only the cap and the long part only the floor
    let short = below(low, 0.0);
    let long = average_reservation_above(fair, slope, 0.0, high, convex_inventory, floor);
    (short * -low + long * high) / (high - low)
}

/// Lots of new exposure a trade of `size` gives the house: how far it carries
/// the house's inventory away from zero.
pub fn exposure_added(inventory: f64, size: f64) -> f64 {
    ((inventory - size).abs() - inventory.abs()).max(0.0)
}

/// Price a trade of `size` lots from the curve's two numbers.
///
/// `half_spread` and `slope` are what the house published for this market and
/// tenor. `slot_flow` is the net lots traders have already bought (positive) or
/// sold in this slot, and `slot_exposure` the new exposure the house has
/// already taken in it. A trade past the slot cap or the inventory limit is
/// filled up to the limit and the rest is refused. A market with a cap fills
/// nothing while its fair value is outside the collar.
#[allow(clippy::too_many_arguments)]
pub fn fill_on_curve(
    fair: f64,
    half_spread: f64,
    slope: f64,
    inventory: f64,
    size: f64,
    limits: &Limits,
    slot_flow: f64,
    slot_exposure: f64,
) -> Fill {
    if size == 0.0 {
        return Fill {
            size: 0.0,
            price: None,
            refused: 0.0,
        };
    }
    let side = if size > 0.0 { 1.0 } else { -1.0 };
    let asked = size.abs();

    // how much of the trade the limits allow
    let reducing = asked.min(side * inventory).max(0.0);
    let room = (limits.slot_cap - slot_exposure)
        .min(limits.max_inventory - (-side * inventory).max(0.0))
        .max(0.0);
    let allowed = asked.min(reducing + room);
    if allowed <= 0.0 || !limits.holds(fair) {
        return Fill {
            size: 0.0,
            price: None,
            refused: asked,
        };
    }

    let end = inventory - side * allowed;
    let mid = average_reservation_held(
        fair,
        slope,
        inventory,
        end,
        limits.convex_inventory,
        limits.floor,
        limits.cap,
    );
    // the surge: flow already in the slot, plus half of this trade, pushing the same way
    let same_way = (side * slot_flow).max(0.0) + allowed / 2.0;
    let surge = if exposure_added(inventory, side * allowed) > 0.0 {
        limits.surge * (same_way / limits.slot_cap).powi(2)
    } else {
        0.0
    };
    let mut price = mid + side * half_spread * (1.0 + surge);
    if let (Some(floor), true) = (limits.floor, side < 0.0) {
        // a sale is never priced below the floor, once the half spread is off
        price = price.max(floor);
    }
    if let (Some(cap), true) = (limits.cap, side > 0.0) {
        // a buy is never priced above the cap, once the half spread is on
        price = price.min(cap);
    }
    Fill {
        size: side * allowed,
        price: Some(price),
        refused: asked - allowed,
    }
}

/// Price a trade of `size` lots against a house holding `inventory`, for a
/// market whose fair value moves `daily_move` a day.
pub fn fill(
    fair: f64,
    daily_move: f64,
    inventory: f64,
    size: f64,
    quoting: &Quoting,
    slot_flow: f64,
    slot_exposure: f64,
) -> Fill {
    fill_widened(
        fair,
        daily_move,
        inventory,
        size,
        quoting,
        slot_flow,
        slot_exposure,
        1.0,
    )
}

/// [`fill`] with the half spread widened, for a stale fair value or the
/// minutes after a forecast release.
#[allow(clippy::too_many_arguments)]
pub fn fill_widened(
    fair: f64,
    daily_move: f64,
    inventory: f64,
    size: f64,
    quoting: &Quoting,
    slot_flow: f64,
    slot_exposure: f64,
    widening: f64,
) -> Fill {
    fill_on_curve(
        fair,
        half_spread_widened(daily_move, quoting, widening),
        inventory_slope(daily_move, quoting),
        inventory,
        size,
        &quoting.limits(),
        slot_flow,
        slot_exposure,
    )
}

/// `fill` for a trader's view of a market against a flat slot, with the curve
/// held at the market's floor: no fill is priced below it.
pub fn fill_with_floor(
    fair: f64,
    daily_move: f64,
    inventory: f64,
    size: f64,
    quoting: &Quoting,
    floor: Option<f64>,
) -> Fill {
    fill_on_curve(
        fair,
        half_spread(daily_move, quoting),
        inventory_slope(daily_move, quoting),
        inventory,
        size,
        &quoting.limits().with_floor(floor),
        0.0,
        0.0,
    )
}

/// [`fill_with_floor`] for a market whose index stays inside a collar: no fill
/// is priced below the floor or above the cap.
pub fn fill_with_collar(
    fair: f64,
    daily_move: f64,
    inventory: f64,
    size: f64,
    quoting: &Quoting,
    floor: Option<f64>,
    cap: Option<f64>,
) -> Fill {
    fill_on_curve(
        fair,
        half_spread(daily_move, quoting),
        inventory_slope(daily_move, quoting),
        inventory,
        size,
        &quoting.limits().with_collar(floor, cap),
        0.0,
        0.0,
    )
}
