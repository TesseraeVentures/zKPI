//! The state machine: folds events into the picture the maker acts on.
//!
//! One [`State`] is everything the maker knows, and all of it comes from the
//! event log: the latest price file (its own, internal fair values), what is
//! published on chain and under which update, the update that is sent and not
//! yet landed, the house's inventory and cash by market and tenor, each
//! trader's position, the open interest, the slot, and what is paused and why.
//!
//! [`State::apply`] takes one event and changes the state. It reads no clock,
//! no network and no file except one a `price.file` event names by path and
//! hash, through [`Files`]. So the same log gives the same state, and
//! [`State::digest`] is its fingerprint.
//!
//! Money is in whole numbers: a price in millionths of the market's unit, a
//! size in thousandths of a lot, and cash in their product (a millionth of a
//! unit times a thousandth of a lot), which is exact.

pub mod testing;

use std::collections::BTreeMap;
use std::rc::Rc;

use maker_log::decimal::{Lots, Price};
use maker_log::serde_json::{Map, Value, json};
use maker_log::{Event, LogError, canonical, sha256_hex};
use whether_fill::Quoting;

/// Nanoseconds in a day.
pub const DAY_NS: u64 = 86_400_000_000_000;
/// A Solana slot when none has been timed yet.
pub const DEFAULT_SLOT_NS: u64 = 400_000_000;
/// The most the house's flow adapter may widen a row's quote by (`spread_scale`).
pub const MAX_SPREAD_SCALE: f64 = 4.0;

/// A market at a tenor: `dallas_tavg` at `1M`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub market: String,
    pub tenor: String,
}

impl Key {
    pub fn new(market: &str, tenor: &str) -> Self {
        Key {
            market: market.to_string(),
            tenor: tenor.to_string(),
        }
    }
}

/// Reads a file an event names. The run loop reads the disk. A test hands
/// over bytes it made.
pub trait Files {
    fn read(&self, path: &str) -> Result<Vec<u8>, String>;
}

impl<T: Files + ?Sized> Files for Rc<T> {
    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        (**self).read(path)
    }
}

/// One row of a price file, as far as the maker uses it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub fair: Price,
    /// How far fair value is expected to move in a day: the quote's scale.
    pub daily_move: f64,
    /// The index's known drift per day, which funding charges to longs.
    pub roll_per_day: Price,
    pub floor: Option<Price>,
    pub window_days: u64,
    /// How much wider than the daily move gives the house quotes this row: the flow
    /// adapter's widening where the house's fills have marked out against it. 1 where
    /// the file does not say.
    pub spread_scale: f64,
}

impl Row {
    /// The move the quote is set on: the daily move, widened by the flow adapter.
    pub fn quote_move(&self) -> f64 {
        self.daily_move * self.spread_scale
    }
}

/// A price file the model wrote: the house's internal fair values.
#[derive(Debug, Clone, PartialEq)]
pub struct PriceFile {
    pub issue: String,
    pub sha256: String,
    pub path: String,
    /// The `seq` and `ts` of the `price.file` event that named it.
    pub seq: u64,
    pub ts: u64,
    /// When the pricing step began fetching the forecasts it priced from
    /// (`live_fetched_ts` in the file), if the file says. A forecast run that
    /// arrived after it is not in these prices.
    pub fetched_ts: Option<u64>,
    pub quoting: Quoting,
    pub rows: BTreeMap<Key, Row>,
}

