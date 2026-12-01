//! What a wallet is told by the venue: the instance it trades on, and the terms of one quote.
//! Both arrive as the JSON the venue's calls answer with, so the page hands them over unread.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use solana_pubkey::Pubkey;
use spr_keypair::X25519Pubkey;
use spr_transaction::Mint;

use crate::error::{Code, Error, Result};

/// Prices are millionths of the market's unit, sizes thousandths of a lot, and USDC is raw
/// (millionths), as the perps program and the ring count them.
pub const PRICE_PLACES: u32 = 6;
pub const LOT_PLACES: u32 = 3;
pub const USDC_PLACES: u32 = 6;

/// A decimal string with at most `places` places, as a whole number of the last place.
pub fn parse_fixed(text: &str, places: u32) -> Option<i64> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.is_empty()
        || fraction.len() > places as usize
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || (text.contains('.') && fraction.is_empty())
    {
        return None;
    }
    let mut value: i64 = whole.parse().ok()?;
    value = value.checked_mul(10i64.checked_pow(places)?)?;
    if !fraction.is_empty() {
        let scale = 10i64.checked_pow(places - fraction.len() as u32)?;
        value = value.checked_add(fraction.parse::<i64>().ok()?.checked_mul(scale)?)?;
    }
    Some(if negative { -value } else { value })
}

/// A whole number of the last place as a decimal string with exactly `places` places.
pub fn format_fixed(value: i128, places: u32) -> String {
    let one = 10i128.pow(places);
    let sign = if value < 0 { "-" } else { "" };
    let magnitude = value.unsigned_abs();
    let one = one.unsigned_abs();
    format!(
        "{sign}{}.{:0width$}",
        magnitude / one,
        magnitude % one,
        width = places as usize
    )
}

/// The instance a wallet trades on: what the venue's `ring/info` answers under `wallet`. Every
/// value is public.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instance {
    /// The ring program. A wallet is built for one, and refuses any other.
    pub ring_program: String,
    pub usdc_mint: String,
    /// The mint's number in the pool's registry.
    pub usdc_asset_id: u64,
    /// The pool tree the ring's notes live in.
    pub tree: String,
    pub tree_id: u16,
    /// Who sends and pays for the member's transactions. The member's signature does not name
    /// it: the pool lets anyone relay a transaction the member signed.
    pub relayer: String,
    /// The key position notes are encrypted to: the venue's, in hex.
    pub venue_viewing_key: String,
    /// The ring's till: the token account of the ring's authority that the taker fee and what a
    /// close moves pass through.
    pub till: String,
}

fn address(text: &str, what: &str) -> Result<Pubkey> {
    Pubkey::from_str(text).map_err(|_| Error::new(Code::Instance, format!("the venue's {what} is not an address")))
}

impl Instance {
    pub fn from_json(value: &Value) -> Result<Self> {
        let instance: Instance = serde_json::from_value(value.clone())
            .map_err(|error| Error::new(Code::Instance, format!("the venue's instance does not parse: {error}")))?;
        instance.check()?;
        Ok(instance)
    }

    /// The instance is one this wallet was built for.
    pub fn check(&self) -> Result<()> {
        let built_for = whether_perps_ring_sdk::program_id();
        if address(&self.ring_program, "ring program")? != built_for {
            return Err(Error::new(
                Code::Instance,
                format!(
                    "this wallet is for the ring at {built_for}, and the venue names {}",
                    self.ring_program
                ),
            ));
        }
        self.usdc()?;
        self.tree()?;
        self.relayer()?;
        self.venue_viewing_key()?;
        self.till()?;
        Ok(())
    }

    pub fn usdc(&self) -> Result<Mint> {
        let mint = address(&self.usdc_mint, "USDC mint")?;
        Ok(Mint::new(
            solana_address::Address::new_from_array(mint.to_bytes()),
            self.usdc_asset_id,
        ))
    }

    pub fn tree(&self) -> Result<Pubkey> {
        address(&self.tree, "tree")
    }

