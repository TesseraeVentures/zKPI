//! The stream: what the relayer has read of the chain, told over a WebSocket as it changes.
//!
//! Anyone connected may subscribe to markets and is told each one's mark and its two prices
//! when they change. A connection that has given an API key is also told what happens to that
//! key's own accounts: fills, changes of margin, liquidations, and what became of each order
//! sent with the key.
//!
//! **It asks the chain nothing more than one open page does.** While anyone is connected the
//! relayer keeps its reading of the chain as fresh as a polling page would: one small request
//! every few seconds for whether anything has named the program, and a whole reading only
//! when something has. Marks and prices are told from that reading. A key's events are read
//! from the logs of the transactions that changed its positions, which is one request to
//! list them for a position that changed and one for each transaction not already read.
//!
//! A client says, as JSON text:
//!
//! - `{"op": "subscribe", "markets": "all"}`, or `"markets": [{"market": "dallas_tavg",
//!   "tenor": "1W"}, {"market": "nyc_tavg"}]`: with no tenor, every tenor of the market;
//! - `{"op": "unsubscribe", "markets": ...}` in the same form;
//! - `{"op": "auth", "key": "wk_..."}`: the key goes in a message and never in the address,
//!   which a web server writes in its log;
//! - `{"op": "ping"}`.
//!
//! and is told `hello`, `subscribed`, `mark`, `authenticated`, `position`, `fill`, `margin`,
//! `liquidation`, `reduction`, `order`, `status`, `pong` and `error`, each with a `type`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{ErrorKind, Read, Write};

use maker_state::Key;
use serde_json::{json, Value};
use solana_address::Address;
use whether_perps_collateral::state::PositionAccount;
use whether_program_core::collateral::Position;

use super::{events_in, Relayer};
use crate::chain::{Chain, Landed};
use crate::client::Id;
use crate::ws;

/// The longest message a client may send.
const MESSAGE_MOST: usize = 4 * 1_024;
/// What may wait to be written to one connection. A client that reads slower than this fills
/// is dropped, so that it cannot make the relayer hold more.
const WAITING_MOST: usize = 2 * 1_024 * 1_024;
/// How many messages a connection may send in ten seconds.
const SAID_MOST: usize = 30;
/// A connection that has said nothing for this long is pinged, and one that has said nothing
/// for three times as long is dropped.
const QUIET_MS: u64 = 30_000;
/// How far before the last reading a position's transactions are listed from, in slots. A
/// reading's accounts are read a moment before its slot is.
const SLOT_SLACK: u64 = 8;
/// How many transactions are remembered as told.
const REPORTED_MOST: usize = 4_096;
/// The fields of a market's row that a `mark` message carries. The open interest that is
/// net long or short and the skew funding it makes are carried where the relayer's rows have
/// them, so a client reads funding from the stream as it would from `markets`.
const MARK_FIELDS: [&str; 9] = [
    "market",
    "tenor",
    "mark",
    "buy",
    "sell",
    "sequence",
    "paused",
    "net_open",
    "skew_per_day",
];

/// What a stream is carried on: a socket that does not block, or a test's stand-in.
pub trait Pipe: Read + Write {}
impl<T: Read + Write> Pipe for T {}

struct Conn {
    id: u64,
    pipe: Box<dyn Pipe>,
    reader: ws::Reader,
    waiting: Vec<u8>,
    /// Subscribed to every market.
    all: bool,
    /// The markets and tenors subscribed to. A tenor of `*` is every tenor of the market.
    markets: BTreeSet<(String, String)>,
    /// The partner or desk whose key this connection gave, and the key's hash.
    account: Option<String>,
    key: Option<String>,
    heard_ms: u64,
    pinged_ms: u64,
    said: VecDeque<u64>,
    done: bool,
}

