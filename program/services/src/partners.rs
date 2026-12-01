//! Who may ask the relayer with an API key: partners, desks, and the keys issued to them.
//!
//! A **partner** is an intermediary with end clients of its own. It is one of five kinds, has
//! a share of the fees its clients pay, and has sub-accounts: one trader address for each end
//! client, whose key the partner or the client holds. The relayer never holds one. Partners
//! are kept in `partners.json`, which the fee ledger reads too, in exactly this shape:
//!
//! ```json
//! {"partners": [{"id": "example-broker", "kind": "introducing_broker", "share": 0.25,
//!                "fee_holiday_until": null, "accounts": ["<trader address>"]}]}
//! ```
//!
//! A **desk** trades for itself: it has addresses and a key, and no share of anything.
//!
//! An **API key** is 32 random bytes, shown once to the operator who issues it. Only its
//! SHA-256 is kept, in `api-keys.json` beside the desks, so neither file is a secret: a
//! reader of them learns who the partners are and cannot ask as any of them.
//!
//! Both files are written by the operator's command (`perps-partner`) and only read by the
//! relayer, which reads them again when they change.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use maker_log::sha256_hex;
use serde_json::{json, Value};
use solana_address::Address;

use crate::cli::address;
use crate::Res;

pub const PARTNERS_FILE: &str = "partners.json";
pub const KEYS_FILE: &str = "api-keys.json";
/// What every key begins with, so that one is known for what it is where it turns up.
pub const KEY_PREFIX: &str = "wk_";

/// The five kinds of partner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    IntroducingBroker,
    Mga,
    Software,
    VaultCurator,
    RwaIssuer,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::IntroducingBroker,
        Kind::Mga,
        Kind::Software,
        Kind::VaultCurator,
        Kind::RwaIssuer,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::IntroducingBroker => "introducing_broker",
            Kind::Mga => "mga",
            Kind::Software => "software",
            Kind::VaultCurator => "vault_curator",
            Kind::RwaIssuer => "rwa_issuer",
        }
    }

    pub fn parse(text: &str) -> Res<Kind> {
        Kind::ALL
            .into_iter()
            .find(|kind| kind.name() == text)
            .ok_or_else(|| {
                format!(
                    "`{text}` is not a kind of partner: {}",
                    Kind::ALL.map(Kind::name).join(", ")
                )
            })
    }
}

/// The share of its clients' fees a new partner of each kind is given when the operator names
/// none. These are settings and not rules: a file can replace them (`--terms`), and each
/// partner's own share is in the registry and can be set to anything from 0 to 1. The numbers
/// here are where an instance starts. Ben has not set them.
#[derive(Debug, Clone, PartialEq)]
pub struct KindTerms {
    pub share: BTreeMap<Kind, f64>,
}

impl Default for KindTerms {
    fn default() -> Self {
        KindTerms {
            share: BTreeMap::from([
                (Kind::IntroducingBroker, 0.25),
                (Kind::Mga, 0.30),
                (Kind::Software, 0.20),
                (Kind::VaultCurator, 0.15),
                (Kind::RwaIssuer, 0.15),
            ]),
        }
    }
}

impl KindTerms {
    /// From `{"introducing_broker": {"share": 0.25}, ...}`. A kind the file leaves out keeps
    /// its default.
    pub fn from_json(value: &Value) -> Res<Self> {
        let mut terms = KindTerms::default();
        let kinds = value
            .as_object()
            .ok_or("the partner terms are not an object of kinds")?;
        for (name, entry) in kinds {
            let kind = Kind::parse(name)?;
            terms.share.insert(
                kind,
                share_of(&entry["share"]).map_err(|e| format!("{name}: {e}"))?,
            );
        }
        Ok(terms)
    }

    pub fn load(path: &Path) -> Res<Self> {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("{}: not JSON: {error}", path.display()))?;
        Self::from_json(&value).map_err(|error| format!("{}: {error}", path.display()))
    }

    pub fn to_json(&self) -> Value {
        Value::Object(
            self.share
                .iter()
                .map(|(kind, share)| (kind.name().to_string(), json!({"share": share})))
                .collect(),
        )
    }
}

fn share_of(value: &Value) -> Res<f64> {
    value
        .as_f64()
        .filter(|share| (0.0..=1.0).contains(share))
        .ok_or_else(|| "`share` is a number from 0 to 1".to_string())
}