    pub fn relayer(&self) -> Result<Pubkey> {
        address(&self.relayer, "relayer")
    }

    pub fn till(&self) -> Result<Pubkey> {
        address(&self.till, "till")
    }

    pub fn venue_viewing_key(&self) -> Result<X25519Pubkey> {
        hex::decode(&self.venue_viewing_key)
            .ok()
            .and_then(|bytes| <[u8; 33]>::try_from(bytes).ok())
            .and_then(|bytes| X25519Pubkey::from_bytes(bytes).ok())
            .ok_or_else(|| Error::new(Code::Instance, "the venue's viewing key is not a viewing key in hex"))
    }
}

/// The side that takes the maker's quote.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Buy,
    Sell,
}

impl Side {
    pub fn is_sell(self) -> bool {
        self == Side::Sell
    }

    pub fn opposite(self) -> Side {
        match self {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        }
    }

    pub fn of(sell: bool) -> Side {
        if sell {
            Side::Sell
        } else {
            Side::Buy
        }
    }
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a Value> {
    value
        .get(name)
        .filter(|found| !found.is_null())
        .ok_or_else(|| Error::new(Code::Quote, format!("the quote has no `{name}`")))
}

fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    field(value, name)?
        .as_str()
        .ok_or_else(|| Error::new(Code::Quote, format!("the quote's `{name}` is not text")))
}

fn count(value: &Value, name: &str) -> Result<u64> {
    field(value, name)?
        .as_u64()
        .ok_or_else(|| Error::new(Code::Quote, format!("the quote's `{name}` is not a count")))
}

fn fixed(value: &Value, name: &str, places: u32) -> Result<i64> {
    parse_fixed(text(value, name)?, places)
        .ok_or_else(|| Error::new(Code::Quote, format!("the quote's `{name}` is not a decimal")))
}

/// The terms of one quote on the perps program with collateral: what a member's position is
/// opened or closed for, with the market's terms as they stood when the quote was made
/// (`docs/collateral_and_makers_spec.md`, sections 4 and 16). The venue signs them (`token`), so
/// it takes back only terms it gave. A member signs the amounts that follow from them, and the
/// ring program checks the same amounts against the chain, so a quote whose market has since
/// changed does not land.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quoted {
    pub market: String,
    pub tenor: String,
    /// The market at this tenor as the chain names it.
    pub number: u16,
    pub days: u16,
    /// The maker whose curve the quote is on, by its key.
    pub maker: String,
    /// The side of this fill: for a close, the opposite of the position's.
    pub side: Side,
    /// Thousandths of a lot.
    pub lots: u64,
    /// The member's limit, in millionths of the market's unit: the quote moved against them by
    /// the venue's allowance. A position is entered, or closed, at exactly this price.
    pub limit: i64,
    /// The maker's update the quote was made on.
    pub sequence: u64,
    /// Unix seconds. The transaction fails after it.
    pub deadline: u64,
    /// Raw USDC one lot pays per one unit of price.
    pub point_value: i64,
    /// Raw USDC a lot posts to open, and what it must hold to stay open.
    pub initial_per_lot: i64,
    pub maintenance_per_lot: i64,
    /// Raw USDC a liquidated lot pays.
    pub penalty_per_lot: i64,
    /// The least share of a position one liquidation closes, in thousandths, and the least size
    /// it leaves open, in thousandths of a lot.
    pub min_close_share: i64,
    pub min_left: i64,
    /// The taker fee, raw USDC a lot.
    pub fee_per_lot: i64,
    /// The market's funding index, in millionths of its unit: a position opened now enters at
    /// it, and one closed now is settled to it.
    pub funding_index: i64,
    /// The venue's mark on these terms.
    pub token: String,
}

