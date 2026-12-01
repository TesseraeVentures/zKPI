//! The ledger: what the perps program has traded and earned, read from the chain and written as
//! JSON files. It signs nothing and holds no key.
//!
//! **What it reads.** The program logs every trade, liquidation and roll. The ledger reads the
//! transactions that name the insurance fund or the treasury, which every instruction that
//! moves a fee or a penalty does, and keeps one record of each event ([`events`]). The
//! platform's and the house's own transactions name neither, so the thousands of them a day
//! are never read. Funding is logged with the platform's terms, so it is looked for only in
//! the markets that have a position open, in the transactions that name that market's terms.
//!
//! **What it keeps.** The records, one line of JSON each, in a file it only adds to, and a
//! small file of where it has read to. So the chain's history is read once. The figures are
//! made again from the records on every pass ([`report`]), so a change to the fee schedule or
//! to the partners changes what is computed for the whole history.
//!
//! **What it asks of the RPC.** A pass first asks which transaction last named the program:
//! one small request. While the answer is the one it has read to, it asks nothing else.

pub mod events;
pub mod report;
pub mod schedule;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use maker_run::files::write_public;
use serde_json::{json, Value};

use crate::chain::Chain;
use crate::client::{token_balance, Id, Program, Snapshot};
use crate::numbers::Prices;
use crate::registry::Registry;
use crate::rpc::Rpc;
use crate::Res;
use events::{events_in, truncated, Detail, Event, TokenChange, What};
use report::{books, holder_words, in_order, Books, Holder, Inputs, OnChain};
use schedule::{nearest, warnings, Partners, Schedule};

/// How far back of where it has read to the ledger lists again, in slots: about a minute. A
/// chain does not always list a transaction the moment it lands.
pub const WINDOW_SLOTS: u64 = 150;

/// How often a risk vault's size is read when nothing else calls for a reading of the chain,
/// in seconds. Its value moves with the marks, which no transaction the ledger lists names.
pub const VAULT_EVERY: i64 = 3_600;

/// A chain the ledger can read a transaction's detail from.
pub trait History {
    fn chain(&mut self) -> &mut dyn Chain;

    /// A transaction with its time, its logs and its token balances, once the chain holds it.
    fn detail(&mut self, signature: &str) -> Res<Option<Detail>>;
}

/// The token balances the RPC gives for one side of a transaction, by the account's place in
/// the transaction's list of accounts.
fn balances(list: &Value) -> BTreeMap<usize, i64> {
    let mut out = BTreeMap::new();
    for item in list.as_array().map_or(&[][..], Vec::as_slice) {
        let amount = item["uiTokenAmount"]["amount"]
            .as_str()
            .and_then(|text| text.parse::<i64>().ok());
        if let (Some(index), Some(amount)) = (item["accountIndex"].as_u64(), amount) {
            out.insert(index as usize, amount);
        }
    }
    out
}

