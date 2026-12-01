//! What the ledger keeps of the chain: one record for each thing the perps program logged that
//! moved a position or the protocol's money. A record is read from a transaction's logs and
//! is then the ledger's own, written as one line of JSON, so the chain's history is read once.
//!
//! Only what the perps program itself logged counts. A transaction's logs carry every
//! program's lines, and another program can log bytes that look like a fill. So the lines are
//! read with the stack of calls the runtime prints around them, and a line counts when the
//! perps program is the one running.

use base64::Engine;
use serde_json::{json, Value};
use solana_address::Address;

use crate::client::Id;
use crate::Res;

/// What the ledger reads of a transaction: its place and time, whether it failed, its logs,
/// and what each token account it named held before and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    pub signature: String,
    pub slot: u64,
    /// The block's time in seconds since 1970, where the chain gives one.
    pub time: Option<i64>,
    pub error: Option<String>,
    pub logs: Vec<String>,
    pub tokens: Vec<TokenChange>,
}

/// One token account across one transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenChange {
    pub account: Address,
    pub before: i64,
    pub after: i64,
}

/// What happened, with the fields the program logged for it. Lots are thousandths of a lot,
/// prices millionths of the market's unit and money millionths of a test USDC, as the program
/// has them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// A trade on the curve. `lots` is signed from the trader's side: a buy is positive. A
    /// member of the ring has no address here: `trader` is `None`, and the ring says whether
    /// the trade opened a position or closed one.
    Fill {
        maker: Address,
        trader: Option<Address>,
        lots: i64,
        price: i64,
        /// The taker fee the program charged, which is what was collected on chain.
        fee: i64,
        /// The part of that fee the protocol's treasury received, where the transaction's
        /// token balances say. The insurance fund received the rest.
        to_treasury: Option<i64>,
        /// For a member of the ring: whether this closed a position. A trader with an address
        /// has a position the ledger follows, so it is not needed there.
        closes: bool,
    },
    /// A keeper's liquidation. `closed` is the part of the position closed, signed as the
    /// position was: a long is positive.
    Liquidated {
        maker: Address,
        trader: Option<Address>,
        closed: i64,
        price: i64,
        to_keeper: i64,
        to_insurance: i64,
        from_insurance: i64,
        maker_bears: i64,
    },
    /// A winner closed whole against a maker whose pool is below its floor. `closed` is the
    /// position, signed.
    Reduced {
        maker: Address,
        trader: Option<Address>,
        closed: i64,
        price: i64,
        from_insurance: i64,
        unpaid: i64,
    },
    /// A day's funding added to a market's index, with the roll. `index` is the index after
    /// it, `day` the issue day it was added at, and `delta` what was added: the day's rate, a
    /// price a lot, positive when longs pay. The program logs the index and not the rate, so
    /// the ledger works `delta` out from the index before, when it reads the record.
    Funding { index: i64, day: u64, delta: i64 },
    /// The platform took this much out of the treasury.
    TreasuryWithdrawn { amount: i64 },
    /// Someone paid this much into the insurance fund.
    InsurancePaid { amount: i64 },
    /// A deposit into a maker's risk vault was claimed: `amount` bought `shares`. It is not a
    /// trade, and it is neither volume nor open interest.
    VaultBought {
        maker: Address,
        depositor: Address,
        tier: u8,
        amount: i64,
        shares: i64,
        /// The pool's value and the shares in issue after it.
        value: i64,
        total_shares: i64,
    },
    /// A withdrawal from a maker's risk vault was claimed: `shares` sold back, `to_depositor`
    /// paid out, and `to_treasury` the protocol's share of the depositor's gain, which the
    /// program paid into the treasury. That part is collected protocol revenue.
    VaultSold {
        maker: Address,
        depositor: Address,
        tier: u8,
        shares: i64,
        to_depositor: i64,
        to_treasury: i64,
        value: i64,
        total_shares: i64,
    },
}

impl What {
    /// Whether it belongs to no market: the treasury's, the insurance fund's and the vault's.
    pub fn of_no_market(&self) -> bool {
        matches!(
            self,
            What::TreasuryWithdrawn { .. }
                | What::InsurancePaid { .. }
                | What::VaultBought { .. }
                | What::VaultSold { .. }
        )
    }
}