impl Quoted {
    /// The terms in a quote as the venue answers it: `market`, `tenor` and `side` at the top, and
    /// the rest under `ring`. A quote the maker would not fill whole has no `ring`.
    pub fn from_quote(quote: &Value) -> Result<Self> {
        let ring = quote.get("ring").filter(|ring| ring.is_object()).ok_or_else(|| {
            Error::new(
                Code::Quote,
                "the maker does not fill this size whole now, so there is nothing to sign",
            )
        })?;
        let side = match text(quote, "side")? {
            "buy" => Side::Buy,
            "sell" => Side::Sell,
            _ => return Err(Error::new(Code::Quote, "the quote's `side` is not buy or sell")),
        };
        let number = |name: &str| -> Result<u16> {
            u16::try_from(count(ring, name)?)
                .map_err(|_| Error::new(Code::Quote, format!("the quote's `{name}` is too large")))
        };
        let quoted = Quoted {
            market: text(quote, "market")?.to_string(),
            tenor: text(quote, "tenor")?.to_string(),
            number: number("number")?,
            days: number("days")?,
            maker: text(ring, "maker")?.to_string(),
            side,
            lots: u64::try_from(fixed(ring, "lots", LOT_PLACES)?)
                .map_err(|_| Error::new(Code::Quote, "the quote's size is more than zero"))?,
            limit: fixed(ring, "limit", PRICE_PLACES)?,
            sequence: count(ring, "sequence")?,
            deadline: count(ring, "deadline")?,
            point_value: fixed(ring, "point_value", USDC_PLACES)?,
            initial_per_lot: fixed(ring, "initial_per_lot", USDC_PLACES)?,
            maintenance_per_lot: fixed(ring, "maintenance_per_lot", USDC_PLACES)?,
            penalty_per_lot: fixed(ring, "penalty_per_lot", USDC_PLACES)?,
            min_close_share: i64::try_from(count(ring, "min_close_share")?)
                .map_err(|_| Error::new(Code::Quote, "the quote's `min_close_share` is too large"))?,
            min_left: fixed(ring, "min_left", LOT_PLACES)?,
            fee_per_lot: fixed(ring, "fee_per_lot", USDC_PLACES)?,
            funding_index: fixed(ring, "funding_index", PRICE_PLACES)?,
            token: text(ring, "token")?.to_string(),
        };
        quoted.check()?;
        Ok(quoted)
    }

    /// The terms are ones the rules take: a size, a maker, a fee that is not negative, and a
    /// market's terms that hold together.
    pub fn check(&self) -> Result<()> {
        if self.lots == 0 || self.fee_per_lot < 0 {
            return Err(Error::new(
                Code::Quote,
                "the quote's size is more than zero and its fee is not negative",
            ));
        }
        self.maker_key()?;
        self.rules()
            .validate()
            .map_err(|_| Error::new(Code::Quote, "the quote's market terms do not hold together"))
    }

    /// The maker's key.
    pub fn maker_key(&self) -> Result<[u8; 32]> {
        Pubkey::from_str(&self.maker)
            .map(|key| key.to_bytes())
            .map_err(|_| Error::new(Code::Quote, "the quote's `maker` is not an address"))
    }

    /// The market's terms as the rules take them.
    pub fn rules(&self) -> whether_perps_ring_sdk::rules::Terms {
        whether_perps_ring_sdk::rules::Terms {
            point_value: self.point_value,
            initial_per_lot: self.initial_per_lot,
            maintenance_per_lot: self.maintenance_per_lot,
            penalty_per_lot: self.penalty_per_lot,
            min_close_share: self.min_close_share,
            min_left: self.min_left,
        }
    }

    /// The market as the ring program reads it from the chain. A quote carries no mark: nothing a
    /// member signs is worked out from one.
    pub fn listed(&self) -> whether_perps_ring_sdk::rules::Listed {
        whether_perps_ring_sdk::rules::Listed {
            market: self.number,
            days: self.days,
            rules: self.rules(),
            fee_per_lot: self.fee_per_lot,
            mark: None,
            funding_index: self.funding_index,
        }
    }