/// A transaction as the RPC's `getTransaction` gives it.
pub fn detail_of(signature: &str, found: &Value) -> Res<Option<Detail>> {
    if found.is_null() {
        return Ok(None);
    }
    let meta = &found["meta"];
    let slot = found["slot"].as_u64().ok_or("a transaction with no slot")?;
    // the accounts as the balances count them: the message's own, then those it loaded
    let mut keys: Vec<&str> = Vec::new();
    for list in [
        &found["transaction"]["message"]["accountKeys"],
        &meta["loadedAddresses"]["writable"],
        &meta["loadedAddresses"]["readonly"],
    ] {
        keys.extend(
            list.as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter_map(Value::as_str),
        );
    }
    let (before, after) = (
        balances(&meta["preTokenBalances"]),
        balances(&meta["postTokenBalances"]),
    );
    let mut tokens = Vec::new();
    let places: BTreeSet<usize> = before.keys().chain(after.keys()).copied().collect();
    for place in places {
        let Some(account) = keys
            .get(place)
            .and_then(|text| crate::cli::address(text).ok())
        else {
            continue;
        };
        tokens.push(TokenChange {
            account,
            before: before.get(&place).copied().unwrap_or(0),
            after: after.get(&place).copied().unwrap_or(0),
        });
    }
    Ok(Some(Detail {
        signature: signature.to_string(),
        slot,
        time: found["blockTime"].as_i64(),
        error: (!meta["err"].is_null()).then(|| meta["err"].to_string()),
        logs: meta["logMessages"]
            .as_array()
            .map(|lines| {
                lines
                    .iter()
                    .filter_map(|line| line.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        tokens,
    }))
}

impl History for Rpc {
    fn chain(&mut self) -> &mut dyn Chain {
        self
    }

    fn detail(&mut self, signature: &str) -> Res<Option<Detail>> {
        let found = self.call(
            "getTransaction",
            json!([signature, {"encoding": "json", "commitment": "confirmed",
                               "maxSupportedTransactionVersion": 0}]),
        )?;
        detail_of(signature, &found)
    }
}

/// A market whose funding the ledger follows, because a position is open in it: its funding
/// is accounted for up to this index and issue day, and the chain is looked at from this slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watch {
    pub slot: u64,
    pub index: i64,
    pub day: u64,
    /// Whether the chain has been looked at a second time since the market was first
    /// followed. A chain does not always list a transaction the moment it lands, and a roll
    /// that landed just before the first look would otherwise be missed for good.
    pub settled: bool,
}

/// Where the ledger has read to, and what it last read of the chain beside its records.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cursor {
    /// The transaction that last named the program when the ledger last read the chain.
    pub newest: Option<String>,
    /// The newest slot it has listed to.
    pub slot: u64,
    /// The transactions it has dealt with in the last [`WINDOW_SLOTS`], with their slots.
    pub recent: Vec<(String, u64)>,
    pub watched: BTreeMap<Id, Watch>,
    /// Each market's point value, and what one daily move of one lot is worth in it.
    pub point_values: BTreeMap<Id, i64>,
    pub moves: BTreeMap<Id, i64>,
    pub treasury: Option<i64>,
    pub insurance: Option<i64>,
    pub fund: Option<(i64, i64, i64)>,
    pub compared: Option<(bool, Vec<String>)>,
    /// Transactions whose logs the chain cut short, the last twenty: what they did may be
    /// missing from the records.
    pub cut: Vec<String>,
    /// Each maker's risk vault as last read, and when, in seconds since 1970.
    pub risk_vaults: Vec<Value>,
    pub risk_vaults_read: Option<i64>,
}

fn id_text(id: Id) -> String {
    format!("{}:{}", id.0, id.1)
}

fn id_of(text: &str) -> Res<Id> {
    let wrong = || format!("`{text}` is not a market and its days");
    let (market, days) = text.split_once(':').ok_or_else(wrong)?;
    Ok((
        market.parse().map_err(|_| wrong())?,
        days.parse().map_err(|_| wrong())?,
    ))
}

impl Cursor {
    pub fn to_json(&self) -> Value {
        let by_id = |map: &BTreeMap<Id, i64>| -> Value {
            Value::Object(
                map.iter()
                    .map(|(id, value)| (id_text(*id), json!(value)))
                    .collect(),
            )
        };
        json!({
            "newest": self.newest,
            "slot": self.slot,
            "recent": self.recent,
            "watched": Value::Object(self.watched.iter().map(|(id, watch)| (
                id_text(*id),
                json!({"slot": watch.slot, "index": watch.index, "day": watch.day,
                       "settled": watch.settled}),
            )).collect()),
            "point_values": by_id(&self.point_values),
            "moves": by_id(&self.moves),
            "treasury": self.treasury,
            "insurance": self.insurance,
            "fund": self.fund.map(|(target, share, above)| json!([target, share, above])),
            "compared": self.compared.as_ref().map(|(agree, list)| json!({"agree": agree, "differences": list})),
            "cut": self.cut,
            "risk_vaults": self.risk_vaults,
            "risk_vaults_read": self.risk_vaults_read,
        })
    }

    pub fn from_json(value: &Value) -> Res<Self> {
        let by_id = |name: &str| -> Res<BTreeMap<Id, i64>> {
            let mut out = BTreeMap::new();
            for (key, number) in value[name].as_object().into_iter().flatten() {
                out.insert(
                    id_of(key)?,
                    number
                        .as_i64()
                        .ok_or(format!("`{name}` holds something that is not a number"))?,
                );
            }
            Ok(out)
        };
        let mut watched = BTreeMap::new();
        for (key, watch) in value["watched"].as_object().into_iter().flatten() {
            let field = |name: &str| watch[name].as_i64().ok_or("a watched market is not whole");
            watched.insert(
                id_of(key)?,
                Watch {
                    slot: field("slot")? as u64,
                    index: field("index")?,
                    day: field("day")? as u64,
                    settled: watch["settled"].as_bool().unwrap_or(true),
                },
            );
        }
        let mut recent = Vec::new();
        for pair in value["recent"].as_array().into_iter().flatten() {
            if let (Some(signature), Some(slot)) = (pair[0].as_str(), pair[1].as_u64()) {
                recent.push((signature.to_string(), slot));
            }
        }
        let fund = value["fund"].as_array().and_then(|three| {
            Some((
                three.first()?.as_i64()?,
                three.get(1)?.as_i64()?,
                three.get(2)?.as_i64()?,
            ))
        });
        let compared = value["compared"]["agree"].as_bool().map(|agree| {
            (
                agree,
                value["compared"]["differences"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|line| line.as_str().map(str::to_string))
                    .collect(),
            )
        });
        Ok(Cursor {
            newest: value["newest"].as_str().map(str::to_string),
            slot: value["slot"].as_u64().unwrap_or(0),
            recent,
            watched,
            point_values: by_id("point_values")?,
            moves: by_id("moves")?,
            treasury: value["treasury"].as_i64(),
            insurance: value["insurance"].as_i64(),
            fund,
            compared,
            cut: value["cut"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|line| line.as_str().map(str::to_string))
                .collect(),
            risk_vaults: value["risk_vaults"].as_array().cloned().unwrap_or_default(),
            risk_vaults_read: value["risk_vaults_read"].as_i64(),
        })
    }
}

/// The ledger's own files: its records, which it only adds to, and where it has read to.
#[derive(Debug)]
pub struct Store {
    folder: PathBuf,
    pub events: Vec<Event>,
    keys: BTreeSet<(String, u32)>,
    signatures: BTreeSet<String>,
    pub cursor: Cursor,
}

impl Store {
    fn records(folder: &Path) -> PathBuf {
        folder.join("records.jsonl")
    }
    fn cursor_file(folder: &Path) -> PathBuf {
        folder.join("cursor.json")
    }

    /// The store in `folder`, or an empty one where the folder holds nothing yet. A last line
    /// that was cut short when the ledger stopped is dropped: its transaction is read again.
    pub fn open(folder: &Path) -> Res<Self> {
        let failed = |path: &Path, error: String| format!("{}: {error}", path.display());
        std::fs::create_dir_all(folder).map_err(|error| failed(folder, error.to_string()))?;
        let mut store = Store {
            folder: folder.to_path_buf(),
            events: Vec::new(),
            keys: BTreeSet::new(),
            signatures: BTreeSet::new(),
            cursor: Cursor::default(),
        };
        let records = Self::records(folder);
        match std::fs::read_to_string(&records) {
            Ok(text) => {
                let whole = text.rfind('\n').map_or(0, |at| at + 1);
                if whole < text.len() {
                    std::fs::write(&records, &text[..whole])
                        .map_err(|error| failed(&records, error.to_string()))?;
                }
                for (at, line) in text[..whole].lines().enumerate() {
                    let value: Value = serde_json::from_str(line)
                        .map_err(|error| failed(&records, format!("line {}: {error}", at + 1)))?;
                    let event = Event::from_json(&value)
                        .map_err(|error| failed(&records, format!("line {}: {error}", at + 1)))?;
                    store.keep(event);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(failed(&records, error.to_string())),
        }
        in_order(&mut store.events);
        let cursor = Self::cursor_file(folder);
        match std::fs::read(&cursor) {
            Ok(bytes) => {
                let value: Value = serde_json::from_slice(&bytes)
                    .map_err(|error| failed(&cursor, error.to_string()))?;
                store.cursor = Cursor::from_json(&value).map_err(|error| failed(&cursor, error))?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(failed(&cursor, error.to_string())),
        }
        Ok(store)
    }

    fn keep(&mut self, event: Event) -> bool {
        if !self.keys.insert(event.key()) {
            return false;
        }
        self.signatures.insert(event.signature.clone());
        self.events.push(event);
        true
    }

    /// Whether a record of this transaction is kept.
    pub fn has(&self, signature: &str) -> bool {
        self.signatures.contains(signature)
    }

    /// Add records and then say where the ledger has read to, in that order: a ledger that
    /// stops between the two reads the same transactions again and keeps each record once.
    pub fn save(&mut self, new: Vec<Event>, cursor: Cursor) -> Res<usize> {
        let path = Self::records(&self.folder);
        let failed = |error: std::io::Error| format!("{}: {error}", path.display());
        let mut lines = String::new();
        let mut kept = 0;
        for event in new {
            let line = event.to_json().to_string();
            if self.keep(event) {
                lines.push_str(&line);
                lines.push('\n');
                kept += 1;
            }
        }
        if kept > 0 {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(failed)?;
            file.write_all(lines.as_bytes()).map_err(failed)?;
            file.sync_data().map_err(failed)?;
            in_order(&mut self.events);
        }
        self.cursor = cursor;
        write_public(
            &Self::cursor_file(&self.folder),
            self.cursor.to_json().to_string().as_bytes(),
        )?;
        Ok(kept)
    }
}

/// The files a ledger reads and the folders it writes.
#[derive(Debug, Clone)]
pub struct Files {
    /// Its own records and where it has read to.
    pub state: PathBuf,
    /// Where the reports go: `public/` for anyone, `partners/` for each partner.
    pub out: PathBuf,
    pub schedule: PathBuf,
    pub partners: Option<PathBuf>,
    /// The platform's registry, for each market's name.
    pub registry: Option<PathBuf>,
    /// The price file, for each market's daily move.
    pub prices: Option<PathBuf>,
}

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Did {
    /// Whether a transaction had named the program since the last pass, so the chain was read.
    pub read: bool,
    /// Transactions read whole.
    pub transactions: usize,
    /// Records kept, the rolls' funding among them.
    pub records: usize,
    pub funding: usize,
    /// What the operator should know: a schedule and a partners file that disagree, logs cut
    /// short, positions that differ from the chain's.
    pub warnings: Vec<String>,
}

impl Did {
    pub fn line(&self) -> String {
        format!(
            "read {} transaction(s), kept {} record(s), {} of them funding",
            self.transactions, self.records, self.funding
        )
    }
}

pub struct Ledger {
    pub program: Program,
    pub network: String,
    pub files: Files,
    pub store: Store,
}

/// One pass's reading of transactions: each is asked for once.
struct Reader<'a> {
    chain: &'a mut dyn History,
    program: Program,
    seen: BTreeMap<String, Vec<Event>>,
    asked: usize,
    cut: Vec<String>,
    now: i64,
}

impl Reader<'_> {
    /// The records of a transaction. One the chain lists and does not yet hold stops the
    /// pass, which is then made again: nothing of it has been saved.
    fn records(&mut self, signature: &str) -> Res<&Vec<Event>> {
        if !self.seen.contains_key(signature) {
            let detail = self.chain.detail(signature)?.ok_or(format!(
                "the chain lists {signature} and does not hold it yet"
            ))?;
            self.asked += 1;
            if detail.error.is_none() && truncated(&detail.logs) {
                self.cut.push(format!(
                    "the logs of {signature} were cut short: some of what it did may be missing"
                ));
            }
            let time = detail.time.unwrap_or(self.now);
            let events = events_in(&detail, &self.program.id, &self.program.treasury(), time);
            self.seen.insert(signature.to_string(), events);
        }
        Ok(&self.seen[signature])
    }

    /// The funding a transaction added to one market's index, if it added any.
    fn funding(&mut self, signature: &str, id: Id) -> Res<Option<Event>> {
        Ok(self
            .records(signature)?
            .iter()
            .find(|event| event.id == Some(id) && matches!(event.what, What::Funding { .. }))
            .cloned())
    }
}

impl Ledger {
    pub fn open(program: Program, network: &str, files: Files) -> Res<Self> {
        let store = Store::open(&files.state)?;
        Ok(Ledger {
            program,
            network: network.to_string(),
            files,
            store,
        })
    }

    fn schedule(&self) -> Res<Schedule> {
        Schedule::load(&self.files.schedule)
    }

    fn partners(&self) -> Res<Partners> {
        match &self.files.partners {
            Some(path) => Partners::load(path),
            None => Ok(Partners::default()),
        }
    }

    fn registry(&self) -> Res<Registry> {
        match &self.files.registry {
            Some(path) => Registry::load(path),
            None => Ok(Registry::default()),
        }
    }

    /// What one daily move of one lot is worth in each market the price file has: its move
    /// for margins at the market's point value. With no price file or no registry there is
    /// none, and what was last read is kept.
    fn moves(&self, point_values: &BTreeMap<Id, i64>) -> Res<BTreeMap<Id, i64>> {
        let (Some(prices), Some(_)) = (&self.files.prices, &self.files.registry) else {
            return Ok(BTreeMap::new());
        };
        let bytes = match std::fs::read(prices) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new())
            }
            Err(error) => return Err(format!("{}: {error}", prices.display())),
        };
        let prices = Prices::parse(&bytes)?;
        let registry = self.registry()?;
        let mut out = BTreeMap::new();
        for row in &prices.rows {
            let Some(id) = registry.id(&row.key) else {
                continue;
            };
            if let Some(point_value) = point_values.get(&id) {
                out.insert(
                    id,
                    nearest(row.margin_move as i128 * *point_value as i128, 1_000_000),
                );
            }
        }
        Ok(out)
    }

    /// One pass: read what is new on the chain, if anything is, and write the reports.
    pub fn pass(&mut self, chain: &mut dyn History, now: i64) -> Res<Did> {
        let schedule = self.schedule()?;
        let partners = self.partners()?;
        let mut did = Did::default();
        let newest = chain.chain().newest(&self.program.id)?;
        if newest.is_some() && newest != self.store.cursor.newest {
            did = self.read(chain, &schedule, &partners, newest, now)?;
        }
        did.warnings.extend(self.store.cursor.cut.iter().cloned());
        did.warnings.extend(warnings(&schedule, &partners, now));
        if let Some((false, _)) = &self.store.cursor.compared {
            did.warnings.push(
                "the positions the records leave open are not the ones the program holds: see \
                 `history.differences` in summary.json"
                    .into(),
            );
        }
        self.write(&schedule, &partners, &did.warnings, now)?;
        Ok(did)
    }

    /// Read the chain: the transactions that moved a fee or a penalty, then the funding of the
    /// markets with a position open. Nothing is saved until all of it has been read.
    fn read(
        &mut self,
        chain: &mut dyn History,
        schedule: &Schedule,
        partners: &Partners,
        newest: Option<String>,
        now: i64,
    ) -> Res<Did> {
        let program = self.program;
        let mut cursor = self.store.cursor.clone();
        let from = cursor.slot.saturating_sub(WINDOW_SLOTS);
        let mut listed: Vec<(String, u64)> = Vec::new();
        for address in [program.insurance(), program.treasury()] {
            for found in chain.chain().mentions(&address, from)? {
                if !listed.contains(&found) {
                    listed.push(found);
                }
            }
        }
        listed.sort_by_key(|(_, slot)| *slot);
        let mut reader = Reader {
            chain,
            program,
            seen: BTreeMap::new(),
            asked: 0,
            cut: Vec::new(),
            now,
        };
        let mut new: Vec<Event> = Vec::new();
        for (signature, slot) in &listed {
            cursor.slot = cursor.slot.max(*slot);
            let dealt_with = self.store.has(signature)
                || cursor.recent.iter().any(|(have, _)| have == signature);
            if dealt_with {
                continue;
            }
            // funding is read with the market it belongs to, below
            new.extend(
                reader
                    .records(signature)?
                    .iter()
                    .filter(|event| !matches!(event.what, What::Funding { .. }))
                    .cloned(),
            );
            cursor.recent.push((signature.clone(), *slot));
        }
        let keep_from = cursor.slot.saturating_sub(WINDOW_SLOTS);
        cursor.recent.retain(|(_, slot)| *slot >= keep_from);

        let mut funding = 0;
        // a vault's value moves with the marks: once an hour it is read whatever else happened
        let vaults_due = !cursor.risk_vaults.is_empty()
            && cursor
                .risk_vaults_read
                .is_none_or(|then| now - then >= VAULT_EVERY);
        if !new.is_empty() || !cursor.watched.is_empty() || vaults_due {
            let snapshot = Snapshot::whole(reader.chain.chain(), &program)?;
            for terms in &snapshot.terms {
                cursor
                    .point_values
                    .insert((terms.market, terms.days), terms.point_value);
            }
            cursor.moves.extend(self.moves(&cursor.point_values)?);
            for event in new.iter_mut() {
                event.move_value = event.id.and_then(|id| cursor.moves.get(&id).copied());
            }
            for (address, held) in [
                (program.treasury(), &mut cursor.treasury),
                (program.insurance(), &mut cursor.insurance),
            ] {
                if let Some(account) = reader.chain.chain().account(&address)? {
                    *held = Some(token_balance(&account.data)?);
                }
            }
            if let Some(config) = &snapshot.config {
                cursor.fund = Some((
                    config.fund_target,
                    config.fund_share,
                    config.fund_share_above,
                ));
            }
            cursor.risk_vaults = Vec::new();
            for vault in &snapshot.vaults {
                let maker = solana_address::Address::new_from_array(vault.maker);
                let pool = match reader.chain.chain().account(&program.pool(&maker))? {
                    Some(account) => token_balance(&account.data)?,
                    None => 0,
                };
                cursor
                    .risk_vaults
                    .push(risk_vault_json(&snapshot, &maker, pool));
            }
            cursor.risk_vaults_read = Some(now);

            // the markets whose funding matters: those with a position open when the ledger
            // last looked, and those that have traded since
            let mut first_new: BTreeMap<Id, u64> = BTreeMap::new();
            for event in &new {
                if let Some(id) = event.id {
                    let slot = first_new.entry(id).or_insert(event.slot);
                    *slot = (*slot).min(event.slot);
                }
            }
            let attention: BTreeSet<Id> = cursor
                .watched
                .keys()
                .chain(first_new.keys())
                .copied()
                .collect();
            let mut found: Vec<Event> = Vec::new();
            for id in &attention {
                let Some(terms) = snapshot.terms_of(*id) else {
                    continue;
                };
                let watched = cursor.watched.get(id).copied();
                let mut watch = watched.unwrap_or(Watch {
                    slot: first_new.get(id).copied().unwrap_or(cursor.slot),
                    index: terms.funding_index,
                    day: terms.funding_day,
                    settled: false,
                });
                if !watch.settled || terms.funding_day > watch.day {
                    let rolls = self.rolls(&mut reader, *id, &mut watch, terms)?;
                    found.extend(rolls);
                    // the second look at a market is the one that settles it
                    watch.settled = watched.is_some();
                }
                cursor.watched.insert(*id, watch);
            }
            funding = found.len();
            for event in found.iter_mut() {
                event.move_value = event.id.and_then(|id| cursor.moves.get(&id).copied());
            }
            new.extend(found);

            // what the records leave open, with the new ones among them
            let mut all: Vec<Event> = self.store.events.clone();
            all.extend(new.iter().cloned());
            in_order(&mut all);
            let after = books(&Inputs {
                events: &all,
                schedule,
                partners,
                point_values: &cursor.point_values,
                moves: &cursor.moves,
                now,
            });
            let open = after.open_lots();
            cursor.watched.retain(|id, _| open.contains_key(id));
            cursor.compared = Some(compare(&after, &snapshot));
        }
        cursor.newest = newest;
        let transactions = reader.asked;
        cursor.cut.extend(reader.cut);
        cursor.cut.dedup();
        let over = cursor.cut.len().saturating_sub(20);
        cursor.cut.drain(..over);
        let records = self.store.save(new, cursor)?;
        Ok(Did {
            read: true,
            transactions,
            records,
            funding,
            warnings: Vec::new(),
        })
    }

    /// The funding one market's index was given since the ledger last looked, as records with
    /// what each roll added. `watch` is moved on to the last of them.
    ///
    /// The program logs the index after a roll and not what the roll added, so each record
    /// needs the index before it. That is the index of the roll before, which is the one the
    /// watch holds when the roll's day is past the watch's. A roll that is not (it landed
    /// between a market's first trade and the ledger's first look at it) has the index before
    /// it looked up on the chain.
    fn rolls(
        &self,
        reader: &mut Reader,
        id: Id,
        watch: &mut Watch,
        terms: &whether_perps_collateral::state::TermsAccount,
    ) -> Res<Vec<Event>> {
        let address = self.program.terms(id);
        let listed = reader.chain.chain().mentions(&address, watch.slot)?;
        let mut out: Vec<Event> = Vec::new();
        // The usual case: one roll since the last look, in the transaction that last published
        // the market's terms. That is one transaction read.
        if watch.settled && terms.funding_day == watch.day + 1 {
            for (signature, slot) in &listed {
                if *slot != terms.terms_slot {
                    continue;
                }
                if let Some(mut event) = reader.funding(signature, id)? {
                    let kept = self.store.keys.contains(&event.key());
                    if let What::Funding { index, day, delta } = &mut event.what {
                        if *day == terms.funding_day && !kept {
                            *delta = *index - watch.index;
                            *watch = Watch {
                                slot: *slot,
                                index: *index,
                                day: *day,
                                settled: true,
                            };
                            return Ok(vec![event]);
                        }
                    }
                }
            }
        }
        // Otherwise every transaction that named the market's terms since, the oldest first.
        let mut before: Option<Vec<(String, u64)>> = None;
        for (signature, slot) in &listed {
            let Some(mut event) = reader.funding(signature, id)? else {
                watch.slot = watch.slot.max(*slot);
                continue;
            };
            let kept = self.store.keys.contains(&event.key());
            if let What::Funding { index, day, delta } = &mut event.what {
                if *day > watch.day {
                    *delta = *index - watch.index;
                    watch.index = *index;
                    watch.day = *day;
                } else if !kept {
                    // the index before this roll, from the roll before it on the chain
                    if before.is_none() {
                        before = Some(reader.chain.chain().mentions(&address, 0)?);
                    }
                    let earlier = before.as_deref().unwrap_or(&[]);
                    let mut prior = 0;
                    for (other, other_slot) in earlier.iter().rev() {
                        if other_slot >= slot {
                            continue;
                        }
                        if let Some(Event {
                            what: What::Funding { index: earlier, .. },
                            ..
                        }) = reader.funding(other, id)?
                        {
                            prior = earlier;
                            break;
                        }
                    }
                    *delta = *index - prior;
                }
            }
            watch.slot = watch.slot.max(*slot);
            if !kept {
                out.push(event);
            }
        }
        Ok(out)
    }

    /// Make the figures from the records and write them: `public/summary.json`,
    /// `public/markets.json`, and each partner's files under `partners/`.
    pub fn write(
        &self,
        schedule: &Schedule,
        partners: &Partners,
        warned: &[String],
        now: i64,
    ) -> Res<()> {
        let cursor = &self.store.cursor;
        // what a daily move is worth now, where the price file can be read now
        let mut moves = cursor.moves.clone();
        moves.extend(self.moves(&cursor.point_values)?);
        let inputs = Inputs {
            events: &self.store.events,
            schedule,
            partners,
            point_values: &cursor.point_values,
            moves: &moves,
            now,
        };
        let made = books(&inputs);
        let chain = OnChain {
            network: self.network.clone(),
            program: self.program.id.to_string(),
            treasury: cursor.treasury,
            insurance: cursor.insurance,
            fund: cursor.fund,
            slot: cursor.slot,
            compared: cursor.compared.clone(),
            warnings: warned.to_vec(),
            risk_vaults: Value::Array(cursor.risk_vaults.clone()),
            risk_vaults_as_of: cursor.risk_vaults_read,
        };
        let public = self.files.out.join("public");
        let pretty = |value: &Value| -> Res<Vec<u8>> {
            serde_json::to_vec_pretty(value).map_err(|error| error.to_string())
        };
        write_public(
            &public.join("summary.json"),
            &pretty(&report::summary(&made, &inputs, &chain))?,
        )?;
        write_public(
            &public.join("markets.json"),
            &pretty(&report::markets(&made, &inputs, &self.registry()?))?,
        )?;
        let folder = self.files.out.join("partners");
        std::fs::create_dir_all(&folder)
            .map_err(|error| format!("{}: {error}", folder.display()))?;
        for (path, statement) in report::partner_files(&made, &inputs) {
            write_public(&folder.join(path), &pretty(&statement)?)?;
        }
        Ok(())
    }
}

