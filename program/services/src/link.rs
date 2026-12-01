//! The house maker's link to the chain.
//!
//! The maker decides and holds no key. It leaves each update and each pause as a file in an
//! outbox (`maker_run::link`). This sends them, signed as the house, and writes what the chain
//! says into a log of its own in the event log's own types: `chain.slot`,
//! `chain.update_landed`, `chain.update_failed` and `chain.fill`. The maker relays that log
//! into its own, so a replay sees what a live run saw.
//!
//! **One update, many transactions.** The maker's update names every market and tenor it
//! quotes, under one sequence number. A transaction holds about a dozen entries. So the link
//! sends an update as a run of the program's `PublishUpdate`, each with the house's next
//! sequence on the chain, in order. The two sequences are different numbers, and the link
//! keeps which of the chain's belong to which of the maker's, so a fill is reported under the
//! maker's own.
//!
//! An update that lands whole is answered `chain.update_landed`. One that stops part way is
//! answered `chain.update_failed`, naming the first market it could not publish: the markets
//! before it carry the new prices, the rest the old ones, and the maker publishes again. That
//! is not the "all or none" of one transaction. Every price on the chain is still one the
//! house published, and one that is too old is refused by the program's own rule.
//!
//! **A fill is reported once.** The link reads the transactions that name the house's maker
//! account and keeps the signature of each one it has dealt with, for as many slots back as
//! a transaction can still turn up in. It does not count on the chain listing them in the
//! order they ran: within one slot a chain may list them in any. Before it writes a
//! transaction's events it notes the signature and where its log stood, so that a link that
//! stops between the two writes knows on its return how many of them it had written.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use base64::Engine;
use maker_log::decimal::{Lots, Price};
use maker_log::{body, Body, LogWriter};
use maker_run::chain::settings as fill_settings;
use maker_run::files::write_public;
use maker_run::link::{answered, waiting, Outgoing};
use maker_run::runner::iso;
use maker_state::Key;
use serde_json::{json, Value};
use solana_address::Address;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_fill::Quoting;
use whether_perps_collateral::instruction::MakerSettings;
use whether_perps_collateral::state::{Maker, MakerMarket, KIND_MARKET};
use whether_program_core::Entry;

use crate::chain::{pack, wire_len, Chain, Landed, PACKET_BYTES};
use crate::client::{accounts_of, Id, Program};
use crate::numbers::Prices;
use crate::registry::Registry;
use crate::Res;

/// The most runs of sequences the journal keeps: far more than any fill still to come names.
const KEPT_UPDATES: usize = 512;
/// The most entries one `PublishUpdate` may carry: its count is one byte.
const MOST_ENTRIES: usize = 255;
/// How many slots back the link looks for a transaction it has not dealt with: about a
/// minute, far longer than one takes to be confirmed.
pub const WINDOW_SLOTS: u64 = 150;

/// Where a link reads and writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// The maker's outbox.
    pub outbox: PathBuf,
    /// The link's own log folder, one file a day, which the maker reads.
    pub log: PathBuf,
    /// The link's journal.
    pub journal: PathBuf,
    /// The platform's registry of listed markets.
    pub registry: PathBuf,
    /// The price file, for the house's own fill settings.
    pub prices: PathBuf,
}

/// What a link must not forget between runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Journal {
    /// The transactions dealt with, each with its slot, as far back as the window reaches,
    /// and the latest slot any of them was in.
    pub done: Vec<(String, u64)>,
    pub done_slot: u64,
    /// A transaction whose fills were being written: its signature, the log file, and the
    /// `seq` the file's next event had before the first of them.
    pub doing: Option<(String, String, u64)>,
    /// For each update that landed in whole or in part: the chain's first and last sequence
    /// for it, and the maker's.
    pub updates: Vec<(u64, u64, u64)>,
    /// The last slot the log was told of.
    pub slot: u64,
}

