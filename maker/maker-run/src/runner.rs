//! The run loop: one thread that turns the outside world into events, logs
//! each one, feeds it to the maker, and logs and carries out what it decides.
//!
//! The adapters hold no logic. The timer reads the clock, the inbox reads what
//! the pricing step wrote, the chain is the stub in [`crate::chain`], the demo
//! adapter takes simulated trades over HTTP, and the executor carries actions
//! to the stubbed chain. Everything that decides anything is in the machines,
//! and they see only the log.
//!
//! With a link ([`crate::link`]) the chain is a real one. The executor leaves
//! each update and pause in an outbox for a separate process that holds the
//! house's key, the chain's slots, answers and fills come back through that
//! process's log, and the stub is kept only as a picture of the chain for the
//! page. The demo adapter is then closed: trades reach the chain another way.
//!
//! Log first: an incoming event is written before the maker sees it, and an
//! action is written before it is carried out. On start the whole log is
//! replayed to rebuild the state, and what the replay decides is compared with
//! what the log holds.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::PathBuf;

use maker_log::decimal::{Lots, Price, format_wide};
use maker_log::serde_json::{Map, Value, json};
use maker_log::{Action, Body, Event, LogWriter, Machine, body, log_files, read_log, sha256_hex};
use maker_reconcile::{Maker, Settings, check_replay};
use maker_state::{DAY_NS, Key};
use whether_program_core::{self as core, Order, RATIO_ONE, Side};

use crate::chain::{ChainResult, PaperChain, slot_at, takes_bundles};
use crate::files::{DiskFiles, write_public};
use crate::http::{Request, Response, Server, serve_file};
use crate::inbox::{Inbox, RELAYED};
use crate::link::{CHAIN_RELAYED, Link, Outbox, Outgoing};

const SECOND_NS: u64 = 1_000_000_000;
/// The page's copy of the venue is written when something changed, at most
/// this often, and at least every [`REFRESH_NS`].
const WRITE_GAP_NS: u64 = SECOND_NS;
const REFRESH_NS: u64 = 15 * SECOND_NS;
const RECENT: usize = 60;

#[derive(Debug, Clone)]
pub struct Config {
    /// The maker's own folder: its log, one file a day, and the inbox cursor.
    pub dir: PathBuf,
    /// The pricing step's log folder. Price files are read from under it.
    pub inbox: PathBuf,
    /// Where `venue.json` and `maker.json` are written for the page.
    pub public: Option<PathBuf>,
    /// The page's folder, to serve it straight from here with no web server.
    pub site: Option<PathBuf>,
    pub listen: Option<SocketAddr>,
    /// Mixed into each trader's id. Never logged and never shown.
    pub salt: String,
    pub settings: Settings,
    /// The most one trader may hold in a market and tenor, either way, in
    /// thousandths of a lot.
    pub max_position: i64,
    /// The largest single order, in thousandths of a lot.
    pub max_order: i64,
    /// A `chain.slot` event is logged this often.
    pub slot_every_secs: u64,
    /// Refuse to start if the log holds an action a replay of it does not decide.
    pub strict: bool,
    /// A real chain behind a link, in place of the stub.
    pub link: Option<Link>,
}

impl Config {
    pub fn new(dir: PathBuf, inbox: PathBuf) -> Self {
        Config {
            dir,
            inbox,
            public: None,
            site: None,
            listen: None,
            salt: String::new(),
            settings: Settings::default(),
            max_position: 20_000,
            max_order: 25_000,
            slot_every_secs: 5,
            strict: true,
            link: None,
        }
    }
}

/// What the replay at start found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplaySummary {
    pub files: usize,
    pub events: usize,
    pub actions: usize,
    /// Actions the replay decided that the log does not hold.
    pub unlogged: usize,
    /// Actions in the log that the replay did not decide.
    pub unexpected: usize,
    pub state_digest: String,
}

/// Days since 1970 to a calendar date (Howard Hinnant's civil-from-days).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// The UTC date of a time, `2026-11-10`.
pub fn date_of(ns: u64) -> String {
    let (year, month, day) = civil((ns / DAY_NS) as i64);
    format!("{year:04}-{month:02}-{day:02}")
}

