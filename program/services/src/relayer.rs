//! The relayer: what a visitor's browser talks to in order to trade on the perps program.
//!
//! A visitor's key is made in their browser and never leaves it. The relayer holds a key of
//! its own, with SOL for fees and a stock of test tokens. It does four things for a visitor:
//!
//! - **reads the chain for them**: the markets with their terms and the makers' prices, a
//!   quote for a size, and their own positions with each one's liquidation price, all
//!   computed with the rules in `program/core`, which are the program's own;
//! - **gives test tokens**, a fixed amount, not often;
//! - **prepares a transaction**: the visitor's trade or margin change, with the relayer as the
//!   payer of its fee. The browser checks the message is what it asked for and signs it;
//! - **sends it**, once the visitor's signature is on it, with its own.
//!
//! It signs nothing for a visitor and cannot: a trade moves a visitor's tokens only under the
//! visitor's own signature. What it pays is the fee of each transaction and, on a first trade
//! in a market, the rent of the position's account, which the program takes from the trader:
//! the relayer sends the trader that much in the same transaction. Both are bounded, by how
//! many positions one visitor may open this way and by how much the relayer does in a minute
//! and an hour.
//!
//! A partner or a desk asks with an API key (`relayer/keyed.rs`), and it is the same
//! arrangement: the key says who asks and how often they may, and signs nothing. A partner
//! prepares one hedge for many of its end clients at once, each client's key signs its own
//! transaction, and the relayer sends them in a row (`relayer/bulk.rs`). The stream
//! (`relayer/stream.rs`) tells what the relayer has read of the chain to whoever is connected,
//! and asks the chain nothing more for it than one open page does.

mod applications;
mod bulk;
mod events;
pub mod indicative;
mod keyed;
mod makers;
mod quotes;
pub mod risk;
mod stream;
pub mod toxic;

pub use bulk::{GIVE_UP_MS, LOOK_EVERY_MS};
pub use events::{events_in, ChainEvent, What};
pub use keyed::Caller;
pub use stream::{Hub, Pipe};

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::time::SystemTime;

use base64::Engine;
use maker_log::sha256_hex;
use maker_run::http::{serve_file, Request, Response};
use maker_state::Key;
use serde_json::{json, Value};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_message::Message;
use solana_signature::Signature;
use solana_signer::Signer;
use solana_transaction::Transaction;
use whether_perps_collateral::processor::SYSTEM_PROGRAM_ID;
use whether_perps_collateral::state::{Config, Maker, MakerMarket, PositionAccount, TermsAccount};
use whether_program_core::collateral::{self as rules, Cover, Position, Terms};
use whether_program_core::{Error as FillError, Filled, Order, Side, MAX_PRICE};

use crate::chain::{Chain, Landed};
use crate::cli::address;
use crate::client::{token_balance, Id, Program, Snapshot};
use crate::link::fills_any;
use crate::net::{Asked, Reply};
use crate::partners::Book;
use crate::registry::Registry;
use crate::Res;

mod vault;
pub use applications::{message as application_message, Applications};
pub use indicative::{message as indicative_quote_message, IndicativeBook};
pub use makers::{names_in as maker_names_in, Record as MakersRecord};
pub use quotes::{day_of, QuoteLog, QUOTE_LOG_VERSION};
pub use toxic::{only_reduces, tagged_in, ToxicList};
pub use vault::Record as VaultRecord;

/// The program that keeps one token account for each holder of a mint, at an address anyone
/// can work out.
pub const ASSOCIATED_TOKEN_PROGRAM: &str = "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL";
/// Where the chain keeps what an account must hold to pay no rent.
pub const RENT_SYSVAR: &str = "SysvarRent111111111111111111111111111111111";
/// What an account's own record costs in rent, in bytes, beside its data.
const ACCOUNT_OVERHEAD: u64 = 128;
/// How long a prepared transaction waits for its signature. A blockhash lasts a little
/// longer than this.
pub const PREPARED_SECS: u64 = 60;
/// The most prepared transactions kept at once. The oldest is dropped for a new one.
const MOST_PREPARED: usize = 512;

/// What the relayer is run with.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The cluster's name as the page shows it: `devnet` or `localnet`.
    pub network: String,
    /// The house: first among makers at an equal price, and the one whose vault the vault page
    /// shows. Visitors trade with any admitted maker that has opened a market.
    pub maker: Address,
    /// The platform's registry of listed markets.
    pub registry: PathBuf,
    /// The price file, for each market's unit. Without it the page shows prices bare.
    pub prices: Option<PathBuf>,
    /// The folder the screen's files are in, if the relayer serves them.
    pub site: Option<PathBuf>,
    /// What every address here begins with, such as `/perps`.
    pub prefix: String,
    /// Test tokens given at a time, in raw money.
    pub faucet_tokens: i64,
    /// How long one visitor waits between gifts.
    pub faucet_every_secs: u64,
    /// The most gifts in an hour, to everyone.
    pub faucet_hourly: usize,
    /// The most transactions relayed in a minute, for everyone.
    pub relays_per_minute: usize,
    /// The most position accounts the relayer pays the rent of for one visitor.
    pub max_positions: usize,
    /// The most lots one trade may ask for, in thousandths.
    pub max_lots: i64,
    /// How long a reading of the chain is used before it is read again.
    pub fresh_secs: u64,
    /// The folder with `partners.json` and `api-keys.json`. Without it no key is known.
    pub partners: Option<PathBuf>,
    /// The folder the fee ledger writes each partner's statement into, as
    /// `partners/<id>.json`. Without it no statement is served.
    pub ledger: Option<PathBuf>,
    /// The most requests one API key may make in a minute.
    pub key_requests_per_minute: usize,
    /// The most transactions relayed in a minute for one API key.
    pub key_relays_per_minute: usize,
    /// The most orders one bulk request may carry.
    pub bulk_most: usize,
    /// The most connections to the stream at once.
    pub stream_most: usize,
    /// The least time between two transactions sent from a bulk request, in milliseconds.
    /// A hosted RPC takes so many transactions a second and no more.
    pub send_gap_ms: u64,
    /// The names the makers' page gives the makers, by address.
    pub maker_names: Option<BTreeMap<String, String>>,
    /// The makers that answer the house's requests for quotes and are not offered to visitors:
    /// the simulated reinsurer desks the house lays its risk off to (`services/src/layoff.rs`).
    /// A visitor never meets one, and the screen's best prices leave them out.
    pub rfq_only: BTreeSet<[u8; 32]>,
}

impl Settings {
    /// The settings with every limit at the value `perps-relayer` gives it when its operator
    /// names none.
    pub fn new(network: &str, maker: Address, registry: PathBuf) -> Self {
        Settings {
            network: network.to_string(),
            maker,
            registry,
            prices: None,
            site: None,
            prefix: "/perps".into(),
            faucet_tokens: 1_000_000_000,
            faucet_every_secs: 3_600,
            faucet_hourly: 30,
            relays_per_minute: 60,
            max_positions: 12,
            max_lots: 100 * whether_program_core::LOT_ONE,
            fresh_secs: 10,
            partners: None,
            ledger: None,
            key_requests_per_minute: 300,
            key_relays_per_minute: 60,
            bulk_most: 20,
            stream_most: 64,
            send_gap_ms: 1_000,
            maker_names: None,
            rfq_only: BTreeSet::new(),
        }
    }
}

/// Why a visitor's request is not done: an HTTP status, a code a page can act on, and a
/// sentence it can show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

fn refuse(status: u16, code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal {
        status,
        code,
        message: message.into(),
    }
}

/// The chain could not be read or reached. Its words go to the log and not to the page.
fn chain_down(error: String) -> Refusal {
    eprintln!("perps-relayer: {error}");
    refuse(
        502,
        "chain",
        "The chain could not be reached. Try again in a moment.",
    )
}

type Answer = Result<Value, Refusal>;

// ─── instructions of other programs ──────────────────────────────────────────

fn known(text: &str) -> Address {
    address(text).expect("a constant address")
}

/// A holder's token account of a mint, at the address the associated token program gives it.
pub fn token_account(owner: &Address, mint: &Address, token_program: &Address) -> Address {
    Address::find_program_address(
        &[owner.as_ref(), token_program.as_ref(), mint.as_ref()],
        &known(ASSOCIATED_TOKEN_PROGRAM),
    )
    .0
}

/// Make `owner`'s token account of `mint` if it is not there. `payer` pays its rent.
pub fn create_token_account(
    payer: &Address,
    owner: &Address,
    mint: &Address,
    token_program: &Address,
) -> Instruction {
    Instruction {
        program_id: known(ASSOCIATED_TOKEN_PROGRAM),
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(token_account(owner, mint, token_program), false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(SYSTEM_PROGRAM_ID, false),
            AccountMeta::new_readonly(*token_program, false),
        ],
        // 1: create, and do nothing if it is there
        data: vec![1],
    }
}

/// Move `amount` of tokens between two accounts of one mint. `holder` signs for the source.
pub fn token_transfer(
    token_program: &Address,
    source: &Address,
    destination: &Address,
    holder: &Address,
    amount: i64,
) -> Instruction {
    let mut data = vec![3u8];
    data.extend((amount as u64).to_le_bytes());
    Instruction {
        program_id: *token_program,
        accounts: vec![
            AccountMeta::new(*source, false),
            AccountMeta::new(*destination, false),
            AccountMeta::new_readonly(*holder, true),
        ],
        data,
    }
}

/// Move lamports from one key to another.
pub fn lamports_transfer(from: &Address, to: &Address, lamports: u64) -> Instruction {
    let mut data = 2u32.to_le_bytes().to_vec();
    data.extend(lamports.to_le_bytes());
    Instruction {
        program_id: SYSTEM_PROGRAM_ID,
        accounts: vec![AccountMeta::new(*from, true), AccountMeta::new(*to, false)],
        data,
    }
}

/// What an account of `len` bytes must hold to pay no rent, from the chain's rent record:
/// lamports a byte a year, and how many years' worth exempts an account.
pub fn rent_for(record: &[u8], len: usize) -> Res<u64> {
    let (rate, years) = record
        .get(..16)
        .map(|head| {
            (
                u64::from_le_bytes(head[..8].try_into().expect("eight bytes")),
                f64::from_le_bytes(head[8..16].try_into().expect("eight bytes")),
            )
        })
        .filter(|(rate, years)| *rate > 0 && years.is_finite() && *years > 0.0)
        .ok_or("the chain's rent record is not one")?;
    Ok(((ACCOUNT_OVERHEAD + len as u64) as f64 * rate as f64 * years) as u64)
}

// ─── what a trade would do ───────────────────────────────────────────────────

/// What a trade would do now, by the program's own rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preview {
    pub filled: Filled,
    /// The taker fee.
    pub fee: i64,
    /// What leaves the trader's tokens: margin posted, a loss beyond the margin closed, the fee.
    pub pays: i64,
    /// What comes back to the trader's tokens from what is closed.
    pub receives: i64,
    /// The position after the trade, if any is left.
    pub after: Option<Position>,
}