    /// What the venue signs: every term, in one fixed order.
    pub fn signed_text(&self) -> String {
        format!(
            "whether-ring-quote-2|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.market,
            self.tenor,
            self.number,
            self.days,
            self.maker,
            if self.side.is_sell() { "sell" } else { "buy" },
            self.lots,
            self.limit,
            self.sequence,
            self.deadline,
            self.point_value,
            self.initial_per_lot,
            self.maintenance_per_lot,
            self.penalty_per_lot,
            self.min_close_share,
            self.min_left,
            self.fee_per_lot,
            self.funding_index
        )
    }

    /// The `ring` object of a quote for these terms.
    pub fn ring_json(&self) -> Value {
        let usdc = |raw: i64| format_fixed(i128::from(raw), USDC_PLACES);
        serde_json::json!({
            "number": self.number, "days": self.days, "maker": self.maker,
            "lots": format_fixed(i128::from(self.lots), LOT_PLACES),
            "limit": format_fixed(i128::from(self.limit), PRICE_PLACES),
            "sequence": self.sequence, "deadline": self.deadline,
            "point_value": usdc(self.point_value),
            "initial_per_lot": usdc(self.initial_per_lot),
            "maintenance_per_lot": usdc(self.maintenance_per_lot),
            "penalty_per_lot": usdc(self.penalty_per_lot),
            "min_close_share": self.min_close_share,
            "min_left": format_fixed(i128::from(self.min_left), LOT_PLACES),
            "fee_per_lot": usdc(self.fee_per_lot),
            "funding_index": format_fixed(i128::from(self.funding_index), PRICE_PLACES),
            "token": self.token,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_parse_exactly_and_print_back() {
        assert_eq!(parse_fixed("18.691622", 6), Some(18_691_622));
        assert_eq!(parse_fixed("-4.25", 6), Some(-4_250_000));
        assert_eq!(parse_fixed("3", 3), Some(3_000));
        assert_eq!(parse_fixed("0.001", 3), Some(1));
        for bad in ["", "-", ".5", "1.", "1.2345", "1e3", " 1", "1,0", "--1", "1.-2"] {
            assert_eq!(parse_fixed(bad, 3), None, "{bad}");
        }
        assert_eq!(parse_fixed("9223372036854775807", 6), None);
        assert_eq!(format_fixed(18_691_622, 6), "18.691622");
        assert_eq!(format_fixed(-4_250_000, 6), "-4.250000");
        assert_eq!(format_fixed(-1, 6), "-0.000001");
        assert_eq!(format_fixed(3_000, 3), "3.000");
        assert_eq!(format_fixed(0, 6), "0.000000");
    }

    fn quoted() -> Value {
        serde_json::json!({
            "network": "solana-devnet", "test_tokens": true,
            "market": "dallas_tavg", "tenor": "1W", "side": "sell",
            "ring": {"number": 4, "days": 7, "maker": "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi",
                     "lots": "3.000", "limit": "18.671622", "sequence": 412, "deadline": 1_794_573_900u64,
                     "point_value": "1.000000", "initial_per_lot": "8.000000",
                     "maintenance_per_lot": "4.000000", "penalty_per_lot": "1.000000",
                     "min_close_share": 200, "min_left": "0.100", "fee_per_lot": "0.100000",
                     "funding_index": "-0.250000", "token": "ab12"},
        })
    }

    #[test]
    fn a_quote_on_the_program_with_collateral_is_read_whole_or_not_at_all() {
        let terms = Quoted::from_quote(&quoted()).unwrap();
        assert_eq!(
            (terms.side, terms.lots, terms.limit, terms.sequence, terms.deadline),
            (Side::Sell, 3_000, 18_671_622, 412, 1_794_573_900)
        );
        assert_eq!(
            terms.rules(),
            whether_perps_ring_sdk::rules::Terms {
                point_value: 1_000_000,
                initial_per_lot: 8_000_000,
                maintenance_per_lot: 4_000_000,
                penalty_per_lot: 1_000_000,
                min_close_share: 200,
                min_left: 100,
            }
        );
        let listed = terms.listed();
        assert_eq!(
            (
                listed.market,
                listed.days,
                listed.fee_per_lot,
                listed.funding_index,
                listed.mark
            ),
            (4, 7, 100_000, -250_000, None)
        );
        assert_eq!(terms.maker_key().unwrap(), [1u8; 32]);
        assert_eq!(terms.ring_json(), quoted()["ring"]);

        let mut partly = quoted();
        partly.as_object_mut().unwrap().remove("ring");
        assert_eq!(Quoted::from_quote(&partly).unwrap_err().code, Code::Quote);
        for (name, value) in [
            ("lots", serde_json::json!("0.000")),
            ("lots", serde_json::json!("-3.000")),
            ("limit", serde_json::json!(18.67)),
            ("maker", serde_json::json!("not an address")),
            ("fee_per_lot", serde_json::json!("-0.100000")),
            // a maintenance margin above the initial margin is not a market's terms
            ("maintenance_per_lot", serde_json::json!("9.000000")),
            ("min_close_share", serde_json::json!(0)),
            ("funding_index", Value::Null),
        ] {
            let mut bad = quoted();
            bad["ring"][name] = value;
            assert_eq!(Quoted::from_quote(&bad).unwrap_err().code, Code::Quote, "{name}");
        }
    }

    #[test]
    fn every_term_of_a_quote_with_collateral_is_in_what_the_venue_signs() {
        let terms = Quoted::from_quote(&quoted()).unwrap();
        let signed = terms.signed_text();
        let mut changed = Vec::new();
        let mut change = |alter: &dyn Fn(&mut Quoted)| {
            let mut other = terms.clone();
            alter(&mut other);
            changed.push(other);
        };
        change(&|q| q.market = "oslo_tmin".into());
        change(&|q| q.tenor = "3D".into());
        change(&|q| q.number = 5);
        change(&|q| q.days = 3);
        change(&|q| q.maker = "8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR".into());
        change(&|q| q.side = Side::Buy);
        change(&|q| q.lots = 3_001);
        change(&|q| q.limit += 1);
        change(&|q| q.sequence = 413);
        change(&|q| q.deadline += 1);
        change(&|q| q.point_value += 1);
        change(&|q| q.initial_per_lot += 1);
        change(&|q| q.maintenance_per_lot += 1);
        change(&|q| q.penalty_per_lot += 1);
        change(&|q| q.min_close_share += 1);
        change(&|q| q.min_left += 1);
        change(&|q| q.fee_per_lot += 1);
        change(&|q| q.funding_index += 1);
        assert_eq!(changed.len(), 18);
        for other in changed {
            assert_ne!(other.signed_text(), signed, "{other:?}");
        }
        // The token itself is not signed: it is the signature. And the text is not the first
        // ring's, so a mark on one kind of terms is never a mark on the other.
        let mut marked = terms.clone();
        marked.token = "ff".into();
        assert_eq!(marked.signed_text(), signed);
        assert!(signed.starts_with("whether-ring-quote-2|"));
    }

    #[test]
    fn an_instance_names_the_rings_till() {
        let without = serde_json::json!({
            "ring_program": whether_perps_ring_sdk::program_id().to_string(),
            "usdc_mint": "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi", "usdc_asset_id": 1,
            "tree": "8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR", "tree_id": 1,
            "relayer": "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi",
            "venue_viewing_key": hex::encode(
                spr_keypair::ShieldedKeypair::from_keypair(spr_keypair::SigningKey::from_ed25519_bytes(&[7u8; 32]))
                    .unwrap()
                    .viewing_pubkey()
                    .as_bytes()
            ),
        });
        // an instance that names no till is not one a wallet can trade on
        assert_eq!(Instance::from_json(&without).unwrap_err().code, Code::Instance);
        let mut with = without.clone();
        with["till"] = serde_json::json!("8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR");
        let instance = Instance::from_json(&with).unwrap();
        assert_eq!(
            instance.till().unwrap().to_string(),
            "8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR"
        );
        assert_eq!(serde_json::to_value(&instance).unwrap(), with);
        with["till"] = serde_json::json!("not an address");
        assert_eq!(Instance::from_json(&with).unwrap_err().code, Code::Instance);
    }
}
