//! What the relayer answers of the makers, for the page that sets them side by side
//! (`docs/maker_contest.md`): `GET makers`, each maker's pool, what its traders are up or down
//! against it at the marks, and so what it is worth, with a record of that over time.
//!
//! A maker's worth is its pool less what its traders' open positions would take from it at
//! the marks, funding included: what closing every position now would leave it. A gain the
//! traders made and took is already out of the pool. The taker fee goes to the treasury and
//! the insurance fund, not to the maker, so a maker earns its spread and what the weather
//! does to the positions it holds against its traders.
//!
//! The record is the relayer's own reading of the chain, at most once every
//! [`RECORD_EVERY_SECS`] for each maker, kept in a file when one is named. Nothing between two
//! readings is shown.

use std::io::Write as _;
use std::path::PathBuf;

use super::*;

/// The least time between two readings of a maker's worth that the record keeps.
pub const RECORD_EVERY_SECS: u64 = 600;
/// The most readings the record keeps for one maker: about four months at one in ten minutes.
pub const RECORD_MOST: usize = 20_000;

/// One reading of what a maker was worth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    pub maker: String,
    /// When it was read, in seconds since 1970, and the chain's slot then.
    pub time: u64,
    pub slot: u64,
    /// What its pool held, what its traders were up against it at the marks, and the
    /// difference, in millionths of a test USDC.
    pub pool: i64,
    pub traders_up: i64,
    pub worth: i64,
}

impl Sample {
    fn json(&self) -> Value {
        json!({"maker": self.maker, "time": self.time, "slot": self.slot, "pool": self.pool,
               "traders_up": self.traders_up, "worth": self.worth})
    }

    fn read(line: &str) -> Option<Sample> {
        let v: Value = serde_json::from_str(line).ok()?;
        Some(Sample {
            maker: v["maker"].as_str()?.to_string(),
            time: v["time"].as_u64()?,
            slot: v["slot"].as_u64()?,
            pool: v["pool"].as_i64()?,
            traders_up: v["traders_up"].as_i64()?,
            worth: v["worth"].as_i64()?,
        })
    }
}

/// The record of every maker's worth, and the file it is kept in.
#[derive(Debug, Default)]
pub struct Record {
    path: Option<PathBuf>,
    samples: BTreeMap<String, Vec<Sample>>,
    loaded: bool,
}

impl Record {
    /// Keeps the record in `path`, one reading to a line, read back when the relayer starts.
    pub fn kept_in(path: PathBuf) -> Self {
        Record {
            path: Some(path),
            ..Record::default()
        }
    }

    fn load(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Some(path) = &self.path else {
            return;
        };
        if let Ok(text) = std::fs::read_to_string(path) {
            for sample in text.lines().filter_map(Sample::read) {
                self.samples
                    .entry(sample.maker.clone())
                    .or_default()
                    .push(sample);
            }
            for kept in self.samples.values_mut() {
                kept.sort_by_key(|sample| sample.time);
                let extra = kept.len().saturating_sub(RECORD_MOST);
                kept.drain(..extra);
            }
        }
    }

    /// Whether a maker's last reading is old enough for another.
    fn due(&mut self, maker: &str, time: u64) -> bool {
        self.load();
        self.samples
            .get(maker)
            .and_then(|kept| kept.last())
            .is_none_or(|last| time >= last.time.saturating_add(RECORD_EVERY_SECS))
    }

    /// Adds a reading, unless the maker's last is younger than [`RECORD_EVERY_SECS`].
    pub fn note(&mut self, sample: Sample) {
        if !self.due(&sample.maker, sample.time) {
            return;
        }
        if let Some(path) = &self.path {
            let written = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut file| writeln!(file, "{}", sample.json()));
            if let Err(error) = written {
                eprintln!(
                    "perps-relayer: the makers' record {}: {error}",
                    path.display()
                );
            }
        }
        let kept = self.samples.entry(sample.maker.clone()).or_default();
        kept.push(sample);
        let extra = kept.len().saturating_sub(RECORD_MOST);
        kept.drain(..extra);
    }

    /// Whether the record is kept in a file, and so is taken whether or not anyone asks.
    pub fn kept(&self) -> bool {
        self.path.is_some()
    }

    pub fn of(&mut self, maker: &str) -> &[Sample] {
        self.load();
        self.samples.get(maker).map_or(&[], Vec::as_slice)
    }
}

