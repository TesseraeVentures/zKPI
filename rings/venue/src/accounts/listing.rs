//! What the ring on account notes offers on one network: which markets and tenors, how far past
//! a quote a member's limit sits, how long a quote lasts, the largest order, the faucet and the
//! test USDC the relayer is given to pay it from. It is committed, and every value in it is
//! public. [`Listing::from_registry`] writes one with the numbers the platform's publisher gave.
//!
//! A market's money terms are not here. The margins, the fee, the point value and the funding
//! index are the perps program's, and a quote reads them from the chain.
//!
//! A market's number and a tenor's days are the perps program's names for them, and the
//! platform's publisher gives them out (`program/services/src/registry.rs`). The listing repeats
//! them, and [`Listing::check_registry`] holds it to the publisher's own list, because the chain
//! does not keep a market's name: a listing with another market's number would quote that
//! market under this one's name.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{anyhow, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use whether_perps_ring_wallet::{parse_fixed, LOT_PLACES, PRICE_PLACES, USDC_PLACES};

use crate::instance::{Faucet, DEVNET, LOCALNET};

/// A market the ring offers: its name in the price file and its number on chain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Market {
    pub name: String,
    pub number: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    pub network: String,
    /// Each tenor's name in the price file and its length in days, which is its name on chain.
    pub tenors: BTreeMap<String, u16>,
    pub markets: Vec<Market>,
    /// How far past the quote a member's limit is set, in the market's unit.
    pub allowance: String,
    /// How long a quote may be traded on.
    pub quote_seconds: u64,
    pub max_order_lots: String,
    pub faucet: Faucet,
    /// Test USDC the relayer is to hold, which the faucet gives from. The set-up mints it where
    /// it holds the mint's authority.
    pub relayer_float: String,
}

/// What a listing says beside its markets and tenors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub allowance: String,
    pub quote_seconds: u64,
    pub max_order_lots: String,
    pub faucet: Faucet,
    pub relayer_float: String,
}

impl Default for Offer {
    /// Starting values, as the first ring's listing had them. Ben has set none of them.
    fn default() -> Self {
        Offer {
            allowance: "0.010000".into(),
            quote_seconds: 90,
            max_order_lots: "25.000".into(),
            faucet: Faucet {
                amount: "500.000000".into(),
                per_address_hours: 24,
            },
            relayer_float: "100000.000000".into(),
        }
    }
}

fn usdc(text: &str, what: &str) -> Result<u64> {
    parse_fixed(text, USDC_PLACES)
        .filter(|value| *value > 0)
        .map(|value| value as u64)
        .ok_or_else(|| anyhow!("{what} `{text}` is not an amount of USDC above zero"))
}