impl PriceFile {
    /// Parse and check a `fair_values.json`. Refuses a file whose hash is not
    /// the one the event gave, or one with no quoting settings or no usable row.
    pub fn parse(
        bytes: &[u8],
        sha256: &str,
        path: &str,
        seq: u64,
        ts: u64,
    ) -> Result<Self, String> {
        let got = sha256_hex(bytes);
        if got != sha256 {
            return Err(format!(
                "{path}: its SHA-256 is {got}, the event says {sha256}"
            ));
        }
        let file: Value =
            maker_log::serde_json::from_slice(bytes).map_err(|e| format!("{path}: {e}"))?;
        let issue = file["issue"]
            .as_str()
            .ok_or(format!("{path}: no pricing day"))?
            .to_string();
        let quoting: Quoting = maker_log::serde_json::from_value(file["quoting"].clone())
            .map_err(|e| format!("{path}: no usable quoting settings ({e})"))?;
        let positive = [
            quoting.risk_aversion,
            quoting.fill_decay,
            quoting.arrival,
            quoting.max_inventory,
            quoting.convex_inventory,
            quoting.slot_cap,
        ];
        if positive.iter().any(|v| !(v.is_finite() && *v > 0.0))
            || !(quoting.surge.is_finite() && quoting.surge >= 0.0)
            || !(quoting.min_half_spread_moves.is_finite() && quoting.min_half_spread_moves >= 0.0)
        {
            return Err(format!("{path}: a quoting setting is out of range"));
        }
        let mut rows = BTreeMap::new();
        for row in file["rows"].as_array().ok_or(format!("{path}: no rows"))? {
            let (Some(market), Some(tenor)) = (row["target"].as_str(), row["anchor"].as_str())
            else {
                return Err(format!("{path}: a row has no market or tenor"));
            };
            let name = format!("{path}: {market} {tenor}");
            let number = |field: &str| {
                row[field]
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or(format!("{name}: no {field}"))
            };
            let price = |field: &str| {
                Price::from_f64(number(field)?).ok_or(format!("{name}: {field} is out of range"))
            };
            let daily_move = number("daily_move")?;
            if daily_move <= 0.0 {
                continue; // no uncertainty, so no quote: the model lists it without a bid or ask
            }
            let floor = match &row["floor"] {
                Value::Null => None,
                _ => Some(price("floor")?),
            };
            let window_days = row["window_days"]
                .as_u64()
                .ok_or(format!("{name}: no window_days"))?;
            // the flow adapter only ever widens, and by a bounded amount
            let spread_scale = match &row["spread_scale"] {
                Value::Null => 1.0,
                _ => number("spread_scale")?,
            };
            if !(1.0..=MAX_SPREAD_SCALE).contains(&spread_scale) {
                return Err(format!(
                    "{name}: spread_scale is from 1 to {MAX_SPREAD_SCALE}, not {spread_scale}"
                ));
            }
            let key = Key::new(market, tenor);
            let row = Row {
                fair: price("fair")?,
                daily_move,
                roll_per_day: price("roll_per_day")?,
                floor,
                window_days,
                spread_scale,
            };
            if rows.insert(key, row).is_some() {
                return Err(format!("{name}: priced twice"));
            }
        }
        if rows.is_empty() {
            return Err(format!("{path}: no row can be quoted"));
        }
        Ok(PriceFile {
            issue,
            sha256: sha256.to_string(),
            path: path.to_string(),
            seq,
            ts,
            fetched_ts: file["live_fetched_ts"].as_u64(),
            quoting,
            rows,
        })
    }

    /// The tenors of a market, shortest first.
    pub fn tenors(&self, market: &str) -> Vec<&str> {
        let mut tenors: Vec<(&str, u64)> = self
            .rows
            .iter()
            .filter(|(key, _)| key.market == market)
            .map(|(key, row)| (key.tenor.as_str(), row.window_days))
            .collect();
        tenors.sort_by_key(|(_, days)| *days);
        tenors.into_iter().map(|(tenor, _)| tenor).collect()
    }

    /// Every market in the file, in name order.
    pub fn markets(&self) -> Vec<&str> {
        let mut markets: Vec<&str> = self.rows.keys().map(|key| key.market.as_str()).collect();
        markets.dedup();
        markets
    }
}

/// What the house publishes for one market and tenor
/// (`docs/maker_stack_spec.md`, section 3). The half spread and the slope are
/// in billionths of the unit, as the program holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub fair: Price,
    pub half_spread: i64,
    pub slope: i64,
    pub release_slot: u64,
    pub release_window_slots: u64,
    pub stale_after_slots: u64,
}

/// An entry in force on chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Published {
    pub entry: Entry,
    /// The update that put it in force, and the slot it landed in.
    pub sequence: u64,
    pub slot: u64,
}

/// An update the maker has asked for and the chain has not yet answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub sequence: u64,
    pub issue: String,
    /// The markets it covers, or `None` for all of them.
    pub markets: Option<Vec<String>>,
    pub bundle: bool,
    /// The `seq` and `ts` of the action that asked for it.
    pub asked_seq: u64,
    pub asked_ts: u64,
    /// How many times this sequence has been sent.
    pub attempts: u64,
    /// The price file it was made from: the `seq` and `ts` of its event.
    pub file_seq: Option<u64>,
    pub file_ts: u64,
    /// What it carries. The action's body does not, so the maker hands them
    /// over with [`State::attach_entries`] as it decides the update.
    pub entries: BTreeMap<Key, Entry>,
}