/// One maker's risk vault as the summary shows it: its shares, its pool, and the pool's value
/// at the marks with funding not yet settled, which is what a share is worth.
pub fn risk_vault_json(snapshot: &Snapshot, maker: &solana_address::Address, pool: i64) -> Value {
    let Some((vault, worth)) = crate::vault::worth(snapshot, maker, pool) else {
        return json!({"maker": maker.to_string(), "counted": false, "pool": pool});
    };
    let tiers: Vec<Value> = vault.tiers[..usize::from(vault.count).min(vault.tiers.len())]
        .iter()
        .map(|tier| {
            json!({
                "cap": tier.cap,
                "depositor_share_of_gain": tier.share as f64 / 1_000.0,
                "lockup_seconds": tier.lockup,
                "held": tier.held,
                "waiting": tier.waiting,
            })
        })
        .collect();
    json!({
        "maker": maker.to_string(),
        "counted": true,
        "open": vault.open,
        "started": vault.started,
        "listed": vault.listed,
        "wait_seconds": vault.wait,
        "total_shares": vault.total_shares,
        "pool": pool,
        "value": worth.value,
        "per_share": worth.per_share(),
        "tiers": tiers,
    })
}

/// Whether the positions the records leave open are the ones the program holds, and what
/// differs, the first ten. A trade that landed between the ledger's two readings shows here
/// until the next pass has read it.
pub fn compare(made: &Books, snapshot: &Snapshot) -> (bool, Vec<String>) {
    let mut differences = Vec::new();
    // each trader's position
    let mut on_chain: BTreeMap<(Id, [u8; 32], [u8; 32]), i64> = BTreeMap::new();
    for position in &snapshot.positions {
        if position.lots != 0 {
            on_chain.insert(
                (
                    (position.market, position.days),
                    position.trader,
                    position.maker,
                ),
                position.lots,
            );
        }
    }
    let mut recorded: BTreeMap<(Id, [u8; 32], [u8; 32]), i64> = BTreeMap::new();
    for (id, positions) in &made.positions {
        for ((holder, maker), lots) in positions {
            if let Holder::Trader(trader) = holder {
                recorded.insert((*id, *trader, *maker), *lots);
            }
        }
    }
    let keys: BTreeSet<_> = on_chain.keys().chain(recorded.keys()).copied().collect();
    for key in keys {
        let (chain_lots, record_lots) = (
            on_chain.get(&key).copied().unwrap_or(0),
            recorded.get(&key).copied().unwrap_or(0),
        );
        if chain_lots != record_lots {
            differences.push(format!(
                "market {}, {} days, {}: the program holds {} thousandths of a lot and the \
                 records leave {}",
                key.0 .0,
                key.0 .1,
                holder_words(&Holder::Trader(key.1)),
                chain_lots,
                record_lots
            ));
        }
    }
    // each market's open interest, which has the ring's members in it too
    let mut chain_open: BTreeMap<Id, (i64, i64)> = BTreeMap::new();
    for (_, market) in &snapshot.markets {
        let open = chain_open
            .entry((market.market, market.days))
            .or_insert((0, 0));
        open.0 += market.state.open_long;
        open.1 += market.state.open_short;
    }
    let ids: BTreeSet<Id> = chain_open
        .iter()
        .filter(|(_, open)| **open != (0, 0))
        .map(|(id, _)| *id)
        .chain(made.open_lots().keys().copied())
        .collect();
    for id in ids {
        let chain = chain_open.get(&id).copied().unwrap_or((0, 0));
        let record = made
            .markets
            .get(&id)
            .map_or((0, 0), |book| (book.open_long, book.open_short));
        if chain != record {
            differences.push(format!(
                "market {}, {} days: the program holds {} long and {} short and the records \
                 leave {} and {}",
                id.0, id.1, chain.0, chain.1, record.0, record.1
            ));
        }
    }
    let agree = differences.is_empty();
    differences.truncate(10);
    (agree, differences)
}