impl Journal {
    pub fn to_json(&self) -> Value {
        json!({
            "done": self.done.iter().map(|(signature, slot)| json!([signature, slot])).collect::<Vec<_>>(),
            "done_slot": self.done_slot,
            "doing": self.doing.as_ref().map(|(signature, file, seq)| json!([signature, file, seq])),
            "updates": self.updates.iter().map(|(a, b, c)| json!([a, b, c])).collect::<Vec<_>>(),
            "slot": self.slot,
        })
    }

    pub fn from_json(value: &Value) -> Res<Self> {
        let damaged = || "the link's journal is damaged".to_string();
        let doing = match &value["doing"] {
            Value::Null => None,
            Value::Array(parts) if parts.len() == 3 => Some((
                parts[0].as_str().ok_or_else(damaged)?.to_string(),
                parts[1].as_str().ok_or_else(damaged)?.to_string(),
                parts[2].as_u64().ok_or_else(damaged)?,
            )),
            _ => return Err(damaged()),
        };
        let mut updates = Vec::new();
        for run in value["updates"].as_array().ok_or_else(damaged)? {
            let three: Vec<u64> = run
                .as_array()
                .ok_or_else(damaged)?
                .iter()
                .map(|n| n.as_u64().ok_or_else(damaged))
                .collect::<Res<_>>()?;
            let [first, last, maker] = three.as_slice() else {
                return Err(damaged());
            };
            updates.push((*first, *last, *maker));
        }
        let mut done = Vec::new();
        for pair in value["done"].as_array().ok_or_else(damaged)? {
            done.push((
                pair[0].as_str().ok_or_else(damaged)?.to_string(),
                pair[1].as_u64().ok_or_else(damaged)?,
            ));
        }
        Ok(Journal {
            done,
            done_slot: value["done_slot"].as_u64().ok_or_else(damaged)?,
            doing,
            updates,
            slot: value["slot"].as_u64().ok_or_else(damaged)?,
        })
    }

    pub fn load(path: &Path) -> Res<Self> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| error.to_string())
                .and_then(|value| Self::from_json(&value))
                .map_err(|error| format!("{}: {error}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Journal::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Res<()> {
        let mut bytes = serde_json::to_vec(&self.to_json()).expect("JSON serialises");
        bytes.push(b'\n');
        write_public(path, &bytes)
    }

    /// The maker's sequence a sequence of the chain's belongs to, or the maker's latest for
    /// one the journal does not know.
    pub fn maker_sequence(&self, on_chain: u64) -> u64 {
        self.updates
            .iter()
            .rev()
            .find(|(first, last, _)| (*first..=*last).contains(&on_chain))
            .or(self.updates.last())
            .map_or(0, |(_, _, maker)| *maker)
    }

    /// Note a transaction as dealt with, and forget those the window has passed.
    fn dealt_with(&mut self, signature: String, slot: u64) {
        self.done_slot = self.done_slot.max(slot);
        self.done.push((signature, slot));
        let horizon = self.done_slot.saturating_sub(WINDOW_SLOTS);
        self.done.retain(|(_, slot)| *slot >= horizon);
    }

    fn landed(&mut self, first: u64, last: u64, maker: u64) {
        self.updates.push((first, last, maker));
        if self.updates.len() > KEPT_UPDATES {
            let extra = self.updates.len() - KEPT_UPDATES;
            self.updates.drain(..extra);
        }
    }
}

/// The link's log: one file a day, in the maker's own format.
struct Log<'a> {
    folder: &'a Path,
}

impl Log<'_> {
    fn file(&self, now: u64) -> PathBuf {
        self.folder.join(format!("{}.jsonl", &iso(now)[..10]))
    }

    fn writer(&self, path: &Path) -> Res<LogWriter> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        LogWriter::open(path, true).map_err(|error| error.to_string())
    }

    fn say(&self, now: u64, kind: &str, body: Body) -> Res<()> {
        let mut writer = self.writer(&self.file(now))?;
        let ts = now.max(writer.last_ts());
        writer
            .append(ts, kind, "chain", body)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// What became of one update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Every entry is on the chain: the slot of the last, and the chain's sequences for it.
    Landed { slot: u64, first: u64, last: u64 },
    /// It stopped here. `published` is the chain's sequences it did land under, if any.
    Failed {
        market: String,
        reason: String,
        published: Option<(u64, u64)>,
    },
}

