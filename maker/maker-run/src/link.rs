//! A real chain, reached through a link: a separate process that holds the
//! house's key, so the maker still holds none.
//!
//! With a link the maker's executor sends nothing itself. It leaves each
//! update and each pause as a file in an outbox folder, in the order it
//! decided them. The link sends them, reads the chain, and writes what the
//! chain says into a log of its own, in the contract's own event types:
//! `chain.slot`, `chain.update_landed`, `chain.update_failed` and
//! `chain.fill`. The maker relays that log into its own exactly as it relays
//! the pricing step's, so a replay sees the same events a live run saw.
//!
//! An outbox file is one JSON object, written whole and then renamed into
//! place, named by a number that only rises. The link removes a file once the
//! chain has answered for it. Prices are whole millionths and the two curve
//! numbers whole billionths, as the program takes them.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use maker_log::decimal::Price;
use maker_log::serde_json::{self, Value, json};
use maker_state::{Entry, Key};

use crate::files::write_public;

/// The event types a link's log carries: what the chain tells the maker.
pub const CHAIN_RELAYED: [&str; 4] = [
    "chain.slot",
    "chain.fill",
    "chain.update_landed",
    "chain.update_failed",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Where each update and each pause is left for the link to send.
    pub outbox: PathBuf,
    /// The link's own log folder, one file a day.
    pub inbox: PathBuf,
    /// The network's name as the page shows it, such as `solana-devnet`.
    pub network: String,
}

/// What the maker leaves for the link to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outgoing {
    /// `publish_update`: this sequence, with these entries, all or none.
    Update {
        sequence: u64,
        entries: BTreeMap<Key, Entry>,
    },
    /// `set_paused` for every tenor of a market.
    Pause { market: String, paused: bool },
}

fn whole(value: &Value, name: &str) -> Result<i64, String> {
    value[name]
        .as_i64()
        .ok_or_else(|| format!("`{name}` is not a whole number"))
}

fn count(value: &Value, name: &str) -> Result<u64, String> {
    value[name]
        .as_u64()
        .ok_or_else(|| format!("`{name}` is not a count"))
}

fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    value[name]
        .as_str()
        .ok_or_else(|| format!("`{name}` is not text"))
}

impl Outgoing {
    pub fn to_json(&self) -> Value {
        match self {
            Outgoing::Update { sequence, entries } => {
                let entries: Vec<Value> = entries
                    .iter()
                    .map(|(key, entry)| {
                        json!({
                            "market": key.market, "tenor": key.tenor,
                            "fair": entry.fair.0,
                            "half_spread": entry.half_spread,
                            "slope": entry.slope,
                            "release_slot": entry.release_slot,
                            "release_window_slots": entry.release_window_slots,
                            "stale_after_slots": entry.stale_after_slots,
                        })
                    })
                    .collect();
                json!({"kind": "update", "sequence": sequence, "entries": entries})
            }
            Outgoing::Pause { market, paused } => {
                json!({"kind": "pause", "market": market, "paused": paused})
            }
        }
    }

    pub fn from_json(value: &Value) -> Result<Self, String> {
        match text(value, "kind")? {
            "update" => {
                let listed = value["entries"]
                    .as_array()
                    .ok_or("`entries` is not a list")?;
                let mut entries = BTreeMap::new();
                for item in listed {
                    let key = Key::new(text(item, "market")?, text(item, "tenor")?);
                    let entry = Entry {
                        fair: Price(whole(item, "fair")?),
                        half_spread: whole(item, "half_spread")?,
                        slope: whole(item, "slope")?,
                        release_slot: count(item, "release_slot")?,
                        release_window_slots: count(item, "release_window_slots")?,
                        stale_after_slots: count(item, "stale_after_slots")?,
                    };
                    if entries.insert(key.clone(), entry).is_some() {
                        return Err(format!("{} {} is named twice", key.market, key.tenor));
                    }
                }
                Ok(Outgoing::Update {
                    sequence: count(value, "sequence")?,
                    entries,
                })
            }
            "pause" => Ok(Outgoing::Pause {
                market: text(value, "market")?.to_string(),
                paused: value["paused"]
                    .as_bool()
                    .ok_or("`paused` is not true or false")?,
            }),
            other => Err(format!("an outbox file of kind `{other}`")),
        }
    }
}

/// The number in an outbox file's name, if it is one.
fn number_of(path: &Path) -> Option<u64> {
    let name = path.file_name()?.to_str()?;
    let digits = name.strip_suffix(".json")?;
    (digits.len() == 12 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse().ok())
        .flatten()
}

fn numbered(folder: &Path) -> Result<Vec<(u64, PathBuf)>, String> {
    let listing = match fs::read_dir(folder) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", folder.display())),
    };
    let mut files = Vec::new();
    for item in listing {
        let path = item
            .map_err(|error| format!("{}: {error}", folder.display()))?
            .path();
        if let Some(number) = number_of(&path) {
            files.push((number, path));
        }
    }
    files.sort();
    Ok(files)
}

/// The maker's side of the outbox.
#[derive(Debug)]
pub struct Outbox {
    folder: PathBuf,
    counter: PathBuf,
    next: u64,
}

impl Outbox {
    /// `counter` is a small file beside the maker's log that keeps the last
    /// number used, so a number is never used twice even after the link has
    /// removed every file.
    pub fn open(folder: &Path, counter: &Path) -> Result<Self, String> {
        fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        let kept = match fs::read_to_string(counter) {
            Ok(text) => text
                .trim()
                .parse::<u64>()
                .map_err(|_| format!("{}: the outbox counter is damaged", counter.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(error) => return Err(format!("{}: {error}", counter.display())),
        };
        let waiting = numbered(folder)?.last().map_or(0, |(number, _)| *number);
        Ok(Outbox {
            folder: folder.to_path_buf(),
            counter: counter.to_path_buf(),
            next: kept.max(waiting) + 1,
        })
    }

    /// Leave one thing for the link. The counter is kept first, so a file that
    /// was written is never written over.
    pub fn put(&mut self, outgoing: &Outgoing) -> Result<PathBuf, String> {
        let number = self.next;
        write_public(&self.counter, format!("{number}\n").as_bytes())?;
        self.next += 1;
        let path = self.folder.join(format!("{number:012}.json"));
        let mut bytes = serde_json::to_vec(&outgoing.to_json()).expect("a JSON value serialises");
        bytes.push(b'\n');
        write_public(&path, &bytes)?;
        Ok(path)
    }
}

/// The link's side: everything waiting, oldest first. A file that does not
/// parse is an error, and nothing after it is returned: what follows a broken
/// file is not to be sent out of order.
pub fn waiting(folder: &Path) -> Result<Vec<(PathBuf, Outgoing)>, String> {
    let mut out = Vec::new();
    for (_, path) in numbered(folder)? {
        let bytes = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let outgoing =
            Outgoing::from_json(&value).map_err(|error| format!("{}: {error}", path.display()))?;
        out.push((path, outgoing));
    }
    Ok(out)
}

/// The link's side: the chain has answered for this file.
pub fn answered(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}