/// Why and when a market was paused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paused {
    pub reason: String,
    pub ts: u64,
    /// The update in force when it was paused.
    pub sequence: u64,
    pub day: u64,
}

impl Paused {
    /// The reason's first word, before the colon: `failed`, `stale` or `loss`.
    pub fn cause(&self) -> &str {
        self.reason.split(':').next().unwrap_or("").trim()
    }
}

/// The house's side of one market and tenor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Book {
    /// The house's position, signed from the house's side.
    pub inventory: i64,
    /// What the house has received less what it has paid for its inventory.
    pub cash: i128,
    /// Funding the house has received.
    pub funding: i128,
    pub open_long: i64,
    pub open_short: i64,
    pub fills: u64,
    /// Lots traded, both sides added.
    pub volume: i64,
    pub last_price: Option<Price>,
    pub last_fill_ts: u64,
    /// The house's profit here at the start of the day, for the daily loss limit.
    pub day_start_pnl: i128,
}

/// One trader's side of one market and tenor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Position {
    /// Signed from the trader's side.
    pub lots: i64,
    pub cash: i128,
    /// Funding the trader has paid.
    pub funding: i128,
    pub fills: u64,
    /// The average price of the lots still open.
    pub entry: Option<Price>,
}

/// What the feed has brought and the model has not yet priced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Feed {
    /// By model: the latest run's nominal time.
    pub runs: BTreeMap<String, String>,
    /// By cell: the latest observed hour.
    pub hours: BTreeMap<String, String>,
    /// By record and cell: the latest settlement day.
    pub days: BTreeMap<(String, String), String>,
    /// When the oldest input since the last price file arrived.
    pub unpriced_since: Option<u64>,
    /// When the oldest forecast run arrived that no price file has priced yet:
    /// from then until one does, anyone who has read the run knows more than
    /// the house's prices say.
    pub unpriced_run_since: Option<u64>,
    pub last_input_ts: u64,
}

/// Everything the maker knows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub ts: u64,
    pub seq: u64,
    pub day: Option<u64>,
    /// Events seen, by type.
    pub counts: BTreeMap<String, u64>,

    pub price_file: Option<Rc<PriceFile>>,
    pub price_files: u64,
    /// Why the last price file named by an event could not be used.
    pub price_file_error: Option<String>,

    pub slot: u64,
    pub slot_ts: u64,
    pub bundles: bool,
    first_slot: Option<(u64, u64)>,

    /// The last update to land.
    pub sequence: u64,
    pub landed_ts: u64,
    pub published: BTreeMap<Key, Published>,
    /// The `seq` of the price file the update in force was made from.
    pub published_file_seq: Option<u64>,
    pub published_file_ts: u64,
    pub pending: Option<Pending>,
    pub last_asked_ts: u64,
    pub updates_landed: u64,
    pub updates_failed: u64,
    /// Updates that have failed in a row, by the market the failure named.
    pub failures: BTreeMap<String, u64>,
    pub last_failure: Option<(u64, String, String)>,
    pub paused: BTreeMap<String, Paused>,

    pub books: BTreeMap<Key, Book>,
    pub positions: BTreeMap<String, BTreeMap<Key, Position>>,
    /// Lots hedged, by venue and contract, signed: a sale is negative.
    pub hedged: BTreeMap<(String, String), i64>,
    pub feed: Feed,
    /// Events whose body did not hold what its type needs, and the last reason.
    pub bad_events: u64,
    pub last_bad_event: Option<String>,
}

fn pnl(cash: i128, lots: i64, mark: Price, funding_received: i128) -> i128 {
    cash + (lots as i128) * (mark.0 as i128) + funding_received
}

impl State {
    pub fn new() -> Self {
        State::default()
    }

    /// Take one event in.
    pub fn apply(&mut self, event: &Event, files: &dyn Files) {
        self.cross_days(event.ts);
        self.ts = event.ts;
        self.seq = event.seq;
        *self.counts.entry(event.kind.clone()).or_insert(0) += 1;
        if let Err(error) = self.fold(event, files) {
            self.bad_events += 1;
            self.last_bad_event = Some(error.to_string());
        }
    }