impl Conn {
    fn wants(&self, key: &Key) -> bool {
        self.all
            || self
                .markets
                .contains(&(key.market.clone(), key.tenor.clone()))
            || self
                .markets
                .contains(&(key.market.clone(), "*".to_string()))
    }

    fn say(&mut self, value: &Value) {
        self.waiting.extend(ws::text(&value.to_string()));
    }

    fn close(&mut self, code: u16, why: &str) {
        let mut payload = code.to_be_bytes().to_vec();
        payload.extend(why.as_bytes().iter().take(100));
        self.waiting.extend(ws::frame(ws::CLOSE, &payload, None));
        self.done = true;
    }
}

/// Everyone connected to the stream.
pub struct Hub {
    conns: Vec<Conn>,
    next: u64,
    most: usize,
}

impl Hub {
    pub fn new(most: usize) -> Self {
        Hub {
            conns: Vec::new(),
            next: 1,
            most,
        }
    }

    pub fn len(&self) -> usize {
        self.conns.len()
    }

    pub fn is_empty(&self) -> bool {
        self.conns.is_empty()
    }

    /// Take a connection whose handshake is done. One more than the hub holds is told so and
    /// closed. Returns its number here.
    fn add(&mut self, pipe: Box<dyn Pipe>, now_ms: u64) -> u64 {
        let id = self.next;
        self.next += 1;
        let mut conn = Conn {
            id,
            pipe,
            reader: ws::Reader::new(true, MESSAGE_MOST),
            waiting: Vec::new(),
            all: false,
            markets: BTreeSet::new(),
            account: None,
            key: None,
            heard_ms: now_ms,
            pinged_ms: now_ms,
            said: VecDeque::new(),
            done: false,
        };
        if self.conns.len() >= self.most {
            conn.close(1013, "the stream is full: try again later");
        }
        self.conns.push(conn);
        id
    }