#[cfg(test)]
mod tests {
    use super::*;
    use solana_address::Address;

    fn key(byte: u8) -> Address {
        Address::new_from_array([byte; 32])
    }

    #[test]
    fn a_transaction_is_read_from_the_rpcs_answer() {
        let (payer, treasury, loaded) = (key(3), key(4), key(5));
        let found = json!({
            "slot": 77, "blockTime": 1_795_262_400,
            "transaction": {"message": {"accountKeys": [payer.to_string(), treasury.to_string()]}},
            "meta": {
                "err": null,
                "logMessages": ["Program log: hello"],
                "loadedAddresses": {"writable": [loaded.to_string()], "readonly": []},
                "preTokenBalances": [
                    {"accountIndex": 1, "uiTokenAmount": {"amount": "1000"}},
                ],
                "postTokenBalances": [
                    {"accountIndex": 1, "uiTokenAmount": {"amount": "1320"}},
                    {"accountIndex": 2, "uiTokenAmount": {"amount": "5"}},
                ],
            },
        });
        let detail = detail_of("sig", &found).unwrap().unwrap();
        assert_eq!((detail.slot, detail.time), (77, Some(1_795_262_400)));
        assert_eq!(detail.error, None);
        assert_eq!(detail.logs, vec!["Program log: hello".to_string()]);
        assert_eq!(
            detail.tokens,
            vec![
                TokenChange {
                    account: treasury,
                    before: 1_000,
                    after: 1_320
                },
                // an account the transaction made: it held nothing before
                TokenChange {
                    account: loaded,
                    before: 0,
                    after: 5
                },
            ]
        );
        assert_eq!(detail_of("sig", &Value::Null), Ok(None));
        let failed = json!({"slot": 1, "meta": {"err": {"InstructionError": [0, "Custom"]}}});
        let detail = detail_of("sig", &failed).unwrap().unwrap();
        assert!(detail.error.is_some() && detail.time.is_none() && detail.tokens.is_empty());
        assert!(detail_of("sig", &json!({"meta": {}})).is_err());
    }

