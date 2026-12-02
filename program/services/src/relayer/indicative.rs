//! Signed two-sided indicative quotes from admitted market makers (`POST /perps/api/maker/quotes`)
//! and multi-maker median mark calculation (Spec v1.1, Sections 7 & 10.2).
//!
//! Each admitted maker (or its registered on-chain `quoter` key) streams signed two-sided quotes
//! with a maximum TTL of `MAX_TTL_SECS` (60s; recommended 30s). When at least
//! `MIN_MAKERS_FOR_MEDIAN` (3) admitted makers have fresh quotes in a `(market, tenor)`, the
//! indicative mark is the median of their midpoints clamped to within `±5%` (`CLAMP_BPS = 500`)
//! of the public index and inside the market collar `[floor, cap]`. With fewer than 3 fresh
//! makers, the mark falls back to the public index and funding is zero (`funding_active: false`).

use std::collections::BTreeMap;

use serde_json::{json, Value};
use solana_address::Address;
use solana_signature::Signature;

use super::{refuse, trader_of, whole, Refusal};

/// Minimum number of fresh admitted makers required before indicative quotes move the mark.
pub const MIN_MAKERS_FOR_MEDIAN: usize = 3;
/// Maximum allowed deviation of the median indicative mark from the public index (5% = 500 bps).
pub const CLAMP_BPS: i128 = 500;
/// Maximum allowed quote lifetime in seconds (Spec Sec. 7 recommends 30s; hard upper bound 60s).
pub const MAX_TTL_SECS: u64 = 60;
/// Maximum total stored indicative quotes across all markets and makers.
pub const QUOTES_MOST: usize = 2_048;

/// Canonical 8-line UTF-8 message signed by the maker or its registered `quoter` key.
pub fn message(
    maker: &str,
    market: &str,
    tenor: &str,
    bid: i64,
    ask: i64,
    max_lots: i64,
    expiry: u64,
) -> String {
    format!(
        "whether.market devnet indicative quote\n\
         maker: {maker}\n\
         market: {market}\n\
         tenor: {tenor}\n\
         bid: {bid}\n\
         ask: {ask}\n\
         max_lots: {max_lots}\n\
         expiry: {expiry}"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndicativeQuote {
    pub maker: String,
    pub market: String,
    pub tenor: String,
    pub bid: i64,
    pub ask: i64,
    pub max_lots: i64,
    pub expiry: u64,
    pub received: u64,
    pub signer: String,
}

impl IndicativeQuote {
    /// Exact integer midpoint `(bid + ask) / 2` without overflow.
    pub fn mid(&self) -> i64 {
        ((i128::from(self.bid) + i128::from(self.ask)) / 2) as i64
    }

    pub fn to_json(&self, now: u64) -> Value {
        json!({
            "maker": self.maker,
            "market": self.market,
            "tenor": self.tenor,
            "bid": self.bid,
            "ask": self.ask,
            "mid": self.mid(),
            "max_lots": self.max_lots,
            "expiry": self.expiry,
            "ttl_secs": self.expiry.saturating_sub(now),
            "received": self.received,
            "signer": self.signer,
        })
    }
}

/// Result of computing the multi-maker median mark for one `(market, tenor)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MedianMark {
    pub mark: i64,
    pub raw_median: Option<i64>,
    pub source: &'static str,
    pub fresh_makers: usize,
    pub funding_active: bool,
}

/// Computes the exact integer median of `mids`, clamped to `±5%` of `index` and `[floor, cap]`.
pub fn compute_median_mark(
    index: i64,
    floor: Option<i64>,
    cap: Option<i64>,
    mids: &[i64],
) -> MedianMark {
    if mids.len() < MIN_MAKERS_FOR_MEDIAN {
        return MedianMark {
            mark: index,
            raw_median: None,
            source: "index_fallback",
            fresh_makers: mids.len(),
            funding_active: false,
        };
    }
    let mut sorted = mids.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let raw = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        ((i128::from(sorted[n / 2 - 1]) + i128::from(sorted[n / 2])) / 2) as i64
    };
    let idx = i128::from(index);
    let band = (idx.abs() * CLAMP_BPS) / 10_000;
    let low = (idx - band) as i64;
    let high = (idx + band) as i64;
    let mut clamped = raw.clamp(low, high);
    if let Some(f) = floor {
        if clamped < f {
            clamped = f;
        }
    }
    if let Some(c) = cap {
        if clamped > c {
            clamped = c;
        }
    }
    MedianMark {
        mark: clamped,
        raw_median: Some(raw),
        source: "median_quotes",
        fresh_makers: mids.len(),
        funding_active: true,
    }
}

/// In-memory store of fresh admitted-maker indicative quotes keyed by `(market, tenor, maker)`.
#[derive(Debug, Default)]
pub struct IndicativeBook {
    quotes: BTreeMap<(String, String, String), IndicativeQuote>,
}