/// One record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub signature: String,
    pub slot: u64,
    /// Seconds since 1970.
    pub time: i64,
    /// Its place among the transaction's records.
    pub n: u32,
    /// The market and tenor, for everything but the treasury's and the fund's own events.
    pub id: Option<Id>,
    /// What one daily move of one lot was worth in the market when the ledger read this, in
    /// millionths of a test USDC. Notional is made from it. `None` where the price file did
    /// not have the market then.
    pub move_value: Option<i64>,
    pub what: What,
}

impl Event {
    /// The key no two records share.
    pub fn key(&self) -> (String, u32) {
        (self.signature.clone(), self.n)
    }

    /// Where a record sorts among those of its slot: funding before the trades, since a roll
    /// is published before anyone trades on the new terms. Within one slot the chain does not
    /// say which came first.
    pub fn rank(&self) -> u8 {
        match self.what {
            What::Funding { .. } => 0,
            _ => 1,
        }
    }

    pub fn to_json(&self) -> Value {
        let mut out = json!({
            "sig": self.signature,
            "slot": self.slot,
            "time": self.time,
            "n": self.n,
        });
        let object = out.as_object_mut().expect("an object");
        let mut put = |name: &str, value: Value| {
            object.insert(name.to_string(), value);
        };
        if let Some((market, days)) = self.id {
            put("market", json!(market));
            put("days", json!(days));
        }
        if let Some(value) = self.move_value {
            put("move", json!(value));
        }
        let address = |address: &Option<Address>| match address {
            Some(address) => json!(address.to_string()),
            None => Value::Null,
        };
        match &self.what {
            What::Fill {
                maker,
                trader,
                lots,
                price,
                fee,
                to_treasury,
                closes,
            } => {
                put("kind", json!("fill"));
                put("maker", json!(maker.to_string()));
                put("trader", address(trader));
                put("lots", json!(lots));
                put("price", json!(price));
                put("fee", json!(fee));
                put("to_treasury", json!(to_treasury));
                put("closes", json!(closes));
            }
            What::Liquidated {
                maker,
                trader,
                closed,
                price,
                to_keeper,
                to_insurance,
                from_insurance,
                maker_bears,
            } => {
                put("kind", json!("liquidated"));
                put("maker", json!(maker.to_string()));
                put("trader", address(trader));
                put("closed", json!(closed));
                put("price", json!(price));
                put("to_keeper", json!(to_keeper));
                put("to_insurance", json!(to_insurance));
                put("from_insurance", json!(from_insurance));
                put("maker_bears", json!(maker_bears));
            }
            What::Reduced {
                maker,
                trader,
                closed,
                price,
                from_insurance,
                unpaid,
            } => {
                put("kind", json!("reduced"));
                put("maker", json!(maker.to_string()));
                put("trader", address(trader));
                put("closed", json!(closed));
                put("price", json!(price));
                put("from_insurance", json!(from_insurance));
                put("unpaid", json!(unpaid));
            }
            What::Funding { index, day, delta } => {
                put("kind", json!("funding"));
                put("index", json!(index));
                put("day", json!(day));
                put("delta", json!(delta));
            }
            What::TreasuryWithdrawn { amount } => {
                put("kind", json!("treasury_withdrawn"));
                put("amount", json!(amount));
            }
            What::InsurancePaid { amount } => {
                put("kind", json!("insurance_paid"));
                put("amount", json!(amount));
            }
            What::VaultBought {
                maker,
                depositor,
                tier,
                amount,
                shares,
                value,
                total_shares,
            } => {
                put("kind", json!("vault_bought"));
                put("maker", json!(maker.to_string()));
                put("depositor", json!(depositor.to_string()));
                put("tier", json!(tier));
                put("amount", json!(amount));
                put("shares", json!(shares));
                put("value", json!(value));
                put("total_shares", json!(total_shares));
            }
            What::VaultSold {
                maker,
                depositor,
                tier,
                shares,
                to_depositor,
                to_treasury,
                value,
                total_shares,
            } => {
                put("kind", json!("vault_sold"));
                put("maker", json!(maker.to_string()));
                put("depositor", json!(depositor.to_string()));
                put("tier", json!(tier));
                put("shares", json!(shares));
                put("to_depositor", json!(to_depositor));
                put("to_treasury", json!(to_treasury));
                put("value", json!(value));
                put("total_shares", json!(total_shares));
            }
        }
        out
    }

