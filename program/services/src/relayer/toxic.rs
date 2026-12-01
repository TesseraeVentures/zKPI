//! Traders the house does not trade with: those whose fills have marked out against it so far
//! and so often that their flow is informed (`docs/house_swarm.md`, section 11).
//!
//! The house swarm's flow adapter (`wat flow`) scores each trader's fills against the prices
//! that followed and writes the addresses it tags to a file. The relayer reads that file again
//! whenever it changes, and refuses a tagged address a quote or an order that would open or add
//! to a position. A tagged trader may still reduce or close a position and change its margin,
//! so no one is held in a position by the tag.
//!
//! This is the relayer's own refusal, for what it relays. A trader who signs and pays for a
//! transaction of their own reaches the program without it.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::SystemTime;

use super::*;

/// The tagged addresses, and the file they are read from.
#[derive(Debug, Default)]
pub struct ToxicList {
    path: Option<PathBuf>,
    modified: Option<SystemTime>,
    tagged: BTreeSet<[u8; 32]>,
    told: bool,
}

/// The addresses a toxic list's file names, from its `traders` array of `{"trader": ...}`.
pub fn tagged_in(text: &str) -> Result<BTreeSet<[u8; 32]>, String> {
    let file: Value = serde_json::from_str(text).map_err(|e| format!("not JSON ({e})"))?;
    let traders = file["traders"]
        .as_array()
        .ok_or("it has no `traders` list")?;
    let mut out = BTreeSet::new();
    for entry in traders {
        let text = entry["trader"].as_str().ok_or("a trader has no address")?;
        let trader = address(text).map_err(|_| format!("{text} is not an address"))?;
        out.insert(trader.to_bytes());
    }
    Ok(out)
}

impl ToxicList {
    /// A list read from `path`, which may not be there yet: until it is, no one is tagged.
    pub fn from_file(path: PathBuf) -> Self {
        let mut list = ToxicList {
            path: Some(path),
            ..ToxicList::default()
        };
        list.refresh();
        list
    }

    /// Read the file again if it has changed. A file that cannot be read or is not a list
    /// leaves the list as it was, and is said once in the journal.
    pub fn refresh(&mut self) {
        let Some(path) = &self.path else {
            return;
        };
        let Ok(meta) = std::fs::metadata(path) else {
            return;
        };
        let modified = meta.modified().ok();
        if modified.is_some() && modified == self.modified {
            return;
        }
        match std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|text| tagged_in(&text))
        {
            Ok(tagged) => {
                self.tagged = tagged;
                self.modified = modified;
                self.told = false;
            }
            Err(reason) => {
                if !self.told {
                    eprintln!(
                        "perps-relayer: the toxic list {} is not used ({reason}): the last one stands",
                        path.display()
                    );
                    self.told = true;
                }
            }
        }
    }

    pub fn is_tagged(&self, trader: &Address) -> bool {
        self.tagged.contains(&trader.to_bytes())
    }

    pub fn len(&self) -> usize {
        self.tagged.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tagged.is_empty()
    }
}

/// Whether a trade only takes a position toward zero: it is on the other side from the
/// position, and no larger. Anything else opens or adds.
pub fn only_reduces(
    held: Option<whether_program_core::collateral::Position>,
    side: Side,
    lots: i64,
) -> bool {
    match held {
        Some(position) => {
            let against = (position.lots > 0 && side == Side::Sell)
                || (position.lots < 0 && side == Side::Buy);
            against && lots <= position.lots.abs()
        }
        None => false,
    }
}

/// The refusal a tagged trader is given.
pub fn refused() -> Refusal {
    refuse(
        403,
        "toxic",
        "The house does not open or add to positions for this address: its trades have marked \
         out against the house. It may still reduce or close a position.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use whether_program_core::collateral::Position;

    fn held(lots: i64) -> Option<Position> {
        Some(Position {
            lots,
            entry: 20_000_000,
            margin: 1_000_000,
            funding_entry: 0,
        })
    }

    #[test]
    fn only_a_trade_toward_zero_reduces() {
        assert!(only_reduces(held(2_000), Side::Sell, 2_000));
        assert!(only_reduces(held(2_000), Side::Sell, 500));
        assert!(!only_reduces(held(2_000), Side::Sell, 2_001));
        assert!(!only_reduces(held(2_000), Side::Buy, 1));
        assert!(only_reduces(held(-3_000), Side::Buy, 3_000));
        assert!(!only_reduces(held(-3_000), Side::Sell, 1));
        assert!(!only_reduces(None, Side::Buy, 1));
        assert!(!only_reduces(None, Side::Sell, 1));
    }

    #[test]
    fn a_list_names_addresses_and_anything_else_is_refused() {
        let a = Address::new_from_array([7; 32]);
        let text = format!(r#"{{"traders": [{{"trader": "{a}", "fills": 12}}]}}"#);
        let tagged = tagged_in(&text).unwrap();
        assert!(tagged.contains(&a.to_bytes()) && tagged.len() == 1);
        assert!(tagged_in(r#"{"traders": [{"trader": "nope"}]}"#).is_err());
        assert!(tagged_in(r#"{"rows": []}"#).is_err());
        assert!(tagged_in("[").is_err());
    }

    #[test]
    fn the_list_is_read_again_when_its_file_changes_and_kept_when_it_breaks() {
        let dir = std::env::temp_dir().join(format!("toxic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("toxic.json");
        let _ = std::fs::remove_file(&path);
        let (a, b) = (
            Address::new_from_array([1; 32]),
            Address::new_from_array([2; 32]),
        );
        let mut list = ToxicList::from_file(path.clone());
        // no file yet: no one is tagged
        assert!(list.is_empty() && !list.is_tagged(&a));
        std::fs::write(&path, format!(r#"{{"traders": [{{"trader": "{a}"}}]}}"#)).unwrap();
        list.refresh();
        assert!(list.is_tagged(&a) && !list.is_tagged(&b));
        // a later file: its own list, read when its time changes
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&path, format!(r#"{{"traders": [{{"trader": "{b}"}}]}}"#)).unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(1);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        list.refresh();
        assert!(!list.is_tagged(&a) && list.is_tagged(&b) && list.len() == 1);
        // a broken one leaves the last list standing
        std::fs::write(&path, "[").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later + std::time::Duration::from_secs(1))
            .unwrap();
        list.refresh();
        assert!(list.is_tagged(&b));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
