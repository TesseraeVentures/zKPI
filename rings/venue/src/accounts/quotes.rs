//! Quotes for the ring on account notes: the price the maker's curve would fill a size at on
//! the market as the chain holds it, the limit a member signs for it, the market's terms as the
//! chain holds them, and the venue's mark on all of it.
//!
//! The price is the perps program's own fill rule run on the maker's own account, and the terms
//! are read from the market's account, so a quote is what the chain would do at that moment and
//! nothing else. A member's wallet works out every amount it signs from the terms in the quote.
//! The venue marks the terms it gives (an HMAC under a key from its seed) and takes back only
//! terms that carry its mark, for the kind of request they were given for.

use hmac::{Hmac, Mac};
use maker_log::decimal;
use serde_json::{json, Value};
use sha2::Sha256;
use solana_pubkey::Pubkey;
use whether_perps_ring_sdk::{self as sdk, rules};
use whether_perps_ring_wallet::{format_fixed, parse_fixed, Quoted, Side, LOT_PLACES, PRICE_PLACES, USDC_PLACES};
use whether_program_core::{self as core, Market, Order};

use super::listing::Listing;
use crate::http::Refusal;

/// What a quote is for. Terms marked for one are not taken for the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A new position.
    Open,
    /// The close of a position: the fill reduces what the member holds.
    Close,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Open => "open",
            Kind::Close => "close",
        }
    }
}

fn mac(key: &[u8; 32], terms: &Quoted, kind: Kind) -> Hmac<Sha256> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("an HMAC takes a key of any length");
    mac.update(terms.signed_text().as_bytes());
    mac.update(b"|");
    mac.update(kind.name().as_bytes());
    mac
}

/// The venue's mark on `terms` for `kind`, in hex.
pub fn mark(key: &[u8; 32], terms: &Quoted, kind: Kind) -> String {
    hex::encode(mac(key, terms, kind).finalize().into_bytes())
}

/// Whether `terms` carry the venue's mark for `kind`. Compared in constant time.
pub fn marked(key: &[u8; 32], terms: &Quoted, kind: Kind) -> bool {
    let Ok(given) = hex::decode(&terms.token) else {
        return false;
    };
    mac(key, terms, kind).verify_slice(&given).is_ok()
}

/// What was asked for a quote, as the page's query gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub market: String,
    pub tenor: String,
    pub number: u16,
    pub days: u16,
    pub side: Side,
    /// Thousandths of a lot.
    pub lots: u64,
    pub kind: Kind,
}

fn get<'a>(query: &'a [(String, String)], name: &str) -> Option<&'a str> {
    query
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

impl Asked {
    /// The query of `GET quote`: `market`, `tenor`, `side`, `lots`, and `close=1` for the quote
    /// that closes a position. A close is not held to the largest order: a position is closed
    /// whole, whatever its size.
    pub fn parse(query: &[(String, String)], listing: &Listing) -> Result<Self, Refusal> {
        let market = get(query, "market").ok_or_else(|| Refusal::bad("`market` is a listed market's name."))?;
        let tenor = get(query, "tenor").ok_or_else(|| Refusal::bad("`tenor` is a listed tenor."))?;
        let (Some(number), Some(days)) = (listing.number_of(market), listing.tenors.get(tenor).copied()) else {
            return Err(Refusal::new(
                404,
                "not_listed",
                format!("{market} {tenor} is not listed on {}.", listing.network),
            ));
        };
        let side = match get(query, "side") {
            Some("buy") => Side::Buy,
            Some("sell") => Side::Sell,
            _ => return Err(Refusal::bad("`side` is buy or sell.")),
        };
        let kind = match get(query, "close") {
            None | Some("0") => Kind::Open,
            Some("1") => Kind::Close,
            Some(_) => return Err(Refusal::bad("`close` is 1 for the quote that closes a position.")),
        };
        let max = listing
            .max_order()
            .map_err(|error| Refusal::new(500, "unavailable", error.to_string()))?;
        let lots = get(query, "lots")
            .and_then(|text| parse_fixed(text, LOT_PLACES))
            .filter(|lots| *lots > 0)
            .ok_or_else(|| Refusal::bad("`lots` is a decimal string with at most three places, more than zero."))?
            as u64;
        if kind == Kind::Open && lots > max {
            return Err(Refusal::bad(format!(
                "An order is at most {} lots.",
                listing.max_order_lots
            )));
        }
        Ok(Asked {
            market: market.to_string(),
            tenor: tenor.to_string(),
            number,
            days,
            side,
            lots,
            kind,
        })
    }
}

