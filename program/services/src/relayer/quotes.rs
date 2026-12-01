//! The quote log: one line for each lot a trader asked the price of or ordered, with the
//! house's book as it stood then (`docs/house_swarm.md`, section 10).
//!
//! The house swarm prices every member's quote for the same lot afterwards, from the member's
//! own prices in force at that time and the house's book as this log gives it, and scores each
//! against what the prices and the weather did next. So the log holds what the swarm cannot
//! read later from anywhere else: the request, and the house's curve and inventory at that
//! slot. It holds no address of a trader.
//!
//! A lot the venue refuses once its market is found listed is a line too, with the refusal's
//! code and no price: the toxic list, a maker that is paused or out of room, a size above the
//! test's largest, a visitor at the test's limit of markets. The swarm reads them as flow the
//! house turned away. A chain that cannot be reached refuses nothing of the lot, and is not
//! logged.
//!
//! One file a day (UTC), `<folder>/<YYYY-MM-DD>.jsonl`, appended to and never rewritten.
//! Every number is a whole number in the program's own units: prices in millionths of the
//! market's unit, sizes in thousandths of a lot, money in millionths of a test USDC, the
//! curve's half spread and slope in billionths. A line that cannot be written is said once in
//! the journal, and the request it is about is answered as if there were no log.

use std::io::Write as _;
use std::path::PathBuf;

use super::*;

/// The version of a line's shape, so that a reader can tell a later one. Version 2 added
/// refused lots: `refused` and `unfilled`, and a line with no maker or price.
pub const QUOTE_LOG_VERSION: u64 = 2;
const DAY_SECS: u64 = 86_400;

/// The log and the folder it is kept in.
#[derive(Debug, Default)]
pub struct QuoteLog {
    folder: Option<PathBuf>,
    told: bool,
}

/// What the log says of one request.
pub struct Asked<'a> {
    pub kind: &'static str,
    pub key: &'a Key,
    pub side: Side,
    pub lots: i64,
    /// The maker the request met, if one was chosen before it was answered.
    pub maker: Option<&'a Address>,
    pub answer: Answered<'a>,
}

/// How a request was answered: what it would fill, or why it was refused.
pub enum Answered<'a> {
    Filled(&'a Filled),
    Refused(&'a Refusal),
}

/// The day a time in seconds since 1970 falls on, as `YYYY-MM-DD` in UTC.
pub fn day_of(secs: u64) -> String {
    let days = (secs / DAY_SECS) as i64;
    // civil from days, after Howard Hinnant's algorithm
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The house's book in one market at one slot: its curve, its inventory, how old its price
/// is, whether a forecast release's window is open, and what its pool holds against what it
/// must hold.
pub fn book(meeting: &Meeting) -> Value {
    let state = &meeting.market.state;
    let slot = meeting.slot;
    let in_release = state.release_window_slots > 0
        && slot >= state.release_slot
        && slot
            < state
                .release_slot
                .saturating_add(state.release_window_slots);
    json!({
        "fair": state.fair,
        "half_spread": state.half_spread,
        "slope": state.slope,
        "sequence": state.sequence,
        "inventory": state.inventory,
        "max_inventory": state.settings.max_inventory,
        "convex_inventory": state.settings.convex_inventory,
        "slot_flow": if state.slot == slot { state.slot_flow } else { 0 },
        "slot_exposure": if state.slot == slot { state.slot_exposure } else { 0 },
        "slot_cap": state.settings.slot_cap,
        "age_slots": slot.saturating_sub(state.updated_slot),
        "stale_after_slots": state.stale_after_slots,
        "in_release": in_release,
        "paused": state.paused,
        "pool": meeting.pool,
        "required": meeting.maker.required_total,
    })
}

impl QuoteLog {
    /// A log kept in `folder`, which is made if it is not there.
    pub fn in_folder(folder: PathBuf) -> Self {
        QuoteLog {
            folder: Some(folder),
            told: false,
        }
    }

    /// One line for a request, at `now` seconds and the chain's `slot`, with the house's book
    /// in that market if the house has opened it.
    pub fn note(&mut self, now: u64, slot: u64, asked: &Asked, house: Option<Value>) {
        let Some(folder) = &self.folder else {
            return;
        };
        let (price, filled, unfilled, widening, refused) = match asked.answer {
            Answered::Filled(filled) => (
                json!(filled.price),
                json!(filled.lots),
                json!(filled.refused),
                json!(filled.widening),
                Value::Null,
            ),
            Answered::Refused(refusal) => (
                Value::Null,
                json!(0),
                json!(asked.lots),
                Value::Null,
                json!({"status": refusal.status, "code": refusal.code}),
            ),
        };
        let line = json!({
            "v": QUOTE_LOG_VERSION,
            "time": now,
            "slot": slot,
            "kind": asked.kind,
            "market": asked.key.market,
            "tenor": asked.key.tenor,
            "side": if asked.side == Side::Buy { "buy" } else { "sell" },
            "lots": asked.lots,
            "maker": asked.maker.map(|maker| maker.to_string()),
            "price": price,
            "filled": filled,
            "unfilled": unfilled,
            "widening": widening,
            "refused": refused,
            "house": house.unwrap_or(Value::Null),
        });
        let written = std::fs::create_dir_all(folder).and_then(|()| {
            let path = folder.join(format!("{}.jsonl", day_of(now)));
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?;
            writeln!(file, "{line}")
        });
        if let Err(error) = written {
            if !self.told {
                eprintln!(
                    "perps-relayer: the quote log in {} cannot be written ({error}): requests \
                     are answered without it",
                    folder.display()
                );
                self.told = true;
            }
        } else {
            self.told = false;
        }
    }

    pub fn kept(&self) -> bool {
        self.folder.is_some()
    }

    /// A line for a lot refused once its market was found listed, from what the request had
    /// shown by then. Nothing for a request refused before that, or for a chain that could not
    /// be reached.
    pub fn note_refused(&mut self, kind: &'static str, now: u64, seen: &Seen, refusal: &Refusal) {
        let Some((key, side, lots)) = &seen.asked else {
            return;
        };
        if !seen.listed || refusal.code == "chain" {
            return;
        }
        let asked = Asked {
            kind,
            key,
            side: *side,
            lots: *lots,
            maker: seen.maker.as_ref(),
            answer: Answered::Refused(refusal),
        };
        self.note(now, seen.slot, &asked, seen.house.clone());
    }
}

/// What a request had shown when it was answered: the lot it asked about, whether its market
/// was found listed, the maker chosen for it, and the house's book then. A refused lot is
/// logged from it.
#[derive(Debug, Default)]
pub struct Seen {
    pub asked: Option<(Key, Side, i64)>,
    pub listed: bool,
    pub maker: Option<Address>,
    pub slot: u64,
    pub house: Option<Value>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_is_the_utc_calendar_day() {
        assert_eq!(day_of(0), "1970-01-01");
        assert_eq!(day_of(1_795_657_775), "2026-11-26");
        assert_eq!(day_of(951_782_400), "2000-02-29");
        assert_eq!(day_of(951_868_799), "2000-02-29");
        assert_eq!(day_of(951_868_800), "2000-03-01");
    }
}