    #[test]
    fn where_it_has_read_to_comes_back_as_it_was_written() {
        let cursor = Cursor {
            newest: Some("abc".into()),
            slot: 900,
            recent: vec![("abc".into(), 899), ("def".into(), 900)],
            watched: BTreeMap::from([(
                (5, 7),
                Watch {
                    slot: 800,
                    index: -250_000,
                    day: 20_779,
                    settled: false,
                },
            )]),
            point_values: BTreeMap::from([((5, 7), 20_000_000)]),
            moves: BTreeMap::from([((5, 7), 10_000_000)]),
            treasury: Some(320_000),
            insurance: None,
            fund: Some((1_000_000_000, 100, 0)),
            compared: Some((false, vec!["one".into()])),
            cut: vec!["the logs of x were cut short".into()],
            risk_vaults: vec![json!({"maker": "abc", "total_shares": 5})],
            risk_vaults_read: Some(1_000),
        };
        assert_eq!(Cursor::from_json(&cursor.to_json()), Ok(cursor));
        assert_eq!(Cursor::from_json(&json!({})), Ok(Cursor::default()));
        assert!(Cursor::from_json(&json!({"moves": {"five": 1}})).is_err());
    }

    fn fill(signature: &str, slot: u64, lots: i64) -> Event {
        Event {
            signature: signature.into(),
            slot,
            time: 1_000 + slot as i64,
            n: 0,
            id: Some((5, 7)),
            move_value: Some(10_000_000),
            what: What::Fill {
                maker: key(4),
                trader: Some(key(6)),
                lots,
                price: 20_000_000,
                fee: 400_000,
                to_treasury: Some(320_000),
                closes: false,
            },
        }
    }