    pub fn from_json(value: &Value) -> Res<Self> {
        let whole = |name: &str| -> Res<i64> {
            value[name]
                .as_i64()
                .ok_or(format!("a record has no whole number `{name}`"))
        };
        let tier = || -> Res<u8> {
            value["tier"]
                .as_u64()
                .and_then(|tier| u8::try_from(tier).ok())
                .ok_or("a record of a vault has no tier".to_string())
        };
        let key = |name: &str| -> Res<Address> {
            let text = value[name]
                .as_str()
                .ok_or(format!("a record has no `{name}`"))?;
            crate::cli::address(text)
        };
        let maybe_key = |name: &str| -> Res<Option<Address>> {
            if value[name].is_null() {
                Ok(None)
            } else {
                key(name).map(Some)
            }
        };
        let id = match (value["market"].as_u64(), value["days"].as_u64()) {
            (Some(market), Some(days)) => Some((
                u16::try_from(market).map_err(|_| "a record's market is out of range")?,
                u16::try_from(days).map_err(|_| "a record's days are out of range")?,
            )),
            _ => None,
        };
        let kind = value["kind"].as_str().ok_or("a record has no `kind`")?;
        let what = match kind {
            "fill" => What::Fill {
                maker: key("maker")?,
                trader: maybe_key("trader")?,
                lots: whole("lots")?,
                price: whole("price")?,
                fee: whole("fee")?,
                to_treasury: value["to_treasury"].as_i64(),
                closes: value["closes"].as_bool().unwrap_or(false),
            },
            "liquidated" => What::Liquidated {
                maker: key("maker")?,
                trader: maybe_key("trader")?,
                closed: whole("closed")?,
                price: whole("price")?,
                to_keeper: whole("to_keeper")?,
                to_insurance: whole("to_insurance")?,
                from_insurance: whole("from_insurance")?,
                maker_bears: whole("maker_bears")?,
            },
            "reduced" => What::Reduced {
                maker: key("maker")?,
                trader: maybe_key("trader")?,
                closed: whole("closed")?,
                price: whole("price")?,
                from_insurance: whole("from_insurance")?,
                unpaid: whole("unpaid")?,
            },
            "funding" => What::Funding {
                index: whole("index")?,
                day: u64::try_from(whole("day")?).map_err(|_| "a record's day is out of range")?,
                delta: whole("delta")?,
            },
            "treasury_withdrawn" => What::TreasuryWithdrawn {
                amount: whole("amount")?,
            },
            "insurance_paid" => What::InsurancePaid {
                amount: whole("amount")?,
            },
            "vault_bought" => What::VaultBought {
                maker: key("maker")?,
                depositor: key("depositor")?,
                tier: tier()?,
                amount: whole("amount")?,
                shares: whole("shares")?,
                value: whole("value")?,
                total_shares: whole("total_shares")?,
            },
            "vault_sold" => What::VaultSold {
                maker: key("maker")?,
                depositor: key("depositor")?,
                tier: tier()?,
                shares: whole("shares")?,
                to_depositor: whole("to_depositor")?,
                to_treasury: whole("to_treasury")?,
                value: whole("value")?,
                total_shares: whole("total_shares")?,
            },
            other => return Err(format!("`{other}` is not a kind of record")),
        };
        if id.is_none() && !what.of_no_market() {
            return Err("a record of a market names no market".into());
        }
        Ok(Event {
            signature: value["sig"]
                .as_str()
                .ok_or("a record has no `sig`")?
                .to_string(),
            slot: u64::try_from(whole("slot")?).map_err(|_| "a record's slot is out of range")?,
            time: whole("time")?,
            n: u32::try_from(whole("n")?).map_err(|_| "a record's place is out of range")?,
            id,
            move_value: value["move"].as_i64(),
            what,
        })
    }
}

