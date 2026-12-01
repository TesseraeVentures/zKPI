//! The house lays its residual risk off to reinsurer desks: a request for quotes from
//! whether.market, the block leg (`docs/reinsurer_rfq.md`).
//!
//! Where the house's net position in a market is larger than it means to keep, it asks each
//! reinsurer desk the price of a block that brings it back, takes the best answer within a
//! premium it accepts, and trades it as a taker against that desk's curve. A desk's answer is
//! the price its own curve gives the block, worked out step for step as the program fills it,
//! so the answer is firm until the desk publishes again; the trade carries it as a limit.
//!
//! On the devnet test the desks are run by us and are labelled simulated: each a maker with a
//! pool of test USDC, quoting from a model of its own plus a premium. The relayer never offers
//! one to a visitor (`Settings::rfq_only`). The house's net position in a market is its
//! inventory as a maker there plus what it holds as a taker against the desks.
//!
//! Which desks are reinsurers, and what the house keeps, is one file the operator writes
//! ([`Reinsurers`]): the relayer hides its desks from visitors, and `perps-desk layoff` asks
//! them.

use std::path::Path;

use serde_json::Value;
use solana_address::Address;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_program_core::{Side, LOT_ONE};

use crate::chain::Chain;
use crate::client::{Id, Program, Snapshot};
use crate::relayer::{preview, Meeting};
use crate::Res;

/// What the house keeps and what it lays off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoffSettings {
    /// A net position larger than this, in thousandths of a lot, is laid off.
    pub keep_lots: i64,
    /// Down to this.
    pub back_to_lots: i64,
    /// No block is larger than this.
    pub most_lots: i64,
    /// The most a block's price may sit from the house's fair value against the house, in
    /// thousandths of the house's half spread there.
    pub most_premium: i64,
}

impl LayoffSettings {
    pub fn check(&self) -> Res<()> {
        if self.back_to_lots < 0
            || self.keep_lots <= self.back_to_lots
            || self.most_lots <= 0
            || self.most_premium < 0
        {
            return Err("keep more than the lots laid back to, both zero or more, a block above zero and a premium of zero or more".into());
        }
        Ok(())
    }
}

/// The operator's file of reinsurer desks and the house's layoff settings, in lots and in half
/// spreads as decimals:
/// `{"desks": ["ADDRESS", ...], "keep": "20", "back_to": "10", "most": "25", "premium": "2"}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reinsurers {
    pub desks: Vec<Address>,
    pub settings: LayoffSettings,
}

impl Reinsurers {
    pub fn from_json(value: &Value) -> Res<Self> {
        let desks = value
            .get("desks")
            .and_then(Value::as_array)
            .ok_or("`desks` is a list of the reinsurer desks' addresses")?
            .iter()
            .map(|desk| {
                let text = desk.as_str().ok_or("each desk is an address, as text")?;
                crate::cli::address(text)
            })
            .collect::<Res<Vec<_>>>()?;
        if desks.is_empty() {
            return Err("`desks` names no desk".into());
        }
        let number = |name: &str, places: u32| -> Res<i64> {
            let text = value
                .get(name)
                .and_then(Value::as_str)
                .ok_or(format!("`{name}` is a decimal, as text"))?;
            maker_log::decimal::parse(text, places).map_err(|e| format!("`{name}`: {e:?}"))
        };
        let settings = LayoffSettings {
            keep_lots: number("keep", 3)?,
            back_to_lots: number("back_to", 3)?,
            most_lots: number("most", 3)?,
            most_premium: number("premium", 3)?,
        };
        settings.check()?;
        Ok(Reinsurers { desks, settings })
    }