/// The names the page gives the makers, by address, from a file of `{"ADDRESS": "name"}`. A
/// maker with no name is shown by its address.
pub fn names_in(path: &std::path::Path) -> Res<BTreeMap<String, String>> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let object = value
        .as_object()
        .ok_or_else(|| format!("{}: not an object of addresses and names", path.display()))?;
    let mut names = BTreeMap::new();
    for (maker, name) in object {
        address(maker).map_err(|_| format!("{}: {maker} is not an address", path.display()))?;
        let name = name
            .as_str()
            .ok_or_else(|| format!("{}: the name of {maker} is not text", path.display()))?;
        names.insert(maker.clone(), name.to_string());
    }
    Ok(names)
}

/// What one maker holds and owes at the reading `view`: its pool, what its traders are up at
/// the marks with funding, how many positions are open against it, and their net lots.
fn standing(view: &View, maker: &Address) -> (i64, i64, usize, i64) {
    let pool = view.pool_of(maker);
    let (mut up, mut open, mut net) = (0i64, 0usize, 0i64);
    for position in view
        .all
        .positions
        .iter()
        .filter(|position| position.maker == maker.to_bytes())
    {
        let Some(held) = position.held() else {
            continue;
        };
        let Some(terms) = view.all.terms_of((position.market, position.days)) else {
            continue;
        };
        let Some(mark) = terms.mark else {
            continue;
        };
        if let Ok(pnl) = rules::pnl(
            held.lots,
            held.entry,
            held.funding_entry,
            mark,
            terms.funding_index,
            terms.point_value,
        ) {
            up = up.saturating_add(pnl);
        }
        open += 1;
        net = net.saturating_add(held.lots);
    }
    (pool, up, open, net)
}

impl<'a> Relayer<'a> {
    /// Note each maker's worth in the record, where it is due. A reading is taken for it only
    /// when one is due, so an idle relayer reads the chain for the record once in ten minutes.
    pub(super) fn note_makers(&mut self, chain: &mut dyn Chain, now: u64) {
        let due = match self.view.as_ref() {
            Some(view) => view.all.makers.iter().any(|maker| {
                self.makers_record
                    .due(&Address::new_from_array(maker.key).to_string(), now)
            }),
            None => true,
        };
        if !due {
            return;
        }
        let Ok(view) = self.view(chain, now) else {
            return;
        };
        let samples: Vec<Sample> = view
            .all
            .makers
            .iter()
            .map(|maker| {
                let key = Address::new_from_array(maker.key);
                let (pool, up, _, _) = standing(view, &key);
                Sample {
                    maker: key.to_string(),
                    time: now,
                    slot: view.slot,
                    pool,
                    traders_up: up,
                    worth: pool.saturating_sub(up),
                }
            })
            .collect();
        for sample in samples {
            self.makers_record.note(sample);
        }
    }

