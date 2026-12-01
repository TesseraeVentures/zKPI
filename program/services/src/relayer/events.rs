//! What a transaction did to a trader, read from the program's own log of it: a fill, a
//! change of margin, a liquidation, or a winner closed against a short pool. This is where
//! the stream's events for a key's own accounts come from. Nothing is inferred: an event is
//! told only when the program logged it.

use base64::Engine;
use serde_json::{json, Value};
use solana_address::Address;

use crate::client::Id;

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// The trader's own trade: which way, how much, at what price, and the fee taken.
    Fill {
        sold: bool,
        lots: i64,
        price: i64,
        fee: Option<i64>,
    },
    /// Margin added (positive) or taken back (negative).
    Margin { change: i64 },
    /// A keeper closed part of the position. `closed` is signed as the position was: a long
    /// is positive. The penalty is what was taken from the margin for it.
    Liquidated {
        closed: i64,
        price: i64,
        penalty: i64,
    },
    /// A winning position closed whole at the mark against a maker whose pool was short.
    /// `closed` is signed as the position was. `paid` is what the trader was paid.
    Reduced { closed: i64, price: i64, paid: i64 },
}

/// One event of one trader. The market is known where the program logs it: a change of
/// margin is logged without one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainEvent {
    pub trader: Address,
    pub market: Option<Id>,
    pub what: What,
}

fn i64_of(bytes: &[u8]) -> Option<i64> {
    Some(i64::from_le_bytes(bytes.try_into().ok()?))
}
fn u16_of(bytes: &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}
fn key_of(bytes: &[u8]) -> Option<Address> {
    Some(Address::new_from_array(bytes.try_into().ok()?))
}

/// Every event of a trader in a transaction's logs, in the order the program logged them.
/// Those of another maker's markets are left out: a position is with one maker.
pub fn events_in(logs: &[String], maker: &Address) -> Vec<ChainEvent> {
    let decode = |line: &str| -> Option<Vec<Vec<u8>>> {
        line.strip_prefix("Program data: ")?
            .split_whitespace()
            .map(|part| base64::engine::general_purpose::STANDARD.decode(part).ok())
            .collect()
    };
    let mut out = Vec::new();
    for line in logs {
        let Some(fields) = decode(line) else {
            continue;
        };
        let read = || -> Option<ChainEvent> {
            let name = fields.first()?.as_slice();
            if name == b"margin" {
                return Some(ChainEvent {
                    trader: key_of(fields.get(1)?)?,
                    market: None,
                    what: What::Margin {
                        change: i64_of(fields.get(2)?)?,
                    },
                });
            }
            if key_of(fields.get(1)?)? != *maker {
                return None;
            }
            let market = Some((u16_of(fields.get(2)?)?, u16_of(fields.get(3)?)?));
            match name {
                b"fill" if fields.len() >= 11 => Some(ChainEvent {
                    trader: key_of(&fields[8])?,
                    market,
                    what: What::Fill {
                        sold: fields[4] == [1],
                        lots: i64_of(&fields[5])?,
                        price: i64_of(&fields[7])?,
                        fee: fields.get(11).and_then(|fee| i64_of(fee)),
                    },
                }),
                b"liquidated" if fields.len() >= 9 => Some(ChainEvent {
                    trader: key_of(&fields[4])?,
                    market,
                    what: What::Liquidated {
                        closed: i64_of(&fields[5])?,
                        price: i64_of(&fields[6])?,
                        // half to the keeper and half to the insurance fund
                        penalty: i64_of(&fields[7])?.checked_add(i64_of(&fields[8])?)?,
                    },
                }),
                b"reduced" if fields.len() >= 8 => Some(ChainEvent {
                    trader: key_of(&fields[4])?,
                    market,
                    what: What::Reduced {
                        closed: i64_of(&fields[5])?,
                        price: i64_of(&fields[6])?,
                        paid: i64_of(&fields[7])?,
                    },
                }),
                _ => None,
            }
        };
        out.extend(read());
    }
    out
}

impl What {
    /// The event as the stream says it, without who and where.
    pub fn to_json(&self) -> Value {
        match self {
            What::Fill {
                sold,
                lots,
                price,
                fee,
            } => json!({"type": "fill", "side": if *sold { "sell" } else { "buy" },
                        "lots": lots, "price": price, "fee": fee}),
            What::Margin { change } => json!({"type": "margin", "change": change}),
            What::Liquidated {
                closed,
                price,
                penalty,
            } => json!({"type": "liquidation", "lots": closed, "price": price,
                        "penalty": penalty}),
            What::Reduced {
                closed,
                price,
                paid,
            } => json!({"type": "reduction", "lots": closed, "price": price, "paid": paid}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(fields: &[&[u8]]) -> String {
        let parts: Vec<String> = fields
            .iter()
            .map(|field| base64::engine::general_purpose::STANDARD.encode(field))
            .collect();
        format!("Program data: {}", parts.join(" "))
    }

    #[test]
    fn each_event_is_read_as_the_program_logs_it() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let (maker, other, trader) = (key(1), key(2), key(3));
        let n = |v: i64| v.to_le_bytes();
        let id = |v: u16| v.to_le_bytes();
        let fill = |maker: &Address, sold: u8| {
            line(&[
                b"fill",
                maker.as_ref(),
                &id(7),
                &id(14),
                &[sold],
                &n(2_000),
                &n(0),
                &n(20_130_860),
                trader.as_ref(),
                &9u64.to_le_bytes(),
                &88u64.to_le_bytes(),
                &n(400_000),
            ])
        };
        let logs = vec![
            "Program log: something else".to_string(),
            fill(&maker, 0),
            fill(&other, 1),
            line(&[b"margin", trader.as_ref(), &n(-20_000_000)]),
            line(&[
                b"liquidated",
                maker.as_ref(),
                &id(7),
                &id(14),
                trader.as_ref(),
                &n(-500),
                &n(21_000_000),
                &n(1_250_000),
                &n(1_250_000),
                &n(0),
                &n(0),
            ]),
            line(&[
                b"reduced",
                maker.as_ref(),
                &id(7),
                &id(14),
                trader.as_ref(),
                &n(1_500),
                &n(19_000_000),
                &n(77_000_000),
                &n(0),
                &n(0),
            ]),
            line(&[b"mark", maker.as_ref(), &id(7), &id(14)]),
            "Program data: !!notbase64".to_string(),
        ];
        let events = events_in(&logs, &maker);
        let whats: Vec<&What> = events.iter().map(|event| &event.what).collect();
        assert_eq!(
            whats,
            [
                &What::Fill {
                    sold: false,
                    lots: 2_000,
                    price: 20_130_860,
                    fee: Some(400_000)
                },
                &What::Margin {
                    change: -20_000_000
                },
                &What::Liquidated {
                    closed: -500,
                    price: 21_000_000,
                    penalty: 2_500_000
                },
                &What::Reduced {
                    closed: 1_500,
                    price: 19_000_000,
                    paid: 77_000_000
                },
            ]
        );
        assert!(events.iter().all(|event| event.trader == trader));
        assert_eq!(events[0].market, Some((7, 14)));
        assert_eq!(events[1].market, None, "a change of margin names no market");
        assert_eq!(
            events[0].what.to_json(),
            json!({"type": "fill", "side": "buy", "lots": 2_000, "price": 20_130_860,
                   "fee": 400_000})
        );
        assert_eq!(events[2].what.to_json()["type"], "liquidation");
        assert_eq!(events[3].what.to_json()["paid"], 77_000_000);
    }
}