    /// The file, or none where it has not been written: then no desk is a reinsurer.
    pub fn read(path: &Path) -> Res<Option<Self>> {
        if !path.exists() {
            return Ok(None);
        }
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_json(&value)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// One block the house asks about: the market, the side the house takes, and the size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub id: Id,
    pub side: Side,
    pub lots: i64,
    /// The house's net position before it.
    pub net: i64,
}

/// The house's net position in each market where it quotes: its inventory as a maker, plus
/// what it holds as a taker against any maker.
pub fn net_positions(all: &Snapshot, house: &Address) -> Vec<(Id, i64)> {
    let key = house.to_bytes();
    all.markets
        .iter()
        .map(|(_, market)| market)
        .filter(|market| market.maker == key)
        .map(|market| {
            let id = (market.market, market.days);
            let taken: i64 = all
                .positions
                .iter()
                .filter(|position| position.trader == key && (position.market, position.days) == id)
                .map(|position| position.lots)
                .sum();
            (id, market.state.inventory + taken)
        })
        .collect()
}

/// The blocks that bring every net position larger than the house keeps back to what it
/// keeps, largest first.
pub fn blocks(nets: &[(Id, i64)], settings: &LayoffSettings) -> Vec<Block> {
    let mut out: Vec<Block> = nets
        .iter()
        .filter(|(_, net)| net.abs() > settings.keep_lots)
        .map(|&(id, net)| Block {
            id,
            // the house sells what it is long and buys back what it is short
            side: if net > 0 { Side::Sell } else { Side::Buy },
            lots: (net.abs() - settings.back_to_lots).min(settings.most_lots),
            net,
        })
        .collect();
    out.sort_by_key(|block| (-block.net.abs(), block.id));
    out
}

/// A desk's answer: the price its curve gives the whole block now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    pub desk: Address,
    pub price: i64,
}

/// The best answer the house takes: one that fills the whole block, at the best price for the
/// house, no further from its fair value against it than the premium allows.
pub fn pick(
    answers: &[Answer],
    side: Side,
    fair: i64,
    half_spread: i64,
    settings: &LayoffSettings,
) -> Option<Answer> {
    // the half spread is in billionths of the unit, a price in millionths
    let allowed = (half_spread as i128 * settings.most_premium as i128 / 1_000 / 1_000) as i64;
    answers
        .iter()
        .filter(|answer| match side {
            // selling, the house wants at least fair less the premium
            Side::Sell => answer.price >= fair - allowed,
            Side::Buy => answer.price <= fair + allowed,
        })
        .copied()
        .reduce(|best, answer| match side {
            Side::Sell if answer.price > best.price => answer,
            Side::Buy if answer.price < best.price => answer,
            _ => best,
        })
}

/// What one block came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub block: Block,
    /// Every desk's answer, and the one taken, if any.
    pub answers: Vec<Answer>,
    pub taken: Option<Answer>,
    pub landed: bool,
}

/// Asks the desks about each block the house's book needs, and trades the best answer within
/// the premium. Signed by the house's own key, which pays the margin of each block from
/// `tokens`, its token account of the program's mint.
pub fn lay_off(
    chain: &mut dyn Chain,
    program: &Program,
    house: &Keypair,
    tokens: &Address,
    desks: &[Address],
    settings: &LayoffSettings,
) -> Res<Vec<Done>> {
    settings.check()?;
    let key = house.pubkey();
    let all = Snapshot::whole(chain, program)?;
    let config = all.config.ok_or("the program is not initialized")?;
    let token_program = Address::new_from_array(config.token_program);
    let mut wanted: Vec<Address> = desks.iter().map(|desk| program.pool(desk)).collect();
    wanted.push(program.insurance());
    let held = chain.accounts(&wanted)?;
    let balance = |account: &Option<crate::chain::Account>| -> i64 {
        account
            .as_ref()
            .filter(|account| account.data.len() >= 72)
            .map_or(0, |account| {
                u64::from_le_bytes(account.data[64..72].try_into().expect("8 bytes")) as i64
            })
    };
    let fund = balance(&held[desks.len()]);
    let slot = chain.slot()?;
    let mut done = Vec::new();
    for block in blocks(&net_positions(&all, &key), settings) {
        let Some(terms) = all.terms_of(block.id) else {
            continue;
        };
        let Some(own) = all
            .markets
            .iter()
            .map(|(_, m)| m)
            .find(|m| m.maker == key.to_bytes() && (m.market, m.days) == block.id)
        else {
            continue;
        };
        let mut answers = Vec::new();
        for (index, desk) in desks.iter().enumerate() {
            let maker = all.makers.iter().find(|maker| maker.key == desk.to_bytes());
            let market = all
                .markets
                .iter()
                .map(|(_, m)| m)
                .find(|m| m.maker == desk.to_bytes() && (m.market, m.days) == block.id);
            let (Some(maker), Some(market)) = (maker, market) else {
                continue;
            };
            let held_here = all
                .positions
                .iter()
                .find(|p| {
                    p.trader == key.to_bytes()
                        && p.maker == desk.to_bytes()
                        && (p.market, p.days) == block.id
                })
                .and_then(|p| p.held());
            let meeting = Meeting {
                terms,
                market,
                maker,
                pool: balance(&held[index]),
                fund,
                slot,
            };
            if let Ok(shown) = preview(&meeting, held_here, block.side, block.lots, None) {
                if shown.filled.lots == block.lots {
                    answers.push(Answer {
                        desk: *desk,
                        price: shown.filled.price,
                    });
                }
            }
        }
        let taken = pick(
            &answers,
            block.side,
            own.state.fair,
            own.state.half_spread,
            settings,
        );
        let mut landed = false;
        if let Some(answer) = taken {
            let trade = program.trade(
                &key,
                tokens,
                &answer.desk,
                block.id,
                &token_program,
                block.side,
                block.lots,
                Some(answer.price),
                None,
            );
            landed = chain.send(&[trade], house, &[])?.error.is_none();
        }
        done.push(Done {
            block,
            answers,
            taken,
            landed,
        });
    }
    Ok(done)
}

