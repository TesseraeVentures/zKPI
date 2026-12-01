//! Price files and logs made in memory, for the tests of the machines and for
//! the simulator. Nothing here touches the disk or the clock.

use std::cell::RefCell;
use std::collections::BTreeMap;

use maker_log::serde_json::{Value, json};
use maker_log::{Body, Event, body, sha256_hex};

use crate::Files;

/// Files held in memory, by path.
#[derive(Debug, Default)]
pub struct MemoryFiles {
    files: RefCell<BTreeMap<String, Vec<u8>>>,
}

impl MemoryFiles {
    pub fn new() -> Self {
        MemoryFiles::default()
    }

    /// Keep some bytes under the path a price file's hash gives it, and
    /// return that path and the hash.
    pub fn keep(&self, bytes: Vec<u8>) -> (String, String) {
        let sha256 = sha256_hex(&bytes);
        let path = format!("prices/{sha256}.json");
        self.files.borrow_mut().insert(path.clone(), bytes);
        (path, sha256)
    }

    /// Every file held, by path, for writing a made-up capture to disk.
    pub fn all(&self) -> Vec<(String, Vec<u8>)> {
        self.files
            .borrow()
            .iter()
            .map(|(path, bytes)| (path.clone(), bytes.clone()))
            .collect()
    }

    pub fn put(&self, path: &str, bytes: Vec<u8>) {
        self.files.borrow_mut().insert(path.to_string(), bytes);
    }
}

impl Files for MemoryFiles {
    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        self.files
            .borrow()
            .get(path)
            .cloned()
            .ok_or(format!("{path}: no such file"))
    }
}

/// The quoting settings in `configs/markets.yaml`, as a price file carries them.
pub fn quoting() -> Value {
    json!({"risk_aversion": 0.1, "fill_decay": 6.0, "arrival": 1.0, "min_half_spread_moves": 0.25,
           "max_inventory": 20.0, "convex_inventory": 10.0, "slot_cap": 8.0, "surge": 3.0})
}

/// One row of a price file: a market at a tenor.
pub fn row(market: &str, tenor: &str, days: u64, fair: f64, daily_move: f64, roll: f64) -> Value {
    let floor = if market.ends_with("wind3") {
        json!(0.0)
    } else {
        Value::Null
    };
    json!({"target": market, "anchor": tenor, "window_days": days, "fair": fair,
           "daily_move": daily_move, "roll_per_day": roll, "floor": floor})
}

/// A `fair_values.json` as the model writes it, cut down to what the maker reads.
pub fn price_file(issue: &str, rows: Vec<Value>) -> Vec<u8> {
    let file = json!({"issue": issue, "live_forecasts": true, "quoting": quoting(), "rows": rows});
    maker_log::serde_json::to_vec(&file).expect("a price file serialises")
}

/// Builds a session's events in order, with `seq` counted for it.
#[derive(Debug, Default)]
pub struct Session {
    pub events: Vec<Event>,
}

impl Session {
    pub fn new() -> Self {
        Session::default()
    }

    pub fn push(&mut self, ts: u64, kind: &str, source: &str, body: Body) -> Event {
        let event = Event {
            seq: self.events.len() as u64,
            ts,
            kind: kind.to_string(),
            source: source.to_string(),
            body,
        };
        self.events.push(event.clone());
        event
    }

    /// A `price.file` event for some bytes kept in `files`.
    pub fn price_file(
        &mut self,
        ts: u64,
        files: &MemoryFiles,
        issue: &str,
        bytes: Vec<u8>,
    ) -> Event {
        let rows = maker_log::serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|file| file["rows"].as_array().map(Vec::len))
            .unwrap_or(0);
        let (path, sha256) = files.keep(bytes);
        self.push(
            ts,
            "price.file",
            "pricing",
            body! {"issue": issue, "rows": rows, "path": path, "sha256": sha256},
        )
    }

    pub fn slot(&mut self, ts: u64, slot: u64, bundles: bool) -> Event {
        self.push(
            ts,
            "chain.slot",
            "chain",
            body! {"slot": slot, "bundles": bundles},
        )
    }

    pub fn tick(&mut self, ts: u64) -> Event {
        self.push(ts, "clock.tick", "timer", Body::new())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paper_fill(
        &mut self,
        ts: u64,
        market: &str,
        tenor: &str,
        side: &str,
        lots: &str,
        price: &str,
        trader: &str,
        sequence: u64,
    ) -> Event {
        self.push(
            ts,
            "paper.fill",
            "demo",
            body! {"market": market, "tenor": tenor, "side": side, "lots": lots, "price": price,
            "trader": trader, "sequence": sequence},
        )
    }
}