/// The house's fill settings, as the program takes a maker's: from the price file's quoting
/// settings, the same the stubbed chain gives every market.
pub fn maker_settings(quoting: &Quoting) -> Res<MakerSettings> {
    let rules = fill_settings(quoting, None)?;
    Ok(MakerSettings {
        convex_inventory: rules.convex_inventory,
        slot_cap: rules.slot_cap,
        surge: rules.surge,
        max_inventory: rules.max_inventory,
    })
}

/// Entries split into as many updates as they need: each as large as a transaction holds.
pub fn chunks(
    program: &Program,
    house: &Address,
    entries: &[(Id, Entry)],
) -> Vec<Vec<(Id, Entry)>> {
    chunks_for(program, house, None, entries)
}

/// [`chunks`] for updates signed by `quoter` for `maker`, which carry one account more.
pub fn chunks_for(
    program: &Program,
    maker: &Address,
    quoter: Option<&Address>,
    entries: &[(Id, Entry)],
) -> Vec<Vec<(Id, Entry)>> {
    let one = |last: &[(Id, Entry)]| match quoter {
        Some(quoter) => program.publish_quoted(quoter, maker, 1, last),
        None => program.publish_update(maker, 1, last),
    };
    let payer = quoter.unwrap_or(maker);
    let mut out: Vec<Vec<(Id, Entry)>> = Vec::new();
    for entry in entries {
        if let Some(last) = out.last_mut() {
            last.push(*entry);
            let fits =
                last.len() <= MOST_ENTRIES && wire_len(&[one(last)], payer, 1) <= PACKET_BYTES;
            if fits {
                continue;
            }
            last.pop();
        }
        out.push(vec![*entry]);
    }
    out
}

/// Send one of the maker's updates: open the markets the house has not opened, then publish
/// every entry, a transaction at a time, each under the house's next sequence on the chain.
pub fn publish(
    chain: &mut dyn Chain,
    program: &Program,
    house: &Keypair,
    registry: &Registry,
    quoting: &Quoting,
    entries: &BTreeMap<Key, maker_state::Entry>,
) -> Res<Outcome> {
    publish_as(
        chain,
        program,
        house,
        None,
        registry,
        &|| maker_settings(quoting),
        entries,
    )
}