/// A size in lots, as a screen says it.
pub fn lots_text(thousandths: i64) -> String {
    format!("{:.3}", thousandths as f64 / LOT_ONE as f64)
}

/// A price in millionths, as the record writes it.
pub fn price_text(millionths: i64) -> String {
    let sign = if millionths < 0 { "-" } else { "" };
    let whole = millionths.unsigned_abs();
    format!("{sign}{}.{:06}", whole / 1_000_000, whole % 1_000_000)
}

/// The line the record keeps for a block that landed: when, the market and tenor, the
/// side the house took, the lots, the price and the desk. The house's book report adds
/// these to what it holds as a maker (`wat/bookrisk.py`). None for a block not traded.
pub fn record_line(done: &Done, market: &str, tenor: &str, now_ns: u64) -> Option<Value> {
    let taken = done.taken.filter(|_| done.landed)?;
    Some(serde_json::json!({
        "ts": now_ns,
        "type": "house.layoff",
        "market": market,
        "tenor": tenor,
        "side": if done.block.side == Side::Sell { "sell" } else { "buy" },
        "lots": lots_text(done.block.lots),
        "price": price_text(taken.price),
        "desk": taken.desk.to_string(),
        "net_before": lots_text(done.block.net),
    }))
}

/// Appends lines to `layoffs.jsonl` in `folder`, one a block, each whole.
pub fn append_record(folder: &Path, lines: &[Value]) -> Res<()> {
    use std::io::Write;
    if lines.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let path = folder.join("layoffs.jsonl");
    let mut text = String::new();
    for line in lines {
        text.push_str(&line.to_string());
        text.push('\n');
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: LayoffSettings = LayoffSettings {
        keep_lots: 20_000,
        back_to_lots: 10_000,
        most_lots: 25_000,
        most_premium: 2_000,
    };

    #[test]
    fn only_a_net_position_past_what_is_kept_is_laid_off_and_back_to_the_target() {
        let nets = [
            ((1, 7), 30_000),
            ((2, 7), -50_000),
            ((3, 7), 5_000),
            ((4, 7), -20_000),
        ];
        let out = blocks(&nets, &SETTINGS);
        assert_eq!(out.len(), 2);
        // the largest first: short 50, bought back 25 of the 40 needed, as much as one block takes
        assert_eq!(
            (out[0].id, out[0].side, out[0].lots),
            ((2, 7), Side::Buy, 25_000)
        );
        assert_eq!(
            (out[1].id, out[1].side, out[1].lots),
            ((1, 7), Side::Sell, 20_000)
        );
        assert!(SETTINGS.check().is_ok());
        assert!(LayoffSettings {
            back_to_lots: 30_000,
            ..SETTINGS
        }
        .check()
        .is_err());
    }

    #[test]
    fn the_best_answer_within_the_premium_is_taken() {
        let desk = |n: u8| Address::new_from_array([n; 32]);
        // fair 20.000000, a half spread of 0.25 (250,000,000 billionths): two half spreads is 0.5
        let answers = [
            Answer {
                desk: desk(1),
                price: 19_600_000,
            },
            Answer {
                desk: desk(2),
                price: 19_700_000,
            },
            Answer {
                desk: desk(3),
                price: 19_400_000,
            },
        ];
        let sold = pick(&answers, Side::Sell, 20_000_000, 250_000_000, &SETTINGS).unwrap();
        assert_eq!(sold.desk, desk(2));
        // buying back, the lowest within fair plus the premium
        let bought = pick(
            &[
                Answer {
                    desk: desk(4),
                    price: 20_600_000,
                },
                Answer {
                    desk: desk(5),
                    price: 20_450_000,
                },
            ],
            Side::Buy,
            20_000_000,
            250_000_000,
            &SETTINGS,
        )
        .unwrap();
        assert_eq!(bought.desk, desk(5));
        // nothing within the premium: no trade
        assert_eq!(
            pick(
                &[Answer {
                    desk: desk(6),
                    price: 19_000_000
                }],
                Side::Sell,
                20_000_000,
                250_000_000,
                &SETTINGS
            ),
            None
        );
        assert_eq!(lots_text(25_500), "25.500");
    }

    #[test]
    fn a_block_that_landed_is_recorded_and_one_that_did_not_is_not() {
        let desk = Address::new_from_array([9; 32]);
        let block = Block {
            id: (3, 7),
            side: Side::Sell,
            lots: 7_000,
            net: 8_000,
        };
        let taken = Answer {
            desk,
            price: 19_850_000,
        };
        let done = Done {
            block,
            answers: vec![taken],
            taken: Some(taken),
            landed: true,
        };
        let line = record_line(&done, "dallas_tavg", "1W", 42).unwrap();
        assert_eq!(line["side"], "sell");
        assert_eq!(line["lots"], "7.000");
        assert_eq!(line["price"], "19.850000");
        assert_eq!(line["desk"], desk.to_string());
        assert_eq!(line["net_before"], "8.000");
        assert!(record_line(
            &Done {
                landed: false,
                ..done.clone()
            },
            "dallas_tavg",
            "1W",
            42
        )
        .is_none());
        assert!(record_line(
            &Done {
                taken: None,
                ..done.clone()
            },
            "dallas_tavg",
            "1W",
            42
        )
        .is_none());
        assert_eq!(price_text(-1_500_000), "-1.500000");
        let folder = std::env::temp_dir().join(format!("layoff-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        append_record(&folder, std::slice::from_ref(&line)).unwrap();
        append_record(&folder, &[line]).unwrap();
        let text = std::fs::read_to_string(folder.join("layoffs.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 2);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_operators_file_names_the_desks_and_the_settings_or_is_refused() {
        let desk = Address::new_from_array([7; 32]).to_string();
        let file = serde_json::json!({"desks": [desk], "keep": "20", "back_to": "10", "most": "25", "premium": "2"});
        let read = Reinsurers::from_json(&file).unwrap();
        assert_eq!(read.desks, vec![Address::new_from_array([7; 32])]);
        assert_eq!(read.settings, SETTINGS);
        let mut none = file.clone();
        none["desks"] = serde_json::json!([]);
        assert!(Reinsurers::from_json(&none).is_err());
        let mut upside = file.clone();
        upside["back_to"] = serde_json::json!("30");
        assert!(Reinsurers::from_json(&upside).is_err());
        let mut number = file.clone();
        number["keep"] = serde_json::json!(20);
        assert!(Reinsurers::from_json(&number).is_err());
        let folder = std::env::temp_dir().join(format!("reinsurers-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("reinsurers.json");
        let _ = std::fs::remove_file(&path);
        assert_eq!(Reinsurers::read(&path).unwrap(), None);
        std::fs::write(&path, file.to_string()).unwrap();
        assert_eq!(Reinsurers::read(&path).unwrap(), Some(read));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