    /// Read what every connection has sent. Pings are answered and closes honoured here, and
    /// the text messages are returned with who sent each.
    fn read(&mut self, now_ms: u64) -> Vec<(u64, String)> {
        let mut heard = Vec::new();
        let mut chunk = [0u8; 2_048];
        for conn in self.conns.iter_mut().filter(|conn| !conn.done) {
            loop {
                match conn.pipe.read(&mut chunk) {
                    Ok(0) => {
                        conn.done = true;
                        break;
                    }
                    Ok(count) => {
                        conn.reader.push(&chunk[..count]);
                        conn.heard_ms = now_ms;
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(_) => {
                        conn.done = true;
                        break;
                    }
                }
            }
            while !conn.done {
                match conn.reader.message() {
                    Ok(None) => break,
                    Ok(Some(ws::Message::Text(text))) => {
                        while conn
                            .said
                            .front()
                            .is_some_and(|at| now_ms.saturating_sub(*at) >= 10_000)
                        {
                            conn.said.pop_front();
                        }
                        if conn.said.len() >= SAID_MOST {
                            conn.close(1008, "too many messages");
                        } else {
                            conn.said.push_back(now_ms);
                            heard.push((conn.id, text));
                        }
                    }
                    Ok(Some(ws::Message::Ping(payload))) => {
                        conn.waiting.extend(ws::frame(ws::PONG, &payload, None));
                    }
                    Ok(Some(ws::Message::Pong(_))) => {}
                    Ok(Some(ws::Message::Close)) => conn.close(1000, ""),
                    Err(why) => conn.close(1002, why),
                }
            }
            let quiet = now_ms.saturating_sub(conn.heard_ms);
            if quiet >= 3 * QUIET_MS {
                conn.done = true;
            } else if quiet >= QUIET_MS && now_ms.saturating_sub(conn.pinged_ms) >= QUIET_MS {
                conn.waiting.extend(ws::frame(ws::PING, b"", None));
                conn.pinged_ms = now_ms;
            }
        }
        heard
    }

    /// Write what is waiting for each connection, as much as it takes now, and let go of
    /// those that are done with.
    fn flush(&mut self) {
        for conn in &mut self.conns {
            while !conn.waiting.is_empty() {
                match conn.pipe.write(&conn.waiting) {
                    Ok(0) => {
                        conn.done = true;
                        conn.waiting.clear();
                    }
                    Ok(count) => {
                        conn.waiting.drain(..count);
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(_) => {
                        conn.done = true;
                        conn.waiting.clear();
                    }
                }
            }
            if conn.waiting.len() > WAITING_MOST {
                conn.done = true;
                conn.waiting.clear();
            }
            let _ = conn.pipe.flush();
        }
        // one that is done with keeps its place only until its last words are written
        self.conns
            .retain(|conn| !(conn.done && conn.waiting.is_empty()));
    }

    fn conn(&mut self, id: u64) -> Option<&mut Conn> {
        self.conns
            .iter_mut()
            .find(|conn| conn.id == id && !conn.done)
    }

    fn say(&mut self, id: u64, value: &Value) {
        if let Some(conn) = self.conn(id) {
            conn.say(value);
        }
    }

    fn say_all(&mut self, value: &Value) {
        for conn in self.conns.iter_mut().filter(|conn| !conn.done) {
            conn.say(value);
        }
    }

    /// Tell every connection that gave a key of `account`.
    pub(super) fn say_account(&mut self, account: &str, value: &Value) {
        for conn in self
            .conns
            .iter_mut()
            .filter(|conn| !conn.done && conn.account.as_deref() == Some(account))
        {
            conn.say(value);
        }
    }

    /// The partners and desks that have a connection with their key given.
    fn accounts(&self) -> BTreeSet<String> {
        self.conns
            .iter()
            .filter(|conn| !conn.done)
            .filter_map(|conn| conn.account.clone())
            .collect()
    }
}

/// What the stream has told so far, so that it tells only what changes.
/// Where a position is: its trader, its maker and its market and tenor.
type Place = ([u8; 32], [u8; 32], Id);

#[derive(Default)]
pub(super) struct Watch {
    /// The reading last told from: when it was read whole, and its slot.
    stamp: Option<(u64, u64)>,
    /// Each market's mark and prices as last told.
    marks: BTreeMap<Key, Value>,
    /// The traders whose positions are followed, with whose each is.
    traders: BTreeMap<[u8; 32], String>,
    /// Their positions as last told, by trader, maker and market.
    held: BTreeMap<Place, Position>,
    /// The slot of the reading `held` is from.
    slot: u64,
    /// The transactions whose events have been told, so that none is told twice.
    reported: BTreeSet<String>,
    reported_in_order: VecDeque<String>,
    /// Whether the chain could not be reached at the last try, and when that was.
    down: bool,
    tried: u64,
    /// The reading of the partners and keys that the connections' keys were last held to.
    book: u64,
}

fn error(code: &str, message: &str) -> Value {
    json!({"type": "error", "code": code, "message": message})
}

/// The markets a subscription names: `None` for all of them.
fn named(value: &Value) -> Result<Option<Vec<(String, String)>>, &'static str> {
    const FORM: &str =
        "`markets` is \"all\", or a list of {\"market\", \"tenor\"}. Without a tenor, all of them.";
    match value {
        Value::String(all) if all == "all" => Ok(None),
        Value::Array(list) if list.len() <= 2_048 => list
            .iter()
            .map(|entry| {
                let market = entry["market"].as_str().filter(|name| name.len() <= 96)?;
                let tenor = match &entry["tenor"] {
                    Value::Null => "*",
                    Value::String(tenor) if tenor.len() <= 16 => tenor.as_str(),
                    _ => return None,
                };
                Some((market.to_string(), tenor.to_string()))
            })
            .collect::<Option<Vec<_>>>()
            .map(Some)
            .ok_or(FORM),
        _ => Err(FORM),
    }
}

impl Relayer<'_> {
    /// Take a connection that has become a WebSocket.
    pub fn attach(&mut self, pipe: Box<dyn Pipe>, now_ms: u64) {
        let id = self.hub.add(pipe, now_ms);
        let hello = json!({
            "type": "hello",
            "network": self.settings.network,
            "slot": self.view.as_ref().map(|view| view.slot),
        });
        self.hub.say(id, &hello);
        self.hub.flush();
    }

