//! The simulator: the maker rerun over a captured log, with traders added.
//!
//! A capture gives the world as it happened: the clock, the slots, each price
//! file the model wrote and when. The simulator plays that back through the
//! same maker and the same program rules the live session uses, drops the
//! capture's own fills and decisions, and adds two kinds of trader:
//!
//! - **Uninformed.** They arrive at random, as the quoting rule itself
//!   assumes: at a rate that falls off with how far the price they are shown
//!   sits from fair value, `A * exp(-k * distance)`. They trade one lot.
//! - **Informed.** They know the next price file some minutes before the house
//!   does, as a trader who reads a forecast release early would. From then
//!   until the house's update for it lands they buy whatever is priced below
//!   the new fair value and sell whatever is priced above it. Once the house
//!   has caught up they trade back out, a lot a tick, and keep the difference.
//!
//! All randomness comes from one seed, so the same seed and the same capture
//! give the same result, byte for byte. The result is the house's profit by
//! market, split by who it was made from, and the simulated session as a log
//! that replays like any other.
//!
//! What it is not: reconciled with real flow. There is none yet. The arrival
//! rate and the informed traders' lead are settings to explore, not
//! measurements.
//!
//! One thing can be measured and is: when forecast runs become public.
//! [`synthetic_arrivals`] makes a capture in which each model's runs arrive at
//! times drawn from those the watcher has logged, the feed says so after a
//! delay it has also logged, and the house reprices after each. The capture
//! says when each price file's forecast became public, so the informed trader
//! is one who reads a run at that moment and not one who is a fixed time ahead.
//!
//! With `SimSettings::collateral` set, every position also posts margin and is
//! held to the collateral rules ([`collateral`]). Without it nothing here
//! changes.

pub mod collateral;

use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use maker_log::decimal::{Lots, Price, format_wide};
use maker_log::serde_json::{Value, json};
use maker_log::{Action, Body, Event, Machine, body, digest};
use maker_pricing::{GUARD_NONE, guard};
use maker_reconcile::{Maker, Settings};
use maker_run::chain::{ChainResult, PaperChain};
use maker_state::testing::{MemoryFiles, Session};
use maker_state::{DAY_NS, Files, Key, PriceFile};
use whether_program_core::{Order, Side};

use collateral::{CollateralReport, CollateralSettings, Forced, Ledger};

const SECOND_NS: u64 = 1_000_000_000;

/// A small seeded generator (SplitMix64 to seed, xoshiro256** to draw), kept
/// here so the numbers are the same on every machine and in every version.
#[derive(Debug, Clone)]
pub struct Rng {
    s: [u64; 4],
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        let mut z = seed;
        let mut next = || {
            z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            x ^ (x >> 31)
        };
        Rng {
            s: [next(), next(), next(), next()],
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        let result = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        result
    }

    /// A number in [0, 1).
    pub fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A whole number in [0, n).
    pub fn below(&mut self, n: usize) -> usize {
        (self.uniform() * n as f64) as usize % n.max(1)
    }

    /// A standard normal draw (Box and Muller).
    pub fn normal(&mut self) -> f64 {
        let u = 1.0 - self.uniform();
        let v = self.uniform();
        libm::sqrt(-2.0 * libm::log(u)) * libm::cos(2.0 * core::f64::consts::PI * v)
    }

    /// A Poisson count with mean `rate`.
    pub fn poisson(&mut self, rate: f64) -> u64 {
        if rate <= 0.0 {
            return 0;
        }
        if rate > 30.0 {
            // far above anything one tick sees: the normal is close enough
            return (rate + libm::sqrt(rate) * self.normal()).round().max(0.0) as u64;
        }
        let limit = libm::exp(-rate);
        let (mut count, mut product) = (0u64, self.uniform());
        while product > limit {
            count += 1;
            product *= self.uniform();
        }
        count
    }
}

/// What the simulator adds to a capture.
#[derive(Debug, Clone, PartialEq)]
pub struct SimSettings {
    pub seed: u64,
    /// Uninformed arrivals a day, per market, tenor and side, at zero distance
    /// from fair value. `None` takes the price file's own `arrival` setting.
    pub uninformed_per_day: Option<f64>,
    /// How fast the uninformed lose interest as the price moves away from
    /// fair value, per daily move. `None` takes the price file's own
    /// `fill_decay`, which is what the quoting rule assumes of them. Set it to
    /// hold the traders still while the house's settings are changed.
    pub uninformed_decay: Option<f64>,
    /// How long before the house an informed trader knows the next price file.
    /// For a file named in `public_at` it is how long before the forecast is
    /// public instead.
    pub informed_lead_secs: u64,
    /// When the forecast behind a price file became public, by the file's own
    /// time in the capture ([`synthetic_arrivals`] gives it). An informed
    /// trader knows such a file from then, less `informed_lead_secs`: with a
    /// lead of zero that is a trader who reads each run the moment it is
    /// public. A file not named here is known `informed_lead_secs` before the
    /// house has it.
    pub public_at: BTreeMap<u64, u64>,
    /// The chance that a given market and tenor is traded on at a release.
    pub informed_share: f64,
    /// The most an informed trader does in one tick, in thousandths of a lot.
    pub informed_clip: i64,
    /// How much better than the new fair value a price must be before an
    /// informed trader takes it, in half spreads of the market at rest. Zero
    /// is a trader who takes anything that pays at all, and then gives the
    /// spread back on the way out. One is a trader who deals only when the
    /// round trip pays.
    pub informed_min_edge: f64,
    /// How long the house's update takes to land.
    pub land_after_secs: u64,
    /// The chance that an update does not land.
    pub update_failure_rate: f64,
    pub maker: Settings,
    /// The collateral rules and what they assume of traders. `None` is the
    /// simulator as it was: no margin, no mark, no liquidation.
    pub collateral: Option<CollateralSettings>,
}