fn i64_of(bytes: &[u8]) -> Option<i64> {
    Some(i64::from_le_bytes(bytes.try_into().ok()?))
}
fn u64_of(bytes: &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}
fn u16_of(bytes: &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}
fn key_of(bytes: &[u8]) -> Option<Address> {
    Some(Address::new_from_array(bytes.try_into().ok()?))
}

/// The lines `program` itself logged as data, each as its fields, in order. The runtime prints
/// `Program X invoke [n]` when a program is called and `Program X success` or `Program X
/// failed` when it returns: a data line belongs to the program running when it was printed.
pub fn data_of(logs: &[String], program: &Address) -> Vec<Vec<Vec<u8>>> {
    let own = program.to_string();
    let mut stack: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for line in logs {
        if let Some(rest) = line.strip_prefix("Program ") {
            let mut words = rest.split(' ');
            let (Some(first), Some(second)) = (words.next(), words.next()) else {
                continue;
            };
            if second == "invoke" {
                stack.push(first);
                continue;
            }
            if second == "success" || second.starts_with("failed") {
                stack.pop();
                continue;
            }
            if first == "data:" && stack.last() == Some(&own.as_str()) {
                let fields: Option<Vec<Vec<u8>>> = rest["data:".len()..]
                    .split_whitespace()
                    .map(|part| base64::engine::general_purpose::STANDARD.decode(part).ok())
                    .collect();
                if let Some(fields) = fields {
                    out.push(fields);
                }
            }
        }
    }
    out
}

/// Whether the runtime cut a transaction's logs short, so that some of what the program
/// logged may be missing.
pub fn truncated(logs: &[String]) -> bool {
    logs.iter().any(|line| line.starts_with("Log truncated"))
}