/// Why the maker's curve fills nothing, or not all, of a size, as the simulated venue words it.
fn refusal(curve: &Market, slot: u64, error: core::Error) -> Refusal {
    let stale = curve.widening(slot).refuse_adding;
    match error {
        core::Error::Refused if curve.paused => Refusal::new(
            409,
            "paused",
            "This market is paused. Only a trade that reduces the maker's position fills.",
        ),
        core::Error::Refused if stale => Refusal::new(
            409,
            "stale",
            "The published price is too old to add exposure against. Only a trade that reduces the maker's position fills.",
        ),
        core::Error::Refused => Refusal::new(
            409,
            "refused",
            "The maker takes no more this way now: the slot cap or its inventory limit is reached. Try a smaller size, the other side, or again in a moment.",
        ),
        core::Error::NotPublished => Refusal::new(
            409,
            "not_published",
            "The maker has not published a price for this market yet.",
        ),
        other => Refusal::new(
            409,
            "refused",
            format!("The maker's curve gives no price for this: {other:?}."),
        ),
    }
}

/// The market as the chain holds it when a quote is asked: the maker, the market's terms, the
/// maker's curve, the slot and the chain's clock.
pub struct Chained<'a> {
    pub maker: &'a Pubkey,
    pub listed: &'a rules::Listed,
    pub curve: &'a Market,
    pub slot: u64,
    pub now: u64,
}

/// The answer to a quote: the maker's price for the whole size, and, when the whole size fills,
/// the terms a member signs, marked by the venue.
pub fn answer(listing: &Listing, key: &[u8; 32], asked: &Asked, chain: &Chained) -> Result<Value, Refusal> {
    let unavailable = |error: anyhow::Error| Refusal::new(500, "unavailable", error.to_string());
    let listed = chain.listed;
    if listed.mark.is_none() {
        return Err(Refusal::new(
            409,
            "not_published",
            "The market's terms are not published yet.",
        ));
    }
    if listed.fee_per_lot <= 0 {
        // A trade in the ring pays its taker fee to the till, and the ring's instruction is
        // built around that payment.
        return Err(Refusal::new(
            409,
            "not_offered",
            "This market has no taker fee, so it is not offered in the ring.",
        ));
    }
    let lots = i64::try_from(asked.lots).map_err(|_| Refusal::bad("`lots` is too large."))?;
    let order = Order {
        side: if asked.side.is_sell() {
            core::Side::Sell
        } else {
            core::Side::Buy
        },
        lots,
        limit_price: None,
        expected_sequence: None,
        // A close reduces what the member holds: the program is told the position it reduces.
        position: match (asked.kind, asked.side) {
            (Kind::Open, _) => 0,
            (Kind::Close, Side::Sell) => lots,
            (Kind::Close, Side::Buy) => -lots,
        },
    };
    let filled = chain
        .curve
        .quote(chain.slot, &order)
        .map_err(|error| refusal(chain.curve, chain.slot, error))?;
    let side = if asked.side.is_sell() { "sell" } else { "buy" };
    let mut answer = json!({
        "network": listing.network, "test_tokens": true,
        "market": asked.market, "tenor": asked.tenor, "side": side,
        "filled": decimal::Lots(filled.lots).to_string(),
        "refused": decimal::Lots(filled.refused).to_string(),
        "price": decimal::Price(filled.price).to_string(),
        "sequence": filled.sequence,
        "widening": decimal::format(filled.widening, 3),
    });
    if filled.refused != 0 {
        // The ring fills the whole size or nothing: there is nothing to sign.
        return Ok(answer);
    }
    let allowance = listing.allowance().map_err(unavailable)?;
    let quote = sdk::Quote {
        price: filled.price,
        sequence: filled.sequence,
    };
    let mut terms = Quoted {
        market: asked.market.clone(),
        tenor: asked.tenor.clone(),
        number: asked.number,
        days: asked.days,
        maker: chain.maker.to_string(),
        side: asked.side,
        lots: asked.lots,
        limit: sdk::limit_for(&quote, asked.side.is_sell(), allowance),
        sequence: filled.sequence,
        deadline: chain.now + listing.quote_seconds,
        point_value: listed.rules.point_value,
        initial_per_lot: listed.rules.initial_per_lot,
        maintenance_per_lot: listed.rules.maintenance_per_lot,
        penalty_per_lot: listed.rules.penalty_per_lot,
        min_close_share: listed.rules.min_close_share,
        min_left: listed.rules.min_left,
        fee_per_lot: listed.fee_per_lot,
        funding_index: listed.funding_index,
        token: String::new(),
    };
    terms
        .check()
        .map_err(|error| Refusal::new(409, "not_published", error.message))?;
    terms.token = mark(key, &terms, asked.kind);
    let amount = |per_lot: i64| -> Result<String, Refusal> {
        rules::requirement(per_lot, lots)
            .map(|raw| format_fixed(i128::from(raw), USDC_PLACES))
            .map_err(|error| Refusal::new(500, "unavailable", error.to_string()))
    };
    answer["ring"] = terms.ring_json();
    answer["ring"]["allowance"] = json!(format_fixed(i128::from(allowance), PRICE_PLACES));
    answer["ring"]["kind"] = json!(asked.kind.name());
    answer["ring"]["fee"] = json!(amount(listed.fee_per_lot)?);
    if asked.kind == Kind::Open {
        answer["ring"]["margin"] = json!(amount(listed.rules.initial_per_lot)?);
    }
    Ok(answer)
}