/// A name an operator gives a partner or a desk: lower-case letters, digits and hyphens. It is
/// a file's name in the ledger's folder, so nothing else is taken.
pub fn valid_id(id: &str) -> Res<()> {
    let ok = (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "`{id}` is not a name: use 1 to 64 lower-case letters, digits and hyphens"
        ))
    }
}

/// A day as `YYYY-MM-DD`.
pub fn valid_day(day: &str) -> Res<()> {
    let bytes = day.as_bytes();
    let digits =
        |range: std::ops::Range<usize>| -> Option<u32> { day.get(range)?.parse::<u32>().ok() };
    let ok = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(at, b)| at == 4 || at == 7 || b.is_ascii_digit())
        && digits(5..7).is_some_and(|month| (1..=12).contains(&month))
        && digits(8..10).is_some_and(|d| (1..=31).contains(&d));
    if ok {
        Ok(())
    } else {
        Err(format!("`{day}` is not a day, such as 2026-12-31"))
    }
}

fn addresses_of(value: &Value) -> Res<Vec<Address>> {
    let list = value.as_array().ok_or("`accounts` is not a list")?;
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let found = address(item.as_str().ok_or("an account is not text")?)?;
        if out.contains(&found) {
            return Err(format!("{found} is listed twice"));
        }
        out.push(found);
    }
    Ok(out)
}

fn addresses_json(accounts: &[Address]) -> Value {
    json!(accounts.iter().map(Address::to_string).collect::<Vec<_>>())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Partner {
    pub id: String,
    pub kind: Kind,
    /// The share of its clients' fees that is the partner's, from 0 to 1.
    pub share: f64,
    /// The day until which its clients pay no fee, if there is one. The ledger reads it.
    pub fee_holiday_until: Option<String>,
    /// Its sub-accounts: one trader address for each end client.
    pub accounts: Vec<Address>,
}

/// The registry of partners: `partners.json`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Partners {
    pub partners: Vec<Partner>,
}

impl Partners {
    pub fn from_json(value: &Value) -> Res<Self> {
        let list = value["partners"]
            .as_array()
            .ok_or("no list of `partners`")?;
        let mut partners: Vec<Partner> = Vec::with_capacity(list.len());
        let mut held: BTreeMap<[u8; 32], String> = BTreeMap::new();
        for entry in list {
            let id = entry["id"].as_str().ok_or("a partner has no `id`")?;
            let read = || -> Res<Partner> {
                valid_id(id)?;
                let fee_holiday_until = match &entry["fee_holiday_until"] {
                    Value::Null => None,
                    Value::String(day) => {
                        valid_day(day)?;
                        Some(day.clone())
                    }
                    _ => return Err("`fee_holiday_until` is a day or null".into()),
                };
                Ok(Partner {
                    id: id.to_string(),
                    kind: Kind::parse(entry["kind"].as_str().ok_or("no `kind`")?)?,
                    share: share_of(&entry["share"])?,
                    fee_holiday_until,
                    accounts: addresses_of(&entry["accounts"])?,
                })
            };
            let partner = read().map_err(|error| format!("partner {id}: {error}"))?;
            if partners.iter().any(|have| have.id == partner.id) {
                return Err(format!("partner {id} is listed twice"));
            }
            // one end client is one partner's: the ledger gives each address's fees to one
            for account in &partner.accounts {
                if let Some(other) = held.insert(account.to_bytes(), partner.id.clone()) {
                    return Err(format!("{account} is an account of both {other} and {id}"));
                }
            }
            partners.push(partner);
        }
        Ok(Partners { partners })
    }

    pub fn to_json(&self) -> Value {
        json!({"partners": self.partners.iter().map(|partner| json!({
            "id": partner.id,
            "kind": partner.kind.name(),
            "share": partner.share,
            "fee_holiday_until": partner.fee_holiday_until,
            "accounts": addresses_json(&partner.accounts),
        })).collect::<Vec<_>>()})
    }