/// One logged line as a record's market and what happened, or nothing where the line is not
/// one the ledger keeps (a mark, an update, new terms).
fn read(fields: &[Vec<u8>]) -> Option<(Option<Id>, What)> {
    let name = fields.first()?.as_slice();
    let id_at = |at: usize| -> Option<Id> {
        Some((u16_of(fields.get(at)?)?, u16_of(fields.get(at + 1)?)?))
    };
    let whole = |at: usize| -> Option<i64> { i64_of(fields.get(at)?) };
    let sold = |at: usize| -> Option<bool> { Some(fields.get(at)?.as_slice() == [1]) };
    let signed = |sold: bool, lots: i64| if sold { -lots } else { lots };
    Some(match name {
        // maker, market, days, sold, lots, refused, price, trader, sequence, slot, fee
        b"fill" if fields.len() >= 12 => (
            id_at(2),
            What::Fill {
                maker: key_of(fields.get(1)?)?,
                trader: Some(key_of(fields.get(8)?)?),
                lots: signed(sold(4)?, whole(5)?),
                price: whole(7)?,
                fee: whole(11)?,
                to_treasury: None,
                closes: false,
            },
        ),
        // maker, market, days, sold, lots, refused, price, sequence, slot, limit, fee
        b"ring_fill" if fields.len() >= 12 => (
            id_at(2),
            What::Fill {
                maker: key_of(fields.get(1)?)?,
                trader: None,
                lots: signed(sold(4)?, whole(5)?),
                price: whole(7)?,
                fee: whole(11)?,
                to_treasury: None,
                closes: false,
            },
        ),
        // maker, market, days, sold, lots, price, sequence, slot, limit, to_trader, to_pool,
        // from_insurance, maker_bears, fee
        b"ring_close" if fields.len() >= 15 => (
            id_at(2),
            What::Fill {
                maker: key_of(fields.get(1)?)?,
                trader: None,
                lots: signed(sold(4)?, whole(5)?),
                price: whole(6)?,
                fee: whole(14)?,
                to_treasury: None,
                closes: true,
            },
        ),
        // maker, market, days, trader, closed, exit, to_keeper, to_insurance, from_insurance,
        // maker_bears
        b"liquidated" if fields.len() >= 11 => (
            id_at(2),
            What::Liquidated {
                maker: key_of(fields.get(1)?)?,
                trader: Some(key_of(fields.get(4)?)?),
                closed: whole(5)?,
                price: whole(6)?,
                to_keeper: whole(7)?,
                to_insurance: whole(8)?,
                from_insurance: whole(9)?,
                maker_bears: whole(10)?,
            },
        ),
        // maker, market, days, closed, mark, to_trader, to_pool, to_keeper, to_insurance,
        // from_insurance, maker_bears
        b"ring_liquidated" if fields.len() >= 12 => (
            id_at(2),
            What::Liquidated {
                maker: key_of(fields.get(1)?)?,
                trader: None,
                closed: whole(4)?,
                price: whole(5)?,
                to_keeper: whole(8)?,
                to_insurance: whole(9)?,
                from_insurance: whole(10)?,
                maker_bears: whole(11)?,
            },
        ),
        // maker, market, days, trader, lots, mark, to_trader, from_insurance, unpaid
        b"reduced" if fields.len() >= 10 => (
            id_at(2),
            What::Reduced {
                maker: key_of(fields.get(1)?)?,
                trader: Some(key_of(fields.get(4)?)?),
                closed: whole(5)?,
                price: whole(6)?,
                from_insurance: whole(8)?,
                unpaid: whole(9)?,
            },
        ),
        // maker, market, days, lots, mark, to_trader, from_insurance, unpaid
        b"ring_reduced" if fields.len() >= 9 => (
            id_at(2),
            What::Reduced {
                maker: key_of(fields.get(1)?)?,
                trader: None,
                closed: whole(4)?,
                price: whole(5)?,
                from_insurance: whole(7)?,
                unpaid: whole(8)?,
            },
        ),
        // market, days, index, day
        b"funding" if fields.len() >= 5 => (
            id_at(1),
            What::Funding {
                index: whole(3)?,
                day: u64_of(fields.get(4)?)?,
                delta: 0,
            },
        ),
        b"earned" if fields.len() >= 2 => (None, What::TreasuryWithdrawn { amount: whole(1)? }),
        b"insured" if fields.len() >= 2 => (None, What::InsurancePaid { amount: whole(1)? }),
        // maker, depositor, tier, amount, shares, pool value, total shares
        b"bought" if fields.len() >= 8 => (
            None,
            What::VaultBought {
                maker: key_of(fields.get(1)?)?,
                depositor: key_of(fields.get(2)?)?,
                tier: *fields.get(3)?.first()?,
                amount: whole(4)?,
                shares: whole(5)?,
                value: whole(6)?,
                total_shares: whole(7)?,
            },
        ),
        // maker, depositor, tier, shares, to depositor, to treasury, pool value, total shares
        b"sold" if fields.len() >= 9 => (
            None,
            What::VaultSold {
                maker: key_of(fields.get(1)?)?,
                depositor: key_of(fields.get(2)?)?,
                tier: *fields.get(3)?.first()?,
                shares: whole(4)?,
                to_depositor: whole(5)?,
                to_treasury: whole(6)?,
                value: whole(7)?,
                total_shares: whole(8)?,
            },
        ),
        _ => return None,
    })
}

/// `amount` shared among `weights` in proportion, in whole units that add up to it exactly:
/// each share is rounded down and the units left over go to the largest remainders, the
/// first of equals first.
pub fn share_out(amount: i64, weights: &[i64]) -> Vec<i64> {
    let total: i128 = weights.iter().map(|weight| (*weight).max(0) as i128).sum();
    if total == 0 || amount <= 0 {
        return vec![0; weights.len()];
    }
    let mut shares: Vec<(i64, i128, usize)> = weights
        .iter()
        .enumerate()
        .map(|(at, weight)| {
            let product = amount as i128 * (*weight).max(0) as i128;
            ((product / total) as i64, product % total, at)
        })
        .collect();
    let mut left = amount - shares.iter().map(|(share, _, _)| share).sum::<i64>();
    let mut order: Vec<usize> = (0..shares.len()).collect();
    order.sort_by(|a, b| shares[*b].1.cmp(&shares[*a].1).then(a.cmp(b)));
    for at in order {
        if left == 0 {
            break;
        }
        shares[at].0 += 1;
        left -= 1;
    }
    shares.into_iter().map(|(share, _, _)| share).collect()
}