/// One market as a trade meets it: its terms, the maker's curve in it, and the two balances
/// the rules read.
#[derive(Debug, Clone, Copy)]
pub struct Meeting<'a> {
    pub terms: &'a TermsAccount,
    pub market: &'a MakerMarket,
    pub maker: &'a Maker,
    /// What the maker's pool holds.
    pub pool: i64,
    /// What the insurance fund holds.
    pub fund: i64,
    pub slot: u64,
}

fn fill_refusal(error: FillError) -> Refusal {
    match error {
        FillError::NotPublished => refuse(
            409,
            "not_quoted",
            "The maker has not quoted this market yet.",
        ),
        FillError::Refused => refuse(
            409,
            "refused",
            "Nothing can fill now: the market is paused, its price is too old, or the maker is at its limit.",
        ),
        FillError::LimitPrice => refuse(409, "limit", "The price has moved past your limit."),
        FillError::BadSize => refuse(400, "size", "That size cannot be traded."),
        other => refuse(409, "rule", format!("The fill rule refuses this ({other:?}).")),
    }
}

fn money_refusal(error: rules::Error) -> Refusal {
    match error {
        rules::Error::Undercollateralised => refuse(
            409,
            "margin",
            "The position is below the margin it must hold, so it cannot be added to.",
        ),
        other => refuse(
            409,
            "rule",
            format!("The margin rules refuse this ({other:?})."),
        ),
    }
}

/// The trade the program would make of this order, step for step as its `trade` does: the
/// fill against the maker's curve, the part that closes what the trader holds, the part that
/// opens, and the fee. The one check left to the chain is the maker's pool after the trade.
pub fn preview(
    meeting: &Meeting,
    held: Option<Position>,
    side: Side,
    lots: i64,
    limit: Option<i64>,
) -> Result<Preview, Refusal> {
    let mut curve = meeting.market.state;
    preview_on(meeting, &mut curve, held, side, lots, limit)
}

/// The same against `curve`, which is left as the trade would leave the maker's curve. So the
/// next of several orders in one market is previewed after this one, as the chain would meet
/// them one after another. A trade that is refused leaves the curve as it was.
pub fn preview_on(
    meeting: &Meeting,
    curve: &mut whether_program_core::Market,
    held: Option<Position>,
    side: Side,
    lots: i64,
    limit: Option<i64>,
) -> Result<Preview, Refusal> {
    let terms = meeting.terms;
    let mark = terms.mark.ok_or_else(|| {
        refuse(
            409,
            "no_terms",
            "The platform has not published this market's terms yet.",
        )
    })?;
    let cover = Cover {
        required: meeting.maker.required_total,
        floor: meeting.maker.floor_total,
    };
    let reduce_only = !meeting.maker.admitted || !cover.may_add_exposure(meeting.pool);
    let order = Order {
        side,
        lots,
        limit_price: limit,
        expected_sequence: None,
        position: held.map_or(0, |held| held.lots),
    };
    let mut moved = *curve;
    let filled =
        rules::fill(&mut moved, meeting.slot, &order, reduce_only).map_err(fill_refusal)?;
    let signed = side.sign() * filled.lots;
    let rule_terms = terms.terms();

    let (mut pays, mut receives) = (0i64, 0i64);
    let mut current = held;
    let mut opening = filled.lots;
    if let Some(open) = current.filter(|open| (open.lots > 0) != (signed > 0)) {
        let closed = opening.min(open.lots.abs());
        let (rest, flows) = rules::decrease(
            &open,
            closed,
            filled.price,
            terms.funding_index,
            &rule_terms,
            meeting.fund,
        )
        .map_err(money_refusal)?;
        pays += flows.from_trader;
        receives += flows.to_trader;
        current = rest;
        opening -= closed;
    }
    if opening > 0 {
        let (after, flows) = rules::increase(
            current.as_ref(),
            side.sign() * opening,
            filled.price,
            mark,
            terms.funding_index,
            &rule_terms,
        )
        .map_err(money_refusal)?;
        pays += flows.from_trader;
        receives += flows.to_trader;
        current = Some(after);
    }
    let fee =
        rules::requirement(terms.published.fee_per_lot, filled.lots).map_err(money_refusal)?;
    *curve = moved;
    Ok(Preview {
        filled,
        fee,
        pays: pays + fee,
        receives,
        after: current,
    })
}

/// The mark at which a keeper may first liquidate the position: for a long the highest mark
/// at which it is below maintenance, for a short the lowest. `None` when no mark the program
/// can hold does that, and when the position is below maintenance at every one of them.
pub fn liquidation_price(position: &Position, funding_now: i64, terms: &Terms) -> Option<i64> {
    let below = |mark: i64| rules::liquidatable(position, mark, funding_now, terms).ok();
    // A long is lost below a mark and a short above one. `toward` is the way to lose.
    let toward: i64 = if position.lots > 0 { -1 } else { 1 };
    let (lost, safe) = (toward * MAX_PRICE, -toward * MAX_PRICE);
    if !below(lost)? || below(safe)? {
        return None;
    }
    // `lost` is below maintenance and `safe` is not: close in on the last mark that is
    let (mut lost, mut safe) = (lost, safe);
    while (safe - lost).abs() > 1 {
        let middle = lost + (safe - lost) / 2;
        if below(middle)? {
            lost = middle;
        } else {
            safe = middle;
        }
    }
    Some(lost)
}

// ─── what the relayer has read ───────────────────────────────────────────────

/// How long one reading of the chain is used for at most, in seconds, when no transaction
/// has named the program. A pool or the insurance fund can be paid into by a plain transfer
/// of tokens, which names neither, and this is how long such a payment can go unseen.
const WHOLE_SECS: u64 = 300;

/// One reading of the chain. It is used for a few seconds, and then for as long as no
/// transaction has named the program since it was made.
struct View {
    /// When it was last found to stand, and when it was read.
    read: u64,
    read_whole: u64,
    /// The newest transaction that named the program when it was read.
    newest: Option<String>,
    slot: u64,
    config: Config,
    all: Snapshot,
    /// What each admitted maker's pool holds, by the maker's key.
    pools: BTreeMap<[u8; 32], i64>,
    fund: i64,
    registry: Registry,
    /// The makers visitors are never offered: the settings' `rfq_only`.
    rfq_only: BTreeSet<[u8; 32]>,
}

impl View {
    fn maker(&self, key: &Address) -> Option<&Maker> {
        self.all
            .makers
            .iter()
            .find(|maker| maker.key == key.to_bytes())
    }

    /// What a maker's pool holds: nothing for one with no maker account.
    fn pool_of(&self, key: &Address) -> i64 {
        self.pools.get(&key.to_bytes()).copied().unwrap_or(0)
    }

    /// The makers that have opened a market and tenor and are admitted, the house first and
    /// the rest in the order of their keys. A maker that only answers the house's requests for
    /// quotes is not among them: a visitor is never offered one.
    fn makers_in(&self, house: &Address, id: Id) -> Vec<Address> {
        let mut found: Vec<Address> = self
            .all
            .markets
            .iter()
            .map(|(_, market)| market)
            .filter(|market| (market.market, market.days) == id)
            .map(|market| Address::new_from_array(market.maker))
            .filter(|key| self.maker(key).is_some_and(|maker| maker.admitted))
            .filter(|key| !self.rfq_only.contains(&key.to_bytes()))
            .collect();
        found.sort_by_key(|key| (key != house, key.to_bytes()));
        found.dedup();
        found
    }

    /// Every position of a trader, with any maker.
    fn positions_of<'a>(
        &'a self,
        trader: &'a Address,
    ) -> impl Iterator<Item = &'a PositionAccount> {
        self.all
            .positions
            .iter()
            .filter(move |position| position.trader == trader.to_bytes())
    }

    fn market(&self, key: &Address, id: Id) -> Option<&MakerMarket> {
        self.all
            .markets
            .iter()
            .map(|(_, market)| market)
            .find(|market| market.maker == key.to_bytes() && (market.market, market.days) == id)
    }

    fn positions<'a>(
        &'a self,
        trader: &'a Address,
        maker: &'a Address,
    ) -> impl Iterator<Item = &'a PositionAccount> {
        self.all.positions.iter().filter(move |position| {
            position.trader == trader.to_bytes() && position.maker == maker.to_bytes()
        })
    }

    fn meeting<'a>(&'a self, maker: &Address, id: Id) -> Result<Meeting<'a>, Refusal> {
        let not_open = || refuse(409, "not_open", "No maker has opened this market yet.");
        Ok(Meeting {
            terms: self.all.terms_of(id).ok_or_else(not_open)?,
            market: self.market(maker, id).ok_or_else(not_open)?,
            maker: self.maker(maker).ok_or_else(not_open)?,
            pool: self.pool_of(maker),
            fund: self.fund,
            slot: self.slot,
        })
    }
}

/// An order as the choice of a maker reads it: its side, its size and its limit.
type Asking = (Side, i64, Option<i64>);

/// Which maker a request meets.
///
/// - One the request names, if it has opened the market.
/// - Else the maker of the trader's position in the market, so that a close, an addition or
///   a change of margin goes where the position is. A trader with positions in one market
///   with two makers has to name one.
/// - Else, for a trade, the maker whose curve fills the most of it, and of those the one at
///   the best price. Among equals the house, then the makers in the order of their keys.
/// - Else the first that has opened the market, so that a refusal says why.
fn choose(
    view: &View,
    house: &Address,
    named: Option<Address>,
    trader: &Address,
    id: Id,
    order: Option<Asking>,
) -> Result<Address, Refusal> {
    let not_open = || refuse(409, "not_open", "No maker has opened this market yet.");
    if let Some(maker) = named {
        if view.market(&maker, id).is_none() {
            return Err(refuse(
                409,
                "not_open",
                "That maker has not opened this market.",
            ));
        }
        return Ok(maker);
    }
    let ambiguous = || {
        refuse(
            409,
            "maker",
            "You hold positions in this market with more than one maker. Name the maker.",
        )
    };
    // each maker the trader holds a position with here, its position, and whether the maker
    // has paused the market: a paused maker only lets positions shrink
    let holding: Vec<(
        Address,
        Option<whether_program_core::collateral::Position>,
        bool,
    )> = view
        .positions_of(trader)
        .filter(|position| (position.market, position.days) == id && position.held().is_some())
        .map(|position| {
            let maker = Address::new_from_array(position.maker);
            let paused = view
                .market(&maker, id)
                .is_some_and(|market| market.state.paused);
            (maker, position.held(), paused)
        })
        .collect();
    match order {
        // a change of margin goes to the position, and has to name one of two
        None => match holding.as_slice() {
            [(one, _, _)] => return Ok(*one),
            [] => {}
            _ => return Err(ambiguous()),
        },
        Some((side, lots, _)) => {
            // An order that only takes a position at a paused maker toward zero goes there,
            // so that the house swarm's retired makers wind down (docs/house_swarm.md).
            if let Some((maker, _, _)) = holding
                .iter()
                .find(|(_, held, paused)| *paused && only_reduces(*held, side, lots))
            {
                return Ok(*maker);
            }
            // Anything else goes to the position with a maker that is quoting, or, with none,
            // to the best price among the makers that are: a paused maker fills no addition.
            let live: Vec<&Address> = holding
                .iter()
                .filter(|(_, _, paused)| !paused)
                .map(|(maker, _, _)| maker)
                .collect();
            match live.as_slice() {
                [one] => return Ok(**one),
                [] => {}
                _ => return Err(ambiguous()),
            }
        }
    }
    let open = view.makers_in(house, id);
    let first = open.first().copied().ok_or_else(not_open)?;
    let Some((side, lots, limit)) = order else {
        return Ok(first);
    };
    let mut best: Option<(Address, i64, i64)> = None;
    for maker in open {
        let Ok(meeting) = view.meeting(&maker, id) else {
            continue;
        };
        let Ok(shown) = preview(&meeting, None, side, lots, limit) else {
            continue;
        };
        let (filled, price) = (shown.filled.lots, shown.filled.price);
        if filled <= 0 {
            continue;
        }
        let better = match best {
            None => true,
            Some((_, most, at)) => {
                filled > most
                    || (filled == most
                        && match side {
                            Side::Buy => price < at,
                            Side::Sell => price > at,
                        })
            }
        };
        if better {
            best = Some((maker, filled, price));
        }
    }
    Ok(best.map_or(first, |(maker, _, _)| maker))
}