/// [`publish`] for any admitted maker: `settings` gives the fill settings of the markets it
/// opens, and is asked only if one is to be opened. With `for_maker`, `house` is that maker's
/// quoting key: it publishes for the maker, and opens nothing, since only the maker's own key
/// opens a market.
pub fn publish_as(
    chain: &mut dyn Chain,
    program: &Program,
    house: &Keypair,
    for_maker: Option<&Address>,
    registry: &Registry,
    settings: &dyn Fn() -> Res<MakerSettings>,
    entries: &BTreeMap<Key, maker_state::Entry>,
) -> Res<Outcome> {
    let whole = |reason: &str| Outcome::Failed {
        market: "all".into(),
        reason: reason.to_string(),
        published: None,
    };
    let signs = house.pubkey();
    let quoter = for_maker.map(|_| signs);
    let who = for_maker.copied().unwrap_or(signs);
    let Some(account) = chain.account(&program.maker(&who))? else {
        return Ok(whole(
            "the maker has no maker account: the platform has not admitted it",
        ));
    };
    if account.owner != program.id || !whether_perps_collateral::state::is_maker(&account.data) {
        return Ok(whole("the maker's account is not the program's"));
    }
    let maker = Maker::load(&account.data);

    // every entry must be a market the platform has listed, before anything is sent
    let mut wanted: Vec<(Id, Entry, &Key)> = Vec::with_capacity(entries.len());
    for (key, entry) in entries {
        let Some(id) = registry.id(key) else {
            return Ok(Outcome::Failed {
                market: key.market.clone(),
                reason: format!("{} is not in the platform's registry", key.tenor),
                published: None,
            });
        };
        wanted.push((
            id,
            Entry {
                fair: entry.fair.0,
                half_spread: entry.half_spread,
                slope: entry.slope,
                release_slot: entry.release_slot,
                release_window_slots: entry.release_window_slots,
                stale_after_slots: entry.stale_after_slots,
            },
            key,
        ));
    }
    if wanted.is_empty() {
        return Ok(whole("the update carries no entries"));
    }

    // the markets the house has not opened yet
    let mine: BTreeSet<Id> = accounts_of(chain, program, KIND_MARKET, MakerMarket::LEN)?
        .iter()
        .map(|(_, data)| MakerMarket::load(data))
        .filter(|market| market.maker == who.to_bytes())
        .map(|market| (market.market, market.days))
        .collect();
    let to_open: Vec<&(Id, Entry, &Key)> = wanted
        .iter()
        .filter(|(id, _, _)| !mine.contains(id))
        .collect();
    if let (Some(_), Some((_, _, key))) = (quoter, to_open.first()) {
        return Ok(Outcome::Failed {
            market: key.market.clone(),
            reason: format!(
                "{} {} is not open for this maker: the maker's own key opens a market, and \
                 its quoting key cannot",
                key.market, key.tenor
            ),
            published: None,
        });
    }
    if !to_open.is_empty() {
        let settings = settings()?;
        let opening = to_open
            .iter()
            .map(|(id, _, _)| program.open_market(&who, *id, &settings))
            .collect();
        let mut at = 0;
        for batch in pack(opening, &who, 1)? {
            let count = batch.len();
            let answer = chain.send(&batch, house, &[])?;
            if let Some(error) = answer.error {
                return Ok(Outcome::Failed {
                    market: to_open[at].2.market.clone(),
                    reason: format!("its market could not be opened: {error}"),
                    published: None,
                });
            }
            at += count;
        }
    }

    let plain: Vec<(Id, Entry)> = wanted.iter().map(|(id, entry, _)| (*id, *entry)).collect();
    let first = maker.sequence + 1;
    let (mut next, mut slot, mut at) = (first, 0, 0);
    for chunk in chunks_for(program, &who, quoter.as_ref(), &plain) {
        let update = match &quoter {
            Some(quoter) => program.publish_quoted(quoter, &who, next, &chunk),
            None => program.publish_update(&who, next, &chunk),
        };
        let answer = chain.send(&[update], house, &[])?;
        if let Some(error) = answer.error {
            return Ok(Outcome::Failed {
                market: wanted[at].2.market.clone(),
                reason: format!("the chain refused it: {error}"),
                published: (next > first).then_some((first, next - 1)),
            });
        }
        slot = answer.slot;
        at += chunk.len();
        next += 1;
    }
    Ok(Outcome::Landed {
        slot,
        first,
        last: next - 1,
    })
}

/// The markets a maker has open, and whether each is paused. One reading of the program's
/// market accounts.
pub fn held(chain: &mut dyn Chain, program: &Program, who: &Address) -> Res<BTreeMap<Id, bool>> {
    Ok(accounts_of(chain, program, KIND_MARKET, MakerMarket::LEN)?
        .iter()
        .map(|(_, data)| MakerMarket::load(data))
        .filter(|held| held.maker == who.to_bytes())
        .map(|held| ((held.market, held.days), held.state.paused))
        .collect())
}

/// Pause or resume every tenor of a market the house has open.
pub fn pause(
    chain: &mut dyn Chain,
    program: &Program,
    house: &Keypair,
    registry: &Registry,
    market: &str,
    paused: bool,
) -> Res<()> {
    let mut mine = held(chain, program, &house.pubkey())?;
    pause_among(chain, program, house, registry, market, paused, &mut mine)
}