impl Default for SimSettings {
    fn default() -> Self {
        SimSettings {
            seed: 1,
            uninformed_per_day: None,
            uninformed_decay: None,
            informed_lead_secs: 300,
            public_at: BTreeMap::new(),
            informed_share: 0.25,
            informed_clip: 1_000,
            informed_min_edge: 0.0,
            land_after_secs: 1,
            update_failure_rate: 0.0,
            maker: Settings::default(),
            collateral: None,
        }
    }
}

/// One market's result, over its tenors, in lots times one daily move of fair
/// value so that markets in different units can be set side by side.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MarketResult {
    pub market: String,
    pub fills: u64,
    /// Lots traded, in thousandths.
    pub volume: i64,
    pub house_profit: f64,
    pub from_uninformed: f64,
    pub from_informed: f64,
    /// The largest position the house held in any tenor, in thousandths.
    pub peak_inventory: i64,
    /// The house's profit in the market's own unit times lots, by tenor.
    pub by_tenor: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub settings: SimSettings,
    pub events: usize,
    pub ticks: u64,
    pub price_files: u64,
    pub updates_landed: u64,
    pub updates_failed: u64,
    pub pauses: u64,
    pub uninformed_fills: u64,
    pub informed_fills: u64,
    pub refused: u64,
    /// How long the guard's wider spread was the one on chain, in seconds.
    pub guard_wide_secs: u64,
    pub markets: Vec<MarketResult>,
    /// A fingerprint of what the maker decided, and of the state it ended in.
    pub decisions: String,
    pub state: String,
    /// What the collateral rules did, when they were on.
    pub collateral: Option<CollateralReport>,
}

impl Report {
    pub fn house_profit(&self) -> f64 {
        self.markets.iter().map(|m| m.house_profit).sum()
    }

    pub fn to_json(&self) -> Value {
        let s = &self.settings;
        let markets: Vec<Value> = self
            .markets
            .iter()
            .map(|m| {
                json!({"market": m.market, "fills": m.fills, "volume": Lots(m.volume).to_string(),
                       "house_profit": round(m.house_profit), "from_uninformed": round(m.from_uninformed),
                       "from_informed": round(m.from_informed),
                       "peak_inventory": Lots(m.peak_inventory).to_string(), "by_tenor": m.by_tenor})
            })
            .collect();
        let mut report = json!({
            "simulated": true,
            "unit": "lots times one daily move of fair value",
            "settings": {"seed": s.seed, "uninformed_per_day": s.uninformed_per_day,
                         "uninformed_decay": s.uninformed_decay,
                         "informed_lead_secs": s.informed_lead_secs, "informed_share": s.informed_share,
                         "informed_clip": Lots(s.informed_clip).to_string(),
                         "informed_min_edge": s.informed_min_edge,
                         "land_after_secs": s.land_after_secs,
                         "update_failure_rate": s.update_failure_rate,
                         "publish_threshold": s.maker.publish_threshold},
            "events": self.events, "ticks": self.ticks, "price_files": self.price_files,
            "updates_landed": self.updates_landed, "updates_failed": self.updates_failed,
            "pauses": self.pauses, "uninformed_fills": self.uninformed_fills,
            "informed_fills": self.informed_fills, "refused": self.refused,
            "guard_wide_secs": self.guard_wide_secs,
            "house_profit": round(self.house_profit()),
            "from_uninformed": round(self.markets.iter().map(|m| m.from_uninformed).sum()),
            "from_informed": round(self.markets.iter().map(|m| m.from_informed).sum()),
            "markets": markets, "decisions": self.decisions, "state": self.state,
        });
        if let Some(collateral) = &self.collateral {
            report["collateral"] = collateral.to_json();
        }
        report
    }

    pub fn markdown(&self) -> String {
        let s = &self.settings;
        let total_u: f64 = self.markets.iter().map(|m| m.from_uninformed).sum();
        let total_i: f64 = self.markets.iter().map(|m| m.from_informed).sum();
        let mut lines = vec![
            "# Simulated flow against the house".to_string(),
            String::new(),
            format!(
                "The maker and the program's rules rerun over a captured log of {} events ({} price \
                 files), with traders added from seed {}. Uninformed traders arrive at the rate the \
                 quoting rule assumes and trade one lot. Informed traders know each new price file \
                 {} seconds before the house and trade {:.0}% of markets and tenors at each release.{} \
                 An update takes {} s to land. Profit is the house's, in lots times one daily move \
                 of fair value. This is not reconciled with real flow: there is none yet.",
                self.events, self.price_files, s.seed, s.informed_lead_secs, s.informed_share * 100.0,
                if s.informed_min_edge > 0.0 {
                    format!(
                        " They take a price only when it beats the new fair value by {} half \
                         spread(s).",
                        s.informed_min_edge
                    )
                } else {
                    String::new()
                },
                s.land_after_secs
            ),
            String::new(),
            "| Market | Fills | Lots | House profit | From uninformed | From informed | Largest inventory |".to_string(),
            "| --- | --- | --- | --- | --- | --- | --- |".to_string(),
        ];
        for m in &self.markets {
            lines.push(format!(
                "| {} | {} | {} | {:+.2} | {:+.2} | {:+.2} | {} |",
                m.market,
                m.fills,
                Lots(m.volume),
                m.house_profit,
                m.from_uninformed,
                m.from_informed,
                Lots(m.peak_inventory)
            ));
        }
        lines.push(format!(
            "| all | {} | {} | {:+.2} | {:+.2} | {:+.2} | |",
            self.uninformed_fills + self.informed_fills,
            Lots(self.markets.iter().map(|m| m.volume).sum()),
            self.house_profit(),
            total_u,
            total_i
        ));
        lines.push(String::new());
        lines.push(format!(
            "{} updates landed and {} failed. {} pauses. {} orders were refused by the slot cap, the \
             inventory limit or a pause.",
            self.updates_landed, self.updates_failed, self.pauses, self.refused
        ));
        if self.guard_wide_secs > 0 {
            lines.push(format!(
                "The guard's wider spread was on chain for {:.1} hours.",
                self.guard_wide_secs as f64 / 3_600.0
            ));
        }
        let mut text = lines.join("\n") + "\n";
        if let Some(collateral) = &self.collateral {
            text.push_str(&collateral.markdown());
        }
        text
    }
}