    /// The file's partners. A file that is not there is no partners.
    pub fn load(path: &Path) -> Res<Self> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let value: Value = serde_json::from_slice(&bytes)
                    .map_err(|error| format!("{}: not JSON: {error}", path.display()))?;
                Self::from_json(&value).map_err(|error| format!("{}: {error}", path.display()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Partners::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Res<()> {
        // read back before it replaces anything: what is written is what a reader takes
        let value = self.to_json();
        Self::from_json(&value)?;
        write_whole(path, &value)
    }

    pub fn get(&self, id: &str) -> Option<&Partner> {
        self.partners.iter().find(|partner| partner.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Partner> {
        self.partners.iter_mut().find(|partner| partner.id == id)
    }

    /// The partner an address is a sub-account of.
    pub fn of_account(&self, account: &Address) -> Option<&Partner> {
        self.partners
            .iter()
            .find(|partner| partner.accounts.contains(account))
    }
}

/// A desk: addresses that trade for themselves, with a key and no share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Desk {
    pub id: String,
    pub accounts: Vec<Address>,
}

/// One issued key, as it is kept: its hash, whose it is, and when it was issued.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issued {
    /// The SHA-256 of the key, in hex.
    pub hash: String,
    /// The partner's or the desk's id.
    pub account: String,
    /// Seconds since 1970.
    pub issued: u64,
}

/// The keys and the desks: `api-keys.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keys {
    pub keys: Vec<Issued>,
    pub desks: Vec<Desk>,
}

/// The SHA-256 of a key, as it is kept and looked up.
pub fn hash_of(key: &str) -> String {
    sha256_hex(key.as_bytes())
}

/// A new key from the system's own randomness: 32 bytes, which no one can guess.
pub fn new_key() -> Res<String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .map_err(|error| format!("the system gave no random bytes: {error}"))?;
    Ok(format!("{KEY_PREFIX}{}", bs58::encode(bytes).into_string()))
}

impl Keys {
    pub fn from_json(value: &Value) -> Res<Self> {
        let mut keys = Keys::default();
        for entry in value["keys"].as_array().ok_or("no list of `keys`")? {
            let hash = entry["hash"].as_str().ok_or("a key has no `hash`")?;
            if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("a key's `hash` is not a SHA-256 in hex".into());
            }
            let account = entry["account"].as_str().ok_or("a key has no `account`")?;
            valid_id(account)?;
            keys.keys.push(Issued {
                hash: hash.to_ascii_lowercase(),
                account: account.to_string(),
                issued: entry["issued"].as_u64().unwrap_or(0),
            });
        }
        for entry in value["desks"].as_array().map_or(&[][..], Vec::as_slice) {
            let id = entry["id"].as_str().ok_or("a desk has no `id`")?;
            valid_id(id)?;
            if keys.desks.iter().any(|desk| desk.id == id) {
                return Err(format!("desk {id} is listed twice"));
            }
            keys.desks.push(Desk {
                id: id.to_string(),
                accounts: addresses_of(&entry["accounts"])
                    .map_err(|error| format!("desk {id}: {error}"))?,
            });
        }
        Ok(keys)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "keys": self.keys.iter().map(|key| json!({
                "hash": key.hash, "account": key.account, "issued": key.issued,
            })).collect::<Vec<_>>(),
            "desks": self.desks.iter().map(|desk| json!({
                "id": desk.id, "accounts": addresses_json(&desk.accounts),
            })).collect::<Vec<_>>(),
        })
    }

    pub fn load(path: &Path) -> Res<Self> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let value: Value = serde_json::from_slice(&bytes)
                    .map_err(|error| format!("{}: not JSON: {error}", path.display()))?;
                Self::from_json(&value).map_err(|error| format!("{}: {error}", path.display()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Keys::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Res<()> {
        write_whole(path, &self.to_json())
    }

    /// Issue a key for `account` and keep its hash. The key itself is returned and kept
    /// nowhere: whoever is given it is the only one who has it.
    pub fn issue(&mut self, account: &str, now: u64) -> Res<String> {
        valid_id(account)?;
        let key = new_key()?;
        self.keys.push(Issued {
            hash: hash_of(&key),
            account: account.to_string(),
            issued: now,
        });
        Ok(key)
    }

    /// Take back every key of `account`. Returns how many there were.
    pub fn revoke(&mut self, account: &str) -> usize {
        let before = self.keys.len();
        self.keys.retain(|key| key.account != account);
        before - self.keys.len()
    }

    /// Whose key this is, if it is one that was issued and not taken back.
    pub fn account_of(&self, key: &str) -> Option<&str> {
        if !key.starts_with(KEY_PREFIX) {
            return None;
        }
        let hash = hash_of(key);
        self.keys
            .iter()
            .find(|issued| issued.hash == hash)
            .map(|issued| issued.account.as_str())
    }

    pub fn desk(&self, id: &str) -> Option<&Desk> {
        self.desks.iter().find(|desk| desk.id == id)
    }
}

/// Write a file whole: beside its name first, then moved over it, so that a reader never
/// sees half of one. It is left readable by its owner and its group and by no one else.
fn write_whole(path: &Path, value: &Value) -> Res<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut text = serde_json::to_string_pretty(value).map_err(|error| error.to_string())?;
    text.push('\n');
    let beside = path.with_extension("json.next");
    let said = |error: std::io::Error| format!("{}: {error}", path.display());
    std::fs::write(&beside, text).map_err(said)?;
    std::fs::set_permissions(&beside, std::fs::Permissions::from_mode(0o640)).map_err(said)?;
    std::fs::rename(&beside, path).map_err(said)
}

