//! The pricing machine: from the state, the curve the house wants on chain.
//!
//! This wraps existing code and adds nothing new. The fair value is the
//! model's, from the latest price file. The half spread and the slope are the
//! quoting rule's (`wat/quoting.py`, ported in `whether-fill`), from how far
//! that market's fair value moves in a day and the quoting settings the price
//! file carries. The release fields come from the schedule of forecast
//! releases and the pace of slots the log has timed.
//!
//! One thing is the maker's own: the guard. The program widens the spread
//! from a release until the house's update for it lands, which does nothing
//! about a trader who has the forecast before the release, or about a run
//! that arrives at some other time. With a guard set, the house widens the
//! half spread it wants in three cases: for the minutes before each scheduled
//! release, from the moment the feed says a forecast run has arrived until a
//! price file made from it is in, and inside a window in which a named run is
//! expected, until the feed says it has arrived. It is off unless the
//! schedule turns it on.
//!
//! The windows are for runs that do not arrive at the same minute each day,
//! which is all of them. A window opens a little before the earliest a run
//! has been seen and closes a little after the latest. While it is open and
//! the run has not come, the spread is wide. When the run comes the second
//! case takes over, so the spread stays wide until the house has repriced.
//!
//! The tests check the two curve numbers against `pricing_cases.json`, which
//! `python -m wat snapshot` writes from the Python implementation.

use std::collections::BTreeMap;

use maker_log::decimal::Price;
use maker_state::{DAY_NS, Entry, Key, PriceFile, State};
use whether_fill::{Quoting, half_spread, inventory_slope};

/// Billionths of the market's unit: the scale of a half spread and a slope.
pub const CURVE_ONE: f64 = 1_000_000_000.0;
/// A guard that widens nothing, in thousandths.
pub const GUARD_NONE: u64 = 1_000;
const MINUTE_NS: u64 = 60_000_000_000;
const SECOND_NS: u64 = 1_000_000_000;
/// The latest a window may close after its run starts: two days, in minutes.
pub const WINDOW_MOST_MINS: u32 = 2 * 1_440;

/// One forecast run the house expects each day, and the time after it starts
/// in which it has been seen to become public.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardWindow {
    /// The model, as the feed names it in a `forecast.run` event.
    pub model: String,
    /// The hour of the day, UTC, at which the run starts.
    pub run_hour: u32,
    /// Minutes after the run starts at which the guard opens.
    pub opens_after_mins: u32,
    /// Minutes after the run starts at which the guard stops waiting for it.
    pub closes_after_mins: u32,
}

impl GuardWindow {
    /// Why this is not a window the guard can keep, if it is not.
    pub fn problem(&self) -> Option<String> {
        if self.model.is_empty() {
            return Some("a guard window names its model".into());
        }
        if self.run_hour > 23 {
            return Some(format!(
                "{}: run_hour is an hour of the day, 0 to 23",
                self.model
            ));
        }
        if self.opens_after_mins >= self.closes_after_mins
            || self.closes_after_mins > WINDOW_MOST_MINS
        {
            return Some(format!(
                "{} {:02}:00: a window opens before it closes, and closes within {WINDOW_MOST_MINS} \
                 minutes of the run",
                self.model, self.run_hour
            ));
        }
        None
    }
}

/// When forecasts are released, and how long a price stays fresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    /// Minutes after midnight UTC at which a forecast release is scheduled.
    pub release_minutes_utc: Vec<u32>,
    /// How long after a release the spread stays widened, unless the house's
    /// update for it lands first.
    pub release_window_secs: u64,
    /// How long a published price stays fresh. Past it the program widens the
    /// spread in proportion.
    pub stale_after_secs: u64,
    /// How long before a scheduled release the house widens its own half
    /// spread. Zero is no guard before a release.
    pub guard_secs: u64,
    /// The guard's widening of the half spread, in thousandths: 1000 is none,
    /// and turns off the guard before a release, the one that follows a
    /// forecast run's arrival and the windows.
    pub guard_widen_milli: u64,
    /// The runs the house expects and when: the guard is on inside each
    /// window until the feed has brought that run. None by default.
    pub guard_windows: Vec<GuardWindow>,
}

impl Default for Schedule {
    fn default() -> Self {
        // The four main runs of the global models. Starting values, like the
        // quoting settings: not tuned against any flow.
        Schedule {
            release_minutes_utc: vec![0, 360, 720, 1080],
            release_window_secs: 1_800,
            stale_after_secs: 8 * 3_600,
            guard_secs: 0,
            guard_widen_milli: GUARD_NONE,
            guard_windows: Vec::new(),
        }
    }
}