/// A maker named in a request, if one is.
fn maker_of(value: &Value) -> Result<Option<Address>, Refusal> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => address(text)
            .map(Some)
            .map_err(|_| refuse(400, "maker", "`maker` is not an address.")),
        _ => Err(refuse(400, "maker", "`maker` is not an address.")),
    }
}

/// A transaction waiting for its visitor's signature.
struct Prepared {
    message: Message,
    trader: Address,
    /// The maker it trades with or moves margin against.
    maker: Address,
    /// The market and tenor it trades or moves margin in, by number and by name.
    market: Id,
    named: Key,
    made: u64,
    /// The bulk request it is part of, and its place there.
    batch: Option<(String, usize)>,
}

/// What a transaction is prepared with beyond its request, where several are prepared at
/// once: each maker's curves as the orders before this one would leave them, and which
/// traders are known to hold a token account, asked of the chain in one request for all of
/// them.
#[derive(Default)]
struct Making {
    curves: BTreeMap<([u8; 32], Id), (whether_program_core::Market, u64)>,
    tokens: Option<BTreeSet<[u8; 32]>>,
    batch: Option<(String, usize)>,
}

/// The relayer's state between requests. Nothing here outlives the process: a restart forgets
/// who was given tokens and when, and the limits start again.
pub struct Relayer<'a> {
    pub program: Program,
    pub key: &'a Keypair,
    pub settings: Settings,
    view: Option<View>,
    units: BTreeMap<Key, String>,
    units_read: Option<SystemTime>,
    rent: Option<u64>,
    prepared: BTreeMap<String, Prepared>,
    gifts: BTreeMap<[u8; 32], u64>,
    gift_times: VecDeque<u64>,
    relay_times: VecDeque<u64>,
    /// The partners, the desks and their keys, where the relayer is given any.
    book: Option<Book>,
    /// When each key last asked, and when a transaction was last relayed for it, by the
    /// key's hash.
    key_asks: BTreeMap<String, VecDeque<u64>>,
    key_relays: BTreeMap<String, VecDeque<u64>>,
    /// Each partner's token balances as last read, and when.
    balances: BTreeMap<String, (u64, Vec<Option<i64>>)>,
    bulk: bulk::Bulk,
    hub: Hub,
    watch: stream::Watch,
    vault_record: VaultRecord,
    makers_record: MakersRecord,
    applications: Applications,
    quote_log: QuoteLog,
    toxic: ToxicList,
    indicative: IndicativeBook,
    risk_monitor: risk::RiskMonitor,
}

fn side_of(text: &str) -> Result<Side, Refusal> {
    match text {
        "buy" => Ok(Side::Buy),
        "sell" => Ok(Side::Sell),
        _ => Err(refuse(400, "side", "The side is `buy` or `sell`.")),
    }
}

fn trader_of(text: Option<&str>) -> Result<Address, Refusal> {
    text.and_then(|text| address(text).ok())
        .ok_or_else(|| refuse(400, "trader", "`trader` is not an address."))
}

fn whole(value: &Value, name: &'static str) -> Result<i64, Refusal> {
    value[name]
        .as_i64()
        .ok_or_else(|| refuse(400, "number", format!("`{name}` is not a whole number.")))
}

/// Whether requests to `path` may carry a large body, under a relayer whose addresses begin
/// with `prefix`: those of a partner, which carry many orders.
pub fn large_path(prefix: &str, path: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|rest| rest.starts_with("/api/partner/"))
}

fn gone() -> Refusal {
    refuse(
        410,
        "expired",
        "That transaction is no longer waiting. Prepare it again.",
    )
}

fn text<'v>(value: &'v Value, name: &'static str) -> Result<&'v str, Refusal> {
    value[name]
        .as_str()
        .ok_or_else(|| refuse(400, "text", format!("`{name}` is missing.")))
}

/// What the chain's refusal of a transaction means to a visitor, where the program's code
/// says. The chain's own words are kept beside it.
pub fn reason_of(error: &str) -> String {
    let code = error
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|part| part.parse::<u32>().ok())
        .next_back();
    let words = match code {
        Some(1) if error.contains("Custom") => "You do not hold enough test USDC for this.",
        Some(512) => "The platform has not published this market's terms yet.",
        Some(514) => "The maker's pool cannot cover this trade now.",
        Some(516) => "There is no position to act on.",
        Some(523) => "That size cannot be traded.",
        Some(524) => "The maker has not quoted this market yet.",
        Some(526) => {
            "Nothing could fill: the market is paused, its price is too old, or the maker is at its limit."
        }
        Some(527) => "The price moved past your limit before the trade landed.",
        Some(541) => "That amount cannot be moved.",
        Some(543) => "The position would be below the margin it must hold.",
        Some(590) => "This maker takes only trades that reduce what you hold with it.",
        Some(591) => "That would take you past the most one trader may hold in this market.",
        Some(592) => {
            "The maker has reached its loss limit in this market today: only trades that reduce its exposure fill until midnight UTC."
        }
        _ => "The chain refused the transaction.",
    };
    words.to_string()
}

impl<'a> Relayer<'a> {
    pub fn new(program: Program, key: &'a Keypair, settings: Settings) -> Self {
        let book = settings.partners.clone().map(Book::new);
        let hub = Hub::new(settings.stream_most);
        Relayer {
            program,
            key,
            settings,
            view: None,
            units: BTreeMap::new(),
            units_read: None,
            rent: None,
            prepared: BTreeMap::new(),
            gifts: BTreeMap::new(),
            gift_times: VecDeque::new(),
            relay_times: VecDeque::new(),
            key_asks: BTreeMap::new(),
            key_relays: BTreeMap::new(),
            balances: BTreeMap::new(),
            bulk: bulk::Bulk::default(),
            hub,
            watch: stream::Watch::default(),
            book,
            vault_record: VaultRecord::default(),
            makers_record: MakersRecord::default(),
            applications: Applications::default(),
            quote_log: QuoteLog::default(),
            toxic: ToxicList::default(),
            indicative: IndicativeBook::default(),
            risk_monitor: risk::RiskMonitor::default(),
        }
    }

    /// Keeps the record of a share's value of the house's vault (`relayer/vault.rs`).
    pub fn keep_vault_record(&mut self, record: VaultRecord) {
        self.vault_record = record;
    }

    /// Keeps the record of every maker's worth (`relayer/makers.rs`).
    /// Keep a line for each lot asked the price of or ordered, with the house's book then, for
    /// the house swarm to score its members' quotes against (`relayer/quotes.rs`).
    pub fn keep_quote_log(&mut self, log: QuoteLog) {
        self.quote_log = log;
    }

    /// Refuse the addresses the house swarm's flow adapter has tagged a quote or an order that
    /// opens or adds to a position (`relayer/toxic.rs`).
    pub fn keep_toxic_list(&mut self, list: ToxicList) {
        self.toxic = list;
    }

    /// A desk's signed request to quote (`POST makers/apply`), `now` in seconds since 1970.
    pub fn apply(&mut self, now: u64, body: &Value) -> Answer {
        self.applications.apply(now, body)
    }

    /// Keeps the desks' requests to quote (`POST makers/apply`) in a file of their own.
    pub fn keep_applications(&mut self, applications: Applications) {
        self.applications = applications;
    }

    pub fn keep_makers_record(&mut self, record: MakersRecord) {
        self.makers_record = record;
    }

    /// The reading of the chain in use, read again if it is older than it may be.
    fn view(&mut self, chain: &mut dyn Chain, now: u64) -> Result<&View, Refusal> {
        let stale = self
            .view
            .as_ref()
            .is_none_or(|view| now.saturating_sub(view.read) >= self.settings.fresh_secs);
        if stale {
            // asked before the chain is read, so that a transaction that lands while it is
            // read shows as a change the next time
            let newest = chain.newest(&self.program.id).map_err(chain_down)?;
            match &mut self.view {
                // nothing has named the program since this reading: it stands, and only the
                // slot has moved on
                Some(view)
                    if view.newest == newest
                        && now.saturating_sub(view.read_whole) < WHOLE_SECS =>
                {
                    view.slot = chain.slot().map_err(chain_down)?;
                    view.read = now;
                }
                _ => {
                    self.view = Some(self.read(chain, now, newest).map_err(chain_down)?);
                    self.read_units();
                }
            }
        }
        Ok(self.view.as_ref().expect("just read"))
    }

    fn read(&self, chain: &mut dyn Chain, now: u64, newest: Option<String>) -> Res<View> {
        let all = Snapshot::whole(chain, &self.program)?;
        let config = all.config.ok_or("the program is not initialized")?;
        // every maker's pool and the insurance fund, in one request. A maker whose admission
        // was taken away still has positions against it, which close against its pool
        let makers: Vec<[u8; 32]> = all.makers.iter().map(|maker| maker.key).collect();
        let mut wanted: Vec<Address> = makers
            .iter()
            .map(|key| self.program.pool(&Address::new_from_array(*key)))
            .collect();
        wanted.push(self.program.insurance());
        let mut held = Vec::with_capacity(wanted.len());
        for account in chain.accounts(&wanted)? {
            held.push(match account {
                Some(account) => token_balance(&account.data)?,
                None => 0,
            });
        }
        let fund = held.pop().unwrap_or(0);
        Ok(View {
            read: now,
            read_whole: now,
            newest,
            slot: chain.slot()?,
            pools: makers.into_iter().zip(held).collect(),
            fund,
            registry: Registry::load(&self.settings.registry)?,
            rfq_only: self.settings.rfq_only.clone(),
            config,
            all,
        })
    }