/// Who asks with a key: a partner or a desk, and the addresses that are its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub id: String,
    /// `None` for a desk.
    pub partner: Option<Partner>,
    pub accounts: Vec<Address>,
}

impl Account {
    pub fn kind(&self) -> &'static str {
        self.partner
            .as_ref()
            .map_or("desk", |partner| partner.kind.name())
    }

    pub fn holds(&self, address: &Address) -> bool {
        self.accounts.contains(address)
    }
}

/// The two files as the relayer holds them: read when it starts, and again when either has
/// changed. A file that cannot be read leaves what was read before in use, and says so once.
#[derive(Debug)]
pub struct Book {
    folder: PathBuf,
    partners: Partners,
    keys: Keys,
    stamps: (Option<SystemTime>, Option<SystemTime>),
    looked: Option<u64>,
    readings: u64,
    complaint: Option<String>,
}

impl Book {
    pub fn new(folder: PathBuf) -> Self {
        Book {
            folder,
            partners: Partners::default(),
            keys: Keys::default(),
            stamps: (None, None),
            looked: None,
            readings: 0,
            complaint: None,
        }
    }

    pub fn partners_path(&self) -> PathBuf {
        self.folder.join(PARTNERS_FILE)
    }

    pub fn keys_path(&self) -> PathBuf {
        self.folder.join(KEYS_FILE)
    }

    /// How many times the files have been read. It changes when what a key may do might have.
    pub fn readings(&self) -> u64 {
        self.readings
    }