/// The half spread and the slope for a daily move, in billionths of the unit.
/// `None` if either is not a number the program can hold.
pub fn curve(daily_move: f64, quoting: &Quoting) -> Option<(i64, i64)> {
    let scaled = |value: f64| {
        let nano = (value * CURVE_ONE).round();
        (nano.is_finite() && (0.0..9.0e18).contains(&nano)).then_some(nano as i64)
    };
    Some((
        scaled(half_spread(daily_move, quoting))?,
        scaled(inventory_slope(daily_move, quoting))?,
    ))
}

/// The first scheduled release strictly after `ts`, in nanoseconds since 1970.
/// With no schedule there is none.
pub fn next_release(ts: u64, schedule: &Schedule) -> Option<u64> {
    let day_start = ts / DAY_NS * DAY_NS;
    let mut minutes: Vec<u64> = schedule
        .release_minutes_utc
        .iter()
        .map(|m| u64::from(*m) % 1_440)
        .collect();
    minutes.sort_unstable();
    minutes.dedup();
    let first = *minutes.first()?;
    Some(
        minutes
            .iter()
            .map(|minute| day_start + minute * MINUTE_NS)
            .find(|at| *at > ts)
            .unwrap_or(day_start + DAY_NS + first * MINUTE_NS),
    )
}

/// A run's nominal time as the feed writes it, `2026-11-10T06:00:00Z`, in
/// nanoseconds since 1970. `None` for anything else.
pub fn run_time(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    let shaped = bytes.len() == 20
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T',
            13 | 16 => *byte == b':',
            19 => *byte == b'Z',
            _ => byte.is_ascii_digit(),
        });
    if !shaped {
        return None;
    }
    let number = |from: usize, to: usize| text[from..to].parse::<u64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if year < 1970
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in[month as usize - 1]
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    // days since 1970 by the civil calendar: whole years, then the months of this one
    let before = year - 1;
    let leaps = before / 4 - before / 100 + before / 400 - (1969 / 4 - 1969 / 100 + 1969 / 400);
    let days =
        (year - 1970) * 365 + leaps + days_in[..month as usize - 1].iter().sum::<u64>() + day - 1;
    Some(days * DAY_NS + (hour * 3_600 + minute * 60 + second) * SECOND_NS)
}

/// True while a window is open whose run the feed has not brought. A later
/// run of the same model counts as that run having come.
pub fn window_open(state: &State, schedule: &Schedule) -> bool {
    let today = state.ts / DAY_NS * DAY_NS;
    schedule.guard_windows.iter().any(|window| {
        let latest = state
            .feed
            .runs
            .get(&window.model)
            .and_then(|run| run_time(run));
        // the run of today, of yesterday and of the day before: a window may
        // still be open two days after its run began
        (0..=2u64).any(|back| {
            let Some(run_at) =
                (today + u64::from(window.run_hour) * 60 * MINUTE_NS).checked_sub(back * DAY_NS)
            else {
                return false;
            };
            let opens = run_at + u64::from(window.opens_after_mins) * MINUTE_NS;
            let closes = run_at + u64::from(window.closes_after_mins) * MINUTE_NS;
            opens <= state.ts && state.ts < closes && latest.is_none_or(|seen| seen < run_at)
        })
    })
}

/// The guard's widening now, in thousandths. The schedule's width while a
/// forecast run has arrived that no price file has priced, inside a window in
/// which an expected run has not come, and inside the guard time before a
/// scheduled release. None otherwise.
pub fn guard(state: &State, schedule: &Schedule) -> u64 {
    if schedule.guard_widen_milli <= GUARD_NONE {
        return GUARD_NONE;
    }
    if state.feed.unpriced_run_since.is_some() || window_open(state, schedule) {
        return schedule.guard_widen_milli;
    }
    match next_release(state.ts, schedule) {
        Some(at)
            if schedule.guard_secs > 0
                && at - state.ts <= schedule.guard_secs.saturating_mul(SECOND_NS) =>
        {
            schedule.guard_widen_milli
        }
        _ => GUARD_NONE,
    }
}

/// A half spread widened by a guard in thousandths. `None` past what the
/// program can hold.
fn guarded(half_spread: i64, widen_milli: u64) -> Option<i64> {
    let wide = i128::from(half_spread) * i128::from(widen_milli) / i128::from(GUARD_NONE);
    (wide < 9_000_000_000_000_000_000).then_some(wide as i64)
}

