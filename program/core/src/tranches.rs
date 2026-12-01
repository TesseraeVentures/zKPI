//! The rules of a tranche fund on the house vault (`docs/tranches.md`), in whole numbers.
//!
//! A fund holds shares of a maker's vault, some test USDC of its own, and the other collateral
//! its investors paid in. Its investors hold units of one of two tranches:
//!
//! - **Senior** is paid first. Its claim is what its investors paid in, grown by a coupon at a
//!   fixed yearly rate, simple interest. It is worth that claim while the fund is worth at least
//!   that, and the whole fund when it is worth less.
//! - **Junior** is what is left: the fund less the senior claim, never below nothing. So a loss
//!   falls on the junior tranche until it is gone, and only then on the senior, and a gain
//!   above the coupon is the junior's. While no one holds junior units the senior tranche
//!   holds the whole fund, so no value waits in a tranche no one holds for its first buyer.
//!
//! Collateral other than USDC counts at its value less a haircut. The demo's two simulated
//! tokens have a value that grows from where it started at a stated yearly rate, simple
//! interest, computed from the cluster's clock: no feed and no fund stands behind them.
//!
//! Units are bought and sold at the tranche's value per unit, rounded against whoever is
//! dealing, so no deal moves value from the other holders to them. A tranche with no units
//! sells its first at one raw USDC each.

use crate::collateral::Error;

/// A rate or a haircut in hundredths of a percent.
pub const BPS: i64 = 10_000;
pub const YEAR_SECS: i64 = 365 * 86_400;
/// The largest haircut a listing may have: a collateral is never worth nothing by its terms.
pub const MAX_HAIRCUT_BPS: i64 = 9_000;
/// The largest yearly rate of a coupon or a simulated collateral's growth.
pub const MAX_RATE_BPS: i64 = 5_000;

fn mul(a: i128, b: i128) -> Result<i128, Error> {
    a.checked_mul(b).ok_or(Error::Overflow)
}

fn floor(a: i128, b: i128) -> i128 {
    a.div_euclid(b)
}

fn ceil(a: i128, b: i128) -> i128 {
    -(-a).div_euclid(b)
}

fn amount(value: i128) -> Result<i64, Error> {
    i64::try_from(value).map_err(|_| Error::Overflow)
}

/// `value` grown at `rate_bps` a year, simple interest, from `since` to `now`, rounded down.
/// A time before `since` grows it by nothing.
pub fn grown(value: i64, rate_bps: i64, since: i64, now: i64) -> Result<i64, Error> {
    if value < 0 || !(0..=MAX_RATE_BPS).contains(&rate_bps) {
        return Err(Error::BadTerms);
    }
    // in 128 bits: two moments as far apart as 64 bits allow must not wrap
    // (`proofs::the_time_between_two_moments_never_overflows`)
    let elapsed = (now as i128 - since as i128).max(0);
    let interest = floor(
        mul(mul(value as i128, rate_bps as i128)?, elapsed)?,
        BPS as i128 * YEAR_SECS as i128,
    );
    amount(value as i128 + interest)
}

/// What `held` raw units of a collateral with `decimals` decimals count for, in raw USDC:
/// their value at `price` (raw USDC a whole token) less the haircut, rounded down.
pub fn counted(held: i64, decimals: u8, price: i64, haircut_bps: i64) -> Result<i64, Error> {
    if held < 0 || price < 0 || decimals > 18 || !(0..=MAX_HAIRCUT_BPS).contains(&haircut_bps) {
        return Err(Error::BadTerms);
    }
    let whole = 10i128.pow(u32::from(decimals));
    amount(floor(
        mul(
            mul(held as i128, price as i128)?,
            (BPS - haircut_bps) as i128,
        )?,
        mul(whole, BPS as i128)?,
    ))
}

/// The two tranches' worth out of the fund's: the senior first, up to its claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Split {
    pub senior: i64,
    pub junior: i64,
}

pub fn split(fund: i64, senior_claim: i64, junior_units: i64) -> Result<Split, Error> {
    if senior_claim < 0 || junior_units < 0 {
        return Err(Error::BadSize);
    }
    let fund = fund.max(0);
    let senior = if junior_units == 0 {
        fund
    } else {
        fund.min(senior_claim)
    };
    Ok(Split {
        senior,
        junior: fund - senior,
    })
}

/// The units `paid` raw USDC buys of a tranche worth `worth` with `units` in issue, rounded
/// down. A tranche with no units is worth nothing by `split`, and sells them at one raw USDC
/// each; one with no units that is worth something is refused, since its first buyer would
/// take what it holds. One with units and worth nothing sells none.
pub fn units_bought(paid: i64, worth: i64, units: i64) -> Result<i64, Error> {
    if paid <= 0 || units < 0 || worth < 0 {
        return Err(Error::BadSize);
    }
    if units == 0 {
        if worth != 0 {
            return Err(Error::BadTerms);
        }
        return Ok(paid);
    }
    if worth == 0 {
        return Err(Error::VaultEmpty);
    }
    let bought = amount(floor(mul(paid as i128, units as i128)?, worth as i128))?;
    if bought == 0 {
        return Err(Error::TooSmall);
    }
    Ok(bought)
}