    /// `GET makers`: every maker, the house first, with what it holds and owes now and the
    /// record of its worth.
    pub fn makers(&mut self, chain: &mut dyn Chain, now: u64) -> Answer {
        self.note_makers(chain, now);
        let house = self.settings.maker;
        let names = self.settings.maker_names.clone().unwrap_or_default();
        let view = self.view(chain, now)?;
        let slot = view.slot;
        let mut rows: Vec<(bool, String, Value)> = Vec::new();
        for maker in &view.all.makers {
            let key = Address::new_from_array(maker.key);
            let (pool, up, open, net) = standing(view, &key);
            let markets = view
                .all
                .markets
                .iter()
                .filter(|(_, market)| market.maker == maker.key)
                .count();
            let quoter = view
                .all
                .quoters
                .iter()
                .find(|entry| entry.maker == maker.key && entry.quoter != [0u8; 32])
                .map(|entry| Address::new_from_array(entry.quoter).to_string());
            // where the key is attested: until when, and within what (docs/zk_tee.md)
            let attested = view
                .all
                .attested
                .iter()
                .find(|(owner, attested)| owner == &maker.key && attested.live)
                .map(|(_, attested)| {
                    json!({"expires_slot": attested.expires_slot,
                           "expired": view.slot > attested.expires_slot,
                           "bounds": attested.bounds.as_array()})
                });
            let text = key.to_string();
            let name = names
                .get(&text)
                .cloned()
                .or_else(|| (key == house).then(|| "The house".to_string()));
            rows.push((
                key != house,
                text.clone(),
                json!({
                    "maker": text,
                    "name": name,
                    "house": key == house,
                    "admitted": maker.admitted,
                    // a reinsurer desk answers the house's requests for quotes and no
                    // visitor's (docs/reinsurer_rfq.md)
                    "reinsurer": view.rfq_only.contains(&maker.key),
                    "quoter": quoter,
                    "attested": attested,
                    "markets": markets,
                    "pool": pool,
                    "traders_up": up,
                    "worth": pool.saturating_sub(up),
                    "open_positions": open,
                    "traders_net_lots": net,
                }),
            ));
        }
        rows.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let mut out = Vec::with_capacity(rows.len());
        for (_, text, mut row) in rows {
            row["record"] = Value::Array(
                self.makers_record
                    .of(&text)
                    .iter()
                    .map(|sample| {
                        json!({"time": sample.time, "pool": sample.pool,
                               "traders_up": sample.traders_up, "worth": sample.worth})
                    })
                    .collect(),
            );
            out.push(row);
        }
        Ok(json!({
            "slot": slot,
            "time": now,
            "record_every_secs": RECORD_EVERY_SECS,
            "makers": out,
        }))
    }
}

impl Relayer<'_> {
    /// One desk as the chain holds it, for the desk itself (`GET maker?address=`): its
    /// admission, its pool, its markets and curves, its quoting key, the name it is shown
    /// by, and its request to quote, if it sent one.
    pub fn maker(&mut self, chain: &mut dyn Chain, now: u64, key: &Address) -> Answer {
        let names = self.settings.maker_names.clone().unwrap_or_default();
        let reinsurer = self.settings.rfq_only.contains(&key.to_bytes());
        let application = self.applications.of(&key.to_string());
        let house = *key == self.settings.maker;
        let view = self.view(chain, now)?;
        let mut shown = crate::desk::status_in(&view.all, view.pool_of(key), key, &view.registry);
        shown["name"] = json!(names.get(&key.to_string()));
        shown["house"] = json!(house);
        shown["reinsurer"] = json!(reinsurer);
        shown["application"] = application.unwrap_or(Value::Null);
        shown["slot"] = json!(view.slot);
        Ok(shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(maker: &str, time: u64, worth: i64) -> Sample {
        Sample {
            maker: maker.into(),
            time,
            slot: time,
            pool: worth,
            traders_up: 0,
            worth,
        }
    }

    #[test]
    fn each_makers_record_keeps_a_reading_in_ten_minutes_and_reads_back_from_its_file() {
        let path = std::env::temp_dir().join(format!("makers-record-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut record = Record::kept_in(path.clone());
        record.note(sample("a", 1_000, 10));
        record.note(sample("a", 1_100, 11));
        record.note(sample("b", 1_100, 20));
        record.note(sample("a", 1_000 + RECORD_EVERY_SECS, 12));
        assert_eq!(
            record.of("a").iter().map(|s| s.worth).collect::<Vec<_>>(),
            [10, 12]
        );
        assert_eq!(record.of("b").len(), 1);
        let mut again = Record::kept_in(path.clone());
        assert_eq!(
            again.of("a").iter().map(|s| s.worth).collect::<Vec<_>>(),
            [10, 12]
        );
        assert_eq!(again.of("b")[0].worth, 20);
        assert!(again.of("c").is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn makers_are_named_from_a_file_of_addresses() {
        let path = std::env::temp_dir().join(format!("maker-names-{}.json", std::process::id()));
        let house = Address::new_unique().to_string();
        std::fs::write(&path, json!({house.clone(): "Forecasts"}).to_string()).unwrap();
        assert_eq!(names_in(&path).unwrap()[&house], "Forecasts");
        std::fs::write(&path, json!({"not an address": "x"}).to_string()).unwrap();
        assert!(names_in(&path).unwrap_err().contains("not an address"));
        let _ = std::fs::remove_file(&path);
    }
}