impl IndicativeBook {
    /// Drops any quotes whose `expiry <= now`.
    pub fn prune(&mut self, now: u64) {
        self.quotes.retain(|_, q| q.expiry > now);
    }

    /// Validates signature, bounds, and TTL, then stores the maker's indicative quote.
    #[allow(clippy::too_many_arguments)]
    pub fn submit(
        &mut self,
        now: u64,
        body: &Value,
        admitted_makers: &BTreeMap<Address, Option<Address>>,
        floor: Option<i64>,
        cap: Option<i64>,
        market: &str,
        tenor: &str,
    ) -> Result<IndicativeQuote, Refusal> {
        self.prune(now);
        let maker = trader_of(body["maker"].as_str())
            .map_err(|_| refuse(400, "maker", "`maker` is not a valid address."))?;
        let Some(quoter) = admitted_makers.get(&maker) else {
            return Err(refuse(
                403,
                "not_admitted",
                "Only admitted market makers may submit indicative quotes.",
            ));
        };
        let bid = whole(body, "bid")?;
        let ask = whole(body, "ask")?;
        let max_lots = whole(body, "max_lots")?;
        let expiry = body["expiry"]
            .as_u64()
            .ok_or_else(|| refuse(400, "expiry", "`expiry` must be a unix timestamp in seconds."))?;
        if ask < bid {
            return Err(refuse(400, "crossed", "`ask` must be greater than or equal to `bid`."));
        }
        if max_lots <= 0 {
            return Err(refuse(400, "max_lots", "`max_lots` must be positive."));
        }
        if let Some(f) = floor {
            if bid < f {
                return Err(refuse(400, "collar", "`bid` is below the market collar floor."));
            }
        }
        if let Some(c) = cap {
            if ask > c {
                return Err(refuse(400, "collar", "`ask` is above the market collar cap."));
            }
        }
        if expiry <= now {
            return Err(refuse(400, "expired", "Quote `expiry` is already in the past."));
        }
        if expiry > now.saturating_add(MAX_TTL_SECS) {
            return Err(refuse(
                400,
                "ttl",
                format!("Quote TTL exceeds the {MAX_TTL_SECS}-second maximum."),
            ));
        }
        let sig_bytes: [u8; 64] = body["signature"]
            .as_str()
            .and_then(|text| bs58::decode(text).into_vec().ok())
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| refuse(400, "signature", "`signature` must be a 64-byte base58 Ed25519 signature."))?;
        let maker_text = maker.to_string();
        let canonical = message(&maker_text, market, tenor, bid, ask, max_lots, expiry);
        let sig = Signature::from(sig_bytes);
        let signer = if sig.verify(maker.as_ref(), canonical.as_bytes()) {
            maker_text.clone()
        } else if let Some(q) = quoter {
            if sig.verify(q.as_ref(), canonical.as_bytes()) {
                q.to_string()
            } else {
                return Err(refuse(
                    403,
                    "signature",
                    "Signature does not match the maker key or its registered quoter key.",
                ));
            }
        } else {
            return Err(refuse(
                403,
                "signature",
                "Signature does not match the maker key.",
            ));
        };