fn round(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

/// The simulated session: the report, and the log it wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub report: Report,
    pub log: Vec<Event>,
}

/// The event types a capture is played back from: what the world did,
/// whatever the maker of that day made of it.
const WORLD: [&str; 6] = [
    "clock.tick",
    "chain.slot",
    "price.file",
    "forecast.run",
    "obs.hour",
    "record.day",
];

struct Sim<F: Files> {
    maker: Maker<F>,
    chain: PaperChain,
    session: Session,
    rng: Rng,
    settings: SimSettings,
    landing: VecDeque<(u64, ChainResult)>,
    decided: Vec<(u64, Action)>,
    peak: BTreeMap<Key, i64>,
    uninformed_fills: u64,
    informed_fills: u64,
    refused: u64,
    pauses: u64,
    /// The collateral rules' books, when they are on, and the draws for how
    /// long each holder holds: apart from the rest, so they disturb nothing.
    ledger: Option<Ledger>,
    holding: Rng,
    opened: u64,
    /// When the platform's terms for the newest price file land: with the house's update.
    terms_due: Option<u64>,
    /// By update: whether it carried the guard's width.
    widths: BTreeMap<u64, bool>,
    /// Whether the update in force carries the guard's width, and for how long one has.
    wide: bool,
    wide_ns: u64,
}

impl<F: Files> Sim<F> {
    fn emit(&mut self, ts: u64, kind: &str, source: &str, body: Body) {
        let event = self.session.push(ts, kind, source, body);
        for action in self.maker.update(&event) {
            let logged = self
                .session
                .push(ts, &action.kind, "maker", action.body.clone());
            self.maker.update(&logged);
            self.carry_out(ts, &action);
            self.decided.push((event.seq, action));
        }
    }

    fn carry_out(&mut self, ts: u64, action: &Action) {
        let market = action
            .body
            .get("market")
            .and_then(Value::as_str)
            .unwrap_or("");
        match action.kind.as_str() {
            "action.publish_update" => {
                let pending = self
                    .maker
                    .pending_entries()
                    .map(|(seq, entries)| (seq, entries.clone()));
                let file = self.maker.state.price_file.clone();
                if let (Some((sequence, entries)), Some(file)) = (pending, file) {
                    if self.rng.uniform() < self.settings.update_failure_rate {
                        self.chain.fail_next_updates(
                            1,
                            "all",
                            "simulated: the update did not land",
                        );
                    }
                    let widened =
                        guard(&self.maker.state, &self.settings.maker.schedule) > GUARD_NONE;
                    self.widths.insert(sequence, widened);
                    self.chain.publish_update(ts, sequence, &entries, &file);
                    let due = ts + self.settings.land_after_secs * SECOND_NS;
                    for result in self.chain.results() {
                        self.landing.push_back((due, result));
                    }
                }
            }
            "action.pause_market" => {
                self.pauses += 1;
                self.chain.set_paused(market, true);
            }
            "action.resume_market" => self.chain.set_paused(market, false),
            _ => {}
        }
    }

    fn land(&mut self, ts: u64) {
        while self.landing.front().is_some_and(|(due, _)| *due <= ts) {
            let (_, result) = self.landing.pop_front().expect("checked above");
            if let Some(ledger) = self.ledger.as_mut() {
                ledger.landed(); // the house's fair value may have changed: so may the marks
            }
            match result {
                ChainResult::Landed { sequence, slot } => {
                    if let Some(widened) = self.widths.remove(&sequence) {
                        self.wide = widened;
                    }
                    self.emit(
                        ts,
                        "chain.update_landed",
                        "chain",
                        body! {"sequence": sequence, "slot": slot},
                    )
                }
                ChainResult::Failed {
                    sequence,
                    market,
                    reason,
                } => {
                    self.widths.remove(&sequence);
                    self.emit(
                        ts,
                        "chain.update_failed",
                        "chain",
                        body! {"sequence": sequence, "market": market, "reason": reason},
                    )
                }
            }
        }
    }

    /// Try one order. True if any of it filled.
    fn order(&mut self, ts: u64, key: &Key, side: Side, lots: i64, trader: &str) -> bool {
        let position = self.maker.state.position(trader, key);
        let filled = match self.ledger.as_mut() {
            // with collateral the trade is the program's whole `trade`: the fill, the margin,
            // the pool's cover and the fee, or nothing
            Some(ledger) => self.chain.markets.get_mut(key).and_then(|market| {
                ledger
                    .trade(
                        key,
                        trader,
                        side,
                        lots,
                        position,
                        market,
                        maker_run::chain::slot_at(ts),
                    )
                    .ok()
            }),
            None => {
                let order = Order {
                    side,
                    lots,
                    limit_price: None,
                    expected_sequence: None,
                    position,
                };
                self.chain.trade(ts, key, &order).ok()
            }
        };
        let Some(filled) = filled else {
            self.refused += 1;
            return false;
        };
        self.filled(
            ts,
            key,
            side,
            filled.lots,
            filled.price,
            trader,
            filled.sequence,
        );
        true
    }

