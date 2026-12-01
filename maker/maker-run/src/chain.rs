//! The chain, stubbed: the program's own rules run in this process.
//!
//! No Solana program is deployed and nothing is sent anywhere. So that the
//! maker has something to publish to and the hosted demo something to trade
//! against, this holds one [`Market`] of `whether-program-core` per market and
//! tenor and applies the three instructions to it exactly as the program will:
//! `publish_update`, `trade` and `set_paused`. It is the simulated venue.
//!
//! Time is turned into slots of 400 ms counted from 1970, and one leader in
//! sixteen does not take bundles, so the maker's other path is used too.

use std::collections::{BTreeMap, VecDeque};

use maker_log::decimal::Price;
use maker_state::{Entry, Key, PriceFile, State};
use whether_fill::Quoting;
use whether_program_core as core;
use whether_program_core::{Filled, LOT_ONE, Market, Order, RATIO_ONE, Settings};

/// The length of a slot on the stubbed chain.
pub const SLOT_NS: u64 = 400_000_000;

/// What the chain answers to an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainResult {
    Landed {
        sequence: u64,
        slot: u64,
    },
    Failed {
        sequence: u64,
        market: String,
        reason: String,
    },
}

/// The slot the stubbed chain is in at a time.
pub fn slot_at(now: u64) -> u64 {
    now / SLOT_NS
}

/// Whether the leader of a slot takes Jito bundles. Leaders hold four slots.
pub fn takes_bundles(slot: u64) -> bool {
    (slot / 4) % 16 != 15
}

/// The fill rule's settings as the program holds them, from the quoting
/// settings a price file carries and a market's floor.
pub fn settings(quoting: &Quoting, floor: Option<Price>) -> Result<Settings, String> {
    let scaled = |value: f64, one: i64| (value * one as f64).round() as i64;
    let settings = Settings {
        convex_inventory: scaled(quoting.convex_inventory, LOT_ONE),
        slot_cap: scaled(quoting.slot_cap, LOT_ONE),
        surge: scaled(quoting.surge, RATIO_ONE),
        max_inventory: scaled(quoting.max_inventory, LOT_ONE),
        floor: floor.map(|price| price.0),
        cap: None,
    };
    settings
        .validate()
        .map_err(|error| format!("the fill settings are refused: {error:?}"))?;
    Ok(settings)
}

fn entry(entry: &Entry) -> core::Entry {
    core::Entry {
        fair: entry.fair.0,
        half_spread: entry.half_spread,
        slope: entry.slope,
        release_slot: entry.release_slot,
        release_window_slots: entry.release_window_slots,
        stale_after_slots: entry.stale_after_slots,
    }
}

#[derive(Debug, Default)]
pub struct PaperChain {
    pub markets: BTreeMap<Key, Market>,
    /// The last update of all.
    pub sequence: u64,
    results: VecDeque<ChainResult>,
    /// Failures to answer the next updates with, for drills and tests.
    planned: VecDeque<(String, String)>,
}

impl PaperChain {
    pub fn new() -> Self {
        PaperChain::default()
    }

    /// The chain as a log says it stood: what is published, the house's
    /// inventory, the open interest and what is paused. The slot accumulators
    /// start empty, as they do in any new slot.
    pub fn restore(state: &State) -> Result<Self, String> {
        let mut chain = PaperChain {
            sequence: state.sequence,
            ..PaperChain::default()
        };
        let Some(file) = &state.price_file else {
            return Ok(chain);
        };
        for (key, published) in &state.published {
            let floor = file.rows.get(key).and_then(|row| row.floor);
            let mut market = Market::new(settings(&file.quoting, floor)?)
                .map_err(|error| format!("{} {}: {error:?}", key.market, key.tenor))?;
            market
                .apply_update(published.sequence, published.slot, &entry(&published.entry))
                .map_err(|error| format!("{} {}: {error:?}", key.market, key.tenor))?;
            if let Some(book) = state.books.get(key) {
                market.inventory = book.inventory;
                market.open_long = book.open_long;
                market.open_short = book.open_short;
            }
            market.paused = state.paused.contains_key(&key.market);
            chain.markets.insert(key.clone(), market);
        }
        Ok(chain)
    }

    /// Answer the next `count` updates with a failure that names `market`.
    pub fn fail_next_updates(&mut self, count: usize, market: &str, reason: &str) {
        for _ in 0..count {
            self.planned
                .push_back((market.to_string(), reason.to_string()));
        }
    }

    /// `publish_update`: all of the entries or none. The answer is read with
    /// [`PaperChain::results`], as a chain reader would hear of it a slot later.
    pub fn publish_update(
        &mut self,
        now: u64,
        sequence: u64,
        entries: &BTreeMap<Key, Entry>,
        file: &PriceFile,
    ) {
        let slot = slot_at(now);
        let result = match self.try_publish(slot, sequence, entries, file) {
            Ok(()) => ChainResult::Landed { sequence, slot },
            Err((market, reason)) => ChainResult::Failed {
                sequence,
                market,
                reason,
            },
        };
        self.results.push_back(result);
    }

    fn try_publish(
        &mut self,
        slot: u64,
        sequence: u64,
        entries: &BTreeMap<Key, Entry>,
        file: &PriceFile,
    ) -> Result<(), (String, String)> {
        if let Some(planned) = self.planned.pop_front() {
            return Err(planned);
        }
        let whole = |reason: String| ("all".to_string(), reason);
        core::check_sequence(self.sequence, sequence).map_err(|_| {
            whole(format!(
                "sequence {sequence} is not one more than {}",
                self.sequence
            ))
        })?;
        if entries.is_empty() {
            return Err(whole("the update carries no entries".into()));
        }
        let mut next = Vec::with_capacity(entries.len());
        for (key, wanted) in entries {
            let named = |reason: String| (key.market.clone(), reason);
            let floor = file.rows.get(key).and_then(|row| row.floor);
            let rules = settings(&file.quoting, floor).map_err(named)?;
            let mut market = match self.markets.get(key) {
                Some(market) => Market {
                    settings: rules,
                    ..*market
                },
                None => Market::new(rules).map_err(|e| named(format!("{e:?}")))?,
            };
            market
                .apply_update(sequence, slot, &entry(wanted))
                .map_err(|e| named(format!("{} is refused: {e:?}", key.tenor)))?;
            next.push((key.clone(), market));
        }
        self.markets.extend(next);
        self.sequence = sequence;
        Ok(())
    }

    /// What the chain has answered since this was last read.
    pub fn results(&mut self) -> Vec<ChainResult> {
        self.results.drain(..).collect()
    }

    /// `trade`: fill an order at the slot `now` falls in.
    pub fn trade(&mut self, now: u64, key: &Key, order: &Order) -> Result<Filled, core::Error> {
        self.markets
            .get_mut(key)
            .ok_or(core::Error::NotPublished)?
            .trade(slot_at(now), order)
    }

    /// The price an order would get now, with nothing changed.
    pub fn quote(&self, now: u64, key: &Key, order: &Order) -> Result<Filled, core::Error> {
        self.markets
            .get(key)
            .ok_or(core::Error::NotPublished)?
            .quote(slot_at(now), order)
    }

    /// `set_paused` for every tenor of a market.
    pub fn set_paused(&mut self, market: &str, paused: bool) {
        for (key, state) in self.markets.iter_mut() {
            if key.market == market {
                state.set_paused(paused);
            }
        }
    }
}
