//! The platform's list of what it has listed: each market's number and each tenor's days.
//!
//! The program names a market by a number and a tenor by its window's days. The price file
//! names them `dallas_tavg` and `1W`. This file is where the two meet. The publisher writes it
//! and is the only one that adds to it. A number, once given, is never given to another
//! market, so the file is kept and never made again from nothing while the program holds
//! markets. The link and the keeper read it.

use std::collections::BTreeMap;
use std::path::Path;

use maker_run::files::write_public;
use maker_state::Key;
use serde_json::{json, Value};

use crate::client::Id;
use crate::Res;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registry {
    markets: BTreeMap<String, u16>,
    tenors: BTreeMap<String, u16>,
}

impl Registry {
    pub fn from_json(value: &Value) -> Res<Self> {
        let read = |name: &str| -> Res<BTreeMap<String, u16>> {
            let mut out = BTreeMap::new();
            let object = value[name]
                .as_object()
                .ok_or(format!("the registry has no `{name}`"))?;
            for (key, number) in object {
                let number = number
                    .as_u64()
                    .and_then(|n| u16::try_from(n).ok())
                    .filter(|n| *n > 0)
                    .ok_or(format!(
                        "`{key}` in `{name}` is not a number from 1 to 65535"
                    ))?;
                if out.values().any(|have| *have == number) {
                    return Err(format!("{number} is given twice in `{name}`"));
                }
                out.insert(key.clone(), number);
            }
            Ok(out)
        };
        Ok(Registry {
            markets: read("markets")?,
            tenors: read("tenors")?,
        })
    }

    pub fn to_json(&self) -> Value {
        json!({"markets": self.markets, "tenors": self.tenors})
    }

    /// The registry in `path`, or an empty one if there is no file yet.
    pub fn load(path: &Path) -> Res<Self> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let value: Value = serde_json::from_slice(&bytes)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                Self::from_json(&value).map_err(|error| format!("{}: {error}", path.display()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Res<()> {
        let mut bytes = serde_json::to_vec_pretty(&self.to_json()).expect("JSON serialises");
        bytes.push(b'\n');
        write_public(path, &bytes)
    }

    /// The program's name for a market at a tenor, if both are listed here.
    pub fn id(&self, key: &Key) -> Option<Id> {
        Some((
            *self.markets.get(&key.market)?,
            *self.tenors.get(&key.tenor)?,
        ))
    }

    /// The price file's name for one of the program's markets, if it is listed here.
    pub fn key(&self, id: Id) -> Option<Key> {
        let market = self.markets.iter().find(|(_, number)| **number == id.0)?.0;
        let tenor = self.tenors.iter().find(|(_, days)| **days == id.1)?.0;
        Some(Key::new(market, tenor))
    }

    /// The tenors of a market that are listed here.
    pub fn ids_of(&self, market: &str) -> Vec<Id> {
        match self.markets.get(market) {
            Some(number) => self.tenors.values().map(|days| (*number, *days)).collect(),
            None => Vec::new(),
        }
    }

    /// The program's name for a market at a tenor, giving the market the next number if it
    /// has none. A tenor's days never change, and no two tenors have the same.
    pub fn assign(&mut self, key: &Key, days: u64) -> Res<Id> {
        let days = u16::try_from(days)
            .ok()
            .filter(|days| *days > 0)
            .ok_or(format!("{}: a window of {days} days", key.tenor))?;
        match self.tenors.get(&key.tenor) {
            Some(have) if *have != days => {
                return Err(format!(
                    "{} was {have} days and the price file now says {days}",
                    key.tenor
                ));
            }
            Some(_) => {}
            None => {
                if let Some((other, _)) = self.tenors.iter().find(|(_, have)| **have == days) {
                    return Err(format!("{} and {other} are both {days} days", key.tenor));
                }
                self.tenors.insert(key.tenor.clone(), days);
            }
        }
        let number = match self.markets.get(&key.market) {
            Some(number) => *number,
            None => {
                let next = self
                    .markets
                    .values()
                    .max()
                    .map_or(Some(1), |most| most.checked_add(1))
                    .ok_or("every market number is used")?;
                self.markets.insert(key.market.clone(), next);
                next
            }
        };
        Ok((number, days))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_market_keeps_its_number_and_a_tenor_its_days() {
        let mut registry = Registry::default();
        let week = Key::new("dallas_tavg", "1W");
        assert_eq!(registry.id(&week), None);
        assert_eq!(registry.assign(&week, 7), Ok((1, 7)));
        assert_eq!(
            registry.assign(&Key::new("dallas_tavg", "1M"), 30),
            Ok((1, 30))
        );
        assert_eq!(
            registry.assign(&Key::new("ercot_west_wind3", "1W"), 7),
            Ok((2, 7))
        );
        assert_eq!(
            registry.assign(&week, 7),
            Ok((1, 7)),
            "asked again, the same"
        );
        assert_eq!(registry.id(&week), Some((1, 7)));
        assert_eq!(
            registry.key((2, 7)),
            Some(Key::new("ercot_west_wind3", "1W"))
        );
        assert_eq!(registry.key((3, 7)), None);
        assert_eq!(registry.ids_of("dallas_tavg"), vec![(1, 30), (1, 7)]);
        assert!(registry.ids_of("nowhere").is_empty());
        // a tenor whose days change, two tenors of the same days, and days no tenor has
        assert!(registry.assign(&week, 8).is_err());
        assert!(registry.assign(&Key::new("dallas_tavg", "7D"), 7).is_err());
        assert!(registry.assign(&Key::new("dallas_tavg", "0D"), 0).is_err());
        assert!(registry
            .assign(&Key::new("dallas_tavg", "200Y"), 73_000)
            .is_err());

        // written and read, it is the same, and a number is never given twice
        let again = Registry::from_json(&registry.to_json()).unwrap();
        assert_eq!(again, registry);
        let twice = json!({"markets": {"a": 1, "b": 1}, "tenors": {}});
        assert!(Registry::from_json(&twice).is_err());
        assert!(Registry::from_json(&json!({"markets": {"a": 0}, "tenors": {}})).is_err());
        assert!(Registry::from_json(&json!({"markets": {}})).is_err());
    }

    #[test]
    fn the_file_is_kept_and_an_absent_one_is_empty() {
        let folder = std::env::temp_dir().join(format!("perps-registry-{}", std::process::id()));
        let path = folder.join("registry.json");
        assert_eq!(Registry::load(&path), Ok(Registry::default()));
        let mut registry = Registry::default();
        registry.assign(&Key::new("dallas_tavg", "1W"), 7).unwrap();
        registry.save(&path).unwrap();
        assert_eq!(Registry::load(&path), Ok(registry));
        std::fs::write(&path, b"not json").unwrap();
        assert!(Registry::load(&path).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
