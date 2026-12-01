//! Prices and sizes as whole numbers, and as the decimal strings a body carries.
//!
//! A body holds no floating point number, because two languages print a float
//! differently and the bytes must match. So a price is a signed whole number of
//! millionths of the market's unit and a size a signed whole number of
//! thousandths of a lot, the scales the program uses on chain
//! (`docs/maker_stack_spec.md`, section 3). In a body each is a decimal string
//! with every place written: `"13.712345"`, `"2.000"`.

use std::fmt;

use crate::LogError;

/// Places after the point in a price: millionths of the market's unit.
pub const PRICE_PLACES: u32 = 6;
/// Places after the point in a size: thousandths of a lot.
pub const LOT_PLACES: u32 = 3;

/// A whole number of 10^-places from a decimal string, exactly.
///
/// Refuses an exponent, a sign other than one leading `-`, more places than
/// the scale holds, and anything that does not fit 64 bits.
pub fn parse(text: &str, places: u32) -> Result<i64, LogError> {
    let bad = || {
        LogError(format!(
            "`{text}` is not a decimal with at most {places} places"
        ))
    };
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || fraction.len() > places as usize
        || (digits.contains('.') && fraction.is_empty())
    {
        return Err(bad());
    }
    let mut value: i64 = 0;
    for digit in whole.bytes().chain(fraction.bytes()) {
        value = value
            .checked_mul(10)
            .and_then(|v| v.checked_add(i64::from(digit - b'0')))
            .ok_or_else(bad)?;
    }
    for _ in fraction.len()..places as usize {
        value = value.checked_mul(10).ok_or_else(bad)?;
    }
    Ok(if negative { -value } else { value })
}

/// The decimal string for a whole number of 10^-places, every place written.
pub fn format(value: i64, places: u32) -> String {
    let scale = 10u64.pow(places);
    let magnitude = value.unsigned_abs();
    let sign = if value < 0 { "-" } else { "" };
    if places == 0 {
        return format!("{sign}{magnitude}");
    }
    format!(
        "{sign}{}.{:0width$}",
        magnitude / scale,
        magnitude % scale,
        width = places as usize
    )
}

/// [`format`] for a number too wide for 64 bits: cash, which is a price times
/// a size.
pub fn format_wide(value: i128, places: u32) -> String {
    let scale = 10u128.pow(places);
    let magnitude = value.unsigned_abs();
    let sign = if value < 0 { "-" } else { "" };
    if places == 0 {
        return format!("{sign}{magnitude}");
    }
    format!(
        "{sign}{}.{:0width$}",
        magnitude / scale,
        magnitude % scale,
        width = places as usize
    )
}

fn from_f64(value: f64, places: u32) -> Option<i64> {
    let scaled = (value * 10f64.powi(places as i32)).round();
    // beyond this a 64-bit whole number cannot hold it, and NaN fails both tests
    if scaled.abs() < 9.0e18 {
        Some(scaled as i64)
    } else {
        None
    }
}

/// A price, or a distance between prices, in millionths of the market's unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Price(pub i64);

impl Price {
    pub const ONE: i64 = 1_000_000;

    pub fn parse(text: &str) -> Result<Self, LogError> {
        parse(text, PRICE_PLACES).map(Price)
    }

    /// The nearest millionth, ties away from zero. `None` for a value that is
    /// not finite or does not fit.
    pub fn from_f64(value: f64) -> Option<Self> {
        from_f64(value, PRICE_PLACES).map(Price)
    }

    pub fn to_f64(self) -> f64 {
        self.0 as f64 / Self::ONE as f64
    }
}

impl fmt::Display for Price {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&format(self.0, PRICE_PLACES))
    }
}

/// A size in thousandths of a lot. Its sign means what the field it sits in
/// says: a trade is signed from the trader's side, inventory from the house's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Lots(pub i64);

impl Lots {
    pub const ONE: i64 = 1_000;

    pub fn parse(text: &str) -> Result<Self, LogError> {
        parse(text, LOT_PLACES).map(Lots)
    }

    pub fn from_f64(value: f64) -> Option<Self> {
        from_f64(value, LOT_PLACES).map(Lots)
    }

    pub fn to_f64(self) -> f64 {
        self.0 as f64 / Self::ONE as f64
    }
}

impl fmt::Display for Lots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&format(self.0, LOT_PLACES))
    }
}