    /// How many are connected to the stream.
    pub fn streaming(&self) -> usize {
        self.hub.len()
    }

    /// Whether the relayer has work of its own waiting: a transaction to send or to look for.
    pub fn busy(&self) -> bool {
        self.bulk.busy()
    }

    /// What the relayer does between requests: hears the stream's clients, sends the next
    /// transaction of a bulk request and looks for those sent, and tells the stream what has
    /// changed. `now_ms` is the time in milliseconds.
    pub fn tick(&mut self, chain: &mut dyn Chain, now_ms: u64) {
        let now = now_ms / 1_000;
        for (id, text) in self.hub.read(now_ms) {
            self.heard(now, id, &text);
        }
        self.send_queued(chain, now_ms);
        self.look(chain, now_ms);
        // the makers' record, where one is kept, grows whether or not anyone is looking: one
        // reading of the chain in ten minutes. Without one, no one connected means no request
        if self.makers_record.kept() {
            self.note_makers(chain, now);
        }
        if !self.hub.is_empty() {
            self.tell(chain, now);
        }
        self.hub.flush();
    }

    /// A market's row of `markets` as the stream tells it: its mark, its two prices and what
    /// moves funding. A field the row does not carry is left out, not sent as null, so the
    /// stream says what the relayer's own rows say and no more.
    pub(super) fn mark_of(row: &Value) -> Value {
        let mut mark = json!({"type": "mark"});
        for name in MARK_FIELDS {
            if let Some(value) = row.get(name) {
                mark[name] = value.clone();
            }
        }
        mark
    }