    /// Log a fill, as the chain would report it, and let the maker see it.
    #[allow(clippy::too_many_arguments)]
    fn filled(
        &mut self,
        ts: u64,
        key: &Key,
        side: Side,
        lots: i64,
        price: i64,
        trader: &str,
        sequence: u64,
    ) {
        let side = if side == Side::Buy { "buy" } else { "sell" };
        self.emit(
            ts,
            "paper.fill",
            "sim",
            body! {"market": key.market.as_str(), "tenor": key.tenor.as_str(), "side": side,
            "lots": Lots(lots).to_string(), "price": Price(price).to_string(),
            "trader": trader, "sequence": sequence},
        );
        let held = self.maker.state.inventory(key).abs();
        let peak = self.peak.entry(key.clone()).or_insert(0);
        *peak = (*peak).max(held);
    }

    /// The platform's part of a new price file, under the collateral rules.
    fn publish_terms(&mut self, ts: u64) {
        if let (Some(ledger), Some(file)) = (self.ledger.as_mut(), &self.maker.state.price_file) {
            ledger.publish(file, ts);
        }
    }

    /// What keepers and holders do at a tick under the collateral rules: funding at the day,
    /// the marks, liquidations, winners closed against a short pool, and holders whose time
    /// has come trading out.
    fn keep(&mut self, ts: u64) {
        let slot = maker_run::chain::slot_at(ts);
        if self.terms_due.is_some_and(|due| due <= ts) {
            self.terms_due = None;
            self.publish_terms(ts);
        }
        let Some(ledger) = self.ledger.as_mut() else {
            return;
        };
        ledger.clock(ts);
        ledger.marks(ts, &self.chain.markets, slot);
        let mut forced: Vec<Forced> = ledger.liquidate(&mut self.chain.markets, slot);
        forced.extend(ledger.reduce(&mut self.chain.markets));
        let leaving = ledger.leaving(ts);
        for fill in forced {
            self.filled(
                ts,
                &fill.key,
                fill.side,
                fill.lots,
                fill.price,
                &fill.trader,
                fill.sequence,
            );
        }
        for (trader, key) in leaving {
            let lots = self.maker.state.position(&trader, &key);
            if lots == 0 {
                continue; // liquidated away, or closed against a short pool
            }
            let side = if lots > 0 { Side::Sell } else { Side::Buy };
            self.order(ts, &key, side, lots.abs(), &trader);
            // refused, or filled in part: they try again in a minute
            if self.maker.state.position(&trader, &key) != 0
                && let Some(ledger) = self.ledger.as_mut()
            {
                ledger.hold(ts, 60 * SECOND_NS, &trader, &key);
            }
        }
    }

    fn uninformed(&mut self, ts: u64, elapsed: u64) {
        let Some(file) = self.maker.state.price_file.clone() else {
            return;
        };
        let keys: Vec<Key> = self.chain.markets.keys().cloned().collect();
        if keys.is_empty() {
            return;
        }
        let per_day = self
            .settings
            .uninformed_per_day
            .unwrap_or(file.quoting.arrival);
        let decay = self
            .settings
            .uninformed_decay
            .unwrap_or(file.quoting.fill_decay);
        let days = elapsed.min(3_600 * SECOND_NS) as f64 / DAY_NS as f64;
        let arrivals = self.rng.poisson(per_day * days * 2.0 * keys.len() as f64);
        for _ in 0..arrivals {
            let key = keys[self.rng.below(keys.len())].clone();
            let side = if self.rng.uniform() < 0.5 {
                Side::Buy
            } else {
                Side::Sell
            };
            let accept = self.rng.uniform();
            let (Some(row), Some(market)) = (file.rows.get(&key), self.chain.markets.get(&key))
            else {
                continue;
            };
            let order = Order {
                side,
                lots: 1_000,
                limit_price: None,
                expected_sequence: None,
                position: 0,
            };
            let Ok(quote) = market.quote(maker_run::chain::slot_at(ts), &order) else {
                self.refused += 1;
                continue;
            };
            // the further the price from fair, in daily moves, the fewer who take it: a taker
            // fee is that much further
            let fee = self.ledger.as_ref().map_or(0.0, Ledger::fee_moves);
            let distance = (quote.price - market.fair).abs() as f64 / 1e6 / row.daily_move + fee;
            if accept < libm::exp(-decay * distance) {
                if self.ledger.is_none() {
                    let trader = format!("uninformed{:02}", self.uninformed_fills % 50);
                    if self.order(ts, &key, side, 1_000, &trader) {
                        self.uninformed_fills += 1;
                    }
                    continue;
                }
                // with collateral each arrival is a trader of its own, who opens one lot,
                // holds it for a while and closes it
                let trader = format!("u{:07}", self.opened);
                if self.order(ts, &key, side, 1_000, &trader) {
                    self.uninformed_fills += 1;
                    self.opened += 1;
                    let wait = -libm::log(1.0 - self.holding.uniform());
                    if let Some(ledger) = self.ledger.as_mut() {
                        let hold = wait * ledger.settings.hold_days * DAY_NS as f64;
                        ledger.hold(ts, hold as u64, &trader, &key);
                    }
                }
            }
        }
    }