/// The entry the house wants on chain for one row of a price file.
pub fn entry(file: &PriceFile, key: &Key, state: &State, schedule: &Schedule) -> Option<Entry> {
    let row = file.rows.get(key)?;
    let (half_spread, slope) = curve(row.quote_move(), &file.quoting)?;
    let half_spread = guarded(half_spread, guard(state, schedule))?;
    let pace = state.slot_ns();
    let slots = |secs: u64| secs * SECOND_NS / pace;
    let (release_slot, release_window_slots) = match next_release(state.ts, schedule) {
        Some(at) if schedule.release_window_secs > 0 => (
            state.slot_at(at),
            slots(schedule.release_window_secs).max(1),
        ),
        _ => (0, 0),
    };
    // A price file published again keeps its age. The chain counts a price's
    // age from the update that carried it, so an update that carries an old
    // price again takes only what is left of that price's life with it.
    let aged = if state.published_file_seq == Some(file.seq) {
        state.ts.saturating_sub(file.ts) / SECOND_NS
    } else {
        0
    };
    let stale_after_slots = match schedule.stale_after_secs {
        0 => 0,
        whole => slots(whole.saturating_sub(aged)).max(1),
    };
    Some(Entry {
        fair: row.fair,
        half_spread,
        slope,
        release_slot,
        release_window_slots,
        stale_after_slots,
    })
}

/// The whole curve the house wants on chain now: one entry per row of the
/// latest price file, for the markets named or for all of them.
pub fn wanted(
    state: &State,
    schedule: &Schedule,
    markets: Option<&[String]>,
) -> BTreeMap<Key, Entry> {
    let Some(file) = &state.price_file else {
        return BTreeMap::new();
    };
    file.rows
        .keys()
        .filter(|key| markets.is_none_or(|names| names.contains(&key.market)))
        .filter_map(|key| Some((key.clone(), entry(file, key, state, schedule)?)))
        .collect()
}

/// True while the guard applies and some published market's half spread is
/// narrower than the guarded one the house wants: the guard has not been
/// published yet. It only ever asks for a wider spread. After the release the
/// published spread stays wide until the update for the next price file, so a
/// publish of the guard's end never cuts short the program's own widening.
/// A price file past its life is left alone.
pub fn guard_due(state: &State, schedule: &Schedule, markets: Option<&[String]>) -> bool {
    let widen = guard(state, schedule);
    let Some(file) = &state.price_file else {
        return false;
    };
    // a price past its life is already widened by the program, in proportion to its age
    let fresh = schedule.stale_after_secs == 0
        || state.ts.saturating_sub(file.ts) < schedule.stale_after_secs.saturating_mul(SECOND_NS);
    widen > GUARD_NONE
        && fresh
        && file
            .rows
            .iter()
            .filter(|(key, _)| markets.is_none_or(|names| names.contains(&key.market)))
            .any(|(key, row)| {
                let wanted = curve(row.quote_move(), &file.quoting)
                    .and_then(|(half_spread, _)| guarded(half_spread, widen));
                match (state.published.get(key), wanted) {
                    (Some(published), Some(wanted)) => published.entry.half_spread < wanted,
                    _ => false,
                }
            })
}

/// True when a guard is set, none applies now, and some published market's
/// half spread is still wider than the one the house wants: the guard has
/// ended and its width is still on chain. The reconciler acts on it only with
/// a price file newer than the one published. Without this a reprice that
/// moves no fair value would leave the guard's width in place until the next
/// update fell due, hours later.
pub fn guard_over(state: &State, schedule: &Schedule, markets: Option<&[String]>) -> bool {
    let Some(file) = &state.price_file else {
        return false;
    };
    schedule.guard_widen_milli > GUARD_NONE
        && guard(state, schedule) == GUARD_NONE
        && file
            .rows
            .iter()
            .filter(|(key, _)| markets.is_none_or(|names| names.contains(&key.market)))
            .any(|(key, row)| {
                let wanted =
                    curve(row.quote_move(), &file.quoting).map(|(half_spread, _)| half_spread);
                match (state.published.get(key), wanted) {
                    (Some(published), Some(wanted)) => published.entry.half_spread > wanted,
                    _ => false,
                }
            })
}

/// How far the house's internal fair value sits from the published one, as a
/// distance in millionths and the published half spread in billionths. `None`
/// where the market is not both priced and published.
pub fn gap(state: &State, key: &Key) -> Option<(i64, i64)> {
    let internal: Price = state.internal(key)?;
    let published = state.published.get(key)?;
    Some((
        (internal.0 - published.entry.fair.0).abs(),
        published.entry.half_spread,
    ))
}

/// True when some market's internal fair value has moved more than
/// `threshold` thousandths of a half spread from what is published, or is
/// priced and not published at all.
pub fn moved(state: &State, threshold: i64, markets: Option<&[String]>) -> bool {
    let Some(file) = &state.price_file else {
        return false;
    };
    file.rows
        .keys()
        .filter(|key| markets.is_none_or(|names| names.contains(&key.market)))
        .any(|key| match gap(state, key) {
            // millionths against thousandths of billionths
            Some((distance, half)) => {
                (distance as i128) * 1_000_000 > (threshold as i128) * (half as i128)
            }
            None => true,
        })
}