        let key = (market.to_string(), tenor.to_string(), maker_text.clone());
        if !self.quotes.contains_key(&key) && self.quotes.len() >= QUOTES_MOST {
            return Err(refuse(507, "full", "Indicative quote book is full."));
        }
        let quote = IndicativeQuote {
            maker: maker_text,
            market: market.to_string(),
            tenor: tenor.to_string(),
            bid,
            ask,
            max_lots,
            expiry,
            received: now,
            signer,
        };
        self.quotes.insert(key, quote.clone());
        Ok(quote)
    }

    /// Fresh quotes for `(market, tenor)` (or all markets when `filter` is `None`).
    pub fn fresh(&mut self, now: u64, filter: Option<(&str, Option<&str>)>) -> Vec<IndicativeQuote> {
        self.prune(now);
        self.quotes
            .values()
            .filter(|q| match filter {
                None => true,
                Some((m, None)) => q.market == m,
                Some((m, Some(t))) => q.market == m && q.tenor == t,
            })
            .cloned()
            .collect()
    }

    /// Computes the multi-maker median mark for `(market, tenor)` at time `now`.
    pub fn median_for(
        &mut self,
        now: u64,
        market: &str,
        tenor: &str,
        index: i64,
        floor: Option<i64>,
        cap: Option<i64>,
    ) -> MedianMark {
        self.prune(now);
        let mids: Vec<i64> = self
            .quotes
            .values()
            .filter(|q| q.market == market && q.tenor == tenor)
            .map(IndicativeQuote::mid)
            .collect();
        compute_median_mark(index, floor, cap, &mids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solana_keypair::Keypair;
    use solana_signer::Signer;

    fn sign_quote(
        signer: &Keypair,
        maker: &Address,
        market: &str,
        tenor: &str,
        bid: i64,
        ask: i64,
        max_lots: i64,
        expiry: u64,
    ) -> Value {
        let m = maker.to_string();
        let text = message(&m, market, tenor, bid, ask, max_lots, expiry);
        let sig = signer.sign_message(text.as_bytes());
        json!({
            "maker": m,
            "market": market,
            "tenor": tenor,
            "bid": bid,
            "ask": ask,
            "max_lots": max_lots,
            "expiry": expiry,
            "signature": sig.to_string(),
        })
    }

    #[test]
    fn median_mark_falls_back_below_three_and_clamps_within_five_percent_at_three() {
        // Fewer than 3 fresh quotes -> index fallback, funding_active = false
        let two = compute_median_mark(400_000_000, Some(0), Some(2_400_000_000), &[410_000_000, 412_000_000]);
        assert_eq!(two.mark, 400_000_000);
        assert_eq!(two.source, "index_fallback");
        assert!(!two.funding_active);

        // 3 fresh quotes inside ±5% -> exact median
        let three = compute_median_mark(
            400_000_000,
            Some(0),
            Some(2_400_000_000),
            &[404_000_000, 415_000_000, 408_000_000],
        );
        assert_eq!(three.mark, 408_000_000);
        assert_eq!(three.raw_median, Some(408_000_000));
        assert_eq!(three.source, "median_quotes");
        assert!(three.funding_active);

        // 3 fresh quotes far above +5% -> clamped at 400M * 1.05 = 420M
        let high = compute_median_mark(
            400_000_000,
            Some(0),
            Some(2_400_000_000),
            &[490_000_000, 500_000_000, 510_000_000],
        );
        assert_eq!(high.mark, 420_000_000);
        assert_eq!(high.raw_median, Some(500_000_000));

        // Collar cap tighter than +5% still binds
        let capped = compute_median_mark(
            7_100_000,
            Some(4_100_000),
            Some(7_200_000),
            &[7_400_000, 7_450_000, 7_500_000],
        );
        assert_eq!(capped.mark, 7_200_000);
    }

    #[test]
    fn book_accepts_maker_or_quoter_signatures_and_enforces_ttl_and_admission() {
        let m1 = Keypair::new();
        let m2 = Keypair::new();
        let q2 = Keypair::new();
        let m3 = Keypair::new();
        let stranger = Keypair::new();

        let mut admitted = BTreeMap::new();
        admitted.insert(m1.pubkey(), None);
        admitted.insert(m2.pubkey(), Some(q2.pubkey()));
        admitted.insert(m3.pubkey(), None);

        let now = 1_796_220_000;
        let mut book = IndicativeBook::default();

        // Stranger rejected
        let bad = sign_quote(&stranger, &stranger.pubkey(), "SOL-REV-PERP", "7E", 420_000_000, 424_000_000, 10_000, now + 30);
        assert!(book.submit(now, &bad, &admitted, Some(0), Some(2_400_000_000), "SOL-REV-PERP", "7E").is_err());

        // TTL > 60s rejected
        let long_ttl = sign_quote(&m1, &m1.pubkey(), "SOL-REV-PERP", "7E", 420_000_000, 424_000_000, 10_000, now + 90);
        assert!(book.submit(now, &long_ttl, &admitted, Some(0), Some(2_400_000_000), "SOL-REV-PERP", "7E").is_err());

        // Valid quotes from m1 (maker key), m2 (registered quoter key), and m3
        for (signer, maker, bid, ask) in [
            (&m1, m1.pubkey(), 422_000_000, 426_000_000),
            (&q2, m2.pubkey(), 424_000_000, 428_000_000),
            (&m3, m3.pubkey(), 428_000_000, 432_000_000),
        ] {
            let body = sign_quote(signer, &maker, "SOL-REV-PERP", "7E", bid, ask, 10_000, now + 30);
            book.submit(now, &body, &admitted, Some(0), Some(2_400_000_000), "SOL-REV-PERP", "7E").unwrap();
        }

        let mark = book.median_for(now + 5, "SOL-REV-PERP", "7E", 425_000_000, Some(0), Some(2_400_000_000));
        assert_eq!(mark.fresh_makers, 3);
        assert_eq!(mark.mark, 426_000_000);
        assert!(mark.funding_active);

        // After expiry, falls back to index
        let expired = book.median_for(now + 31, "SOL-REV-PERP", "7E", 425_000_000, Some(0), Some(2_400_000_000));
        assert_eq!(expired.fresh_makers, 0);
        assert_eq!(expired.mark, 425_000_000);
        assert!(!expired.funding_active);
    }
}