    fn fold(&mut self, event: &Event, files: &dyn Files) -> Result<(), LogError> {
        match event.kind.as_str() {
            "clock.tick" => {}
            "forecast.run" => {
                let (model, run) = (event.text("model")?, event.text("run")?);
                self.feed.runs.insert(model.to_string(), run.to_string());
                self.feed.unpriced_run_since.get_or_insert(event.ts);
                self.input(event.ts);
            }
            "obs.hour" => {
                let (market, hour) = (event.text("market")?, event.text("hour")?);
                self.feed.hours.insert(market.to_string(), hour.to_string());
                self.input(event.ts);
            }
            "record.day" => {
                let key = (
                    event.text("record")?.to_string(),
                    event.text("market")?.to_string(),
                );
                self.feed.days.insert(key, event.text("date")?.to_string());
                self.input(event.ts);
            }
            "price.file" => {
                let (path, sha256) = (event.text("path")?, event.text("sha256")?);
                let parsed = files
                    .read(path)
                    .and_then(|bytes| PriceFile::parse(&bytes, sha256, path, event.seq, event.ts));
                match parsed {
                    Ok(file) => {
                        // A run is priced once a file made from forecasts fetched
                        // after it arrived is in. A file that does not say when it
                        // fetched is taken to have every run before it.
                        let run_priced = match (self.feed.unpriced_run_since, file.fetched_ts) {
                            (Some(since), Some(fetched)) => fetched >= since,
                            _ => true,
                        };
                        if run_priced {
                            self.feed.unpriced_run_since = None;
                        }
                        self.price_file = Some(Rc::new(file));
                        self.price_files += 1;
                        self.price_file_error = None;
                        self.feed.unpriced_since = None;
                    }
                    // the last good file stays in force
                    Err(error) => self.price_file_error = Some(error),
                }
            }
            "chain.slot" => {
                let slot = event.count("slot")?;
                self.bundles = event.flag("bundles")?;
                if self.first_slot.is_none() || slot < self.slot {
                    self.first_slot = Some((slot, event.ts));
                }
                self.slot = slot;
                self.slot_ts = event.ts;
            }
            "chain.fill" | "paper.fill" => self.fill(event)?,
            "chain.update_landed" => {
                let (sequence, slot) = (event.count("sequence")?, event.count("slot")?);
                self.landed(sequence, slot, event.ts);
            }
            "chain.update_failed" => {
                let sequence = event.count("sequence")?;
                let (market, reason) = (event.text("market")?, event.text("reason")?);
                self.updates_failed += 1;
                *self.failures.entry(market.to_string()).or_insert(0) += 1;
                self.last_failure = Some((event.ts, market.to_string(), reason.to_string()));
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.sequence == sequence)
                {
                    self.pending = None;
                }
            }
            "action.publish_update" => {
                let sequence = event.count("sequence")?;
                let markets = match event.body.get("markets") {
                    Some(Value::String(all)) if all == "all" => None,
                    Some(Value::Array(names)) => Some(
                        names
                            .iter()
                            .map(|name| name.as_str().map(str::to_string))
                            .collect::<Option<Vec<_>>>()
                            .ok_or(LogError("a market name is not text".into()))?,
                    ),
                    _ => return Err(LogError("`markets` must be a list or `all`".into())),
                };
                let attempts = match &self.pending {
                    Some(before) if before.sequence == sequence => before.attempts + 1,
                    _ => 1,
                };
                self.pending = Some(Pending {
                    sequence,
                    issue: event.text("issue")?.to_string(),
                    markets,
                    bundle: event.flag("bundle")?,
                    asked_seq: event.seq,
                    asked_ts: event.ts,
                    attempts,
                    file_seq: self.price_file.as_ref().map(|file| file.seq),
                    file_ts: self.price_file.as_ref().map_or(0, |file| file.ts),
                    entries: BTreeMap::new(),
                });
                self.last_asked_ts = event.ts;
            }
            "action.pause_market" => {
                let paused = Paused {
                    reason: event.text("reason")?.to_string(),
                    ts: event.ts,
                    sequence: self.sequence,
                    day: event.ts / DAY_NS,
                };
                self.paused
                    .insert(event.text("market")?.to_string(), paused);
            }
            "action.resume_market" => {
                let market = event.text("market")?;
                self.paused.remove(market);
                self.failures.remove(market);
            }
            "action.hedge" => {
                let size = Lots::parse(event.text("size")?)?.0;
                let signed = match event.text("side")? {
                    "buy" => size,
                    "sell" => -size,
                    other => return Err(LogError(format!("side `{other}`"))),
                };
                let key = (
                    event.text("venue")?.to_string(),
                    event.text("contract")?.to_string(),
                );
                *self.hedged.entry(key).or_insert(0) += signed;
            }
            other => return Err(LogError(format!("no rule for event type {other}"))),
        }
        Ok(())
    }

    fn input(&mut self, ts: u64) {
        self.feed.unpriced_since.get_or_insert(ts);
        self.feed.last_input_ts = ts;
    }

    /// The entries of the update just decided. The action's body names the
    /// update but does not carry it, so the maker hands the entries over when
    /// the action comes back to it from the log.
    pub fn attach_entries(&mut self, sequence: u64, entries: BTreeMap<Key, Entry>) {
        if let Some(pending) = &mut self.pending
            && pending.sequence == sequence
        {
            pending.entries = entries;
        }
    }

    fn landed(&mut self, sequence: u64, slot: u64, ts: u64) {
        self.updates_landed += 1;
        self.sequence = self.sequence.max(sequence);
        self.landed_ts = ts;
        let Some(pending) = self.pending.take_if(|p| p.sequence == sequence) else {
            return; // an update this log never asked for: only the sequence is known
        };
        for (key, entry) in &pending.entries {
            self.published.insert(
                key.clone(),
                Published {
                    entry: *entry,
                    sequence,
                    slot,
                },
            );
        }
        // The path to the chain works again. Only a market this update left out keeps
        // its count: it is still waiting for an update that carries it to land.
        let carried = |market: &str| pending.entries.keys().any(|key| key.market == market);
        let known = |market: &str| self.published.keys().any(|key| key.market == market);
        self.failures
            .retain(|market, _| known(market) && !carried(market));
        self.published_file_seq = pending.file_seq;
        self.published_file_ts = pending.file_ts;
    }

    fn fill(&mut self, event: &Event) -> Result<(), LogError> {
        let key = Key::new(event.text("market")?, event.text("tenor")?);
        let lots = Lots::parse(event.text("lots")?)?.0;
        let price = Price::parse(event.text("price")?)?;
        let side: i64 = match event.text("side")? {
            "buy" => 1,
            "sell" => -1,
            other => return Err(LogError(format!("side `{other}`"))),
        };
        if lots <= 0 {
            return Err(LogError(format!("a fill of {lots} thousandths of a lot")));
        }
        let trader = event.text("trader")?.to_string();
        let signed = side * lots;
        let paid = (signed as i128) * (price.0 as i128);

        let position = self
            .positions
            .entry(trader)
            .or_default()
            .entry(key.clone())
            .or_default();
        let before = position.lots;
        let after = before + signed;
        if before == 0 || before.signum() == signed.signum() {
            // opening or adding: the entry is the average over the lots now open
            let held = (before.unsigned_abs() as i128) * position.entry.map_or(0, |p| p.0 as i128);
            let total = held + (lots as i128) * (price.0 as i128);
            position.entry = Some(Price((total / after.unsigned_abs() as i128) as i64));
        } else if after == 0 {
            position.entry = None;
        } else if after.signum() != before.signum() {
            position.entry = Some(price); // through zero: what is left opened at this price
        }
        position.lots = after;
        position.cash -= paid;
        position.fills += 1;

        let book = self.books.entry(key).or_default();
        book.inventory -= signed;
        book.cash += paid;
        book.open_long += after.max(0) - before.max(0);
        book.open_short += (-after).max(0) - (-before).max(0);
        book.fills += 1;
        book.volume += lots;
        book.last_price = Some(price);
        book.last_fill_ts = event.ts;
        Ok(())
    }

    /// Funding, once for each day boundary the clock has crossed: a long pays
    /// the roll of the price file in force, a short receives it, and the house
    /// takes the other side of the net. Then the day's starting profit is
    /// noted for the daily loss limit.
    fn cross_days(&mut self, ts: u64) {
        let today = ts / DAY_NS;
        let Some(before) = self.day.replace(today) else {
            return;
        };
        if today <= before {
            return;
        }
        if let Some(file) = self.price_file.clone() {
            for _ in before..today {
                for positions in self.positions.values_mut() {
                    for (key, position) in positions.iter_mut() {
                        if let Some(row) = file.rows.get(key) {
                            position.funding +=
                                (position.lots as i128) * (row.roll_per_day.0 as i128);
                        }
                    }
                }
                for (key, book) in self.books.iter_mut() {
                    if let Some(row) = file.rows.get(key) {
                        book.funding -= (book.inventory as i128) * (row.roll_per_day.0 as i128);
                    }
                }
            }
        }
        let marks: Vec<(Key, i128)> = self
            .books
            .keys()
            .map(|key| (key.clone(), self.house_pnl(key).unwrap_or(0)))
            .collect();
        for (key, value) in marks {
            if let Some(book) = self.books.get_mut(&key) {
                book.day_start_pnl = value;
            }
        }
    }

    /// The value a position is marked at: the house's own fair value, or what
    /// is published if the model no longer prices it, or the last fill.
    pub fn mark(&self, key: &Key) -> Option<Price> {
        self.internal(key)
            .or_else(|| self.published.get(key).map(|p| p.entry.fair))
            .or_else(|| self.books.get(key).and_then(|book| book.last_price))
    }

    /// The house's internal fair value: the latest price file's.
    pub fn internal(&self, key: &Key) -> Option<Price> {
        self.price_file
            .as_ref()
            .and_then(|file| file.rows.get(key))
            .map(|row| row.fair)
    }

    /// The house's profit in one market and tenor, in millionths of the unit
    /// times thousandths of a lot: cash, inventory at the mark, and funding.
    pub fn house_pnl(&self, key: &Key) -> Option<i128> {
        let book = self.books.get(key)?;
        Some(pnl(
            book.cash,
            book.inventory,
            self.mark(key)?,
            book.funding,
        ))
    }

    /// The house's profit since the start of the day.
    pub fn house_day_pnl(&self, key: &Key) -> Option<i128> {
        Some(self.house_pnl(key)? - self.books.get(key)?.day_start_pnl)
    }

    /// A trader's profit in one market and tenor, in the same unit.
    pub fn trader_pnl(&self, trader: &str, key: &Key) -> Option<i128> {
        let position = self.positions.get(trader)?.get(key)?;
        Some(pnl(
            position.cash,
            position.lots,
            self.mark(key)?,
            -position.funding,
        ))
    }

    /// A trader's position in a market and tenor, signed from the trader's side.
    pub fn position(&self, trader: &str, key: &Key) -> i64 {
        self.positions
            .get(trader)
            .and_then(|all| all.get(key))
            .map_or(0, |p| p.lots)
    }

    pub fn inventory(&self, key: &Key) -> i64 {
        self.books.get(key).map_or(0, |book| book.inventory)
    }

    /// The length of a slot as the log has timed it, or the nominal 400 ms
    /// before two slots a while apart have been seen.
    pub fn slot_ns(&self) -> u64 {
        match self.first_slot {
            Some((slot, ts)) if self.slot >= slot + 25 && self.slot_ts > ts => {
                ((self.slot_ts - ts) / (self.slot - slot)).clamp(100_000_000, 2_000_000_000)
            }
            _ => DEFAULT_SLOT_NS,
        }
    }

    /// The slot the chain should be in at `ts`, from the last slot seen.
    pub fn slot_at(&self, ts: u64) -> u64 {
        let pace = self.slot_ns();
        if ts >= self.slot_ts {
            self.slot + (ts - self.slot_ts) / pace
        } else {
            self.slot.saturating_sub((self.slot_ts - ts) / pace)
        }
    }

    /// The state as one JSON value, every number exact.
    pub fn to_json(&self) -> Value {
        let text = |n: i128| Value::String(n.to_string());
        let name = |key: &Key| format!("{} {}", key.market, key.tenor);
        let entry = |e: &Entry| {
            json!({"fair": e.fair.to_string(), "half_spread": e.half_spread, "slope": e.slope,
                   "release_slot": e.release_slot, "release_window_slots": e.release_window_slots,
                   "stale_after_slots": e.stale_after_slots})
        };
        let mut books = Map::new();
        for (key, book) in &self.books {
            books.insert(
                name(key),
                json!({"inventory": book.inventory, "cash": text(book.cash),
                       "funding": text(book.funding), "open_long": book.open_long,
                       "open_short": book.open_short, "fills": book.fills, "volume": book.volume,
                       "last_price": book.last_price.map(|p| p.to_string()),
                       "last_fill_ts": book.last_fill_ts,
                       "day_start_pnl": text(book.day_start_pnl)}),
            );
        }
        let mut positions = Map::new();
        for (trader, held) in &self.positions {
            let mut by_key = Map::new();
            for (key, p) in held {
                by_key.insert(
                    name(key),
                    json!({"lots": p.lots, "cash": text(p.cash), "funding": text(p.funding),
                           "fills": p.fills, "entry": p.entry.map(|e| e.to_string())}),
                );
            }
            positions.insert(trader.clone(), Value::Object(by_key));
        }
        let mut published = Map::new();
        for (key, p) in &self.published {
            published.insert(
                name(key),
                json!({"entry": entry(&p.entry), "sequence": p.sequence, "slot": p.slot}),
            );
        }
        let pending = self.pending.as_ref().map(|p| {
            let entries: Map<String, Value> = p
                .entries
                .iter()
                .map(|(key, e)| (name(key), entry(e)))
                .collect();
            json!({"sequence": p.sequence, "issue": p.issue, "markets": p.markets,
                   "bundle": p.bundle, "asked_seq": p.asked_seq, "asked_ts": p.asked_ts,
                   "attempts": p.attempts, "file_seq": p.file_seq, "file_ts": p.file_ts,
                   "entries": entries})
        });
        let paused: Map<String, Value> = self
            .paused
            .iter()
            .map(|(market, p)| {
                let value = json!({"reason": p.reason, "ts": p.ts, "sequence": p.sequence,
                                   "day": p.day});
                (market.clone(), value)
            })
            .collect();
        let file = self.price_file.as_ref().map(|file| {
            let rows: Map<String, Value> = file
                .rows
                .iter()
                .map(|(key, row)| {
                    let mut value = json!({"fair": row.fair.to_string(),
                        "daily_move_bits": format!("{:016x}", row.daily_move.to_bits()),
                        "roll_per_day": row.roll_per_day.to_string(),
                        "floor": row.floor.map(|f| f.to_string()), "window_days": row.window_days});
                    // said only where the flow adapter widened, so a file without it digests
                    // as it always has
                    if row.spread_scale != 1.0 {
                        value["spread_scale_bits"] =
                            json!(format!("{:016x}", row.spread_scale.to_bits()));
                    }
                    (name(key), value)
                })
                .collect();
            json!({"issue": file.issue, "sha256": file.sha256, "seq": file.seq, "ts": file.ts,
                   "rows": rows})
        });
        let hedged: Map<String, Value> = self
            .hedged
            .iter()
            .map(|((venue, contract), lots)| (format!("{venue} {contract}"), json!(lots)))
            .collect();
        let days: Map<String, Value> = self
            .feed
            .days
            .iter()
            .map(|((record, market), date)| (format!("{record} {market}"), json!(date)))
            .collect();
        json!({
            "ts": self.ts, "seq": self.seq, "day": self.day, "counts": self.counts,
            "price_file": file, "price_files": self.price_files,
            "price_file_error": self.price_file_error,
            "slot": self.slot, "slot_ts": self.slot_ts, "bundles": self.bundles,
            "first_slot": self.first_slot.map(|(slot, ts)| json!([slot, ts])),
            "sequence": self.sequence, "landed_ts": self.landed_ts, "published": published,
            "published_file_seq": self.published_file_seq,
            "published_file_ts": self.published_file_ts, "pending": pending,
            "last_asked_ts": self.last_asked_ts, "updates_landed": self.updates_landed,
            "updates_failed": self.updates_failed, "failures": self.failures,
            "last_failure": self.last_failure.as_ref().map(|(ts, m, r)| json!([ts, m, r])),
            "paused": paused, "books": books, "positions": positions, "hedged": hedged,
            "feed": {"runs": self.feed.runs, "hours": self.feed.hours, "days": days,
                     "unpriced_since": self.feed.unpriced_since,
                     "unpriced_run_since": self.feed.unpriced_run_since,
                     "last_input_ts": self.feed.last_input_ts},
            "bad_events": self.bad_events, "last_bad_event": self.last_bad_event,
        })
    }

    /// A fingerprint of the whole state. Two replays agree exactly when these match.
    pub fn digest(&self) -> String {
        sha256_hex(canonical(&self.to_json()).as_bytes())
    }
}