    /// One message from a client.
    fn heard(&mut self, now: u64, id: u64, text: &str) {
        let Ok(said) = serde_json::from_str::<Value>(text) else {
            self.hub
                .say(id, &error("message", "A message is one JSON object."));
            return;
        };
        match said["op"].as_str() {
            Some(op @ ("subscribe" | "unsubscribe")) => {
                let wanted = match named(&said["markets"]) {
                    Ok(wanted) => wanted,
                    Err(form) => {
                        self.hub.say(id, &error("markets", form));
                        return;
                    }
                };
                // Each market as the stream last told it, or as it stands if it has not been
                // told yet. What changes after that is told to everyone, this one too.
                let rows: Vec<(Key, Value)> = if op == "subscribe" {
                    self.rows()
                        .into_iter()
                        .map(|(key, row)| {
                            let told = self
                                .watch
                                .marks
                                .entry(key.clone())
                                .or_insert_with(|| Self::mark_of(&row))
                                .clone();
                            (key, told)
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let slot = self.view.as_ref().map(|view| view.slot);
                let Some(conn) = self.hub.conn(id) else {
                    return;
                };
                if op == "unsubscribe" {
                    match wanted {
                        None => {
                            conn.all = false;
                            conn.markets.clear();
                        }
                        Some(list) => {
                            for entry in list {
                                conn.markets.remove(&entry);
                            }
                        }
                    }
                    conn.say(&json!({"type": "unsubscribed", "all": conn.all,
                                     "markets": conn.markets.len()}));
                    return;
                }
                // what the subscription adds, to be told as it stands now
                let before = (conn.all, conn.markets.clone());
                match wanted {
                    None => conn.all = true,
                    Some(list) => conn.markets.extend(list),
                }
                conn.say(&json!({"type": "subscribed", "all": conn.all,
                                 "markets": conn.markets.len()}));
                let had = |key: &Key| {
                    before.0
                        || before.1.contains(&(key.market.clone(), key.tenor.clone()))
                        || before.1.contains(&(key.market.clone(), "*".to_string()))
                };
                for (key, told) in &rows {
                    if conn.wants(key) && !had(key) {
                        let mut mark = told.clone();
                        mark["slot"] = json!(slot);
                        conn.say(&mark);
                    }
                }
            }
            Some("auth") => {
                let caller = match said["key"].as_str() {
                    Some(key) => self.caller_of(now, key),
                    None => Err(super::refuse(400, "key", "`key` is missing.")),
                };
                match caller {
                    Ok(caller) => {
                        let account = &caller.account;
                        let known = account
                            .accounts
                            .iter()
                            .all(|trader| self.watch.traders.contains_key(&trader.to_bytes()));
                        let mut lines = vec![json!({
                            "type": "authenticated",
                            "id": account.id,
                            "kind": account.kind(),
                            "accounts": account.accounts.iter().map(Address::to_string)
                                .collect::<Vec<_>>(),
                        })];
                        // Accounts that are followed already are told as they stand. Those
                        // that are not are told at the next look at the chain, to everyone
                        // of this key's.
                        if known {
                            lines.extend(self.positions_now(&account.accounts));
                        }
                        if let Some(conn) = self.hub.conn(id) {
                            conn.account = Some(account.id.clone());
                            conn.key = Some(caller.key.clone());
                            for line in &lines {
                                conn.say(line);
                            }
                        }
                        // told from the next look on, whatever the last one saw
                        self.watch.stamp = None;
                    }
                    Err(refusal) => self.hub.say(id, &error(refusal.code, &refusal.message)),
                }
            }
            Some("ping") => self.hub.say(id, &json!({"type": "pong", "time": now})),
            _ => self.hub.say(
                id,
                &error(
                    "op",
                    "`op` is `subscribe`, `unsubscribe`, `auth` or `ping`.",
                ),
            ),
        }
    }

    /// The positions of these traders as last told, each as a `position` message.
    fn positions_now(&self, traders: &[Address]) -> Vec<Value> {
        let Some(view) = self.view.as_ref() else {
            return Vec::new();
        };
        traders
            .iter()
            .flat_map(|trader| {
                view.positions_of(trader)
                    .filter_map(|position| {
                        let shown = Self::position_json(view, position)?;
                        Some(json!({
                            "type": "position", "account": trader.to_string(),
                            "market": shown["market"], "tenor": shown["tenor"],
                            "position": shown, "slot": view.slot,
                        }))
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Tell the stream what has changed since it was last told. The reading of the chain is
    /// the one every request uses, kept as fresh as a page that asks every few seconds
    /// keeps it, and no fresher.
    fn tell(&mut self, chain: &mut dyn Chain, now: u64) {
        // a chain that cannot be reached is tried again as often as a reading is taken, and
        // not at every look
        self.drop_revoked(now);
        let wait = self.settings.fresh_secs.max(1);
        if self.watch.down && now.saturating_sub(self.watch.tried) < wait {
            return;
        }
        let stamp = match self.view(chain, now) {
            Ok(view) => (view.read_whole, view.slot),
            Err(_) => {
                self.watch.tried = now;
                if !self.watch.down {
                    self.watch.down = true;
                    self.hub
                        .say_all(&json!({"type": "status", "chain": "unreachable"}));
                }
                return;
            }
        };
        if std::mem::take(&mut self.watch.down) {
            self.hub.say_all(&json!({"type": "status", "chain": "ok"}));
        }
        if self.watch.stamp == Some(stamp) {
            return;
        }
        self.watch.stamp = Some(stamp);
        let slot = stamp.1;

        // each market's mark and its two prices, where any of them has changed
        for (key, row) in self.rows() {
            let mut mark = Self::mark_of(&row);
            if self.watch.marks.get(&key) == Some(&mark) {
                continue;
            }
            self.watch.marks.insert(key.clone(), mark.clone());
            mark["slot"] = json!(slot);
            for conn in self.hub.conns.iter_mut().filter(|conn| !conn.done) {
                if conn.wants(&key) {
                    conn.say(&mark);
                }
            }
        }
        self.tell_positions(chain, slot);
    }

    /// A connection whose key has been taken back since it gave it is told so and closed.
    /// The files are looked at once a second, so a key stops working on the stream within a
    /// second of the operator's command.
    fn drop_revoked(&mut self, now: u64) {
        let Some(book) = self.book.as_mut() else {
            return;
        };
        book.refresh(now);
        if std::mem::replace(&mut self.watch.book, book.readings()) == book.readings() {
            return;
        }
        for conn in self.hub.conns.iter_mut().filter(|conn| !conn.done) {
            if let (Some(account), Some(key)) = (&conn.account, &conn.key) {
                if !book.stands(key, account) {
                    conn.say(&error("key", "This API key no longer works."));
                    conn.account = None;
                    conn.key = None;
                    conn.close(1008, "the key no longer works");
                }
            }
        }
    }

    /// Tell each key's holder what has happened to its accounts' positions since the last
    /// reading: the events of each transaction that changed one, read from its logs, and then
    /// the position as it stands.
    fn tell_positions(&mut self, chain: &mut dyn Chain, slot: u64) {
        // whose positions are followed now: the accounts of every key that is connected
        let connected = self.hub.accounts();
        let mut traders: BTreeMap<[u8; 32], String> = BTreeMap::new();
        if let Some(book) = self.book.as_ref() {
            for id in &connected {
                if let Some(account) = book.account(id) {
                    for trader in &account.accounts {
                        traders.insert(trader.to_bytes(), id.clone());
                    }
                }
            }
        }
        self.watch
            .held
            .retain(|(trader, _, _), _| traders.contains_key(trader));
        let since = self.watch.slot.saturating_sub(SLOT_SLACK);
        let Some(view) = self.view.as_ref() else {
            return;
        };
        let now_held: BTreeMap<Place, &PositionAccount> = view
            .all
            .positions
            .iter()
            .filter(|position| traders.contains_key(&position.trader) && position.held().is_some())
            .map(|position| {
                (
                    (
                        position.trader,
                        position.maker,
                        (position.market, position.days),
                    ),
                    position,
                )
            })
            .collect();

        // what to say, gathered before anything is asked of the chain
        struct Change {
            owner: String,
            trader: Address,
            maker: Address,
            market: Id,
            named: Option<Key>,
            now: Option<Position>,
            shown: Value,
            fresh: bool,
        }
        let mut changes = Vec::new();
        let places: BTreeSet<Place> = now_held
            .keys()
            .chain(self.watch.held.keys())
            .copied()
            .collect();
        for place in places {
            let (before, now) = (
                self.watch.held.get(&place).copied(),
                now_held.get(&place).and_then(|position| position.held()),
            );
            if before == now {
                continue;
            }
            let trader = Address::new_from_array(place.0);
            let named = view.registry.key(place.2);
            let shown = now_held
                .get(&place)
                .and_then(|position| Self::position_json(view, position))
                .unwrap_or(Value::Null);
            changes.push(Change {
                owner: traders[&place.0].clone(),
                trader,
                maker: Address::new_from_array(place.1),
                market: place.2,
                named,
                now,
                shown,
                // a trader followed from this reading on: it is where they start
                fresh: !self.watch.traders.contains_key(&place.0),
            });
        }
        self.watch.traders = traders;

        let mut all_told = true;
        for change in changes {
            let place = (
                change.trader.to_bytes(),
                change.maker.to_bytes(),
                change.market,
            );
            let mut read_all = true;
            if let (false, Some(named)) = (change.fresh, &change.named) {
                let position = self
                    .program
                    .position(&change.trader, &change.maker, change.market);
                match chain.mentions(&position, since) {
                    Ok(listed) => {
                        for (signature, _) in listed {
                            if self.watch.reported.contains(&signature) {
                                continue;
                            }
                            match chain.transaction(&signature) {
                                Ok(Some(landed)) => self.report(
                                    &change.owner,
                                    &signature,
                                    &landed,
                                    (&change.trader, &change.maker),
                                    change.market,
                                    named,
                                ),
                                Ok(None) => read_all = false,
                                Err(error) => {
                                    eprintln!("perps-relayer: {error}");
                                    read_all = false;
                                }
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!("perps-relayer: {error}");
                        read_all = false;
                    }
                }
            }
            if !read_all {
                // Told at the next reading: the position is left as it was last told, and
                // its transactions are listed from as far back as they were this time.
                all_told = false;
                continue;
            }
            match change.now {
                Some(now) => self.watch.held.insert(place, now),
                None => self.watch.held.remove(&place),
            };
            let (market, tenor) = match &change.named {
                Some(named) => (json!(named.market), json!(named.tenor)),
                None => (Value::Null, Value::Null),
            };
            self.hub.say_account(
                &change.owner,
                &json!({"type": "position", "account": change.trader.to_string(),
                        "market": market, "tenor": tenor, "position": change.shown,
                        "slot": slot}),
            );
        }
        if all_told {
            self.watch.slot = slot;
        }
    }

    /// Tell a key's holder what one transaction did to one of its accounts in one market,
    /// from the transaction's own logs. A transaction is told once however it is come by.
    pub(super) fn report(
        &mut self,
        owner: &str,
        signature: &str,
        landed: &Landed,
        (trader, maker): (&Address, &Address),
        market: Id,
        named: &Key,
    ) {
        if !self.watch.reported.insert(signature.to_string()) {
            return;
        }
        self.watch
            .reported_in_order
            .push_back(signature.to_string());
        while self.watch.reported_in_order.len() > REPORTED_MOST {
            if let Some(oldest) = self.watch.reported_in_order.pop_front() {
                self.watch.reported.remove(&oldest);
            }
        }
        // one the chain refused changed nothing
        if landed.error.is_some() {
            return;
        }
        for event in events_in(&landed.logs, maker) {
            if event.trader != *trader || event.market.is_some_and(|logged| logged != market) {
                continue;
            }
            let mut line = event.what.to_json();
            line["account"] = json!(trader.to_string());
            line["market"] = json!(named.market);
            line["tenor"] = json!(named.tenor);
            line["signature"] = json!(signature);
            line["slot"] = json!(landed.slot);
            self.hub.say_account(owner, &line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_carries_what_its_row_has_and_nothing_it_does_not() {
        let row = json!({"market": "dallas_tavg", "tenor": "1W", "mark": 20_000_000,
                         "buy": 20_125_000, "sell": 19_875_000, "sequence": 4, "paused": false,
                         "net_open": -1_500, "skew_per_day": 12_000, "fee_per_lot": 1});
        let mark = Relayer::mark_of(&row);
        assert_eq!(mark["type"], "mark");
        assert_eq!(mark["net_open"], -1_500);
        assert_eq!(mark["skew_per_day"], 12_000);
        assert!(
            mark.get("fee_per_lot").is_none(),
            "terms are read from `markets`"
        );
        // a row of a relayer that has no skew yet gives a mark without it, and not a null
        let older = json!({"market": "dallas_tavg", "tenor": "1W", "mark": 20_000_000,
                           "buy": null, "sell": null, "sequence": 4, "paused": false});
        let mark = Relayer::mark_of(&older);
        assert!(mark.get("net_open").is_none() && mark.get("skew_per_day").is_none());
        assert!(
            mark["buy"].is_null(),
            "a price the row has as none stays none"
        );
    }
}