    /// Trade against the house on what the next price file will say.
    fn informed(&mut self, ts: u64, next: &PriceFile, chosen: &[Key], trader: &str) {
        for key in chosen {
            let Some(row) = next.rows.get(key) else {
                continue;
            };
            // the edge asked for, in millionths of the unit: so many of the half spreads
            // this market has with a flat book and no widening
            let need = (self.settings.informed_min_edge
                * whether_fill::half_spread(row.quote_move(), &next.quoting)
                * 1e6)
                .round()
                .max(0.0) as i64;
            let mut left = self.settings.informed_clip;
            while left > 0 {
                let lots = left.min(1_000);
                let Some(market) = self.chain.markets.get(key) else {
                    break;
                };
                // the side the new fair value says to take, if the price for it still pays
                let side = if row.fair.0 > market.fair {
                    Side::Buy
                } else {
                    Side::Sell
                };
                let order = Order {
                    side,
                    lots,
                    limit_price: None,
                    expected_sequence: None,
                    position: self.maker.state.position(trader, key),
                };
                let pays = match market.quote(maker_run::chain::slot_at(ts), &order) {
                    Ok(quote) if side == Side::Buy => quote.price.saturating_add(need) < row.fair.0,
                    Ok(quote) => quote.price.saturating_sub(need) > row.fair.0,
                    Err(_) => {
                        self.refused += 1; // the slot cap, the inventory limit or a pause
                        false
                    }
                };
                if !pays || !self.order(ts, key, side, lots, trader) {
                    break;
                }
                self.informed_fills += 1;
                left -= lots;
            }
        }
    }

    /// Informed traders from earlier releases trade back out: the house has the
    /// news now, so there is nothing left in holding the position.
    fn unwind(&mut self, ts: u64, current: &str) {
        let open: Vec<(String, Key, i64)> = self
            .maker
            .state
            .positions
            .iter()
            .filter(|(trader, _)| trader.starts_with("informed") && trader.as_str() != current)
            .flat_map(|(trader, held)| {
                held.iter()
                    .filter(|(_, position)| position.lots != 0)
                    .map(|(key, position)| (trader.clone(), key.clone(), position.lots))
            })
            .collect();
        for (trader, key, lots) in open {
            let side = if lots > 0 { Side::Sell } else { Side::Buy };
            let size = lots.abs().min(self.settings.informed_clip.max(1));
            if self.order(ts, &key, side, size, &trader) {
                self.informed_fills += 1;
            }
        }
    }
}

/// Rerun the maker over a capture with simulated traders.
///
/// `capture` is a session's events in order, from one file or several. Only
/// what the world did is taken from it. `files` reads the price files its
/// `price.file` events name.
pub fn simulate<F: Files + Clone>(
    capture: &[Event],
    files: F,
    settings: SimSettings,
) -> Result<Outcome, String> {
    let world: Vec<&Event> = capture
        .iter()
        .filter(|event| WORLD.contains(&event.kind.as_str()))
        .collect();
    // every price file the capture names, in order, for the traders who see them early
    let mut upcoming: VecDeque<(u64, Rc<PriceFile>)> = VecDeque::new();
    for event in world.iter().filter(|event| event.kind == "price.file") {
        let (path, sha256) = (
            event.text("path").map_err(|e| e.to_string())?,
            event.text("sha256").map_err(|e| e.to_string())?,
        );
        let bytes = files.read(path)?;
        upcoming.push_back((
            event.ts,
            Rc::new(PriceFile::parse(&bytes, sha256, path, event.seq, event.ts)?),
        ));
    }
    let price_files = upcoming.len() as u64;
    let mut sim = Sim {
        maker: Maker::new(settings.maker.clone(), files),
        chain: PaperChain::new(),
        session: Session::new(),
        rng: Rng::new(settings.seed),
        settings: settings.clone(),
        landing: VecDeque::new(),
        decided: Vec::new(),
        peak: BTreeMap::new(),
        uninformed_fills: 0,
        informed_fills: 0,
        refused: 0,
        pauses: 0,
        ledger: settings.collateral.clone().map(Ledger::new).transpose()?,
        holding: Rng::new(settings.seed ^ 0x0C01_1A7E_4A1D),
        opened: 0,
        terms_due: None,
        widths: BTreeMap::new(),
        wide: false,
        wide_ns: 0,
    };
    let lead = settings.informed_lead_secs * SECOND_NS;
    let (mut ticks, mut last_tick) = (0u64, None::<u64>);
    let mut chosen: Option<(u64, Vec<Key>)> = None;
    let mut release = 0u64;
    for event in world {
        let ts = event.ts;
        sim.land(ts);
        sim.emit(ts, &event.kind, &event.source, event.body.clone());
        if event.kind == "price.file" {
            // the house has it now: the traders who had it early have no edge left in it
            // once its update lands, and the next file becomes the one to know
            while upcoming.front().is_some_and(|(at, _)| *at <= ts) {
                upcoming.pop_front();
            }
            chosen = None;
            release += 1;
            // the platform publishes its terms from the same file, and they take as long to
            // land as the house's update does
            sim.terms_due = Some(ts + settings.land_after_secs * SECOND_NS);
        }
        if event.kind != "clock.tick" {
            continue;
        }
        ticks += 1;
        sim.keep(ts);
        let elapsed = last_tick.map_or(0, |before| ts - before);
        last_tick = Some(ts);
        if sim.wide {
            sim.wide_ns += elapsed;
        }
        sim.uninformed(ts, elapsed);
        let trader = format!("informed{release:04}");
        sim.unwind(ts, &trader);
        if let Some((at, next)) = upcoming.front().cloned()
            && match settings.public_at.get(&at) {
                // the forecast behind it is public, or will be within the trader's lead
                Some(public) => ts + lead >= *public,
                None => lead > 0 && ts + lead >= at,
            }
        {
            if chosen.as_ref().is_none_or(|(of, _)| *of != at) {
                let keys: Vec<Key> = next
                    .rows
                    .keys()
                    .filter(|_| sim.rng.uniform() < settings.informed_share)
                    .cloned()
                    .collect();
                chosen = Some((at, keys));
            }
            let keys = chosen
                .as_ref()
                .map(|(_, keys)| keys.clone())
                .unwrap_or_default();
            sim.informed(ts, &next, &keys, &trader);
        }
    }

    let state = &sim.maker.state;
    let mut markets: BTreeMap<String, MarketResult> = BTreeMap::new();
    for (key, book) in &state.books {
        let Some(row) = state
            .price_file
            .as_ref()
            .and_then(|file| file.rows.get(key))
        else {
            continue;
        };
        // millionths of a unit times thousandths of a lot, into lots times daily moves
        let moves = |value: i128| value as f64 / 1e9 / row.daily_move;
        let result = markets
            .entry(key.market.clone())
            .or_insert_with(|| MarketResult {
                market: key.market.clone(),
                ..MarketResult::default()
            });
        let house = state.house_pnl(key).unwrap_or(0);
        result.fills += book.fills;
        result.volume += book.volume;
        result.house_profit += moves(house);
        result.peak_inventory = result
            .peak_inventory
            .max(sim.peak.get(key).copied().unwrap_or(0));
        result
            .by_tenor
            .insert(key.tenor.clone(), format_wide(house, 9));
        for (trader, held) in &state.positions {
            if held.contains_key(key) {
                let theirs = moves(state.trader_pnl(trader, key).unwrap_or(0));
                if trader.starts_with("informed") {
                    result.from_informed -= theirs;
                } else {
                    result.from_uninformed -= theirs;
                }
            }
        }
    }
    let report = Report {
        settings,
        events: sim.session.events.len(),
        ticks,
        price_files,
        updates_landed: state.updates_landed,
        updates_failed: state.updates_failed,
        pauses: sim.pauses,
        uninformed_fills: sim.uninformed_fills,
        informed_fills: sim.informed_fills,
        refused: sim.refused,
        guard_wide_secs: sim.wide_ns / SECOND_NS,
        markets: markets.into_values().collect(),
        decisions: digest(&sim.decided),
        state: state.digest(),
        collateral: sim.ledger.as_ref().map(Ledger::report),
    };
    Ok(Outcome {
        report,
        log: sim.session.events,
    })
}