    #[test]
    fn records_are_kept_once_and_a_line_cut_short_is_dropped() {
        let folder =
            std::env::temp_dir().join(format!("perps-ledger-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let mut store = Store::open(&folder).unwrap();
        assert!(store.events.is_empty());
        let cursor = Cursor {
            slot: 12,
            ..Cursor::default()
        };
        // the later one first: they are kept in the order they happened
        assert_eq!(
            store.save(
                vec![fill("b", 12, -500), fill("a", 11, 2_000)],
                cursor.clone()
            ),
            Ok(2)
        );
        // the same again is kept once
        assert_eq!(
            store.save(vec![fill("a", 11, 2_000)], cursor.clone()),
            Ok(0)
        );
        assert!(store.has("a") && !store.has("c"));
        let again = Store::open(&folder).unwrap();
        assert_eq!(again.events, store.events);
        assert_eq!(again.events[0].signature, "a");
        assert_eq!(again.cursor, cursor);
        // a ledger that stopped half way through a line
        let records = Store::records(&folder);
        let mut text = std::fs::read_to_string(&records).unwrap();
        text.push_str("{\"sig\":\"c\",\"slo");
        std::fs::write(&records, &text).unwrap();
        let mended = Store::open(&folder).unwrap();
        assert_eq!(mended.events.len(), 2);
        assert!(std::fs::read_to_string(&records).unwrap().ends_with("}\n"));
        // and a whole line that is not a record is an error, not a silence
        std::fs::write(&records, "{\"kind\":\"fill\"}\n").unwrap();
        assert!(Store::open(&folder).unwrap_err().contains("line 1"));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