/// What `sold` units of a tranche worth `worth` with `units` in issue pay, rounded down.
pub fn units_paid(sold: i64, worth: i64, units: i64) -> Result<i64, Error> {
    if sold <= 0 || sold > units || worth < 0 {
        return Err(Error::BadSize);
    }
    amount(floor(mul(sold as i128, worth as i128)?, units as i128))
}

/// The senior claim after a deal: grown to `now` from where it was last set, then raised by
/// what a buyer paid or lowered by the share of it the sold units held, rounded up so the
/// holders who stay never lose to the one who leaves.
pub fn senior_claim_after(
    claim: i64,
    coupon_bps: i64,
    since: i64,
    now: i64,
    paid_in: i64,
    sold: i64,
    units: i64,
) -> Result<i64, Error> {
    let grown_claim = grown(claim, coupon_bps, since, now)?;
    if sold > 0 {
        if sold > units || units <= 0 {
            return Err(Error::BadSize);
        }
        let left = units - sold;
        return amount(ceil(mul(grown_claim as i128, left as i128)?, units as i128));
    }
    amount(grown_claim as i128 + paid_in.max(0) as i128)
}

#[cfg(test)]
mod tests {
    use super::*;

    const USDC: i64 = 1_000_000;

    #[test]
    fn a_claim_grows_by_simple_interest_and_not_before_it_starts() {
        assert_eq!(grown(100 * USDC, 500, 0, YEAR_SECS).unwrap(), 105 * USDC);
        assert_eq!(
            grown(100 * USDC, 500, 0, YEAR_SECS / 2).unwrap(),
            102_500_000
        );
        assert_eq!(grown(100 * USDC, 500, 10, 5).unwrap(), 100 * USDC);
        assert!(grown(1, MAX_RATE_BPS + 1, 0, 1).is_err());
        // two moments as far apart as 64 bits allow: counted or refused, never wrapped. Kani
        // found the subtraction that wrapped here (docs/formal_verification.md)
        assert_eq!(grown(0, 0, i64::MIN, i64::MAX), Ok(0));
        assert_eq!(
            grown(100 * USDC, 500, i64::MAX, i64::MIN).unwrap(),
            100 * USDC
        );
        assert_eq!(
            grown(i64::MAX, MAX_RATE_BPS, i64::MIN, i64::MAX),
            Err(Error::Overflow)
        );
    }

    #[test]
    fn collateral_counts_at_its_value_less_its_haircut() {
        // 10 tokens of six decimals at 1.02 USDC each, 2% off: 9.996 USDC
        assert_eq!(counted(10 * USDC, 6, 1_020_000, 200).unwrap(), 9_996_000);
        // a token of nine decimals
        assert_eq!(
            counted(2_000_000_000, 9, 150 * USDC, 2_000).unwrap(),
            240 * USDC
        );
        assert!(counted(1, 6, 1, MAX_HAIRCUT_BPS + 1).is_err());
        assert!(counted(-1, 6, 1, 0).is_err());
    }

    #[test]
    fn a_loss_falls_on_the_junior_tranche_first() {
        assert_eq!(
            split(150, 100, 10).unwrap(),
            Split {
                senior: 100,
                junior: 50
            }
        );
        assert_eq!(
            split(80, 100, 10).unwrap(),
            Split {
                senior: 80,
                junior: 0
            }
        );
        assert_eq!(
            split(-5, 100, 10).unwrap(),
            Split {
                senior: 0,
                junior: 0
            }
        );
        assert_eq!(
            split(100, 0, 10).unwrap(),
            Split {
                senior: 0,
                junior: 100
            }
        );
        // with no junior holder the senior holds it all, gains above its claim included
        assert_eq!(
            split(150, 100, 0).unwrap(),
            Split {
                senior: 150,
                junior: 0
            }
        );
    }

    #[test]
    fn units_are_dealt_at_the_tranche_value_rounded_against_the_dealer() {
        assert_eq!(units_bought(500, 0, 0).unwrap(), 500);
        assert_eq!(units_bought(500, 7, 0), Err(Error::BadTerms));
        assert_eq!(units_bought(100, 300, 200).unwrap(), 66);
        assert_eq!(units_paid(66, 300, 200).unwrap(), 99);
        assert_eq!(units_bought(100, 0, 10), Err(Error::VaultEmpty));
        assert_eq!(units_bought(1, 1_000, 1), Err(Error::TooSmall));
        assert!(units_paid(11, 100, 10).is_err());
    }

    #[test]
    fn the_senior_claim_follows_deals_and_never_shrinks_for_those_who_stay() {
        // 100 paid in, a year at 5%, then 50 more
        assert_eq!(
            senior_claim_after(100, 500, 0, YEAR_SECS, 50, 0, 100).unwrap(),
            155
        );
        // a third of the units sold: two thirds of the grown claim stay, rounded up
        assert_eq!(senior_claim_after(100, 0, 0, 0, 0, 1, 3).unwrap(), 67);
        assert!(senior_claim_after(100, 0, 0, 0, 0, 4, 3).is_err());
    }
}