fn name_is_plain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl Listing {
    pub fn read(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("{}", path.display()))?;
        let listing: Listing = serde_json::from_str(&text).with_context(|| format!("{}", path.display()))?;
        listing.check()?;
        Ok(listing)
    }

    /// A listing of `markets` at `tenors` with the numbers and the days the platform's registry
    /// gives them, so the two cannot disagree. A market or a tenor the registry does not hold is
    /// refused: the publisher has not listed it, and nothing could trade in it.
    pub fn from_registry(
        network: &str,
        registry: &Value,
        markets: &[&str],
        tenors: &[&str],
        offer: Offer,
    ) -> Result<Self> {
        let short = |part: &str, name: &str| -> Result<u16> {
            registry[part]
                .as_object()
                .ok_or_else(|| anyhow!("the registry has no `{part}`"))?
                .get(name)
                .and_then(Value::as_u64)
                .and_then(|number| u16::try_from(number).ok())
                .ok_or_else(|| anyhow!("the registry does not list `{name}` in `{part}`"))
        };
        let listing = Listing {
            network: network.to_string(),
            tenors: tenors
                .iter()
                .map(|tenor| Ok((tenor.to_string(), short("tenors", tenor)?)))
                .collect::<Result<_>>()?,
            markets: markets
                .iter()
                .map(|name| {
                    Ok(Market {
                        name: name.to_string(),
                        number: short("markets", name)?,
                    })
                })
                .collect::<Result<_>>()?,
            allowance: offer.allowance,
            quote_seconds: offer.quote_seconds,
            max_order_lots: offer.max_order_lots,
            faucet: offer.faucet,
            relayer_float: offer.relayer_float,
        };
        ensure!(
            listing.markets.len() == markets.len() && listing.tenors.len() == tenors.len(),
            "a market or a tenor is named twice"
        );
        listing.check()?;
        listing.check_registry(registry)?;
        Ok(listing)
    }

    /// Every name the registry holds under `part`, which is `markets` or `tenors`, in the
    /// order of their numbers or their days: what `all` stands for when a listing is written.
    pub fn all_of(registry: &Value, part: &str) -> Result<Vec<String>> {
        let mut named: Vec<(u64, &String)> = registry[part]
            .as_object()
            .ok_or_else(|| anyhow!("the registry has no `{part}`"))?
            .iter()
            .map(|(name, number)| {
                number
                    .as_u64()
                    .map(|number| (number, name))
                    .ok_or_else(|| anyhow!("the registry's `{name}` in `{part}` has no number"))
            })
            .collect::<Result<_>>()?;
        ensure!(!named.is_empty(), "the registry's `{part}` is empty");
        named.sort();
        Ok(named.into_iter().map(|(_, name)| name.clone()).collect())
    }

    /// The listing as the file that is committed: readable, and the same every time.
    pub fn write(&self, path: &Path) -> Result<()> {
        self.check()?;
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        std::fs::write(path, text).with_context(|| format!("{}", path.display()))
    }

    /// The listing holds together: names, numbers and tenors are each used once, and every
    /// amount parses.
    pub fn check(&self) -> Result<()> {
        ensure!(
            self.network == DEVNET || self.network == LOCALNET,
            "a listing is for {DEVNET} or a {LOCALNET}, not `{}`",
            self.network
        );
        ensure!(!self.markets.is_empty() && !self.tenors.is_empty(), "nothing is listed");
        let mut names = BTreeSet::new();
        let mut numbers = BTreeSet::new();
        for market in &self.markets {
            ensure!(name_is_plain(&market.name), "`{}` is not a market's name", market.name);
            ensure!(names.insert(&market.name), "{} is listed twice", market.name);
            ensure!(numbers.insert(market.number), "number {} is used twice", market.number);
        }
        let mut days = BTreeSet::new();
        for (tenor, length) in &self.tenors {
            ensure!(
                !tenor.is_empty() && tenor.bytes().all(|b| b.is_ascii_alphanumeric()),
                "`{tenor}` is not a tenor's name"
            );
            ensure!(
                *length > 0 && days.insert(*length),
                "{tenor}'s {length} days are used twice or are zero"
            );
        }
        self.allowance()?;
        self.max_order()?;
        ensure!(
            (10..=600).contains(&self.quote_seconds),
            "a quote lasts 10 to 600 seconds"
        );
        ensure!(self.faucet.per_address_hours > 0, "the faucet waits at least an hour");
        ensure!(
            self.relayer_float()? >= self.faucet_amount()?,
            "the relayer's float does not cover one faucet grant"
        );
        Ok(())
    }

    /// Holds the listing to the platform's registry, as its publisher writes it: an object of
    /// `markets`, each name with its number, and `tenors`, each name with its days. Every market
    /// and tenor listed here must be there under the same number and the same days.
    pub fn check_registry(&self, registry: &Value) -> Result<()> {
        let named = |part: &str, name: &str| -> Result<u64> {
            registry[part]
                .as_object()
                .ok_or_else(|| anyhow!("the registry has no `{part}`"))?
                .get(name)
                .and_then(Value::as_u64)
                .ok_or_else(|| anyhow!("the registry does not list `{name}` in `{part}`"))
        };
        for market in &self.markets {
            let number = named("markets", &market.name)?;
            ensure!(
                number == u64::from(market.number),
                "{} is market {number} in the registry and {} in the listing",
                market.name,
                market.number
            );
        }
        for (tenor, days) in &self.tenors {
            let length = named("tenors", tenor)?;
            ensure!(
                length == u64::from(*days),
                "{tenor} is {length} days in the registry and {days} in the listing"
            );
        }
        Ok(())
    }

    /// [`Self::check_registry`] against the registry in a file.
    pub fn check_registry_file(&self, path: &Path) -> Result<()> {
        let bytes = std::fs::read(path).with_context(|| format!("{}", path.display()))?;
        let registry: Value = serde_json::from_slice(&bytes).with_context(|| format!("{}", path.display()))?;
        self.check_registry(&registry)
            .with_context(|| format!("{}", path.display()))
    }

    /// A market's number on chain, by its name.
    pub fn number_of(&self, name: &str) -> Option<u16> {
        self.markets
            .iter()
            .find(|market| market.name == name)
            .map(|market| market.number)
    }

    /// Whether `name` at `tenor` is listed as market `number` at `days`.
    pub fn lists(&self, name: &str, tenor: &str, number: u16, days: u16) -> bool {
        self.number_of(name) == Some(number) && self.tenors.get(tenor) == Some(&days)
    }

    /// Whether market `number` at `days` is listed under any name.
    pub fn lists_number(&self, number: u16, days: u16) -> bool {
        self.markets.iter().any(|market| market.number == number) && self.tenors.values().any(|length| *length == days)
    }

    /// Every listed market at every tenor: name, tenor, number, days.
    pub fn keys(&self) -> Vec<(String, String, u16, u16)> {
        let mut keys = Vec::new();
        for market in &self.markets {
            for (tenor, days) in &self.tenors {
                keys.push((market.name.clone(), tenor.clone(), market.number, *days));
            }
        }
        keys
    }

    /// The allowance past a quote, in millionths of the market's unit.
    pub fn allowance(&self) -> Result<u32> {
        parse_fixed(&self.allowance, PRICE_PLACES)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| anyhow!("the allowance `{}` is not a price step", self.allowance))
    }

    /// The largest order, in thousandths of a lot.
    pub fn max_order(&self) -> Result<u64> {
        parse_fixed(&self.max_order_lots, LOT_PLACES)
            .filter(|value| *value > 0)
            .map(|value| value as u64)
            .ok_or_else(|| anyhow!("the largest order `{}` is not a size", self.max_order_lots))
    }

    /// Test USDC a member is given at a time, raw.
    pub fn faucet_amount(&self) -> Result<u64> {
        usdc(&self.faucet.amount, "the faucet's amount")
    }

    /// Test USDC the relayer is to hold, raw.
    pub fn relayer_float(&self) -> Result<u64> {
        usdc(&self.relayer_float, "the relayer's float")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn listing() -> Listing {
        serde_json::from_value(serde_json::json!({
            "network": LOCALNET,
            "tenors": {"1W": 7, "1M": 30},
            "markets": [{"name": "dallas_tavg", "number": 7}, {"name": "london_hdd", "number": 8}],
            "allowance": "0.010000",
            "quote_seconds": 90,
            "max_order_lots": "8.000",
            "faucet": {"amount": "500.000000", "per_address_hours": 24},
            "relayer_float": "2000.000000",
        }))
        .unwrap()
    }

    #[test]
    fn a_listing_names_each_market_and_tenor_once_and_its_amounts_parse() {
        let good = listing();
        good.check().unwrap();
        assert_eq!(good.number_of("london_hdd"), Some(8));
        assert!(good.lists("dallas_tavg", "1M", 7, 30));
        assert!(!good.lists("dallas_tavg", "1M", 8, 30));
        assert!(!good.lists("dallas_tavg", "1W", 7, 30));
        assert!(good.lists_number(8, 7) && !good.lists_number(9, 7) && !good.lists_number(8, 3));
        assert_eq!(good.keys().len(), 4);
        assert_eq!((good.allowance().unwrap(), good.max_order().unwrap()), (10_000, 8_000));
        assert_eq!(good.faucet_amount().unwrap(), 500_000_000);
        assert_eq!(good.relayer_float().unwrap(), 2_000_000_000);

        type Change = fn(&mut Listing);
        let broken: [(&str, Change); 11] = [
            ("another network", |l| l.network = "solana-mainnet".into()),
            ("a name twice", |l| l.markets[1].name = "dallas_tavg".into()),
            ("a number twice", |l| l.markets[1].number = 7),
            ("a name that is not plain", |l| l.markets[0].name = "Dallas TAVG".into()),
            ("a tenor's days twice", |l| {
                l.tenors.insert("7D".into(), 7);
            }),
            ("an allowance that is no price", |l| l.allowance = "a cent".into()),
            ("no largest order", |l| l.max_order_lots = "0.000".into()),
            ("a quote that lasts an hour", |l| l.quote_seconds = 3_600),
            ("a faucet that gives nothing", |l| l.faucet.amount = "0.000000".into()),
            ("a float under one grant", |l| l.relayer_float = "499.999999".into()),
            ("a float that is no amount", |l| l.relayer_float = "plenty".into()),
        ];
        for (what, change) in broken {
            let mut listing = listing();
            change(&mut listing);
            assert!(listing.check().is_err(), "{what} was taken");
        }
    }
    #[test]
    fn a_listing_is_held_to_the_numbers_the_publisher_gave() {
        let listing = listing();
        let registry = serde_json::json!({
            "markets": {"dallas_tavg": 7, "london_hdd": 8, "tokyo_tavg": 9},
            "tenors": {"1D": 1, "1W": 7, "1M": 30},
        });
        listing.check_registry(&registry).unwrap();
        for (what, registry) in [
            (
                "another market's number",
                serde_json::json!({"markets": {"dallas_tavg": 8, "london_hdd": 7}, "tenors": {"1W": 7, "1M": 30}}),
            ),
            (
                "a market the publisher has not listed",
                serde_json::json!({"markets": {"dallas_tavg": 7}, "tenors": {"1W": 7, "1M": 30}}),
            ),
            (
                "a tenor of other days",
                serde_json::json!({"markets": {"dallas_tavg": 7, "london_hdd": 8}, "tenors": {"1W": 7, "1M": 31}}),
            ),
            (
                "no tenors",
                serde_json::json!({"markets": {"dallas_tavg": 7, "london_hdd": 8}}),
            ),
            ("not a registry", serde_json::json!([])),
        ] {
            assert!(listing.check_registry(&registry).is_err(), "{what} was taken");
        }
    }

    #[test]
    fn all_of_the_registry_is_every_market_and_tenor_it_holds_in_order() {
        let registry = serde_json::json!({
            "markets": {"tokyo_tavg": 9, "dallas_tavg": 7, "london_hdd": 8},
            "tenors": {"1M": 30, "1D": 1, "1W": 7},
        });
        let markets = Listing::all_of(&registry, "markets").unwrap();
        let tenors = Listing::all_of(&registry, "tenors").unwrap();
        assert_eq!(markets, ["dallas_tavg", "london_hdd", "tokyo_tavg"]);
        assert_eq!(tenors, ["1D", "1W", "1M"]);
        // and a listing of all of it lists every market at every tenor
        fn names(list: &[String]) -> Vec<&str> {
            list.iter().map(String::as_str).collect()
        }
        let whole =
            Listing::from_registry(LOCALNET, &registry, &names(&markets), &names(&tenors), Offer::default()).unwrap();
        assert_eq!(whole.keys().len(), 9);
        assert!(whole.lists("tokyo_tavg", "1M", 9, 30));
        for (what, registry) in [
            ("no markets", serde_json::json!({"tenors": {"1D": 1}})),
            ("none listed", serde_json::json!({"markets": {}, "tenors": {"1D": 1}})),
            (
                "a market with no number",
                serde_json::json!({"markets": {"dallas_tavg": "seven"}}),
            ),
        ] {
            assert!(Listing::all_of(&registry, "markets").is_err(), "{what} was taken");
        }
    }

    #[test]
    fn a_listing_written_from_the_registry_carries_its_numbers() {
        let registry = serde_json::json!({
            "markets": {"dallas_tavg": 7, "london_hdd": 8, "tokyo_tavg": 9},
            "tenors": {"1D": 1, "1W": 7, "1M": 30},
        });
        let made = Listing::from_registry(
            DEVNET,
            &registry,
            &["london_hdd", "dallas_tavg"],
            &["1W", "1D"],
            Offer::default(),
        )
        .unwrap();
        // in the order asked for, with the publisher's numbers and days
        assert_eq!(
            made.markets,
            [
                Market {
                    name: "london_hdd".into(),
                    number: 8
                },
                Market {
                    name: "dallas_tavg".into(),
                    number: 7
                }
            ]
        );
        assert_eq!(
            made.tenors,
            BTreeMap::from([("1D".to_string(), 1), ("1W".to_string(), 7)])
        );
        assert_eq!((made.network.as_str(), made.quote_seconds), (DEVNET, 90));
        made.check_registry(&registry).unwrap();
        // what is written is read back the same
        let path = std::env::temp_dir().join(format!("whether-listing-{}.json", std::process::id()));
        made.write(&path).unwrap();
        assert_eq!(Listing::read(&path).unwrap(), made);
        std::fs::remove_file(&path).unwrap();

        let refused = |markets: &[&str], tenors: &[&str], offer: Offer| {
            Listing::from_registry(DEVNET, &registry, markets, tenors, offer).is_err()
        };
        assert!(
            refused(&["oslo_tmin"], &["1W"], Offer::default()),
            "a market not published"
        );
        assert!(
            refused(&["dallas_tavg"], &["3D"], Offer::default()),
            "a tenor not published"
        );
        assert!(refused(&[], &["1W"], Offer::default()), "no market");
        assert!(refused(&["dallas_tavg"], &[], Offer::default()), "no tenor");
        assert!(
            refused(&["dallas_tavg", "dallas_tavg"], &["1W"], Offer::default()),
            "a market twice"
        );
        assert!(
            refused(&["dallas_tavg"], &["1W", "1W"], Offer::default()),
            "a tenor twice"
        );
        assert!(
            refused(
                &["dallas_tavg"],
                &["1W"],
                Offer {
                    relayer_float: "1.000000".into(),
                    ..Offer::default()
                }
            ),
            "a float under one grant"
        );
        assert!(
            Listing::from_registry("solana-mainnet", &registry, &["dallas_tavg"], &["1W"], Offer::default()).is_err(),
            "another network"
        );
        // a number too large to be a market's is not one
        let large = serde_json::json!({"markets": {"dallas_tavg": 70000}, "tenors": {"1W": 7}});
        assert!(Listing::from_registry(DEVNET, &large, &["dallas_tavg"], &["1W"], Offer::default()).is_err());
    }
}