/// A made-up capture, for when no real one exists yet: the clock, the slots
/// and a new price file every `every_secs`, each fair value a random step from
/// the last, sized by that market's own daily move. The roll is set to zero,
/// since a walk with no drift has no calendar drift for funding to cancel.
/// Everything else in a row is kept from the base file. It is synthetic and
/// says nothing about weather.
pub fn synthetic_capture(
    base: &[u8],
    start: u64,
    days: u64,
    tick_secs: u64,
    every_secs: u64,
    seed: u64,
) -> Result<(Vec<Event>, Rc<MemoryFiles>), String> {
    synthetic_capture_delayed(base, start, days, tick_secs, every_secs, 0, seed)
}

/// [`synthetic_capture`] with the house running late: every price file after
/// the first arrives `delay_secs` later than it otherwise would. With a start
/// at midnight UTC and a file every six hours, the files then land that long
/// after the scheduled releases, as a pricing job that starts some minutes
/// past the hour does. An informed trader whose lead is the delay is one who
/// reads the forecast at its release.
pub fn synthetic_capture_delayed(
    base: &[u8],
    start: u64,
    days: u64,
    tick_secs: u64,
    every_secs: u64,
    delay_secs: u64,
    seed: u64,
) -> Result<(Vec<Event>, Rc<MemoryFiles>), String> {
    synthetic(
        base,
        &Synthetic {
            start,
            days,
            tick_secs,
            every_secs,
            delay_secs,
            notice_secs: None,
            seed,
        },
    )
}

/// How a synthetic capture is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Synthetic {
    /// When the capture begins, in nanoseconds since 1970.
    pub start: u64,
    pub days: u64,
    pub tick_secs: u64,
    /// How far apart the price files are.
    pub every_secs: u64,
    /// How late the house is: every price file after the first arrives this
    /// long after the forecast it prices became public.
    pub delay_secs: u64,
    /// How long after a forecast becomes public the feed says so, with a
    /// `forecast.run` event. `None` is a feed that never does. It cannot be
    /// longer than the delay: the notice comes before the prices made from it.
    pub notice_secs: Option<u64>,
    pub seed: u64,
}