/// Pause or resume the tenors of a market that `mine` says are not so already, and note in
/// `mine` what the chain took. A market that is as asked sends nothing.
fn pause_among(
    chain: &mut dyn Chain,
    program: &Program,
    house: &Keypair,
    registry: &Registry,
    market: &str,
    paused: bool,
    mine: &mut BTreeMap<Id, bool>,
) -> Res<()> {
    let who = house.pubkey();
    let to_change: Vec<Id> = registry
        .ids_of(market)
        .into_iter()
        .filter(|id| mine.get(id).is_some_and(|is| *is != paused))
        .collect();
    let mut at = 0;
    let instructions = to_change
        .iter()
        .map(|id| program.set_paused(&who, *id, paused))
        .collect();
    for batch in pack(instructions, &who, 1)? {
        let count = batch.len();
        chain.send(&batch, house, &[])?.ok()?;
        for id in &to_change[at..at + count] {
            mine.insert(*id, paused);
        }
        at += count;
    }
    Ok(())
}

/// A fill as the chain logged it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    /// The maker whose curve it filled against.
    pub maker: Address,
    pub id: Id,
    /// True when the trader sold.
    pub sold: bool,
    pub lots: i64,
    pub price: i64,
    pub trader: Address,
    /// The house's sequence on the chain the fill was against, where the chain says.
    pub sequence: Option<u64>,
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

/// The fills of one maker in a transaction's logs: trades, liquidations, and winners closed
/// against a short pool. Each of the last two closes part of a position, which is a fill the
/// other way.
pub fn fills_in(logs: &[String], maker: &Address) -> Vec<Fill> {
    fills_where(logs, Some(maker))
}

/// The fills of every maker in a transaction's logs. A visitor's transaction trades with one
/// maker, so these are that maker's.
pub fn fills_any(logs: &[String]) -> Vec<Fill> {
    fills_where(logs, None)
}

fn fills_where(logs: &[String], maker: Option<&Address>) -> Vec<Fill> {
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
        let read = || -> Option<Fill> {
            let name = fields.first()?.as_slice();
            let logged = key_of(fields.get(1)?)?;
            if maker.is_some_and(|maker| logged != *maker) {
                return None;
            }
            let id = (u16_of(fields.get(2)?)?, u16_of(fields.get(3)?)?);
            match name {
                b"fill" if fields.len() >= 11 => Some(Fill {
                    maker: logged,
                    id,
                    sold: fields[4] == [1],
                    lots: i64_of(&fields[5])?,
                    price: i64_of(&fields[7])?,
                    trader: key_of(&fields[8])?,
                    sequence: Some(u64::from_le_bytes(fields[9].as_slice().try_into().ok()?)),
                }),
                // the part of the position closed, signed as the position was, and its price
                b"liquidated" | b"reduced" if fields.len() >= 7 => {
                    let closed = i64_of(&fields[5])?;
                    Some(Fill {
                        maker: logged,
                        id,
                        sold: closed > 0,
                        lots: closed.abs(),
                        price: i64_of(&fields[6])?,
                        trader: key_of(&fields[4])?,
                        sequence: None,
                    })
                }
                _ => None,
            }
        };
        if let Some(fill) = read().filter(|fill| fill.lots > 0) {
            out.push(fill);
        }
    }
    out
}

/// One link, between one house and one program.
pub struct Link<'a> {
    pub program: Program,
    pub house: &'a Keypair,
    pub paths: Paths,
}