/// The terms a request carries, if they are the venue's own for `kind` and have time left.
/// `now` is the chain's clock and `least_left` how long a transaction needs to be proved and
/// sent.
pub fn accept(key: &[u8; 32], terms: &Quoted, kind: Kind, now: u64, least_left: u64) -> Result<(), Refusal> {
    if !marked(key, terms, kind) {
        return Err(Refusal::new(
            400,
            "proof",
            "These are not terms this venue quoted for this kind of request.",
        ));
    }
    if now + least_left >= terms.deadline {
        return Err(Refusal::new(
            409,
            "expired",
            "The quote has run out. Ask for a new one.",
        ));
    }
    Ok(())
}

/// Whether the market's terms on chain are still the ones a quote carried. The ring program
/// holds a trade and a close to the chain's terms, so a quote from before a change cannot land.
pub fn still_stands(terms: &Quoted, listed: &rules::Listed) -> bool {
    listed.mark.is_some()
        && (listed.market, listed.days) == (terms.number, terms.days)
        && listed.rules == terms.rules()
        && listed.fee_per_lot == terms.fee_per_lot
        && listed.funding_index == terms.funding_index
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::accounts::listing::tests::listing;

    const KEY: [u8; 32] = [11u8; 32];
    const SLOT: u64 = 521_826_000;
    const NOW: u64 = 1_794_573_000;
    const MAKER: Pubkey = Pubkey::new_from_array([6u8; 32]);

    /// A curve the maker has published 18.5 on, fresh and with no release near.
    fn curve() -> Market {
        let mut market = Market::new(core::Settings {
            convex_inventory: 10_000,
            slot_cap: 8_000,
            surge: 3_000,
            max_inventory: 20_000,
            floor: None,
            cap: None,
        })
        .unwrap();
        market
            .apply_update(
                7,
                SLOT - 10,
                &core::Entry {
                    fair: 18_500_000,
                    half_spread: 150_000_000,
                    slope: 20_000_000,
                    release_slot: SLOT + 100_000,
                    release_window_slots: 600,
                    stale_after_slots: 54_000,
                },
            )
            .unwrap();
        market
    }

    pub(crate) fn listed() -> rules::Listed {
        rules::Listed {
            market: 7,
            days: 7,
            rules: rules::Terms {
                point_value: 1_000_000,
                initial_per_lot: 8_000_000,
                maintenance_per_lot: 4_000_000,
                penalty_per_lot: 1_000_000,
                min_close_share: 200,
                min_left: 100,
            },
            fee_per_lot: 100_000,
            mark: Some(18_500_000),
            funding_index: -250_000,
        }
    }

    fn query(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn asked(side: &str, lots: &str, close: bool) -> Asked {
        let mut pairs = vec![
            ("market", "dallas_tavg"),
            ("tenor", "1W"),
            ("side", side),
            ("lots", lots),
        ];
        if close {
            pairs.push(("close", "1"));
        }
        Asked::parse(&query(&pairs), &listing()).unwrap()
    }

    fn quote(asked: &Asked, listed: &rules::Listed) -> Result<Value, Refusal> {
        let curve = curve();
        answer(
            &listing(),
            &KEY,
            asked,
            &Chained {
                maker: &MAKER,
                listed,
                curve: &curve,
                slot: SLOT,
                now: NOW,
            },
        )
    }

    #[test]
    fn a_quote_carries_the_curves_fill_and_the_markets_terms_under_the_venues_mark() {
        let buy = asked("buy", "3.000", false);
        let answer = quote(&buy, &listed()).unwrap();
        assert_eq!(answer["refused"], "0.000");
        let terms = Quoted::from_quote(&answer).unwrap();
        // the limit is the curve's own fill, moved against the member by the allowance
        let order = Order {
            side: core::Side::Buy,
            lots: 3_000,
            limit_price: None,
            expected_sequence: None,
            position: 0,
        };
        let filled = curve().quote(SLOT, &order).unwrap();
        assert_eq!(answer["price"], decimal::Price(filled.price).to_string());
        assert_eq!(terms.limit, filled.price + 10_000);
        assert_eq!((terms.sequence, terms.deadline), (7, NOW + 90));
        assert_eq!((terms.number, terms.days, terms.lots), (7, 7, 3_000));
        assert_eq!(terms.maker, MAKER.to_string());
        // the terms are the chain's, and what three lots post and pay is worked out by the rule
        assert_eq!(terms.rules(), listed().rules);
        assert_eq!((terms.fee_per_lot, terms.funding_index), (100_000, -250_000));
        assert_eq!(answer["ring"]["margin"], "24.000000");
        assert_eq!(answer["ring"]["fee"], "0.300000");
        assert_eq!(answer["ring"]["kind"], "open");
        assert!(still_stands(&terms, &listed()));

        // the mark is for this kind of request and for exactly these terms
        assert!(accept(&KEY, &terms, Kind::Open, NOW, 12).is_ok());
        assert_eq!(accept(&KEY, &terms, Kind::Close, NOW, 12).unwrap_err().code, "proof");
        assert_eq!(
            accept(&[12u8; 32], &terms, Kind::Open, NOW, 12).unwrap_err().code,
            "proof"
        );
        let changed: [fn(&mut Quoted); 9] = [
            |t| t.limit += 1,
            |t| t.lots += 1,
            |t| t.deadline += 1,
            |t| t.initial_per_lot -= 1,
            |t| t.maintenance_per_lot -= 1,
            |t| t.fee_per_lot -= 1,
            |t| t.funding_index += 1,
            |t| t.point_value += 1,
            |t| t.maker = Pubkey::new_from_array([7u8; 32]).to_string(),
        ];
        for change in changed {
            let mut other = terms.clone();
            change(&mut other);
            assert_eq!(accept(&KEY, &other, Kind::Open, NOW, 12).unwrap_err().code, "proof");
        }
        // it runs out with time to prove and send to spare
        assert!(accept(&KEY, &terms, Kind::Open, NOW + 77, 12).is_ok());
        assert_eq!(
            accept(&KEY, &terms, Kind::Open, NOW + 78, 12).unwrap_err().code,
            "expired"
        );
    }

    #[test]
    fn a_close_is_quoted_as_a_fill_that_reduces_and_shows_no_margin() {
        let close = asked("sell", "3.000", true);
        let answer = quote(&close, &listed()).unwrap();
        let terms = Quoted::from_quote(&answer).unwrap();
        let order = Order {
            side: core::Side::Sell,
            lots: 3_000,
            limit_price: None,
            expected_sequence: None,
            position: 3_000,
        };
        let filled = curve().quote(SLOT, &order).unwrap();
        assert_eq!(terms.limit, filled.price - 10_000);
        assert_eq!(answer["ring"]["kind"], "close");
        assert!(answer["ring"].get("margin").is_none());
        assert_eq!(answer["ring"]["fee"], "0.300000");
        assert!(accept(&KEY, &terms, Kind::Close, NOW, 12).is_ok());
        assert_eq!(accept(&KEY, &terms, Kind::Open, NOW, 12).unwrap_err().code, "proof");
        // a close may be larger than the largest order, and an open may not
        assert!(Asked::parse(
            &query(&[
                ("market", "dallas_tavg"),
                ("tenor", "1W"),
                ("side", "sell"),
                ("lots", "9.000"),
                ("close", "1")
            ]),
            &listing()
        )
        .is_ok());
        assert_eq!(
            Asked::parse(
                &query(&[
                    ("market", "dallas_tavg"),
                    ("tenor", "1W"),
                    ("side", "sell"),
                    ("lots", "9.000")
                ]),
                &listing()
            )
            .unwrap_err()
            .code,
            "bad_request"
        );
    }

    #[test]
    fn a_quote_is_refused_or_carries_nothing_to_sign_when_it_should() {
        // not listed, and a query that does not parse
        for (pairs, code) in [
            (
                vec![
                    ("market", "paris_tavg"),
                    ("tenor", "1W"),
                    ("side", "buy"),
                    ("lots", "1"),
                ],
                "not_listed",
            ),
            (
                vec![
                    ("market", "dallas_tavg"),
                    ("tenor", "3D"),
                    ("side", "buy"),
                    ("lots", "1"),
                ],
                "not_listed",
            ),
            (
                vec![
                    ("market", "dallas_tavg"),
                    ("tenor", "1W"),
                    ("side", "hold"),
                    ("lots", "1"),
                ],
                "bad_request",
            ),
            (
                vec![
                    ("market", "dallas_tavg"),
                    ("tenor", "1W"),
                    ("side", "buy"),
                    ("lots", "0"),
                ],
                "bad_request",
            ),
            (
                vec![
                    ("market", "dallas_tavg"),
                    ("tenor", "1W"),
                    ("side", "buy"),
                    ("lots", "1.0005"),
                ],
                "bad_request",
            ),
        ] {
            assert_eq!(
                Asked::parse(&query(&pairs), &listing()).unwrap_err().code,
                code,
                "{pairs:?}"
            );
        }
        // terms that are not published, and a market with no fee
        let buy = asked("buy", "3.000", false);
        let mut unpublished = listed();
        unpublished.mark = None;
        assert_eq!(quote(&buy, &unpublished).unwrap_err().code, "not_published");
        let mut free = listed();
        free.fee_per_lot = 0;
        assert_eq!(quote(&buy, &free).unwrap_err().code, "not_offered");
        // a size past the curve's cap for one slot: the price of the part it fills is shown, and
        // there is nothing to sign
        let large = Asked {
            lots: 9_000,
            ..buy.clone()
        };
        let partly = quote(&large, &listed()).unwrap();
        assert_ne!(partly["refused"], "0.000");
        assert!(partly.get("ring").is_none());
        assert_eq!(Quoted::from_quote(&partly).unwrap_err().code.as_str(), "quote");
    }

    #[test]
    fn terms_that_changed_on_chain_since_the_quote_no_longer_stand() {
        let answer = quote(&asked("buy", "3.000", false), &listed()).unwrap();
        let terms = Quoted::from_quote(&answer).unwrap();
        let changed: [fn(&mut rules::Listed); 6] = [
            |l| l.funding_index += 1,
            |l| l.fee_per_lot += 1,
            |l| l.rules.initial_per_lot += 1,
            |l| l.rules.maintenance_per_lot += 1,
            |l| l.mark = None,
            |l| l.days = 30,
        ];
        for change in changed {
            let mut now = listed();
            change(&mut now);
            assert!(!still_stands(&terms, &now));
        }
        // the mark moving is not a change of terms
        let mut moved = listed();
        moved.mark = Some(19_000_000);
        assert!(still_stands(&terms, &moved));
    }
}