/// A time as `2026-11-10T08:40:00Z`.
pub fn iso(ns: u64) -> String {
    let seconds = ns % DAY_NS / SECOND_NS;
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        date_of(ns),
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// The opaque id a trader is known by: the first 16 hex characters of SHA-256
/// over the secret salt and what the client sent. No wallet address is ever
/// asked for, and what the client sent is never logged.
pub fn trader_id(salt: &str, client: &str) -> String {
    sha256_hex(format!("{salt}:{client}").as_bytes())[..16].to_string()
}

fn valid_client(client: &str) -> bool {
    (16..=64).contains(&client.len())
        && client
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Cash, in millionths of a unit times thousandths of a lot, as unit-lots.
fn unit_lots(value: i128) -> String {
    format_wide(value, 9)
}

pub struct Runner {
    pub config: Config,
    pub maker: Maker<DiskFiles>,
    pub chain: PaperChain,
    writer: LogWriter,
    file_day: u64,
    inbox: Inbox,
    /// With a link: the link's log, and where the executor leaves its work.
    chain_inbox: Option<Inbox>,
    outbox: Option<Outbox>,
    pub link_error: Option<String>,
    server: Option<Server>,
    last_ts: u64,
    last_tick: u64,
    last_slot: u64,
    last_inbox: u64,
    pub replay: ReplaySummary,
    pub started: u64,
    recent: VecDeque<Value>,
    dirty: bool,
    last_write: u64,
    pub inbox_error: Option<String>,
    pub trades: u64,
    pub refused: u64,
    pub hedges_noted: u64,
}

impl Runner {
    /// Open the maker's folder, replay its log, rebuild the stubbed chain from
    /// it and get ready to continue the log.
    pub fn open(config: Config, now: u64) -> Result<Self, String> {
        std::fs::create_dir_all(&config.dir)
            .map_err(|error| format!("{}: {error}", config.dir.display()))?;
        let files = DiskFiles {
            root: config.inbox.clone(),
        };
        let mut maker = Maker::new(config.settings.clone(), files);
        let mut replay = ReplaySummary::default();
        let mut last_day = 0;
        for path in log_files(&config.dir).map_err(|e| e.to_string())? {
            let events = read_log(&path).map_err(|e| e.to_string())?;
            let verdict = check_replay(&events, &mut maker).map_err(|e| e.to_string())?;
            replay.files += 1;
            replay.events += verdict.events;
            replay.actions += events.iter().filter(|event| event.is_action()).count();
            replay.unlogged += verdict.unlogged.len();
            replay.unexpected += verdict.unexpected.len();
            if config.strict
                && let Some((seq, action)) = verdict.unexpected.first()
            {
                return Err(format!(
                    "{}: the log holds {} after event {seq}, and a replay does not decide it. The \
                     log, the price files or the settings are not those of the run that wrote \
                     it. Nothing was started.",
                    path.display(),
                    action.kind
                ));
            }
            if let Some(last) = events.last() {
                last_day = last.ts / DAY_NS;
            }
        }
        replay.state_digest = maker.state.digest();
        let chain = PaperChain::restore(&maker.state)?;
        let last_ts = maker.state.ts.max(now);
        let file_day = (last_ts / DAY_NS).max(last_day);
        let writer = Self::writer(&config, file_day)?;
        let last_ts = last_ts.max(writer.last_ts());
        let inbox = Inbox::open(&config.inbox, &config.dir.join("inbox.cursor"))?;
        let (chain_inbox, outbox) = match &config.link {
            Some(link) => (
                Some(Inbox::open(&link.inbox, &config.dir.join("chain.cursor"))?),
                Some(Outbox::open(
                    &link.outbox,
                    &config.dir.join("outbox.counter"),
                )?),
            ),
            None => (None, None),
        };
        let server = config.listen.map(Server::bind).transpose()?;
        Ok(Runner {
            config,
            maker,
            chain,
            writer,
            file_day,
            inbox,
            chain_inbox,
            outbox,
            link_error: None,
            server,
            last_ts,
            last_tick: 0,
            last_slot: 0,
            last_inbox: 0,
            replay,
            started: last_ts,
            recent: VecDeque::new(),
            dirty: true,
            last_write: 0,
            inbox_error: None,
            trades: 0,
            refused: 0,
            hedges_noted: 0,
        })
    }

    fn writer(config: &Config, day: u64) -> Result<LogWriter, String> {
        let path = config.dir.join(format!("{}.jsonl", date_of(day * DAY_NS)));
        LogWriter::open(&path, true).map_err(|error| error.to_string())
    }

    /// The address the HTTP adapter listens on, if it does.
    pub fn address(&self) -> Option<SocketAddr> {
        self.server
            .as_ref()
            .and_then(|server| server.address().ok())
    }

    /// Time as the log may take it: never before the last event.
    fn clock(&mut self, now: u64) -> u64 {
        self.last_ts = self.last_ts.max(now);
        self.last_ts
    }

    /// Log an incoming event, feed it to the maker, then log, feed back and
    /// carry out each action it decides.
    fn emit(&mut self, now: u64, kind: &str, source: &str, body: Body) -> Result<Event, String> {
        let ts = self.clock(now);
        if ts / DAY_NS > self.file_day {
            self.file_day = ts / DAY_NS;
            self.writer = Self::writer(&self.config, self.file_day)?;
        }
        let event = self
            .writer
            .append(ts, kind, source, body)
            .map_err(|e| e.to_string())?;
        self.note(&event);
        for action in self.maker.update(&event) {
            let logged = self
                .writer
                .append(ts, &action.kind, "maker", action.body.clone())
                .map_err(|e| e.to_string())?;
            self.note(&logged);
            self.maker.update(&logged);
            self.carry_out(ts, &action);
        }
        Ok(event)
    }

    fn note(&mut self, event: &Event) {
        if matches!(event.kind.as_str(), "clock.tick" | "chain.slot") {
            return;
        }
        self.dirty = true;
        if self.recent.len() == RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(
            json!({"seq": event.seq, "ts": iso(event.ts), "type": event.kind,
                                     "source": event.source, "body": event.body}),
        );
    }

    /// The executor: an action already in the log, carried to the chain.
    fn carry_out(&mut self, now: u64, action: &Action) {
        let market = || {
            action
                .body
                .get("market")
                .and_then(Value::as_str)
                .unwrap_or("")
        };
        match action.kind.as_str() {
            "action.publish_update" => {
                let pending = self
                    .maker
                    .pending_entries()
                    .map(|(seq, entries)| (seq, entries.clone()));
                if let (Some((sequence, entries)), Some(file)) =
                    (pending, self.maker.state.price_file.clone())
                {
                    if self.outbox.is_some() {
                        self.leave(Outgoing::Update { sequence, entries });
                    } else {
                        self.chain.publish_update(now, sequence, &entries, &file);
                    }
                }
            }
            "action.pause_market" | "action.resume_market" => {
                let paused = action.kind == "action.pause_market";
                let market = market().to_string();
                // The maker treats its own pause as in force, so the picture of the
                // chain shows it at once, with a link as without.
                self.chain.set_paused(&market, paused);
                if self.outbox.is_some() {
                    self.leave(Outgoing::Pause { market, paused });
                }
            }
            // No listed venue is connected: a hedge is logged, counted, and goes nowhere.
            _ => self.hedges_noted += 1,
        }
    }

    /// Leave an action for the link. An outbox that cannot be written never
    /// stops the loop: the update stays pending, times out and is asked again.
    fn leave(&mut self, outgoing: Outgoing) {
        let Some(outbox) = self.outbox.as_mut() else {
            return;
        };
        match outbox.put(&outgoing) {
            Ok(_) => {
                if self.link_error.take().is_some() {
                    self.dirty = true;
                }
            }
            Err(error) => {
                eprintln!("the outbox cannot be written: {error}");
                self.link_error = Some(error);
                self.dirty = true;
            }
        }
    }

    /// The chain's slot at `now`: the stub's own count, or with a link the
    /// slot the log last timed, carried forward at the pace it has measured.
    pub fn slot(&self, now: u64) -> u64 {
        if self.config.link.is_some() {
            self.maker.state.slot_at(now)
        } else {
            slot_at(now)
        }
    }

    /// One turn of the loop at time `now` (nanoseconds since 1970).
    pub fn step(&mut self, now: u64) -> Result<(), String> {
        let now = self.clock(now);
        let second = now / SECOND_NS;
        if second > self.last_tick {
            self.last_tick = second;
            self.emit(now, "clock.tick", "timer", Body::new())?;
        }
        if self.config.link.is_some() {
            if second > self.last_slot {
                self.last_slot = second;
                self.read_chain(now)?;
            }
        } else if second >= self.last_slot + self.config.slot_every_secs {
            self.last_slot = second;
            let slot = slot_at(now);
            self.emit(
                now,
                "chain.slot",
                "chain",
                body! {"slot": slot, "bundles": takes_bundles(slot)},
            )?;
        }
        for result in self.chain.results() {
            match result {
                ChainResult::Landed { sequence, slot } => self.emit(
                    now,
                    "chain.update_landed",
                    "chain",
                    body! {"sequence": sequence, "slot": slot},
                )?,
                ChainResult::Failed {
                    sequence,
                    market,
                    reason,
                } => self.emit(
                    now,
                    "chain.update_failed",
                    "chain",
                    body! {"sequence": sequence, "market": market, "reason": reason},
                )?,
            };
        }
        if second > self.last_inbox {
            self.last_inbox = second;
            self.read_inbox(now)?;
        }
        if let Some(server) = self.server.take() {
            server.poll(32, &mut |request| self.handle(self.last_ts, &request));
            self.server = Some(server);
        }
        self.write_public(now);
        Ok(())
    }

    /// Relay what the link has written since the last look: the chain's
    /// slots, its answers to updates, and its fills. Then draw the picture of
    /// the chain again from the state, which is what the page is shown. A link
    /// that is down never stops the loop: updates stay pending and time out.
    fn read_chain(&mut self, now: u64) -> Result<(), String> {
        let Some(inbox) = self.chain_inbox.as_ref() else {
            return Ok(());
        };
        let unread = match inbox.unread() {
            Ok(unread) => unread,
            Err(error) => {
                if self.link_error.as_deref() != Some(error.as_str()) {
                    eprintln!("the link's log cannot be read: {error}");
                    self.dirty = true;
                }
                self.link_error = Some(error);
                return Ok(());
            }
        };
        let mut changed = false;
        for (event, place) in unread {
            if CHAIN_RELAYED.contains(&event.kind.as_str()) {
                changed |= event.kind != "chain.slot";
                self.emit(now, &event.kind, "chain", event.body)?;
            }
            if let Some(inbox) = self.chain_inbox.as_mut() {
                inbox.advance(place)?;
            }
        }
        if changed {
            match PaperChain::restore(&self.maker.state) {
                Ok(chain) => self.chain = chain,
                Err(error) => eprintln!("the picture of the chain was not redrawn: {error}"),
            }
        }
        Ok(())
    }

    /// Relay what the pricing step and the feed have written since the last
    /// look. A feed that is down, or an inbox that cannot be read, never stops
    /// the loop: the maker carries on with what it has.
    fn read_inbox(&mut self, now: u64) -> Result<(), String> {
        let unread = match self.inbox.unread() {
            Ok(unread) => unread,
            Err(error) => {
                if self.inbox_error.as_deref() != Some(error.as_str()) {
                    eprintln!("the inbox cannot be read: {error}");
                    self.dirty = true;
                }
                self.inbox_error = Some(error);
                return Ok(());
            }
        };
        if self.inbox_error.take().is_some() {
            self.dirty = true;
        }
        for (event, place) in unread {
            if RELAYED.contains(&event.kind.as_str()) {
                self.emit(now, &event.kind, &event.source, event.body)?;
            }
            self.inbox.advance(place)?;
        }
        Ok(())
    }

    fn write_public(&mut self, now: u64) {
        let Some(folder) = self.config.public.clone() else {
            return;
        };
        let since = now.saturating_sub(self.last_write);
        if !(self.dirty && since >= WRITE_GAP_NS || since >= REFRESH_NS) {
            return;
        }
        self.dirty = false;
        self.last_write = now;
        for (name, value) in [
            ("venue.json", self.venue(now)),
            ("maker.json", self.status(now)),
        ] {
            let mut bytes = maker_log::serde_json::to_vec(&value).expect("a JSON value serialises");
            bytes.push(b'\n');
            if let Err(error) = write_public(&folder.join(name), &bytes) {
                eprintln!("{name} was not written: {error}");
            }
        }
    }

    // ---------- the demo adapter: simulated trades

    fn order(&self, request: &Value, key: &Key, trader: &str) -> Result<Order, Response> {
        let bad = |message: &str| Response::error(400, "bad_request", message);
        let side = match request["side"].as_str() {
            Some("buy") => Side::Buy,
            Some("sell") => Side::Sell,
            _ => return Err(bad("`side` is buy or sell.")),
        };
        let lots = request["lots"]
            .as_str()
            .and_then(|text| Lots::parse(text).ok())
            .ok_or_else(|| {
                bad("`lots` is a decimal string with at most three places, such as \"1.000\".")
            })?
            .0;
        if lots <= 0 || lots > self.config.max_order {
            return Err(bad(&format!(
                "An order is more than zero and at most {} lots.",
                Lots(self.config.max_order)
            )));
        }
        let limit_price = match &request["limit_price"] {
            Value::Null => None,
            Value::String(text) => Some(
                Price::parse(text)
                    .map_err(|_| bad("`limit_price` is a decimal string with at most six places."))?
                    .0,
            ),
            _ => {
                return Err(bad(
                    "`limit_price` is a decimal string with at most six places.",
                ));
            }
        };
        let expected_sequence = match &request["expected_sequence"] {
            Value::Null => None,
            value => Some(
                value
                    .as_u64()
                    .ok_or_else(|| bad("`expected_sequence` is a whole number."))?,
            ),
        };
        Ok(Order {
            side,
            lots,
            limit_price,
            expected_sequence,
            position: self.maker.state.position(trader, key),
        })
    }

    fn refusal(&self, key: &Key, error: core::Error, now: u64) -> Response {
        let market = self.chain.markets.get(key);
        let paused = market.is_some_and(|m| m.paused);
        let stale = market.is_some_and(|m| m.widening(slot_at(now)).refuse_adding);
        match error {
            core::Error::Refused if paused => Response::error(
                409,
                "paused",
                "This market is paused. Only a trade that reduces the house's position fills.",
            ),
            core::Error::Refused if stale => Response::error(
                409,
                "stale",
                "The published price is too old to add exposure against. Only a trade that reduces the house's position fills.",
            ),
            core::Error::Refused => Response::error(
                409,
                "refused",
                "The house takes no more this way now: the slot cap or its inventory limit is reached. Try a smaller size, the other side, or again in a moment.",
            ),
            core::Error::LimitPrice => Response::error(
                409,
                "limit_price",
                "The price for this size is worse than your limit.",
            ),
            core::Error::WrongSequence => Response::error(
                409,
                "wrong_sequence",
                "The price update you named is not the one in force.",
            ),
            core::Error::NotPublished => Response::error(
                404,
                "unknown_market",
                "No price is published for this market and tenor.",
            ),
            core::Error::BadSize => {
                Response::error(400, "bad_request", "The size is out of range.")
            }
            other => Response::error(
                422,
                "rejected",
                &format!("The venue rejected the order: {other:?}."),
            ),
        }
    }

    fn key_of(&self, market: Option<&str>, tenor: Option<&str>) -> Result<Key, Response> {
        match (market, tenor) {
            (Some(market), Some(tenor)) if market.len() <= 64 && tenor.len() <= 8 => {
                Ok(Key::new(market, tenor))
            }
            _ => Err(Response::error(
                400,
                "bad_request",
                "`market` and `tenor` are needed.",
            )),
        }
    }

    /// A simulated trade: priced by the program's rules on the stubbed chain,
    /// logged as a `paper.fill` event, and only then answered.
    pub fn trade(&mut self, now: u64, request: &Value) -> Response {
        let now = self.clock(now);
        let Some(client) = request["client"]
            .as_str()
            .filter(|client| valid_client(client))
        else {
            return Response::error(
                400,
                "bad_request",
                "`client` is 16 to 64 letters, digits, - or _.",
            );
        };
        let trader = trader_id(&self.config.salt, client);
        let key = match self.key_of(request["market"].as_str(), request["tenor"].as_str()) {
            Ok(key) => key,
            Err(response) => return response,
        };
        let mut order = match self.order(request, &key, &trader) {
            Ok(order) => order,
            Err(response) => return response,
        };
        // one trader's position is capped, so one visitor cannot hold the whole house
        let asked = order.lots;
        let room = self.config.max_position - order.side.sign() * order.position;
        if room <= 0 {
            self.refused += 1;
            return Response::error(
                409,
                "position_limit",
                &format!(
                    "A paper position is at most {} lots either way in one market and tenor.",
                    Lots(self.config.max_position)
                ),
            );
        }
        order.lots = order.lots.min(room);
        let filled = match self.chain.trade(now, &key, &order) {
            Ok(filled) => filled,
            Err(error) => {
                self.refused += 1;
                return self.refusal(&key, error, now);
            }
        };
        let side = if order.side == Side::Buy {
            "buy"
        } else {
            "sell"
        };
        let logged = self.emit(
            now,
            "paper.fill",
            "demo",
            body! {"market": key.market.as_str(), "tenor": key.tenor.as_str(), "side": side,
            "lots": Lots(filled.lots).to_string(), "price": Price(filled.price).to_string(),
            "trader": trader.as_str(), "sequence": filled.sequence},
        );
        if let Err(error) = logged {
            // The fill is not in the log, so it did not happen: put the chain back
            // to what the log says and tell the trader.
            eprintln!("a fill could not be logged: {error}");
            if let Ok(chain) = PaperChain::restore(&self.maker.state) {
                self.chain = chain;
            }
            return Response::error(
                503,
                "unavailable",
                "The simulated venue could not record the trade, so it was not made.",
            );
        }
        self.trades += 1;
        debug_assert_eq!(
            self.chain.markets[&key].inventory,
            self.maker.state.inventory(&key)
        );
        Response::json(
            200,
            &json!({
                "simulated": true, "recorded": true,
                "market": key.market, "tenor": key.tenor, "side": side,
                "filled": Lots(filled.lots).to_string(),
                "refused": Lots(asked - filled.lots).to_string(),
                "price": Price(filled.price).to_string(),
                "sequence": filled.sequence,
                "widening": maker_log::decimal::format(filled.widening, 3),
                "trader": trader,
                "position": self.position_json(&trader, &key),
            }),
        )
    }

    /// The price a size would get now, with nothing changed and nothing logged.
    pub fn quote(&self, now: u64, query: &std::collections::BTreeMap<String, String>) -> Response {
        let get = |name: &str| query.get(name).map(String::as_str);
        let key = match self.key_of(get("market"), get("tenor")) {
            Ok(key) => key,
            Err(response) => return response,
        };
        let trader = get("client")
            .filter(|c| valid_client(c))
            .map(|c| trader_id(&self.config.salt, c));
        let request = json!({"side": get("side"), "lots": get("lots")});
        let order = match self.order(&request, &key, trader.as_deref().unwrap_or("")) {
            Ok(order) => order,
            Err(response) => return response,
        };
        match self.chain.quote(now, &key, &order) {
            Ok(filled) => Response::json(
                200,
                &json!({
                    "simulated": true, "market": key.market, "tenor": key.tenor,
                    "side": get("side"), "filled": Lots(filled.lots).to_string(),
                    "refused": Lots(filled.refused).to_string(),
                    "price": Price(filled.price).to_string(), "sequence": filled.sequence,
                    "widening": maker_log::decimal::format(filled.widening, 3),
                }),
            ),
            Err(error) => self.refusal(&key, error, now),
        }
    }

    fn position_json(&self, trader: &str, key: &Key) -> Value {
        let state = &self.maker.state;
        let Some(position) = state.positions.get(trader).and_then(|held| held.get(key)) else {
            return Value::Null;
        };
        let mark = state.mark(key);
        let trading = mark.map(|mark| position.cash + (position.lots as i128) * (mark.0 as i128));
        json!({
            "market": key.market, "tenor": key.tenor,
            "lots": Lots(position.lots).to_string(),
            "entry": position.entry.map(|price| price.to_string()),
            "mark": mark.map(|price| price.to_string()),
            "trading": trading.map(unit_lots),
            // what the trader has received: a long pays a positive roll
            "funding": unit_lots(-position.funding),
            "net": trading.map(|trading| unit_lots(trading - position.funding)),
            "fills": position.fills,
        })
    }

    /// One trader's paper positions, by the id the client keeps.
    pub fn account(&self, query: &std::collections::BTreeMap<String, String>) -> Response {
        let Some(client) = query.get("client").filter(|client| valid_client(client)) else {
            return Response::error(
                400,
                "bad_request",
                "`client` is 16 to 64 letters, digits, - or _.",
            );
        };
        let trader = trader_id(&self.config.salt, client);
        let positions: Vec<Value> = self
            .maker
            .state
            .positions
            .get(&trader)
            .map(|held| {
                held.keys()
                    .map(|key| self.position_json(&trader, key))
                    .collect()
            })
            .unwrap_or_default();
        Response::json(
            200,
            &json!({"simulated": true, "trader": trader, "positions": positions}),
        )
    }

    /// How an answer says what it is: simulated, or on a named network with
    /// test tokens.
    fn labelled(&self, mut value: Value) -> Value {
        if let (Some(link), Some(object)) = (&self.config.link, value.as_object_mut()) {
            object.remove("simulated");
            object.insert("network".into(), json!(link.network));
            object.insert("test_tokens".into(), json!(true));
        }
        value
    }

    /// Answer one HTTP request.
    pub fn handle(&mut self, now: u64, request: &Request) -> Response {
        let linked = self.config.link.is_some();
        match (request.method.as_str(), request.path.as_str()) {
            (_, "/api/trade" | "/api/quote" | "/api/account") if linked => Response::error(
                404,
                "not_here",
                "This venue's trades are on a chain and go through its ring service. \
                 Nothing is simulated here.",
            ),
            ("POST", "/api/trade") => {
                match maker_log::serde_json::from_slice::<Value>(&request.body) {
                    Ok(body) if body.is_object() => self.trade(now, &body),
                    _ => Response::error(400, "bad_request", "The body is a JSON object."),
                }
            }
            ("GET", "/api/quote") => self.quote(now, &request.query),
            ("GET", "/api/account") => self.account(&request.query),
            ("GET", "/api/health") => Response::json(
                200,
                &self.labelled(json!({
                    "ok": true, "simulated": true, "sequence": self.maker.state.sequence,
                    "events": self.maker.state.counts.values().sum::<u64>(),
                })),
            ),
            (_, path) if path.starts_with("/api/") => {
                Response::error(405, "not_allowed", "There is no such call.")
            }
            ("GET", "/data/venue.json") => Response::json(200, &self.venue(now)),
            ("GET", "/data/maker.json") => Response::json(200, &self.status(now)),
            ("GET", path) => {
                let data = path.strip_prefix("/data/");
                match (data, &self.config.public, &self.config.site) {
                    (Some(rest), Some(public), _) => serve_file(public, rest),
                    (None, _, Some(site)) => serve_file(site, path),
                    _ => Response::error(404, "not_found", "There is nothing at this address."),
                }
            }
            _ => Response::error(405, "not_allowed", "Only GET and POST are answered."),
        }
    }

    // ---------- what the page reads

    /// The venue as the page shows it: for every market and tenor what is
    /// published, the quote at the house's inventory, the price of 1 and 5
    /// lots each way, the house's position and the open interest.
    pub fn venue(&self, now: u64) -> Value {
        let state = &self.maker.state;
        let slot = self.slot(now);
        let mut markets = Map::new();
        for (key, market) in &self.chain.markets {
            let price = |side: Side, lots: i64| {
                let order = Order {
                    side,
                    lots,
                    limit_price: None,
                    expected_sequence: None,
                    position: 0,
                };
                market
                    .quote(slot, &order)
                    .ok()
                    .filter(|f| f.refused == 0)
                    .map(|f| Price(f.price).to_string())
            };
            let (bid, ask) = market.touch(slot).unwrap_or((None, None));
            let book = state.books.get(key);
            let row = state
                .price_file
                .as_ref()
                .and_then(|file| file.rows.get(key));
            let tenor = json!({
                "fair": Price(market.fair).to_string(),
                "internal": state.internal(key).map(|p| p.to_string()),
                "half_spread": maker_log::decimal::format(market.half_spread, 9),
                "slope": maker_log::decimal::format(market.slope, 9),
                "sequence": market.sequence,
                "widening": maker_log::decimal::format(market.widening(slot).ratio(), 3),
                "bid": bid.map(|p| Price(p).to_string()),
                "ask": ask.map(|p| Price(p).to_string()),
                "buy": {"1": price(Side::Buy, 1_000), "5": price(Side::Buy, 5_000)},
                "sell": {"1": price(Side::Sell, 1_000), "5": price(Side::Sell, 5_000)},
                "inventory": Lots(market.inventory).to_string(),
                "open_long": Lots(market.open_long).to_string(),
                "open_short": Lots(market.open_short).to_string(),
                "fills": book.map_or(0, |b| b.fills),
                "volume": Lots(book.map_or(0, |b| b.volume)).to_string(),
                "last_price": book.and_then(|b| b.last_price).map(|p| p.to_string()),
                "roll_per_day": row.map(|r| r.roll_per_day.to_string()),
                "days": row.map(|r| r.window_days),
            });
            let entry = markets.entry(key.market.clone()).or_insert_with(|| {
                json!({"paused": state.paused.get(&key.market).map(|p| p.reason.clone()), "tenors": {}})
            });
            entry["tenors"][key.tenor.as_str()] = tenor;
        }
        let quoting = state.price_file.as_ref().map(|file| &file.quoting);
        self.labelled(json!({
            "simulated": true,
            "ts": iso(now), "slot": slot, "sequence": state.sequence,
            "issue": state.price_file.as_ref().map(|file| file.issue.clone()),
            "pending": state.pending.as_ref().map(|p| p.sequence),
            "limits": {
                "max_inventory": quoting.map(|q| q.max_inventory),
                "slot_cap": quoting.map(|q| q.slot_cap),
                "max_position": Lots(self.config.max_position).to_string(),
                "max_order": Lots(self.config.max_order).to_string(),
            },
            "markets": markets,
        }))
    }

    /// The maker as the page shows it: what it has seen and decided, what is
    /// pending, what is paused, the house's book, and the replay check.
    pub fn status(&self, now: u64) -> Value {
        let state = &self.maker.state;
        let file = state.price_file.as_ref();
        let mut book = Vec::new();
        for (key, held) in &state.books {
            let unit = |value: Option<i128>| value.map(unit_lots);
            book.push(json!({
                "market": key.market, "tenor": key.tenor,
                "inventory": Lots(held.inventory).to_string(),
                "fills": held.fills, "volume": Lots(held.volume).to_string(),
                "profit": unit(state.house_pnl(key)),
                "profit_today": unit(state.house_day_pnl(key)),
                "funding": unit_lots(held.funding),
                "mark": state.mark(key).map(|p| p.to_string()),
            }));
        }
        let paused: Map<String, Value> = state
            .paused
            .iter()
            .map(|(market, p)| {
                (
                    market.clone(),
                    json!({"reason": p.reason, "since": iso(p.ts)}),
                )
            })
            .collect();
        let settings = &self.config.settings;
        self.labelled(json!({
            "simulated": true,
            "ts": iso(now), "started": iso(self.started),
            "log": {"file": self.writer.path().file_name().map(|n| n.to_string_lossy().into_owned()),
                    "next_seq": self.writer.next_seq(), "events": state.counts.values().sum::<u64>(),
                    "by_type": state.counts},
            "replay": {"files": self.replay.files, "events": self.replay.events,
                       "actions": self.replay.actions, "unlogged": self.replay.unlogged,
                       "unexpected": self.replay.unexpected,
                       "matched": self.replay.unlogged == 0 && self.replay.unexpected == 0,
                       "state_digest": self.replay.state_digest},
            "price_file": file.map(|f| json!({"issue": f.issue, "sha256": f.sha256, "seen": iso(f.ts),
                                               "age_secs": now.saturating_sub(f.ts) / SECOND_NS,
                                               "rows": f.rows.len()})),
            "price_file_error": state.price_file_error,
            "inbox_error": self.inbox_error,
            "link_error": self.link_error,
            "published": {"sequence": state.sequence,
                          "landed": (state.landed_ts > 0).then(|| iso(state.landed_ts)),
                          "markets": state.published.len(),
                          "from_current_file": file.is_some_and(|f| state.published_file_seq == Some(f.seq)),
                          "updates_landed": state.updates_landed, "updates_failed": state.updates_failed},
            "pending": state.pending.as_ref().map(|p| json!({"sequence": p.sequence, "asked": iso(p.asked_ts),
                                                              "attempts": p.attempts, "bundle": p.bundle})),
            "last_failure": state.last_failure.as_ref().map(|(ts, market, reason)| json!({"at": iso(*ts), "market": market, "reason": reason})),
            "paused": paused,
            "chain": {"slot": self.slot(now), "bundles": state.bundles, "slot_ms": state.slot_ns() / 1_000_000,
                      "stub": self.config.link.is_none()},
            "feed": {"runs": state.feed.runs, "hours": state.feed.hours.len(), "days": state.feed.days.len(),
                     "unpriced_since": state.feed.unpriced_since.map(iso)},
            "demo": {"trades": self.trades, "refused": self.refused, "traders": state.positions.len(),
                     "hedges_noted": self.hedges_noted},
            "book": book,
            "settings": {
                "publish_threshold": maker_log::decimal::format(settings.publish_threshold, 3),
                "publish_every_secs": settings.publish_every_secs,
                "pending_timeout_secs": settings.pending_timeout_secs,
                "max_failures": settings.max_failures,
                "pause_after_secs": settings.pause_after_secs,
                "loss_limit": settings.loss_limit.map(|l| Lots(l).to_string()),
                "release_minutes_utc": settings.schedule.release_minutes_utc,
                "release_window_secs": settings.schedule.release_window_secs,
                "stale_after_secs": settings.schedule.stale_after_secs,
                "release_peak": core::RELEASE_PEAK, "ratio_one": RATIO_ONE,
            },
            "bad_events": state.bad_events,
            "recent": self.recent,
        }))
    }
}