/// The records of one transaction. A failed transaction changed nothing and has none.
/// `treasury` is the protocol's treasury: what it received in the transaction, with what the
/// platform took out of it added back, is the treasury's part of the fees charged, and is
/// shared among the transaction's fills in proportion to their fees. One trade is one
/// transaction on the screen, so that is nearly always one fill's exact part.
pub fn events_in(detail: &Detail, program: &Address, treasury: &Address, time: i64) -> Vec<Event> {
    if detail.error.is_some() {
        return Vec::new();
    }
    let mut out: Vec<Event> = Vec::new();
    for fields in data_of(&detail.logs, program) {
        if let Some((id, what)) = read(&fields) {
            out.push(Event {
                signature: detail.signature.clone(),
                slot: detail.slot,
                time,
                n: out.len() as u32,
                id,
                move_value: None,
                what,
            });
        }
    }
    let received = detail
        .tokens
        .iter()
        .find(|change| change.account == *treasury)
        .map(|change| change.after - change.before);
    if let Some(received) = received {
        // what left the treasury is added back, and what a vault's withdrawal paid in is the
        // vault's and not the fills'
        let withdrawn: i64 = out
            .iter()
            .map(|event| match event.what {
                What::TreasuryWithdrawn { amount } => amount,
                What::VaultSold { to_treasury, .. } => -to_treasury,
                _ => 0,
            })
            .sum();
        let fees: Vec<i64> = out
            .iter()
            .map(|event| match event.what {
                What::Fill { fee, .. } => fee,
                _ => 0,
            })
            .collect();
        let total: i64 = fees.iter().sum();
        // never more than was charged: anything past it reached the treasury another way
        let shares = share_out((received + withdrawn).clamp(0, total), &fees);
        for (event, share) in out.iter_mut().zip(shares) {
            if let What::Fill { to_treasury, .. } = &mut event.what {
                *to_treasury = Some(share);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(byte: u8) -> Address {
        Address::new_from_array([byte; 32])
    }

    fn data(fields: &[&[u8]]) -> String {
        let parts: Vec<String> = fields
            .iter()
            .map(|field| base64::engine::general_purpose::STANDARD.encode(field))
            .collect();
        format!("Program data: {}", parts.join(" "))
    }

    fn fill(maker: u8, trader: u8, sold: bool, lots: i64, price: i64, fee: i64) -> String {
        data(&[
            b"fill",
            &[maker; 32],
            &5u16.to_le_bytes(),
            &7u16.to_le_bytes(),
            &[u8::from(sold)],
            &lots.to_le_bytes(),
            &0i64.to_le_bytes(),
            &price.to_le_bytes(),
            &[trader; 32],
            &3u64.to_le_bytes(),
            &900u64.to_le_bytes(),
            &fee.to_le_bytes(),
        ])
    }

    fn inside(program: &Address, lines: Vec<String>) -> Vec<String> {
        let mut out = vec![format!("Program {program} invoke [1]")];
        out.extend(lines);
        out.push(format!("Program {program} success"));
        out
    }

    fn detail(logs: Vec<String>, tokens: Vec<TokenChange>) -> Detail {
        Detail {
            signature: "sig".into(),
            slot: 900,
            time: Some(1_000),
            error: None,
            logs,
            tokens,
        }
    }

    #[test]
    fn a_fill_is_read_with_its_side_its_fee_and_the_treasurys_part() {
        let (program, treasury) = (key(1), key(2));
        let logs = inside(
            &program,
            vec![
                "Program log: something".into(),
                fill(4, 6, false, 2_000, 20_130_000, 400_000),
            ],
        );
        let tokens = vec![TokenChange {
            account: treasury,
            before: 1_000_000,
            after: 1_320_000,
        }];
        let events = events_in(&detail(logs, tokens), &program, &treasury, 1_000);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id, Some((5, 7)));
        assert_eq!(
            events[0].what,
            What::Fill {
                maker: key(4),
                trader: Some(key(6)),
                lots: 2_000,
                price: 20_130_000,
                fee: 400_000,
                to_treasury: Some(320_000),
                closes: false,
            }
        );
        // and it comes back from its line of JSON as it was
        let line = events[0].to_json().to_string();
        let back = Event::from_json(&serde_json::from_str(&line).unwrap()).unwrap();
        assert_eq!(back, events[0]);
    }

    #[test]
    fn a_sale_is_negative_and_a_transaction_with_no_balances_leaves_the_split_unknown() {
        let (program, treasury) = (key(1), key(2));
        let logs = inside(&program, vec![fill(4, 6, true, 500, 19_000_000, 100_000)]);
        let events = events_in(&detail(logs, Vec::new()), &program, &treasury, 1_000);
        match &events[0].what {
            What::Fill {
                lots, to_treasury, ..
            } => assert_eq!((*lots, *to_treasury), (-500, None)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_line_another_program_logged_is_not_the_perps_programs() {
        let (program, other, treasury) = (key(1), key(9), key(2));
        // the other program logs a fill of its own making, alone and while it has called ours
        let mut logs = vec![format!("Program {other} invoke [1]")];
        logs.push(fill(4, 6, false, 9_000_000, 1, 0));
        logs.push(format!("Program {program} invoke [2]"));
        logs.push(fill(4, 6, false, 1_000, 20_000_000, 200_000));
        logs.push(format!("Program {program} success"));
        logs.push(fill(4, 6, false, 9_000_000, 1, 0));
        logs.push(format!("Program {other} success"));
        let events = events_in(&detail(logs, Vec::new()), &program, &treasury, 1_000);
        assert_eq!(events.len(), 1, "only the one our program logged");
        assert!(matches!(events[0].what, What::Fill { lots: 1_000, .. }));
        // and a program that failed is off the stack too
        let logs = vec![
            format!("Program {other} invoke [1]"),
            format!("Program {program} invoke [2]"),
            format!("Program {program} failed: custom program error: 0x1"),
            fill(4, 6, false, 1_000, 20_000_000, 200_000),
            format!("Program {other} success"),
        ];
        assert!(data_of(&logs, &program).is_empty());
    }

    #[test]
    fn a_failed_transaction_has_no_records() {
        let (program, treasury) = (key(1), key(2));
        let mut failed = detail(
            inside(&program, vec![fill(4, 6, false, 1_000, 1, 1)]),
            Vec::new(),
        );
        failed.error = Some("it failed".into());
        assert!(events_in(&failed, &program, &treasury, 1).is_empty());
    }

    #[test]
    fn a_liquidation_funding_and_the_treasurys_own_events_are_read() {
        let (program, treasury) = (key(1), key(2));
        let logs = inside(
            &program,
            vec![
                data(&[
                    b"liquidated",
                    &[4; 32],
                    &5u16.to_le_bytes(),
                    &7u16.to_le_bytes(),
                    &[6; 32],
                    &(-1_200i64).to_le_bytes(),
                    &15_800_000i64.to_le_bytes(),
                    &30i64.to_le_bytes(),
                    &30i64.to_le_bytes(),
                    &0i64.to_le_bytes(),
                    &0i64.to_le_bytes(),
                ]),
                data(&[
                    b"funding",
                    &5u16.to_le_bytes(),
                    &7u16.to_le_bytes(),
                    &(-250_000i64).to_le_bytes(),
                    &20_779u64.to_le_bytes(),
                ]),
                data(&[b"earned", &7_000i64.to_le_bytes()]),
                data(&[b"insured", &9_000i64.to_le_bytes()]),
                // what the ledger does not keep
                data(&[
                    b"mark",
                    &5u16.to_le_bytes(),
                    &7u16.to_le_bytes(),
                    &[0; 8],
                    &[0; 8],
                ]),
            ],
        );
        let events = events_in(&detail(logs, Vec::new()), &program, &treasury, 1_000);
        assert_eq!(events.len(), 4);
        assert!(matches!(
            events[0].what,
            What::Liquidated {
                closed: -1_200,
                to_keeper: 30,
                to_insurance: 30,
                ..
            }
        ));
        assert_eq!(
            events[1].what,
            What::Funding {
                index: -250_000,
                day: 20_779,
                delta: 0
            }
        );
        assert_eq!(events[1].rank(), 0);
        assert_eq!(events[2].what, What::TreasuryWithdrawn { amount: 7_000 });
        assert_eq!(events[2].id, None);
        assert_eq!(events[3].what, What::InsurancePaid { amount: 9_000 });
        assert_eq!(
            events.iter().map(|event| event.n).collect::<Vec<_>>(),
            vec![0, 1, 2, 3]
        );
        for event in &events {
            let back = Event::from_json(&event.to_json()).unwrap();
            assert_eq!(&back, event);
        }
    }

    #[test]
    fn a_vaults_deposit_and_withdrawal_are_read_and_its_treasury_part_is_not_a_fills() {
        let (program, treasury) = (key(1), key(2));
        let sold = data(&[
            b"sold",
            &[4; 32],
            &[7; 32],
            &[0],
            &500i64.to_le_bytes(),
            &520i64.to_le_bytes(),
            &3i64.to_le_bytes(),
            &50_000i64.to_le_bytes(),
            &49_500i64.to_le_bytes(),
        ]);
        let bought = data(&[
            b"bought",
            &[4; 32],
            &[7; 32],
            &[1],
            &1_000i64.to_le_bytes(),
            &990i64.to_le_bytes(),
            &51_000i64.to_le_bytes(),
            &50_490i64.to_le_bytes(),
        ]);
        // one transaction that holds a fill and a withdrawal: the treasury received both
        let logs = inside(
            &program,
            vec![fill(4, 6, false, 1_000, 1, 100), sold, bought],
        );
        let tokens = vec![TokenChange {
            account: treasury,
            before: 0,
            after: 80 + 3,
        }];
        let events = events_in(&detail(logs, tokens), &program, &treasury, 1_000);
        assert_eq!(events.len(), 3);
        assert!(
            matches!(
                events[0].what,
                What::Fill {
                    to_treasury: Some(80),
                    ..
                }
            ),
            "the vault's 3 are not the fill's"
        );
        assert_eq!(
            events[1].what,
            What::VaultSold {
                maker: key(4),
                depositor: key(7),
                tier: 0,
                shares: 500,
                to_depositor: 520,
                to_treasury: 3,
                value: 50_000,
                total_shares: 49_500,
            }
        );
        assert!(matches!(
            events[2].what,
            What::VaultBought {
                tier: 1,
                amount: 1_000,
                shares: 990,
                ..
            }
        ));
        for event in &events[1..] {
            assert_eq!(event.id, None);
            assert!(event.what.of_no_market());
            assert_eq!(&Event::from_json(&event.to_json()).unwrap(), event);
        }
    }

    #[test]
    fn the_treasurys_part_of_two_fills_adds_up_and_a_withdrawal_is_added_back() {
        let (program, treasury) = (key(1), key(2));
        let logs = inside(
            &program,
            vec![
                fill(4, 6, false, 1_000, 1, 100),
                fill(4, 6, false, 2_000, 1, 201),
                data(&[b"earned", &50i64.to_le_bytes()]),
            ],
        );
        // the treasury received 240 of the 301 charged and paid out 50
        let tokens = vec![TokenChange {
            account: treasury,
            before: 1_000,
            after: 1_190,
        }];
        let events = events_in(&detail(logs, tokens), &program, &treasury, 1_000);
        let parts: Vec<i64> = events
            .iter()
            .filter_map(|event| match event.what {
                What::Fill { to_treasury, .. } => to_treasury,
                _ => None,
            })
            .collect();
        assert_eq!(parts.iter().sum::<i64>(), 240);
        assert_eq!(parts, vec![80, 160]);
    }

    #[test]
    fn an_amount_is_shared_in_whole_units_that_add_up() {
        assert_eq!(share_out(10, &[1, 1, 1]), vec![4, 3, 3]);
        assert_eq!(share_out(7, &[0, 5, 2]), vec![0, 5, 2]);
        assert_eq!(share_out(0, &[3, 4]), vec![0, 0]);
        assert_eq!(share_out(5, &[0, 0]), vec![0, 0]);
        assert_eq!(share_out(100, &[1, 2]).iter().sum::<i64>(), 100);
    }

    #[test]
    fn logs_the_runtime_cut_short_are_told() {
        assert!(truncated(&["Log truncated".to_string()]));
        assert!(!truncated(&["Program log: fine".to_string()]));
    }
}