impl Link<'_> {
    fn log(&self) -> Log<'_> {
        Log {
            folder: &self.paths.log,
        }
    }

    /// Tell the maker the chain's slot, when it has moved on.
    pub fn slot(&self, chain: &mut dyn Chain, now: u64) -> Res<u64> {
        let mut journal = Journal::load(&self.paths.journal)?;
        let slot = chain.slot()?;
        if slot > journal.slot {
            self.log()
                .say(now, "chain.slot", body! {"slot": slot, "bundles": false})?;
            journal.slot = slot;
            journal.save(&self.paths.journal)?;
        }
        Ok(slot)
    }

    /// Send everything in the outbox, oldest first, and answer for each. Returns how many
    /// were answered. A file that cannot be sent for want of an answer from the chain stays,
    /// and nothing after it is sent.
    ///
    /// A later file for the same sequence is the maker asking again, and a later pause or
    /// resume of the same market is its newer wish for it. Only the last of each is carried
    /// out, and the earlier ones are answered by it. An update here is many transactions and
    /// takes minutes, so a maker that has waited asks again more than once. Without this a
    /// link that was down, or is slower than a maker that pauses and resumes, sends every
    /// asking in turn and falls further behind.
    pub fn outbox(&self, chain: &mut dyn Chain, now: u64) -> Res<usize> {
        let waiting = waiting(&self.paths.outbox)?;
        if waiting.is_empty() {
            return Ok(0);
        }
        let mut last_update: BTreeMap<u64, usize> = BTreeMap::new();
        let mut last_pause: BTreeMap<String, usize> = BTreeMap::new();
        for (index, (_, outgoing)) in waiting.iter().enumerate() {
            match outgoing {
                Outgoing::Update { sequence, .. } => {
                    last_update.insert(*sequence, index);
                }
                Outgoing::Pause { market, .. } => {
                    last_pause.insert(market.clone(), index);
                }
            }
        }
        let registry = Registry::load(&self.paths.registry)?;
        // The house's markets, read once for all the pauses of this pass. An update may open
        // markets, so they are read again after one.
        let mut mine: Option<BTreeMap<Id, bool>> = None;
        let mut done = 0;
        for (index, (path, outgoing)) in waiting.into_iter().enumerate() {
            let asked_again = match &outgoing {
                Outgoing::Update { sequence, .. } => last_update[sequence] != index,
                Outgoing::Pause { market, .. } => last_pause[market] != index,
            };
            if asked_again {
                answered(&path)?;
                done += 1;
                continue;
            }
            match outgoing {
                Outgoing::Update { sequence, entries } => {
                    let bytes = std::fs::read(&self.paths.prices)
                        .map_err(|error| format!("{}: {error}", self.paths.prices.display()))?;
                    let quoting = Prices::parse(&bytes)?.quoting;
                    let outcome = publish(
                        chain,
                        &self.program,
                        self.house,
                        &registry,
                        &quoting,
                        &entries,
                    )?;
                    let mut journal = Journal::load(&self.paths.journal)?;
                    match outcome {
                        Outcome::Landed { slot, first, last } => {
                            journal.landed(first, last, sequence);
                            journal.save(&self.paths.journal)?;
                            self.log().say(
                                now,
                                "chain.update_landed",
                                body! {"sequence": sequence, "slot": slot},
                            )?;
                        }
                        Outcome::Failed {
                            market,
                            reason,
                            published,
                        } => {
                            if let Some((first, last)) = published {
                                journal.landed(first, last, sequence);
                                journal.save(&self.paths.journal)?;
                            }
                            self.log().say(
                                now,
                                "chain.update_failed",
                                body! {"sequence": sequence, "market": market, "reason": reason},
                            )?;
                        }
                    }
                    mine = None;
                }
                Outgoing::Pause { market, paused } => {
                    let mine = match &mut mine {
                        Some(mine) => mine,
                        empty => empty.insert(held(chain, &self.program, &self.house.pubkey())?),
                    };
                    pause_among(
                        chain,
                        &self.program,
                        self.house,
                        &registry,
                        &market,
                        paused,
                        mine,
                    )?;
                }
            }
            answered(&path)?;
            done += 1;
        }
        Ok(done)
    }

    /// Write every fill against the house since the last one reported. Returns how many.
    pub fn fills(&self, chain: &mut dyn Chain, now: u64) -> Res<usize> {
        let mut journal = Journal::load(&self.paths.journal)?;
        let who = self.house.pubkey();
        let horizon = journal.done_slot.saturating_sub(WINDOW_SLOTS);
        let fresh: Vec<(String, u64)> = chain
            .mentions(&self.program.maker(&who), horizon)?
            .into_iter()
            .filter(|(signature, _)| journal.done.iter().all(|(done, _)| done != signature))
            .collect();
        if fresh.is_empty() {
            return Ok(0);
        }
        let registry = Registry::load(&self.paths.registry)?;
        let log = self.log();
        let mut written = 0;
        for (signature, slot) in fresh {
            // listed and not yet readable: it waits a turn
            let Some(Landed { error, logs, .. }) = chain.transaction(&signature)? else {
                continue;
            };
            let fills = if error.is_none() {
                fills_in(&logs, &who)
            } else {
                Vec::new()
            };
            // how many of this transaction's fills an earlier run had already written
            let already = match &journal.doing {
                Some((doing, file, seq)) if *doing == signature => {
                    let writer = log.writer(&self.paths.log.join(file))?;
                    writer.next_seq().saturating_sub(*seq) as usize
                }
                _ => 0,
            };
            if fills.len() > already {
                let path = log.file(now);
                let writer = log.writer(&path)?;
                let file = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                journal.doing = Some((
                    signature.clone(),
                    file,
                    writer.next_seq().saturating_sub(already as u64),
                ));
                drop(writer);
                journal.save(&self.paths.journal)?;
                for fill in fills.iter().skip(already) {
                    let Some(key) = registry.key(fill.id) else {
                        continue; // a market this registry has never listed: not the house's
                    };
                    let sequence = match fill.sequence {
                        Some(on_chain) => journal.maker_sequence(on_chain),
                        None => journal.updates.last().map_or(0, |(_, _, maker)| *maker),
                    };
                    log.say(
                        now,
                        "chain.fill",
                        body! {"market": key.market.as_str(), "tenor": key.tenor.as_str(),
                        "side": if fill.sold { "sell" } else { "buy" },
                        "lots": Lots(fill.lots).to_string(),
                        "price": Price(fill.price).to_string(),
                        "trader": fill.trader.to_string(), "sequence": sequence},
                    )?;
                    written += 1;
                }
            }
            journal.dealt_with(signature, slot);
            journal.doing = None;
            journal.save(&self.paths.journal)?;
        }
        Ok(written)
    }

    /// One turn. The outbox is a folder on this machine and is looked at every turn. The
    /// chain is asked for its slot and for the house's fills only when `look` says so, or
    /// when this turn sent something: each asking is a request, and a turn is a second.
    pub fn step(&self, chain: &mut dyn Chain, now: u64, look: bool) -> Res<(usize, usize)> {
        if look {
            self.slot(chain, now)?;
        }
        let sent = self.outbox(chain, now)?;
        if !look && sent == 0 {
            return Ok((0, 0));
        }
        if !look {
            self.slot(chain, now)?;
        }
        let fills = self.fills(chain, now)?;
        Ok((sent, fills))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_line(fields: &[&[u8]]) -> String {
        let parts: Vec<String> = fields
            .iter()
            .map(|field| base64::engine::general_purpose::STANDARD.encode(field))
            .collect();
        format!("Program data: {}", parts.join(" "))
    }

    #[test]
    fn fills_are_read_from_the_programs_log_for_one_maker_only() {
        let (house, other, trader) = (
            Address::new_from_array([4; 32]),
            Address::new_from_array([5; 32]),
            Address::new_from_array([6; 32]),
        );
        let fill = |maker: &Address, sold: u8, lots: i64| {
            data_line(&[
                b"fill",
                maker.as_ref(),
                &3u16.to_le_bytes(),
                &7u16.to_le_bytes(),
                &[sold],
                &lots.to_le_bytes(),
                &0i64.to_le_bytes(),
                &21_250_000i64.to_le_bytes(),
                trader.as_ref(),
                &42u64.to_le_bytes(),
                &900u64.to_le_bytes(),
                &5i64.to_le_bytes(),
            ])
        };
        let forced = |name: &[u8], closed: i64| {
            data_line(&[
                name,
                house.as_ref(),
                &3u16.to_le_bytes(),
                &30u16.to_le_bytes(),
                trader.as_ref(),
                &closed.to_le_bytes(),
                &19_000_000i64.to_le_bytes(),
                &1i64.to_le_bytes(),
            ])
        };
        let logs = vec![
            "Program log: Instruction: Transfer".to_string(),
            fill(&house, 0, 2_000),
            fill(&other, 1, 9_000),
            forced(b"liquidated", 763),
            forced(b"reduced", -1_000),
            data_line(&[b"mark", &3u16.to_le_bytes(), &7u16.to_le_bytes()]),
            "Program data: not-base64!".to_string(),
        ];
        let found = fills_in(&logs, &house);
        assert_eq!(found.len(), 3);
        assert_eq!(
            found[0],
            Fill {
                maker: house,
                id: (3, 7),
                sold: false,
                lots: 2_000,
                price: 21_250_000,
                trader,
                sequence: Some(42),
            }
        );
        // a long liquidated in part is a sale by its trader, with no sequence of its own
        assert_eq!(
            (found[1].id, found[1].sold, found[1].lots, found[1].sequence),
            ((3, 30), true, 763, None)
        );
        // a short closed against a short pool is a purchase by its trader
        assert_eq!((found[2].sold, found[2].lots), (false, 1_000));
        assert_eq!(fills_in(&logs, &other).len(), 1);
    }

    #[test]
    fn the_journal_knows_which_of_the_makers_updates_a_chain_sequence_belongs_to() {
        let mut journal = Journal::default();
        assert_eq!(journal.maker_sequence(9), 0);
        journal.landed(1, 71, 1);
        journal.landed(72, 142, 2);
        journal.landed(143, 150, 3);
        assert_eq!(journal.maker_sequence(1), 1);
        assert_eq!(journal.maker_sequence(71), 1);
        assert_eq!(journal.maker_sequence(72), 2);
        assert_eq!(journal.maker_sequence(150), 3);
        assert_eq!(
            journal.maker_sequence(999),
            3,
            "one it does not know: the latest"
        );
        journal.dealt_with("abc".into(), 400);
        journal.doing = Some(("def".into(), "2026-11-21.jsonl".into(), 17));
        journal.slot = 400;
        assert_eq!(Journal::from_json(&journal.to_json()), Ok(journal.clone()));
        for _ in 0..KEPT_UPDATES + 20 {
            journal.landed(200, 200, 4);
        }
        assert_eq!(journal.updates.len(), KEPT_UPDATES);
        // a transaction the window has passed is forgotten, and one inside it is kept
        journal.dealt_with("old".into(), 100);
        journal.dealt_with("new".into(), 400 + WINDOW_SLOTS + 1);
        let kept: Vec<&str> = journal.done.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(kept, ["new"]);
        for bad in [
            json!({}),
            json!({"done": 3, "done_slot": 0, "updates": [], "slot": 0}),
        ] {
            assert!(Journal::from_json(&bad).is_err());
        }
    }

    #[test]
    fn an_update_is_split_into_transactions_that_each_fit() {
        let program = Program {
            id: Address::new_from_array([7; 32]),
        };
        let house = Address::new_from_array([4; 32]);
        let entry = Entry {
            fair: 1,
            half_spread: 2,
            slope: 3,
            release_slot: 4,
            release_window_slots: 5,
            stale_after_slots: 6,
        };
        let all: Vec<(Id, Entry)> = (1..=85u16)
            .flat_map(|market| {
                [1u16, 3, 7, 14, 30, 91, 182, 365, 730, 1826].map(|days| ((market, days), entry))
            })
            .collect();
        assert_eq!(all.len(), 850);
        let split = chunks(&program, &house, &all);
        assert!(split.iter().all(|chunk| wire_len(
            &[program.publish_update(&house, 1, chunk)],
            &house,
            1
        ) <= PACKET_BYTES));
        let flat: Vec<(Id, Entry)> = split.iter().flatten().copied().collect();
        assert_eq!(flat, all, "every entry once, in order");
        // about a dozen to a transaction
        assert!((60..=85).contains(&split.len()), "{}", split.len());
        assert!(chunks(&program, &house, &[]).is_empty());
    }
}