    /// Each market's unit, from the price file, read again only when the file has changed. A
    /// file that cannot be read leaves the units as they were.
    fn read_units(&mut self) {
        let Some(path) = &self.settings.prices else {
            return;
        };
        let changed = std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok();
        if changed.is_none() || changed == self.units_read {
            return;
        }
        let Some(file) = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            return;
        };
        self.units = file["rows"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|row| {
                Some((
                    Key::new(row["target"].as_str()?, row["anchor"].as_str()?),
                    row["unit"].as_str()?.to_string(),
                ))
            })
            .collect();
        self.units_read = changed;
    }

    fn mint(view: &View) -> (Address, Address) {
        (
            Address::new_from_array(view.config.mint),
            Address::new_from_array(view.config.token_program),
        )
    }

    // ─── reading ─────────────────────────────────────────────────────────────

    /// What the page needs to know of this instance before anything else.
    pub fn info(&mut self, chain: &mut dyn Chain, now: u64) -> Answer {
        let relayer = self.key.pubkey().to_string();
        let (program, maker) = (self.program.id.to_string(), self.settings.maker.to_string());
        let settings = self.settings.clone();
        let view = self.view(chain, now)?;
        let (mint, _) = Self::mint(view);
        Ok(json!({
            "network": settings.network,
            "program": program,
            "mint": mint.to_string(),
            "maker": maker,
            "relayer": relayer,
            "slot": view.slot,
            "faucet_tokens": settings.faucet_tokens,
            "faucet_every_secs": settings.faucet_every_secs,
            "max_lots": settings.max_lots,
            "max_positions": settings.max_positions,
            "prepared_secs": PREPARED_SECS,
        }))
    }

    /// One lot each way against the curve as it stands, for the list of markets.
    fn touch(meeting: &Meeting, side: Side) -> Option<i64> {
        preview(meeting, None, side, whether_program_core::LOT_ONE, None)
            .ok()
            .filter(|preview| preview.filled.refused == 0)
            .map(|preview| preview.filled.price)
    }

    /// Every market and tenor a maker has opened, with its terms and the best price of one lot
    /// each way across the makers, and each maker's own.
    pub fn markets(&mut self, chain: &mut dyn Chain, now: u64) -> Answer {
        let slot = self.view(chain, now)?.slot;
        Ok(json!({
            "slot": slot,
            "rows": self.rows().into_iter().map(|(_, row)| row).collect::<Vec<_>>(),
        }))
    }

    /// The platform's registry: the number the program gives each market and the days of each
    /// tenor. A maker other than the house needs it to name the markets it quotes
    /// (`perps-desk`).
    pub fn registry(&mut self, chain: &mut dyn Chain, now: u64) -> Answer {
        Ok(self.view(chain, now)?.registry.to_json())
    }

    /// Accepts a signed two-sided indicative quote from an admitted market maker (or its
    /// registered `quoter` key) and returns the updated multi-maker median mark for that
    /// `(market, tenor)` (Spec v1.1, Sections 7 & 10.2).
    pub fn submit_indicative_quote(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        body: &Value,
    ) -> Answer {
        let market = text(body, "market")?.to_string();
        let tenor = text(body, "tenor")?.to_string();
        let (admitted, floor, cap, index) = {
            let view = self.view(chain, now)?;
            let id = view
                .registry
                .id(&Key::new(&market, &tenor))
                .ok_or_else(|| refuse(404, "unknown_market", "That market or tenor is not listed."))?;
            let terms = view
                .all
                .terms_of(id)
                .ok_or_else(|| refuse(409, "not_open", "No maker has opened this market yet."))?;
            let mut admitted: BTreeMap<Address, Option<Address>> = BTreeMap::new();
            for maker in view.all.makers.iter().filter(|m| m.admitted && !m.barred) {
                let quoter = view
                    .all
                    .quoters
                    .iter()
                    .find(|entry| entry.maker == maker.key && entry.quoter != [0u8; 32])
                    .map(|entry| Address::new_from_array(entry.quoter));
                admitted.insert(Address::new_from_array(maker.key), quoter);
            }
            let index = terms.mark.unwrap_or(terms.published.reference_fair);
            (admitted, terms.floor, terms.cap, index)
        };
        let quote = self
            .indicative
            .submit(now, body, &admitted, floor, cap, &market, &tenor)?;
        let median = self
            .indicative
            .median_for(now, &market, &tenor, index, floor, cap);
        Ok(json!({
            "accepted": true,
            "quote": quote.to_json(now),
            "median_mark": {
                "market": market,
                "tenor": tenor,
                "index": index,
                "mark": median.mark,
                "raw_median": median.raw_median,
                "source": median.source,
                "fresh_makers": median.fresh_makers,
                "funding_active": median.funding_active,
                "min_makers_for_median": indicative::MIN_MAKERS_FOR_MEDIAN,
                "clamp_bps": indicative::CLAMP_BPS,
            },
        }))
    }

    /// Returns fresh admitted-maker indicative quotes and the computed multi-maker median mark
    /// for every matching `(market, tenor)`.
    pub fn indicative_quotes(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        market: Option<&str>,
        tenor: Option<&str>,
    ) -> Answer {
        let network = self.settings.network.clone();
        let (slot, entries) = {
            let view = self.view(chain, now)?;
            let mut entries: Vec<(Key, u16, i64, Option<i64>, Option<i64>)> = Vec::new();
            for terms in &view.all.terms {
                let id = (terms.market, terms.days);
                let Some(key) = view.registry.key(id) else {
                    continue;
                };
                if market.is_some_and(|m| m != key.market) {
                    continue;
                }
                if tenor.is_some_and(|t| t != key.tenor) {
                    continue;
                }
                let index = terms.mark.unwrap_or(terms.published.reference_fair);
                entries.push((key, terms.days, index, terms.floor, terms.cap));
            }
            entries.sort_by(|a, b| (&a.0.market, a.1).cmp(&(&b.0.market, b.1)));
            (view.slot, entries)
        };
        let filter = market.map(|m| (m, tenor));
        let quotes: Vec<Value> = self
            .indicative
            .fresh(now, filter)
            .into_iter()
            .filter(|q| tenor.is_none_or(|t| q.tenor == t))
            .map(|q| q.to_json(now))
            .collect();
        let marks: Vec<Value> = entries
            .into_iter()
            .map(|(key, _, index, floor, cap)| {
                let median = self
                    .indicative
                    .median_for(now, &key.market, &key.tenor, index, floor, cap);
                json!({
                    "market": key.market,
                    "tenor": key.tenor,
                    "index": index,
                    "floor": floor,
                    "cap": cap,
                    "mark": median.mark,
                    "raw_median": median.raw_median,
                    "source": median.source,
                    "fresh_makers": median.fresh_makers,
                    "funding_active": median.funding_active,
                })
            })
            .collect();
        Ok(json!({
            "network": network,
            "slot": slot,
            "time": now,
            "min_makers_for_median": indicative::MIN_MAKERS_FOR_MEDIAN,
            "clamp_bps": indicative::CLAMP_BPS,
            "max_ttl_secs": indicative::MAX_TTL_SECS,
            "quotes": quotes,
            "marks": marks,
        }))
    }

    /// Aggregated public solvency, open-interest, and mark-source telemetry (Spec v1.1,
    /// Sections 7 & 11.3). Never exposes individual trader addresses or position sizes.
    pub fn telemetry(&mut self, chain: &mut dyn Chain, now: u64) -> Answer {
        let network = self.settings.network.clone();
        let program = self.program.id.to_string();
        let house = self.settings.maker;
        let (
            slot,
            insurance_fund,
            insurance_fund_target,
            ring_configured,
            admitted_makers,
            total_maker_pool,
            total_open_positions,
            total_gross_open_lots,
            total_net_open_lots,
            market_inputs,
        ) = {
            let view = self.view(chain, now)?;
            let mut admitted_makers = 0usize;
            let mut total_maker_pool = 0i64;
            for maker in view.all.makers.iter().filter(|m| m.admitted && !m.barred) {
                admitted_makers += 1;
                total_maker_pool = total_maker_pool
                    .saturating_add(view.pool_of(&Address::new_from_array(maker.key)));
            }
            let mut per_market_gross: BTreeMap<Id, (usize, i64)> = BTreeMap::new();
            let mut total_open_positions = 0usize;
            let mut total_gross_open_lots = 0i64;
            for pos in &view.all.positions {
                if let Some(held) = pos.held() {
                    let abs_lots = held.lots.abs();
                    total_open_positions += 1;
                    total_gross_open_lots = total_gross_open_lots.saturating_add(abs_lots);
                    let entry = per_market_gross
                        .entry((pos.market, pos.days))
                        .or_insert((0, 0));
                    entry.0 += 1;
                    entry.1 = entry.1.saturating_add(abs_lots);
                }
            }
            let mut total_net_open_lots = 0i64;
            let mut inputs = Vec::new();
            for terms in &view.all.terms {
                let id = (terms.market, terms.days);
                let Some(key) = view.registry.key(id) else {
                    continue;
                };
                let makers_quoting = view.makers_in(&house, id);
                if makers_quoting.is_empty() {
                    continue;
                }
                let paused = makers_quoting.iter().all(|m| {
                    view.market(m, id)
                        .is_none_or(|market| market.state.paused)
                });
                let (open_positions, gross_open) =
                    per_market_gross.get(&id).copied().unwrap_or((0, 0));
                total_net_open_lots = total_net_open_lots.saturating_add(terms.net_open);
                let index = terms.mark.unwrap_or(terms.published.reference_fair);
                let skew = skew_per_day(
                    terms.net_open,
                    terms.published.skew_scale,
                    terms.published.skew_cap,
                );
                inputs.push((
                    key,
                    terms.days,
                    index,
                    terms.floor,
                    terms.cap,
                    terms.net_open,
                    gross_open,
                    open_positions,
                    skew,
                    paused,
                    makers_quoting.len(),
                ));
            }
            inputs.sort_by(|a, b| (&a.0.market, a.1).cmp(&(&b.0.market, b.1)));
            (
                view.slot,
                view.fund,
                view.config.fund_target,
                view.config.ring.is_some(),
                admitted_makers,
                total_maker_pool,
                total_open_positions,
                total_gross_open_lots,
                total_net_open_lots,
                inputs,
            )
        };
        let markets: Vec<Value> = market_inputs
            .into_iter()
            .map(
                |(
                    key,
                    days,
                    index,
                    floor,
                    cap,
                    net_open,
                    gross_open,
                    open_positions,
                    skew,
                    paused,
                    makers_quoting,
                )| {
                    let median = self
                        .indicative
                        .median_for(now, &key.market, &key.tenor, index, floor, cap);
                    json!({
                        "market": key.market,
                        "tenor": key.tenor,
                        "days": days,
                        "index": index,
                        "indicative_mark": median.mark,
                        "raw_median": median.raw_median,
                        "mark_source": median.source,
                        "fresh_quote_makers": median.fresh_makers,
                        "funding_active": median.funding_active,
                        "floor": floor,
                        "cap": cap,
                        "net_open": net_open,
                        "gross_open": gross_open,
                        "open_positions": open_positions,
                        "skew_per_day": skew,
                        "paused": paused,
                        "makers_quoting": makers_quoting,
                    })
                },
            )
            .collect();
        Ok(json!({
            "network": network,
            "program": program,
            "slot": slot,
            "time": now,
            "decimals": 6,
            "lot_scale": whether_program_core::LOT_ONE,
            "ring_configured": ring_configured,
            "insurance_fund": insurance_fund,
            "insurance_fund_target": insurance_fund_target,
            "admitted_makers": admitted_makers,
            "total_maker_pool": total_maker_pool,
            "total_open_positions": total_open_positions,
            "total_gross_open_lots": total_gross_open_lots,
            "total_net_open_lots": total_net_open_lots,
            "min_makers_for_median": indicative::MIN_MAKERS_FOR_MEDIAN,
            "clamp_bps": indicative::CLAMP_BPS,
            "markets": markets,
        }))
    }

    /// Live dynamic risk caps, insurance reserve depletion guard, and 5-scenario solvency
    /// stress test report (`GET /perps/api/risk`, Spec v1.1 Sections 10.8, 11.2, 11.3).
    pub fn risk_report(&mut self, chain: &mut dyn Chain, now: u64) -> Answer {
        let network = self.settings.network.clone();
        let program = self.program.id.to_string();
        let house = self.settings.maker;
        let (slot, insurance_fund, maker_pools, market_inputs, positions) = {
            let view = self.view(chain, now)?;
            let maker_pools: Vec<i64> = view
                .all
                .makers
                .iter()
                .filter(|m| m.admitted && !m.barred)
                .map(|m| view.pool_of(&Address::new_from_array(m.key)))
                .collect();
            let mut gross_by_id: BTreeMap<Id, i64> = BTreeMap::new();
            for pos in &view.all.positions {
                if let Some(held) = pos.held() {
                    *gross_by_id.entry((pos.market, pos.days)).or_insert(0) += held.lots.abs();
                }
            }
            let mut inputs = Vec::new();
            for terms in &view.all.terms {
                let id = (terms.market, terms.days);
                let Some(key) = view.registry.key(id) else {
                    continue;
                };
                let makers_quoting = view.makers_in(&house, id);
                if makers_quoting.is_empty() {
                    continue;
                }
                let index = terms.mark.unwrap_or(terms.published.reference_fair);
                let floor = terms.floor.unwrap_or(0);
                let cap = terms.cap.unwrap_or(index.saturating_mul(2).max(floor));
                inputs.push(risk::MarketRiskInput {
                    market: key.market,
                    tenor: key.tenor,
                    id,
                    index,
                    floor,
                    cap,
                    terms: *terms,
                    net_open: terms.net_open,
                    gross_open: gross_by_id.get(&id).copied().unwrap_or(0),
                    makers_quoting: makers_quoting.len(),
                });
            }
            inputs.sort_by(|a, b| (&a.market, a.id.1).cmp(&(&b.market, b.id.1)));
            (
                view.slot,
                view.fund,
                maker_pools,
                inputs,
                view.all.positions.clone(),
            )
        };
        let depletion_paused = self.risk_monitor.observe_fund(insurance_fund);
        let fund_hwm = self.risk_monitor.fund_high_water_mark;
        let total_maker_pool: i64 = maker_pools.iter().copied().fold(0i64, i64::saturating_add);
        let cap_basis = if insurance_fund > 0 {
            insurance_fund
        } else {
            total_maker_pool
        };
        let caps: Vec<Value> = market_inputs
            .iter()
            .map(|m| {
                let multiple = risk::oi_cap_multiple(&m.market);
                let market_cap = cap_basis.saturating_mul(multiple);
                let account_cap = (i128::from(market_cap) * i128::from(risk::ACCOUNT_CAP_BPS) / 10_000) as i64;
                let vault_cap = (i128::from(market_cap) * i128::from(risk::VAULT_CAP_BPS) / 10_000) as i64;
                let single_rfq_cap =
                    (i128::from(market_cap) * i128::from(risk::SINGLE_RFQ_CAP_BPS) / 10_000) as i64;
                json!({
                    "market": m.market,
                    "tenor": m.tenor,
                    "tier": if risk::is_network_wide(&m.market) { "network_wide" } else { "single_protocol" },
                    "oi_cap_multiple": multiple,
                    "market_oi_cap": market_cap,
                    "account_oi_cap": account_cap,
                    "vault_oi_cap": vault_cap,
                    "single_rfq_cap": single_rfq_cap,
                    "gross_open_lots": m.gross_open,
                    "net_open_lots": m.net_open,
                    "floor": m.floor,
                    "cap": m.cap,
                    "index": m.index,
                })
            })
            .collect();
        let stress_tests =
            risk::run_stress_tests(&market_inputs, &positions, &maker_pools, insurance_fund);
        Ok(json!({
            "network": network,
            "program": program,
            "slot": slot,
            "time": now,
            "decimals": 6,
            "insurance_fund": insurance_fund,
            "fund_high_water_mark": fund_hwm,
            "depletion_paused": depletion_paused,
            "cap_basis": if insurance_fund > 0 { "insurance_fund" } else { "devnet_maker_pool_provisional" },
            "cap_basis_amount": cap_basis,
            "launch_max_leverage": risk::LAUNCH_MAX_LEVERAGE,
            "mature_max_leverage": risk::MATURE_MAX_LEVERAGE,
            "max_hourly_funding_bps": risk::MAX_HOURLY_FUNDING_BPS,
            "account_cap_bps": risk::ACCOUNT_CAP_BPS,
            "vault_cap_bps": risk::VAULT_CAP_BPS,
            "single_rfq_cap_bps": risk::SINGLE_RFQ_CAP_BPS,
            "caps": caps,
            "stress_tests": stress_tests,
        }))
    }

    /// Exact worst-case scenario cross-margin offset preview (`POST /perps/api/margin-offset`,
    /// Spec v1.1 Sections 4.2, 4.6, 11.3).
    pub fn margin_offset(&self, body: &Value) -> Answer {
        risk::compute_margin_offset(body)
    }

    /// The rows of [`Relayer::markets`] from the reading in use, each with its market and
    /// tenor, in the order a page lists them. Empty before the chain has been read.
    fn rows(&self) -> Vec<(Key, Value)> {
        let house = self.settings.maker;
        let names = self.settings.maker_names.as_ref();
        let Some(view) = self.view.as_ref() else {
            return Vec::new();
        };
        let mut rows: Vec<(Key, u16, Value)> = Vec::new();
        for terms in &view.all.terms {
            let id = (terms.market, terms.days);
            let Some(key) = view.registry.key(id) else {
                continue;
            };
            let meetings: Vec<(Address, Meeting)> = view
                .makers_in(&house, id)
                .into_iter()
                .filter_map(|maker| Some((maker, view.meeting(&maker, id).ok()?)))
                .collect();
            // the house's market where it has one, for the fields that are one maker's
            let Some((_, meeting)) = meetings.first() else {
                continue;
            };
            let quotes: Vec<(Address, Option<i64>, Option<i64>, &Meeting)> = meetings
                .iter()
                .map(|(maker, meeting)| {
                    (
                        *maker,
                        Self::touch(meeting, Side::Buy),
                        Self::touch(meeting, Side::Sell),
                        meeting,
                    )
                })
                .collect();
            let buy = quotes.iter().filter_map(|quote| quote.1).min();
            let sell = quotes.iter().filter_map(|quote| quote.2).max();
            let makers: Vec<Value> = quotes
                .iter()
                .map(|(maker, buy, sell, meeting)| {
                    let text = maker.to_string();
                    json!({
                        "name": names.and_then(|names| names.get(&text)),
                        "maker": text,
                        "house": *maker == house,
                        "buy": buy,
                        "sell": sell,
                        "sequence": meeting.market.state.sequence,
                        "paused": meeting.market.state.paused,
                    })
                })
                .collect();
            let paused = meetings
                .iter()
                .all(|(_, meeting)| meeting.market.state.paused);
            let published = &terms.published;
            // the house's own net position: its inventory as a maker, and what it holds as a
            // taker where it has laid risk off to a reinsurer desk (src/layoff.rs)
            let house_net = view.market(&house, id).map(|market| {
                market.state.inventory
                    + view
                        .all
                        .positions
                        .iter()
                        .filter(|position| {
                            position.trader == house.to_bytes()
                                && (position.market, position.days) == id
                        })
                        .map(|position| position.lots)
                        .sum::<i64>()
            });
            let row = json!({
                "market": key.market,
                "tenor": key.tenor,
                "days": terms.days,
                "unit": self.units.get(&key),
                "mark": terms.mark,
                "reference": published.reference_fair,
                "point_value": terms.point_value,
                "initial_per_lot": published.initial_per_lot,
                "maintenance_per_lot": published.maintenance_per_lot,
                "fee_per_lot": published.fee_per_lot,
                "roll_per_day": published.roll_per_day,
                // the skew a day's funding would add at the open interest now: the roll's
                // funding takes the open interest at the roll, which can differ
                "net_open": terms.net_open,
                "skew_per_day": skew_per_day(
                    terms.net_open,
                    published.skew_scale,
                    published.skew_cap,
                ),
                "house_net": house_net,
                "issue_day": published.issue_day,
                "sequence": meeting.market.state.sequence,
                "paused": paused,
                "buy": buy,
                "sell": sell,
                "makers": makers,
            });
            rows.push((key, terms.days, row));
        }
        rows.sort_by(|a, b| (&a.0.market, a.1).cmp(&(&b.0.market, b.1)));
        rows.into_iter().map(|(key, _, row)| (key, row)).collect()
    }

    fn position_json(view: &View, position: &PositionAccount) -> Option<Value> {
        let held = position.held()?;
        let id = (position.market, position.days);
        let (key, terms) = (view.registry.key(id)?, view.all.terms_of(id)?);
        let rule_terms = terms.terms();
        let funding = terms.funding_index;
        let mark = terms.mark?;
        Some(json!({
            "market": key.market,
            "tenor": key.tenor,
            "maker": Address::new_from_array(position.maker).to_string(),
            "lots": held.lots,
            "entry": held.entry,
            "margin": held.margin,
            "mark": mark,
            "pnl": rules::pnl(held.lots, held.entry, held.funding_entry, mark, funding,
                              terms.point_value).ok()?,
            "equity": rules::equity(&held, mark, funding, &rule_terms).ok()?,
            "maintenance": rules::requirement(terms.published.maintenance_per_lot, held.lots).ok()?,
            "initial": rules::requirement(terms.published.initial_per_lot, held.lots).ok()?,
            "liquidation": liquidation_price(&held, funding, &rule_terms),
            "liquidatable": rules::liquidatable(&held, mark, funding, &rule_terms).ok()?,
        }))
    }

    /// A visitor's test tokens and open positions.
    pub fn account(&mut self, chain: &mut dyn Chain, now: u64, trader: &Address) -> Answer {
        let view = self.view(chain, now)?;
        let (mint, token_program) = Self::mint(view);
        let tokens = token_account(trader, &mint, &token_program);
        let positions: Vec<Value> = view
            .positions_of(trader)
            .filter_map(|position| Self::position_json(view, position))
            .collect();
        let slot = view.slot;
        let balance = match chain.account(&tokens).map_err(chain_down)? {
            Some(account) => Some(token_balance(&account.data).map_err(chain_down)?),
            None => None,
        };
        Ok(json!({
            "trader": trader.to_string(),
            "tokens": tokens.to_string(),
            "balance": balance,
            "positions": positions,
            "slot": slot,
        }))
    }

    fn preview_json(preview: &Preview, funding: i64, terms: &Terms) -> Value {
        json!({
            "filled": preview.filled.lots,
            "refused": preview.filled.refused,
            "price": preview.filled.price,
            "sequence": preview.filled.sequence,
            "fee": preview.fee,
            "pays": preview.pays,
            "receives": preview.receives,
            "after": preview.after.map(|after| json!({
                "lots": after.lots,
                "entry": after.entry,
                "margin": after.margin,
                "liquidation": liquidation_price(&after, funding, terms),
            })),
        })
    }

    /// What a trade of this size would do now for this visitor, against the maker it names or
    /// the one [`choose`] picks. The answer says which. A refused lot is a line of the quote
    /// log too.
    #[allow(clippy::too_many_arguments)]
    pub fn quote(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        trader: &Address,
        key: &Key,
        side: Side,
        lots: i64,
        named: Option<Address>,
    ) -> Answer {
        let mut seen = quotes::Seen {
            asked: Some((key.clone(), side, lots)),
            ..quotes::Seen::default()
        };
        let answer = self.quote_seen(chain, now, trader, key, side, lots, named, &mut seen);
        if let Err(refusal) = &answer {
            self.quote_log.note_refused("quote", now, &seen, refusal);
        }
        answer
    }

    #[allow(clippy::too_many_arguments)]
    fn quote_seen(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        trader: &Address,
        key: &Key,
        side: Side,
        lots: i64,
        named: Option<Address>,
        seen: &mut quotes::Seen,
    ) -> Answer {
        let (house, most) = (self.settings.maker, self.settings.max_lots);
        self.toxic.refresh();
        let tagged = self.toxic.is_tagged(trader);
        let view = self.view(chain, now)?;
        let id = view
            .registry
            .id(key)
            .ok_or_else(|| refuse(404, "market", "That market and tenor are not listed."))?;
        seen.listed = true;
        seen.slot = view.slot;
        seen.house = view.meeting(&house, id).ok().map(|met| quotes::book(&met));
        // a size is checked once the market is known, so that a lot too large is logged
        if !(1..=most).contains(&lots) {
            return Err(refuse(400, "size", "That size cannot be traded here."));
        }
        let maker = choose(view, &house, named, trader, id, Some((side, lots, None)))?;
        seen.maker = Some(maker);
        let meeting = view.meeting(&maker, id)?;
        let held = view
            .positions(trader, &maker)
            .find(|position| (position.market, position.days) == id)
            .and_then(PositionAccount::held);
        if tagged && !only_reduces(held, side, lots) {
            return Err(toxic::refused());
        }
        let preview = preview(&meeting, held, side, lots, None)?;
        let mut shown = Self::preview_json(
            &preview,
            meeting.terms.funding_index,
            &meeting.terms.terms(),
        );
        shown["maker"] = json!(maker.to_string());
        let asked = quotes::Asked {
            kind: "quote",
            key,
            side,
            lots,
            maker: Some(&maker),
            answer: quotes::Answered::Filled(&preview.filled),
        };
        let (slot, house_book) = (seen.slot, seen.house.take());
        self.quote_log.note(now, slot, &asked, house_book);
        Ok(shown)
    }

    // ─── giving and sending ──────────────────────────────────────────────────

    fn within(times: &mut VecDeque<u64>, now: u64, window: u64, most: usize) -> bool {
        while times
            .front()
            .is_some_and(|at| now.saturating_sub(*at) >= window)
        {
            times.pop_front();
        }
        times.len() < most
    }

    /// Test tokens for a visitor: a fixed amount, into their own token account, which is
    /// made if it is not there.
    pub fn faucet(&mut self, chain: &mut dyn Chain, now: u64, trader: &Address) -> Answer {
        let me = self.key.pubkey();
        if *trader == me || *trader == self.settings.maker {
            return Err(refuse(400, "trader", "That address is not a visitor's."));
        }
        let (amount, every, hourly) = (
            self.settings.faucet_tokens,
            self.settings.faucet_every_secs,
            self.settings.faucet_hourly,
        );
        if let Some(last) = self.gifts.get(&trader.to_bytes()) {
            let waited = now.saturating_sub(*last);
            if waited < every {
                return Err(refuse(
                    429,
                    "wait",
                    format!(
                        "Test tokens were sent to this address {waited} seconds ago. Ask again in {} seconds.",
                        every - waited
                    ),
                ));
            }
        }
        if !Self::within(&mut self.gift_times, now, 3_600, hourly) {
            return Err(refuse(
                429,
                "busy",
                "The faucet has given all it gives in an hour. Try again later.",
            ));
        }
        let view = self.view(chain, now)?;
        let (mint, token_program) = Self::mint(view);
        let (stock, theirs) = (
            token_account(&me, &mint, &token_program),
            token_account(trader, &mint, &token_program),
        );
        let holds = |chain: &mut dyn Chain, account: &Address| -> Result<i64, Refusal> {
            match chain.account(account).map_err(chain_down)? {
                Some(account) => token_balance(&account.data).map_err(chain_down),
                None => Ok(0),
            }
        };
        if holds(chain, &theirs)? >= amount {
            return Err(refuse(
                409,
                "funded",
                "This address still holds test tokens. Ask again when it holds fewer.",
            ));
        }
        if holds(chain, &stock)? < amount {
            return Err(refuse(
                503,
                "empty",
                "The faucet has no test tokens left. Its operator has to refill it.",
            ));
        }
        let instructions = [
            create_token_account(&me, trader, &mint, &token_program),
            token_transfer(&token_program, &stock, &theirs, &me, amount),
        ];
        let blockhash = chain.blockhash().map_err(chain_down)?;
        let message = Message::new_with_blockhash(&instructions, Some(&me), &blockhash);
        let transaction = Transaction::new(&[self.key], message, blockhash);
        let signature = chain.post(&transaction).map_err(chain_down)?;
        self.gifts.insert(trader.to_bytes(), now);
        self.gift_times.push_back(now);
        Ok(json!({"signature": signature, "tokens": amount}))
    }

    /// What a position's account must hold to pay no rent, asked of the chain once.
    fn position_rent(&mut self, chain: &mut dyn Chain) -> Result<u64, Refusal> {
        if let Some(rent) = self.rent {
            return Ok(rent);
        }
        let record = chain
            .account(&known(RENT_SYSVAR))
            .map_err(chain_down)?
            .ok_or_else(|| chain_down("the chain has no rent record".into()))?;
        let rent = rent_for(&record.data, PositionAccount::LEN).map_err(chain_down)?;
        self.rent = Some(rent);
        Ok(rent)
    }

    /// A visitor's trade or margin change as a transaction for them to sign: the relayer pays
    /// its fee, and the rent of a first position in a market. The request is
    /// `{trader, kind, market, tenor}` with `{side, lots, limit}` for a `trade` and `{amount}`
    /// for `add_margin` and `remove_margin`.
    pub fn prepare(&mut self, chain: &mut dyn Chain, now: u64, request: &Value) -> Answer {
        self.prepare_in(chain, now, request, &mut Making::default())
    }

    /// The same, as one of several prepared together (`making`). A refused trade is a line of
    /// the quote log.
    fn prepare_in(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        request: &Value,
        making: &mut Making,
    ) -> Answer {
        let mut seen = quotes::Seen::default();
        let answer = self.prepare_seen(chain, now, request, making, &mut seen);
        if let Err(refusal) = &answer {
            self.quote_log.note_refused("order", now, &seen, refusal);
        }
        answer
    }

    fn prepare_seen(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        request: &Value,
        making: &mut Making,
        seen: &mut quotes::Seen,
    ) -> Answer {
        let me = self.key.pubkey();
        let (house, most_lots, most_positions) = (
            self.settings.maker,
            self.settings.max_lots,
            self.settings.max_positions,
        );
        let trader = trader_of(request["trader"].as_str())?;
        if trader == me || trader == house {
            return Err(refuse(400, "trader", "That address is not a visitor's."));
        }
        let key = Key::new(text(request, "market")?, text(request, "tenor")?);
        let kind = text(request, "kind")?;
        let named = maker_of(&request["maker"])?;
        // a trade's side, size and limit, read before any maker is chosen by them
        let asking = match kind {
            "trade" => {
                let side = side_of(text(request, "side")?)?;
                let lots = whole(request, "lots")?;
                seen.asked = Some((key.clone(), side, lots));
                let limit =
                    match &request["limit"] {
                        Value::Null => None,
                        value => Some(value.as_i64().ok_or_else(|| {
                            refuse(400, "number", "`limit` is not a whole number.")
                        })?),
                    };
                Some((side, lots, limit))
            }
            _ => None,
        };
        let rent = self.position_rent(chain)?;
        self.toxic.refresh();
        let tagged = self.toxic.is_tagged(&trader);

        let view = self.view(chain, now)?;
        let (mint, token_program) = Self::mint(view);
        let id = view
            .registry
            .id(&key)
            .ok_or_else(|| refuse(404, "market", "That market and tenor are not listed."))?;
        seen.listed = true;
        seen.slot = view.slot;
        seen.house = view.meeting(&house, id).ok().map(|met| quotes::book(&met));
        // a size is checked once the market is known, so that a lot too large is logged
        if asking.is_some_and(|(_, lots, _)| !(1..=most_lots).contains(&lots)) {
            return Err(refuse(400, "size", "That size cannot be traded here."));
        }
        let maker = choose(view, &house, named, &trader, id, asking)?;
        seen.maker = Some(maker);
        if trader == maker {
            return Err(refuse(
                400,
                "trader",
                "A maker cannot trade against itself.",
            ));
        }
        let mut meeting = view.meeting(&maker, id)?;
        // after another order of the same request in this market: the curve as that one
        // leaves it, and a slot later, since each is a transaction of its own
        let (mut curve, later) = making
            .curves
            .get(&(maker.to_bytes(), id))
            .copied()
            .unwrap_or((meeting.market.state, 0));
        meeting.slot += later;
        seen.slot = meeting.slot;
        // the visitor's limit on positions counts those with every maker
        let open_with_any = view.positions_of(&trader).count();
        let position = view
            .positions(&trader, &maker)
            .find(|position| (position.market, position.days) == id);
        let held = position.and_then(PositionAccount::held);
        let tokens = token_account(&trader, &mint, &token_program);

        let mut instructions = Vec::new();
        let mut shown = Value::Null;
        // what the quote log says of a trade, once the order is prepared
        let mut logged = None;
        match (kind, asking) {
            ("trade", Some((side, lots, limit))) => {
                if tagged && !only_reduces(held, side, lots) {
                    return Err(toxic::refused());
                }
                // what the chain would refuse is refused here, with the reason
                let preview = preview_on(&meeting, &mut curve, held, side, lots, limit)?;
                logged = Some((side, lots, preview.filled));
                shown = Self::preview_json(
                    &preview,
                    meeting.terms.funding_index,
                    &meeting.terms.terms(),
                );
                shown["maker"] = json!(maker.to_string());
                if position.is_none() {
                    if open_with_any >= most_positions {
                        return Err(refuse(
                            409,
                            "positions",
                            format!(
                                "This test opens at most {most_positions} markets for one visitor."
                            ),
                        ));
                    }
                    // the program takes a first position's rent from the trader
                    instructions.push(lamports_transfer(&me, &trader, rent));
                }
                instructions.push(self.program.trade(
                    &trader,
                    &tokens,
                    &maker,
                    id,
                    &token_program,
                    side,
                    lots,
                    limit,
                    None,
                ));
            }
            ("add_margin" | "remove_margin", _) => {
                let amount = whole(request, "amount")?;
                if amount <= 0 {
                    return Err(refuse(400, "amount", "The amount is more than zero."));
                }
                if held.is_none() {
                    return Err(refuse(
                        409,
                        "no_position",
                        "There is no open position in this market.",
                    ));
                }
                instructions.push(if kind == "add_margin" {
                    self.program
                        .add_margin(&trader, &tokens, &maker, id, &token_program, amount)
                } else {
                    self.program
                        .remove_margin(&trader, &tokens, &maker, id, &token_program, amount)
                });
            }
            _ => {
                return Err(refuse(
                    400,
                    "kind",
                    "`kind` is `trade`, `add_margin` or `remove_margin`.",
                ))
            }
        }
        let has_tokens = match &making.tokens {
            Some(known) => known.contains(&trader.to_bytes()),
            None => chain.account(&tokens).map_err(chain_down)?.is_some(),
        };
        if !has_tokens {
            return Err(refuse(
                409,
                "no_tokens",
                "This address has no test tokens yet. Ask the faucet first.",
            ));
        }

        let blockhash = chain.blockhash().map_err(chain_down)?;
        let message = Message::new_with_blockhash(&instructions, Some(&me), &blockhash);
        let bytes = message.serialize();
        let market = id;
        making
            .curves
            .insert((maker.to_bytes(), market), (curve, later + 1));
        let id = sha256_hex(&bytes)[..32].to_string();
        self.prepared
            .retain(|_, waiting| now.saturating_sub(waiting.made) < PREPARED_SECS);
        while self.prepared.len() >= MOST_PREPARED {
            let oldest = self
                .prepared
                .iter()
                .min_by_key(|(_, waiting)| waiting.made)
                .map(|(id, _)| id.clone())
                .expect("not empty");
            self.prepared.remove(&oldest);
        }
        if let Some((side, lots, filled)) = logged {
            let asked = quotes::Asked {
                kind: "order",
                key: &key,
                side,
                lots,
                maker: Some(&maker),
                answer: quotes::Answered::Filled(&filled),
            };
            let (slot, house_book) = (seen.slot, seen.house.take());
            self.quote_log.note(now, slot, &asked, house_book);
        }
        self.prepared.insert(
            id.clone(),
            Prepared {
                message,
                trader,
                maker,
                market,
                named: key,
                made: now,
                batch: making.batch.take(),
            },
        );
        Ok(json!({
            "id": id,
            "message": base64::engine::general_purpose::STANDARD.encode(&bytes),
            "expires_in": PREPARED_SECS,
            "maker": maker.to_string(),
            "preview": shown,
        }))
    }

    /// Send a prepared transaction, now that its visitor has signed it. The signature is
    /// checked against the visitor's key and the message here before anything is sent.
    pub fn submit(&mut self, chain: &mut dyn Chain, now: u64, request: &Value) -> Answer {
        self.submit_as(chain, now, request, None)
    }

    /// The same for whoever asks: with a key, the limit is the key's own, and the stream
    /// tells its holder what became of the transaction.
    pub fn submit_as(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        request: &Value,
        caller: Option<&Caller>,
    ) -> Answer {
        let id = text(request, "id")?;
        if self
            .prepared
            .get(id)
            .is_some_and(|waiting| waiting.batch.is_some())
        {
            // its place in the row, and what is said of it, are the bulk request's
            return Err(refuse(
                409,
                "batch",
                "That order is part of a bulk request. Send its signature with the others.",
            ));
        }
        let theirs = self.signature_for(now, id, text(request, "signature")?)?;
        self.may_relay(now, caller)?;
        // sent once: from here on the transaction is no longer waiting
        let waiting = self.prepared.remove(id).ok_or_else(gone)?;
        let (trader, maker, market, named) = (
            waiting.trader,
            waiting.maker,
            waiting.market,
            waiting.named.clone(),
        );
        let transaction = self.signed(waiting, theirs)?;
        let signature = chain.post(&transaction).map_err(chain_down)?;
        self.relayed(now, caller);
        if let Some(caller) = caller {
            let owner = &caller.account.id;
            self.bulk.watch(
                &signature,
                (trader, maker),
                market,
                named,
                owner,
                now * 1_000,
            );
        }
        Ok(json!({"signature": signature}))
    }

    /// A trader's signature of a prepared transaction, checked against the message kept here.
    fn signature_for(&self, now: u64, id: &str, signature: &str) -> Result<Signature, Refusal> {
        let signature: [u8; 64] = base64::engine::general_purpose::STANDARD
            .decode(signature)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| refuse(400, "signature", "`signature` is not a signature."))?;
        let waiting = self
            .prepared
            .get(id)
            .filter(|waiting| now.saturating_sub(waiting.made) < PREPARED_SECS)
            .ok_or_else(gone)?;
        let theirs = Signature::from(signature);
        if !theirs.verify(waiting.trader.as_ref(), &waiting.message.serialize()) {
            return Err(refuse(
                403,
                "signature",
                "The signature is not this address's signature of that transaction.",
            ));
        }
        Ok(theirs)
    }

    /// Whether one more transaction may be relayed now: by the key's own limit for whoever
    /// asks with one, and by everyone's for whoever asks without.
    fn may_relay(&mut self, now: u64, caller: Option<&Caller>) -> Result<(), Refusal> {
        let room = match caller {
            Some(caller) => Self::within(
                self.key_relays.entry(caller.key.clone()).or_default(),
                now,
                60,
                self.settings.key_relays_per_minute,
            ),
            None => Self::within(
                &mut self.relay_times,
                now,
                60,
                self.settings.relays_per_minute,
            ),
        };
        if room {
            Ok(())
        } else {
            Err(refuse(
                429,
                "busy",
                "The relayer is sending as much as it sends in a minute. Try again shortly.",
            ))
        }
    }

    fn relayed(&mut self, now: u64, caller: Option<&Caller>) {
        match caller {
            Some(caller) => self
                .key_relays
                .entry(caller.key.clone())
                .or_default()
                .push_back(now),
            None => self.relay_times.push_back(now),
        }
    }

    /// A prepared transaction with both signatures on it: the trader's, which was checked,
    /// and the relayer's own, which pays.
    fn signed(&self, waiting: Prepared, theirs: Signature) -> Result<Transaction, Refusal> {
        let bytes = waiting.message.serialize();
        let mut transaction = Transaction::new_unsigned(waiting.message);
        let signers = transaction.message.header.num_required_signatures as usize;
        let me = self.key.pubkey();
        for (at, key) in transaction.message.account_keys[..signers]
            .iter()
            .enumerate()
        {
            if *key == me {
                transaction.signatures[at] = self.key.sign_message(&bytes);
            } else if *key == waiting.trader {
                transaction.signatures[at] = theirs;
            } else {
                return Err(chain_down(
                    "a prepared transaction names a signer that is neither party".into(),
                ));
            }
        }
        Ok(transaction)
    }

    /// Whether a transaction has landed, and what it did.
    pub fn landed(&mut self, chain: &mut dyn Chain, signature: &str) -> Answer {
        let Some(landed) = chain.transaction(signature).map_err(chain_down)? else {
            return Ok(json!({"landed": false}));
        };
        // what was read before it landed is out of date now
        self.view = None;
        let answer = self.landed_json(&landed);
        // one that is watched for its key's holder is done with here, and said on the stream
        self.finish(signature, &landed);
        Ok(answer)
    }

    /// What a landed transaction did, as [`Relayer::landed`] answers.
    fn landed_json(&self, landed: &Landed) -> Value {
        // a visitor's transaction meets one maker, so its fills are that maker's
        let fill = fills_any(&landed.logs).first().map(|fill| {
            json!({"lots": fill.lots, "price": fill.price, "sold": fill.sold,
                   "maker": fill.maker.to_string()})
        });
        json!({
            "landed": true,
            "slot": landed.slot,
            "ok": landed.error.is_none(),
            "reason": landed.error.as_deref().map(reason_of),
            "error": landed.error,
            "fill": fill,
        })
    }

    // ─── over HTTP ───────────────────────────────────────────────────────────

    fn body(request: &Request) -> Result<Value, Refusal> {
        serde_json::from_slice(&request.body)
            .map_err(|_| refuse(400, "body", "The request's body is not JSON."))
    }

    fn answer(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        request: &Request,
        api: &str,
        caller: Option<&Caller>,
    ) -> Answer {
        if let Some(name) = api.strip_prefix("partner/") {
            let caller = caller.ok_or_else(|| {
                refuse(
                    401,
                    "key",
                    "This address needs an API key: send it as `Authorization: Bearer KEY`.",
                )
            })?;
            return self.partner(chain, now, request, name, caller);
        }
        let query = |name: &'static str| -> Result<&str, Refusal> {
            request
                .query
                .get(name)
                .map(String::as_str)
                .ok_or_else(|| refuse(400, "query", format!("`{name}` is missing.")))
        };
        match (request.method.as_str(), api) {
            ("GET", "health") => Ok(json!({"ok": true, "network": self.settings.network})),
            ("GET", "info") => self.info(chain, now),
            ("GET", "markets") => self.markets(chain, now),
            ("GET", "registry") => self.registry(chain, now),
            ("GET", "makers") => self.makers(chain, now),
            ("GET", "maker") => {
                let maker = trader_of(request.query.get("address").map(String::as_str))?;
                self.maker(chain, now, &maker)
            }
            ("POST", "makers/apply") => {
                let body = Self::body(request)?;
                self.apply(now, &body)
            }
            ("GET", "maker/quotes") => {
                let market = request.query.get("market").map(String::as_str);
                let tenor = request.query.get("tenor").map(String::as_str);
                self.indicative_quotes(chain, now, market, tenor)
            }
            ("POST", "maker/quotes") => {
                let body = Self::body(request)?;
                self.submit_indicative_quote(chain, now, &body)
            }
            ("GET", "telemetry") => self.telemetry(chain, now),
            ("GET", "risk") => self.risk_report(chain, now),
            ("POST", "margin-offset") => {
                let body = Self::body(request)?;
                self.margin_offset(&body)
            }
            ("GET", "account") => {
                let trader = trader_of(request.query.get("trader").map(String::as_str))?;
                self.account(chain, now, &trader)
            }
            ("GET", "quote") => {
                let trader = trader_of(request.query.get("trader").map(String::as_str))?;
                let key = Key::new(query("market")?, query("tenor")?);
                let side = side_of(query("side")?)?;
                let lots = query("lots")?
                    .parse::<i64>()
                    .map_err(|_| refuse(400, "number", "`lots` is not a whole number."))?;
                let named = maker_of(
                    &request
                        .query
                        .get("maker")
                        .map_or(Value::Null, |text| json!(text)),
                )?;
                self.quote(chain, now, &trader, &key, side, lots, named)
            }
            ("GET", "landed") => {
                let signature = query("signature")?.to_string();
                self.landed(chain, &signature)
            }
            ("POST", "faucet") => {
                let body = Self::body(request)?;
                let trader = trader_of(body["trader"].as_str())?;
                self.faucet(chain, now, &trader)
            }
            ("POST", "prepare") => {
                let body = Self::body(request)?;
                if let Some(caller) = caller {
                    // a key prepares for its own addresses and for no one else's
                    caller.owns(&trader_of(body["trader"].as_str())?)?;
                }
                self.prepare(chain, now, &body)
            }
            ("POST", "submit") => {
                let body = Self::body(request)?;
                self.submit_as(chain, now, &body, caller)
            }
            ("GET", "stream") => Err(refuse(
                426,
                "upgrade",
                "This address is a WebSocket: open it as one.",
            )),
            (_, name) if name == "vault" || name.starts_with("vault/") => {
                self.vault_answer(chain, now, request, name)
            }
            (
                _,
                "health" | "info" | "markets" | "registry" | "makers" | "maker/quotes"
                | "telemetry" | "risk" | "margin-offset" | "account" | "quote" | "landed"
                | "faucet" | "prepare" | "submit" | "stream",
            ) => Err(refuse(
                405,
                "method",
                "That address does not take this method.",
            )),
            _ => Err(refuse(
                404,
                "not_found",
                "There is nothing at this address.",
            )),
        }
    }

    /// One request with no headers, answered. `now` is the time in seconds.
    pub fn handle(&mut self, chain: &mut dyn Chain, now: u64, request: &Request) -> Response {
        match self.handle_asked(chain, now, &Asked::plain(request.clone())) {
            Reply::Answer(response) => response,
            Reply::Stream => Response::error(
                426,
                "upgrade",
                "This address is a WebSocket: open it as one.",
            ),
        }
    }

    /// Whether requests to this path may carry a large body: those with many orders.
    pub fn large(&self, path: &str) -> bool {
        large_path(&self.settings.prefix, path)
    }

    /// One request, answered: with a key if it carries one, and as a WebSocket if it is the
    /// stream's address and asks to be one.
    pub fn handle_asked(&mut self, chain: &mut dyn Chain, now: u64, asked: &Asked) -> Reply {
        let request = &asked.request;
        let api = format!("{}/api/", self.settings.prefix);
        if let Some(name) = request.path.strip_prefix(&api) {
            if name == "stream" && asked.wants_stream() {
                return Reply::Stream;
            }
            let answer = self
                .caller(now, asked.bearer())
                .and_then(|caller| self.answer(chain, now, request, name, caller.as_ref()));
            return Reply::Answer(match answer {
                Ok(value) => Response::json(200, &value),
                Err(refusal) => Response::error(refusal.status, refusal.code, &refusal.message),
            });
        }
        Reply::Answer(self.file(request))
    }

    /// One of the screen's own files.
    fn file(&self, request: &Request) -> Response {
        match (&self.settings.site, request.method.as_str()) {
            (Some(site), "GET") => {
                let path = if request.path.ends_with('/') {
                    format!("{}index.html", request.path)
                } else {
                    request.path.clone()
                };
                serve_file(site, &path)
            }
            _ => Response::error(404, "not_found", "There is nothing at this address."),
        }
    }
}