/// A synthetic capture: [`synthetic_capture_delayed`], and with a notice, a
/// `forecast.run` event from the feed after each forecast becomes public and
/// before the house's price file for it.
pub fn synthetic(base: &[u8], plan: &Synthetic) -> Result<(Vec<Event>, Rc<MemoryFiles>), String> {
    let Synthetic {
        start,
        days,
        tick_secs,
        every_secs,
        delay_secs,
        notice_secs,
        seed,
    } = plan.clone();
    if notice_secs.is_some_and(|notice| notice > delay_secs) {
        return Err(
            "the feed's notice of a forecast cannot come after the house's prices for it".into(),
        );
    }
    let mut file: Value = maker_log::serde_json::from_slice(base).map_err(|e| e.to_string())?;
    let issue = file["issue"].as_str().unwrap_or("synthetic").to_string();
    for row in file["rows"]
        .as_array_mut()
        .ok_or("the base price file has no rows")?
    {
        row["roll_per_day"] = json!(0.0);
    }
    let files = Rc::new(MemoryFiles::new());
    let mut session = Session::new();
    let mut rng = Rng::new(seed ^ 0x5EED_CA97);
    let (tick, every) = (tick_secs.max(1) * SECOND_NS, every_secs.max(1) * SECOND_NS);
    let step = libm::sqrt(every_secs as f64 / 86_400.0);
    let end = start + days * DAY_NS;
    let (mut ts, mut next_file, mut next_slot) = (start, start + tick, start);
    let mut late = delay_secs * SECOND_NS;
    let mut next_notice: Option<u64> = None;
    while ts <= end {
        session.tick(ts);
        if next_notice.is_some_and(|at| ts >= at) {
            next_notice = None;
            session.push(
                ts,
                "forecast.run",
                "feed",
                body! {"model": "synthetic", "run": maker_run::runner::iso(ts),
                "path": "", "sha256": ""},
            );
        }
        if ts >= next_slot {
            let slot = maker_run::chain::slot_at(ts);
            session.slot(ts, slot, maker_run::chain::takes_bundles(slot));
            next_slot = ts + 5 * SECOND_NS.max(tick);
        }
        if ts >= next_file {
            let bytes = maker_log::serde_json::to_vec(&file).map_err(|e| e.to_string())?;
            session.price_file(ts, &files, &issue, bytes);
            // only the first gap is longer: after it the files are `every` apart again
            next_file = ts + every + std::mem::take(&mut late);
            // the forecast that file prices becomes public `delay` before it
            next_notice =
                notice_secs.map(|notice| next_file - delay_secs * SECOND_NS + notice * SECOND_NS);
            walk(&mut file, step, None, &mut rng)?;
        }
        ts += tick;
    }
    Ok((session.events, files))
}

/// Move every fair value of a price file by a random step: `step` daily moves
/// of that market, times a standard normal draw, and never below its floor.
/// A tenor named in `by_tenor` takes the step given for it there instead.
fn walk(
    file: &mut Value,
    step: f64,
    by_tenor: Option<&BTreeMap<String, f64>>,
    rng: &mut Rng,
) -> Result<(), String> {
    for row in file["rows"]
        .as_array_mut()
        .ok_or("the base price file has no rows")?
    {
        let (Some(fair), Some(daily)) = (row["fair"].as_f64(), row["daily_move"].as_f64()) else {
            continue;
        };
        let step = by_tenor
            .zip(row["anchor"].as_str())
            .and_then(|(steps, tenor)| steps.get(tenor))
            .copied()
            .unwrap_or(step);
        let mut moved = fair + daily * step * rng.normal();
        if let Some(floor) = row["floor"].as_f64() {
            moved = moved.max(floor);
        }
        row["fair"] = json!((moved * 1e6).round() / 1e6);
    }
    Ok(())
}

/// One model's run at one hour of the day, and how long after it starts it
/// has been seen to become public.
#[derive(Debug, Clone, PartialEq)]
pub struct RunGroup {
    pub model: String,
    /// The hour of the day, UTC, at which the run starts.
    pub run_hour: u32,
    /// The waits seen, in seconds from the run's start to its being public.
    pub waits_secs: Vec<u64>,
    /// How far one of these runs moves a fair value, by tenor, in daily moves
    /// of the market: the size seen (`python -m wat reprices`). A tenor not
    /// named here, and every tenor when this is empty, takes an even share of
    /// one daily move a day.
    pub moves: BTreeMap<String, f64>,
}

/// How a capture of forecast arrivals is made.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrivals {
    /// When the capture begins, in nanoseconds since 1970.
    pub start: u64,
    pub days: u64,
    pub tick_secs: u64,
    /// The runs that arrive each day. Each one's wait is drawn from its own.
    pub groups: Vec<RunGroup>,
    /// How long after a run is public the feed has said so, in seconds: one of
    /// these is drawn for each run.
    pub notice_secs: Vec<u64>,
    /// How long the house takes to make prices from a run once the feed has
    /// said it is in. One reprice runs at a time.
    pub reprice_secs: u64,
    pub seed: u64,
}

/// A capture of forecast arrivals, and what the simulator needs beside it.
#[derive(Debug, Clone)]
pub struct ArrivalCapture {
    pub events: Vec<Event>,
    pub files: Rc<MemoryFiles>,
    /// By price file, its time in the capture: when the run it prices became
    /// public. This is `SimSettings::public_at`.
    pub public_at: BTreeMap<u64, u64>,
    /// The runs that became public inside the capture.
    pub runs: usize,
}