    /// Read the files again if they have changed, at most once a second.
    pub fn refresh(&mut self, now: u64) {
        if self.looked == Some(now) {
            return;
        }
        self.looked = Some(now);
        let changed = |path: &Path| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
        };
        let stamps = (changed(&self.partners_path()), changed(&self.keys_path()));
        if stamps == self.stamps {
            return;
        }
        let read = Partners::load(&self.partners_path()).and_then(|partners| {
            let keys = Keys::load(&self.keys_path())?;
            // a desk and a partner of one name would share a key's rights
            if let Some(desk) = keys
                .desks
                .iter()
                .find(|desk| partners.get(&desk.id).is_some())
            {
                return Err(format!("{} is both a partner and a desk", desk.id));
            }
            Ok((partners, keys))
        });
        match read {
            Ok((partners, keys)) => {
                self.partners = partners;
                self.keys = keys;
                self.stamps = stamps;
                self.readings += 1;
                if self.complaint.take().is_some() {
                    eprintln!("perps-relayer: the partners and keys are read again");
                }
            }
            Err(error) => {
                if self.complaint.as_deref() != Some(error.as_str()) {
                    eprintln!("perps-relayer: the partners and keys are as they were: {error}");
                    self.complaint = Some(error);
                }
            }
        }
    }

    /// Whether a key with this hash is still one of `account`'s: it has not been taken back,
    /// and its partner or desk is still there.
    pub fn stands(&self, hash: &str, account: &str) -> bool {
        self.keys
            .keys
            .iter()
            .any(|issued| issued.hash == hash && issued.account == account)
            && self.account(account).is_some()
    }

    /// Who a key belongs to, and the key's hash, which is what its limits are counted under.
    pub fn who(&self, key: &str) -> Option<(Account, String)> {
        let id = self.keys.account_of(key)?;
        self.account(id).map(|account| (account, hash_of(key)))
    }

    /// A partner or a desk by its id.
    pub fn account(&self, id: &str) -> Option<Account> {
        if let Some(partner) = self.partners.get(id) {
            return Some(Account {
                id: id.to_string(),
                accounts: partner.accounts.clone(),
                partner: Some(partner.clone()),
            });
        }
        self.keys.desk(id).map(|desk| Account {
            id: id.to_string(),
            partner: None,
            accounts: desk.accounts.clone(),
        })
    }

    /// Every address that some partner or desk holds, with whose it is.
    pub fn held(&self) -> BTreeMap<[u8; 32], String> {
        let partners = self
            .partners
            .partners
            .iter()
            .flat_map(|partner| partner.accounts.iter().map(move |a| (a, &partner.id)));
        let desks = self
            .keys
            .desks
            .iter()
            .flat_map(|desk| desk.accounts.iter().map(move |a| (a, &desk.id)));
        partners
            .chain(desks)
            .map(|(account, id)| (account.to_bytes(), id.clone()))
            .collect()
    }

    pub fn ids(&self) -> BTreeSet<String> {
        self.partners
            .partners
            .iter()
            .map(|partner| partner.id.clone())
            .chain(self.keys.desks.iter().map(|desk| desk.id.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("perps-partners-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn the_registry_is_the_shape_the_ledger_reads() {
        let example: Value =
            serde_json::from_str(include_str!("../partners.example.json")).unwrap();
        let partners = Partners::from_json(&example).unwrap();
        assert_eq!(partners.partners.len(), 1);
        let broker = &partners.partners[0];
        assert_eq!(
            (broker.id.as_str(), broker.kind, broker.share),
            ("example-broker", Kind::IntroducingBroker, 0.25)
        );
        assert_eq!(broker.fee_holiday_until, None);
        assert_eq!(broker.accounts.len(), 1);
        // written back, it is the same file: these keys and no others
        assert_eq!(partners.to_json(), example);
        let entry = example["partners"][0].as_object().unwrap();
        let names: Vec<&str> = entry.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            ["accounts", "fee_holiday_until", "id", "kind", "share"]
        );
    }

    #[test]
    fn a_registry_that_is_not_one_is_refused_with_the_reason() {
        let with = |entry: Value| Partners::from_json(&json!({"partners": [entry]}));
        let good = json!({"id": "a-broker", "kind": "mga", "share": 0.3,
                          "fee_holiday_until": "2026-12-31", "accounts": [key(1).to_string()]});
        assert_eq!(
            with(good.clone()).unwrap().partners[0].fee_holiday_until,
            Some("2026-12-31".into())
        );
        for (name, value, says) in [
            ("id", json!("Not A Name"), "is not a name"),
            ("id", json!("../etc"), "is not a name"),
            ("kind", json!("bank"), "not a kind of partner"),
            ("share", json!(1.5), "from 0 to 1"),
            ("share", json!("0.3"), "from 0 to 1"),
            ("fee_holiday_until", json!("soon"), "is not a day"),
            ("fee_holiday_until", json!("2026-13-01"), "is not a day"),
            ("accounts", json!(["nobody"]), "is not an address"),
            (
                "accounts",
                json!([key(1).to_string(), key(1).to_string()]),
                "listed twice",
            ),
        ] {
            let mut entry = good.clone();
            entry[name] = value;
            let refused = with(entry).expect_err(name);
            assert!(refused.contains(says), "{refused}");
        }
        // one address is one partner's, and one name is one partner
        let mut second = good.clone();
        second["id"] = json!("b-broker");
        let both = Partners::from_json(&json!({"partners": [good.clone(), second]}));
        assert!(both.unwrap_err().contains("an account of both"));
        let twice = Partners::from_json(&json!({"partners": [good.clone(), good]}));
        assert!(twice.unwrap_err().contains("listed twice"));
        assert!(Partners::from_json(&json!({})).is_err());
    }

    #[test]
    fn a_key_is_kept_as_its_hash_and_found_by_it() {
        let mut keys = Keys::default();
        let first = keys.issue("example-broker", 100).unwrap();
        let second = keys.issue("example-broker", 200).unwrap();
        let other = keys.issue("a-desk", 300).unwrap();
        assert!(first.starts_with(KEY_PREFIX) && first.len() > 40);
        assert_ne!(first, second);
        // nothing that is kept holds the key or any part of it
        let kept = keys.to_json().to_string();
        for key in [&first, &second, &other] {
            assert!(!kept.contains(&key[KEY_PREFIX.len()..]), "{kept}");
            assert!(kept.contains(&hash_of(key)));
        }
        assert_eq!(keys.account_of(&first), Some("example-broker"));
        assert_eq!(keys.account_of(&other), Some("a-desk"));
        assert_eq!(keys.account_of("wk_guess"), None);
        assert_eq!(
            keys.account_of(&hash_of(&first)),
            None,
            "a hash is not a key"
        );
        assert_eq!(keys.account_of(""), None);
        // read back from what was written, and taken back
        let mut read = Keys::from_json(&keys.to_json()).unwrap();
        assert_eq!(read, keys);
        assert_eq!(read.revoke("example-broker"), 2);
        assert_eq!(read.account_of(&first), None);
        assert_eq!(read.account_of(&other), Some("a-desk"));
        assert!(Keys::from_json(&json!({"keys": [{"hash": "short", "account": "x"}]})).is_err());
    }

    #[test]
    fn the_relayer_reads_the_files_again_when_they_change() {
        let folder = folder("book");
        let mut book = Book::new(folder.clone());
        book.refresh(1);
        assert!(book.who("wk_anything").is_none());

        let mut partners = Partners::default();
        partners.partners.push(Partner {
            id: "example-mga".into(),
            kind: Kind::Mga,
            share: 0.3,
            fee_holiday_until: None,
            accounts: vec![key(1), key(2)],
        });
        partners.save(&book.partners_path()).unwrap();
        let mut keys = Keys::default();
        keys.desks.push(Desk {
            id: "a-desk".into(),
            accounts: vec![key(9)],
        });
        let partner_key = keys.issue("example-mga", 5).unwrap();
        let desk_key = keys.issue("a-desk", 5).unwrap();
        let stray = keys.issue("no-one", 5).unwrap();
        keys.save(&book.keys_path()).unwrap();

        // not within the same second as the last look
        book.refresh(1);
        assert!(book.who(&partner_key).is_none());
        book.refresh(2);
        let (account, hash) = book.who(&partner_key).expect("the partner");
        assert_eq!(
            (account.id.as_str(), account.kind()),
            ("example-mga", "mga")
        );
        assert_eq!(hash, hash_of(&partner_key));
        assert!(account.holds(&key(2)) && !account.holds(&key(9)));
        let (desk, _) = book.who(&desk_key).expect("the desk");
        assert_eq!((desk.kind(), desk.partner.is_none()), ("desk", true));
        assert!(
            book.who(&stray).is_none(),
            "a key of no account is no one's"
        );
        assert_eq!(book.held().len(), 3);
        assert_eq!(book.held()[&[9u8; 32]], "a-desk");

        // a file that cannot be read leaves the last reading in use
        std::fs::write(book.partners_path(), "{not json").unwrap();
        book.refresh(3);
        assert!(book.who(&partner_key).is_some());
        // and the files are their owner's and group's to read, and no one else's
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(book.keys_path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o640);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn each_kind_has_a_share_a_file_can_replace() {
        let terms = KindTerms::default();
        assert_eq!(terms.share.len(), 5);
        assert!(terms
            .share
            .values()
            .all(|share| (0.0..=1.0).contains(share)));
        let example: Value =
            serde_json::from_str(include_str!("../partner-kinds.example.json")).unwrap();
        assert_eq!(KindTerms::from_json(&example).unwrap(), terms);
        assert_eq!(terms.to_json(), example);
        let changed = KindTerms::from_json(&json!({"mga": {"share": 0.4}})).unwrap();
        assert_eq!(changed.share[&Kind::Mga], 0.4);
        assert_eq!(changed.share[&Kind::Software], 0.20);
        assert!(KindTerms::from_json(&json!({"bank": {"share": 0.4}})).is_err());
        assert!(KindTerms::from_json(&json!({"mga": {"share": 2}})).is_err());
        for kind in Kind::ALL {
            assert_eq!(Kind::parse(kind.name()), Ok(kind));
        }
    }
}