/// The skew term of a day's funding at this net open interest, in price units a lot: more
/// than zero is paid by longs. Nothing when the terms' two skew settings cannot be used.
fn skew_per_day(net_open: i64, scale: i64, cap: i64) -> Option<i64> {
    rules::skew(net_open, scale, cap).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_skew_shown_is_the_one_the_program_would_charge() {
        // the settings Ben chose on 25 November 2026: at most 0.05 of a daily move a day,
        // reached at 20 lots. Here a daily move is 0.3 of a unit, so the cap is 15,000.
        let (scale, cap) = (20 * whether_program_core::LOT_ONE, 15_000);
        assert_eq!(
            skew_per_day(20 * whether_program_core::LOT_ONE, scale, cap),
            Some(15_000)
        );
        assert_eq!(
            skew_per_day(90 * whether_program_core::LOT_ONE, scale, cap),
            Some(15_000)
        );
        // half the lean is a quarter of the charge, and the other way round the shorts pay
        assert_eq!(
            skew_per_day(10 * whether_program_core::LOT_ONE, scale, cap),
            Some(3_750)
        );
        assert_eq!(
            skew_per_day(-10 * whether_program_core::LOT_ONE, scale, cap),
            Some(-3_750)
        );
        assert_eq!(skew_per_day(0, scale, cap), Some(0));
        // switched off, and settings the program would refuse
        assert_eq!(
            skew_per_day(10 * whether_program_core::LOT_ONE, scale, 0),
            Some(0)
        );
        assert_eq!(skew_per_day(10, 0, cap), None);
    }

    #[test]
    fn rent_is_read_from_the_chains_record() {
        // lamports a byte a year, then how many years exempt an account, as the chain keeps them
        let mut record = 3_480u64.to_le_bytes().to_vec();
        record.extend(2.0f64.to_le_bytes());
        record.push(50);
        assert_eq!(rent_for(&record, 112), Ok(1_670_400));
        assert_eq!(rent_for(&record, 165), Ok(2_039_280));
        assert!(rent_for(&record[..9], 112).is_err());
        assert!(rent_for(&[0u8; 17], 112).is_err());
    }

    #[test]
    fn a_token_account_is_where_the_token_tools_put_it() {
        // a pair anyone can check with `spl-token address`: the system program as the owner
        // and the wrapped SOL mint
        let owner = known("11111111111111111111111111111111");
        let mint = known("So11111111111111111111111111111111111111112");
        let token_program = known("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
        let found = token_account(&owner, &mint, &token_program);
        // off the curve, as every such address is, and the same each time
        assert_eq!(found, token_account(&owner, &mint, &token_program));
        assert_ne!(found, token_account(&mint, &mint, &token_program));
        let made = create_token_account(&owner, &owner, &mint, &token_program);
        assert_eq!(made.data, vec![1]);
        assert_eq!(made.accounts[1].pubkey, found);
        assert!(made.accounts[0].is_signer && !made.accounts[2].is_signer);
    }

    #[test]
    fn a_liquidation_price_is_the_last_mark_below_maintenance() {
        let terms = Terms {
            point_value: 10_000_000,
            initial_per_lot: 80_000_000,
            maintenance_per_lot: 40_000_000,
            penalty_per_lot: 5_000_000,
            min_close_share: 200,
            min_left: 100,
        };
        for lots in [2_000i64, -2_000, 500, -1] {
            let position = Position {
                lots,
                entry: 20_000_000,
                margin: rules::requirement(terms.initial_per_lot, lots).unwrap(),
                funding_entry: 0,
            };
            let at = liquidation_price(&position, 0, &terms).expect("a price");
            let away = if lots > 0 { 1 } else { -1 };
            assert!(
                rules::liquidatable(&position, at, 0, &terms).unwrap(),
                "{lots}"
            );
            assert!(
                !rules::liquidatable(&position, at + away, 0, &terms).unwrap(),
                "{lots}"
            );
            // a long is lost below its entry and a short above
            assert_eq!(at < position.entry, lots > 0, "{lots}");
            // funding owed since entry brings it nearer
            let owed = liquidation_price(&position, 1_000_000 * lots.signum(), &terms).unwrap();
            assert_eq!(owed > at, lots > 0, "{lots}");
        }
        // a position with so much margin that no mark loses it has none
        let padded = Position {
            lots: 1,
            entry: 0,
            margin: i64::MAX / 4,
            funding_entry: 0,
        };
        assert_eq!(liquidation_price(&padded, 0, &terms), None);
        // and one below maintenance at every mark has none either
        let empty = Position {
            lots: 1_000,
            entry: 0,
            margin: -(i64::MAX / 4),
            funding_entry: 0,
        };
        assert_eq!(liquidation_price(&empty, 0, &terms), None);
    }

    #[test]
    fn a_refusal_by_the_chain_is_put_in_words() {
        let rpc = r#"{"InstructionError":[1,{"Custom":527}]}"#;
        assert!(reason_of(rpc).contains("limit"));
        let svm = "InstructionError(0, Custom(514))";
        assert!(reason_of(svm).contains("pool"));
        assert!(reason_of("InstructionError(1, Custom(1))").contains("test USDC"));
        assert_eq!(
            reason_of("BlockhashNotFound"),
            "The chain refused the transaction."
        );
        assert_eq!(
            reason_of("InstructionError(0, Custom(599))"),
            "The chain refused the transaction."
        );
        // a maker's own guards on its book
        assert!(reason_of("InstructionError(0, Custom(590))").contains("only trades that reduce"));
        assert!(reason_of("InstructionError(0, Custom(591))").contains("past the most"));
        assert!(reason_of("InstructionError(0, Custom(592))").contains("loss limit"));
    }

    /// The page's tests check a prepared message from its bytes (`site/test`). This is the
    /// same message made here, as `prepare` makes one: what both must agree on.
    #[test]
    fn the_message_the_pages_tests_read_is_the_one_made_here() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let (relayer, visitor, maker, mint) = (key(1), key(2), key(3), key(4));
        let program = Program { id: key(9) };
        let token_program = known("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
        let tokens = token_account(&visitor, &mint, &token_program);
        let request = json!({"kind": "trade", "market": "dallas_tavg", "tenor": "1W",
                             "side": "buy", "lots": 2_000, "limit": 20_130_860});
        let message = Message::new_with_blockhash(
            &[
                lamports_transfer(&relayer, &visitor, 1_670_400),
                program.trade(
                    &visitor,
                    &tokens,
                    &maker,
                    (7, 7),
                    &token_program,
                    Side::Buy,
                    2_000,
                    Some(20_130_860),
                    None,
                ),
            ],
            Some(&relayer),
            &solana_hash::Hash::new_from_array([5; 32]),
        );
        let made = json!({
            "relayer": relayer.to_string(),
            "me": visitor.to_string(),
            "program": program.id.to_string(),
            "request": request,
            "message": base64::engine::general_purpose::STANDARD.encode(message.serialize()),
        });
        let kept: Value = serde_json::from_str(include_str!(
            "../../../site/test/fixtures/perps-prepared.json"
        ))
        .expect("the fixture is JSON");
        assert_eq!(
            kept, made,
            "site/test/fixtures/perps-prepared.json should hold:\n{made:#}"
        );
    }

    #[test]
    fn limits_count_only_what_is_inside_their_window() {
        let mut times = VecDeque::new();
        for at in [0u64, 10, 20] {
            assert!(Relayer::within(&mut times, at, 60, 3));
            times.push_back(at);
        }
        assert!(!Relayer::within(&mut times, 59, 60, 3));
        // the first has left the window a minute after it
        assert!(Relayer::within(&mut times, 60, 60, 3));
        assert_eq!(times.len(), 2);
        assert!(!Relayer::within(&mut times, 60, 60, 2));
    }
}