/// A synthetic capture in which the news is forecast runs arriving when they
/// have been seen to arrive. Each run of each group becomes public after a
/// wait drawn from that group's own, the feed logs a `forecast.run` after a
/// delay drawn from `notice_secs`, and the house's price file for it lands
/// `reprice_secs` after that, or after the reprice before it if that is still
/// running. The file says its forecasts were fetched when its reprice began.
///
/// Each run moves every fair value by a random step. Where the run's group
/// says how far its runs have been seen to move a tenor, the step is that
/// size. Otherwise it is sized so that the runs of one day together make one
/// daily move, as the four files a day of [`synthetic`] do, split evenly
/// between the runs. Either way it is synthetic and says nothing about weather.
pub fn synthetic_arrivals(base: &[u8], plan: &Arrivals) -> Result<ArrivalCapture, String> {
    if plan.groups.is_empty() || plan.notice_secs.is_empty() {
        return Err("a capture of arrivals needs a run and a notice delay".into());
    }
    if let Some(group) = plan
        .groups
        .iter()
        .find(|group| group.waits_secs.is_empty() || group.run_hour > 23)
    {
        return Err(format!(
            "{} {:02}:00 has no wait to draw, or no such hour",
            group.model, group.run_hour
        ));
    }
    let mut file: Value = maker_log::serde_json::from_slice(base).map_err(|e| e.to_string())?;
    let issue = file["issue"].as_str().unwrap_or("synthetic").to_string();
    for row in file["rows"]
        .as_array_mut()
        .ok_or("the base price file has no rows")?
    {
        row["roll_per_day"] = json!(0.0);
    }
    let mut rng = Rng::new(plan.seed ^ 0xA771_7A15);
    let tick = plan.tick_secs.max(1) * SECOND_NS;
    let (start, end) = (plan.start, plan.start + plan.days * DAY_NS);
    let first_file = start + tick;

    // every run that becomes public inside the capture: public, notice, model, run, group
    let mut runs: Vec<(u64, u64, &str, u64, usize)> = Vec::new();
    let first_day = start / DAY_NS * DAY_NS;
    for day in 0..plan.days + 3 {
        for (index, group) in plan.groups.iter().enumerate() {
            let wait = group.waits_secs[rng.below(group.waits_secs.len())];
            let delay = plan.notice_secs[rng.below(plan.notice_secs.len())];
            // from two days before the capture, since a run is public hours after it starts
            let Some(run_at) =
                (first_day + day * DAY_NS + u64::from(group.run_hour) * 3_600 * SECOND_NS)
                    .checked_sub(2 * DAY_NS)
            else {
                continue;
            };
            let public = run_at + wait * SECOND_NS;
            if public > first_file && public <= end {
                runs.push((
                    public,
                    public + delay * SECOND_NS,
                    &group.model,
                    run_at,
                    index,
                ));
            }
        }
    }
    runs.sort_by(|a, b| (a.1, a.2, a.3).cmp(&(b.1, b.2, b.3)));

    // on the capture's own clock: when the feed says each run is in, and when the
    // house's prices for it land
    let on_tick = |ts: u64| start + (ts - start).div_ceil(tick) * tick;
    let mut free = first_file;
    let mut notices: VecDeque<(u64, &str, u64)> = VecDeque::new();
    // lands, fetched, public, group
    let mut reprices: VecDeque<(u64, u64, u64, usize)> = VecDeque::new();
    for (public, notice, model, run_at, group) in &runs {
        let said = on_tick(*notice);
        let fetched = said.max(free);
        let lands = on_tick(fetched + plan.reprice_secs * SECOND_NS).max(fetched + tick);
        free = lands;
        notices.push_back((said, model, *run_at));
        reprices.push_back((lands, fetched, *public, *group));
    }

    let files = Rc::new(MemoryFiles::new());
    let mut session = Session::new();
    let step = libm::sqrt(1.0 / plan.groups.len() as f64);
    let mut public_at = BTreeMap::new();
    let (mut ts, mut next_slot, mut begun) = (start, start, false);
    while ts <= end {
        session.tick(ts);
        while notices.front().is_some_and(|(said, _, _)| *said <= ts) {
            let (_, model, run_at) = notices.pop_front().expect("checked above");
            session.push(
                ts,
                "forecast.run",
                "feed",
                body! {"model": model, "run": maker_run::runner::iso(run_at),
                "path": "", "sha256": ""},
            );
        }
        if ts >= next_slot {
            let slot = maker_run::chain::slot_at(ts);
            session.slot(ts, slot, maker_run::chain::takes_bundles(slot));
            next_slot = ts + 5 * SECOND_NS.max(tick);
        }
        if !begun && ts >= first_file {
            begun = true;
            file["live_fetched_ts"] = json!(start);
            let bytes = maker_log::serde_json::to_vec(&file).map_err(|e| e.to_string())?;
            session.price_file(ts, &files, &issue, bytes);
        } else if reprices
            .front()
            .is_some_and(|(lands, _, _, _)| *lands <= ts)
        {
            let (_, fetched, public, group) = reprices.pop_front().expect("checked above");
            walk(&mut file, step, Some(&plan.groups[group].moves), &mut rng)?;
            file["live_fetched_ts"] = json!(fetched);
            let bytes = maker_log::serde_json::to_vec(&file).map_err(|e| e.to_string())?;
            session.price_file(ts, &files, &issue, bytes);
            public_at.insert(ts, public);
        }
        ts += tick;
    }
    Ok(ArrivalCapture {
        events: session.events,
        files,
        runs: runs.len(),
        public_at,
    })
}

/// The names a price file's quoting settings go by.
pub const QUOTING_KEYS: [&str; 8] = [
    "risk_aversion",
    "fill_decay",
    "arrival",
    "min_half_spread_moves",
    "max_inventory",
    "convex_inventory",
    "slot_cap",
    "surge",
];

/// A price file with some of its quoting settings replaced: the same model
/// prices, quoted under other settings. Refuses a name the quoting rule does
/// not have and a value that is not a number.
pub fn with_quoting(base: &[u8], changes: &[(String, f64)]) -> Result<Vec<u8>, String> {
    let mut file: Value = maker_log::serde_json::from_slice(base).map_err(|e| e.to_string())?;
    let quoting = file["quoting"]
        .as_object_mut()
        .ok_or("the price file has no quoting settings")?;
    for (name, value) in changes {
        if !QUOTING_KEYS.contains(&name.as_str()) {
            return Err(format!("`{name}` is not a quoting setting"));
        }
        if !value.is_finite() {
            return Err(format!("`{name}` must be a number"));
        }
        quoting.insert(name.clone(), json!(value));
    }
    maker_log::serde_json::to_vec(&file).map_err(|e| e.to_string())
}
