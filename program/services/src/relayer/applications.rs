//! A desk's request to quote on the devnet test (`docs/makers_guide.md`): `POST
//! makers/apply`, signed with the desk's maker key, kept for the platform to read. Nothing is
//! admitted here: the platform admits a desk with its own key (`perps-setup admit`, or
//! `scripts/devnet/admit-maker.sh`), and only once Ben has read the request.
//!
//! A request holds the desk's maker address, the name the desk wants shown, its quoting key
//! if it has one, the time it signed, and the signature. It asks for nothing about a person,
//! and refuses a name that looks like an address for mail. The signature is the maker key's,
//! over [`message`], so no one can apply in another desk's name, and it is fresh for
//! [`FRESH_SECS`], so an old one cannot be sent again.

use std::io::Write as _;
use std::path::PathBuf;

use super::*;

/// How long a signed request stays good to send.
pub const FRESH_SECS: u64 = 600;
/// The most desks the file keeps a request for.
pub const APPLICATIONS_MOST: usize = 500;
/// The most requests taken in an hour, from everyone.
pub const HOURLY_MOST: usize = 30;
/// The longest name a desk may ask for.
pub const NAME_MOST: usize = 48;

/// What the maker key signs: every field of the request, one to a line.
pub fn message(maker: &str, name: &str, quoter: Option<&str>, at: u64) -> String {
    format!(
        "whether.market devnet maker application\nmaker: {maker}\nname: {name}\nquoter: {}\nat: {at}",
        quoter.unwrap_or("none")
    )
}

/// A name a page can show: letters, digits, spaces and a few marks, and nothing that could
/// be an address for mail or a link.
pub fn name_ok(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed.chars().count() <= NAME_MOST
        && trimmed == name
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " -.&'()".contains(c))
        && !name.contains("..")
}

/// Every desk's latest request, and the file they are kept in.
#[derive(Debug, Default)]
pub struct Applications {
    path: Option<PathBuf>,
    by_maker: BTreeMap<String, Value>,
    loaded: bool,
    times: VecDeque<u64>,
}

impl Applications {
    /// Keeps the requests in `path`, one to a line, read back when the relayer starts. A
    /// desk that asks again replaces its last request.
    pub fn kept_in(path: PathBuf) -> Self {
        Applications {
            path: Some(path),
            ..Applications::default()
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
            for line in text.lines() {
                if let Ok(value) = serde_json::from_str::<Value>(line) {
                    if let Some(maker) = value["maker"].as_str() {
                        self.by_maker.insert(maker.to_string(), value);
                    }
                }
            }
        }
    }

    /// The desk's latest request, without its signature.
    pub fn of(&mut self, maker: &str) -> Option<Value> {
        self.load();
        self.by_maker.get(maker).map(|value| {
            json!({"name": value["name"], "quoter": value["quoter"], "at": value["at"],
                   "received": value["received"]})
        })
    }

    /// Takes a signed request, `now` in seconds since 1970.
    pub fn apply(&mut self, now: u64, body: &Value) -> Answer {
        self.load();
        let Some(path) = self.path.clone() else {
            return Err(refuse(
                503,
                "closed",
                "This relayer takes no requests to quote.",
            ));
        };
        let maker = trader_of(body["maker"].as_str())
            .map_err(|_| refuse(400, "maker", "`maker` is not an address."))?;
        let name = body["name"]
            .as_str()
            .filter(|name| name_ok(name))
            .ok_or_else(|| {
                refuse(
                    400,
                    "name",
                    format!(
                        "`name` is 1 to {NAME_MOST} letters, digits, spaces or the marks - . & ' ( ), with nothing about a person in it."
                    ),
                )
            })?;
        let quoter = match &body["quoter"] {
            Value::Null => None,
            value => Some(
                trader_of(value.as_str())
                    .map_err(|_| refuse(400, "quoter", "`quoter` is not an address."))?,
            ),
        };
        if quoter == Some(maker) {
            return Err(refuse(
                400,
                "quoter",
                "A quoting key is a key of its own, not the maker key.",
            ));
        }
        let at = body["at"]
            .as_u64()
            .ok_or_else(|| refuse(400, "at", "`at` is the time it was signed, in seconds."))?;
        if at > now.saturating_add(60) || now.saturating_sub(at) > FRESH_SECS {
            return Err(refuse(
                400,
                "stale",
                format!(
                    "The request was signed more than {FRESH_SECS} seconds ago: sign it again."
                ),
            ));
        }
        let signature: [u8; 64] = body["signature"]
            .as_str()
            .and_then(|text| bs58::decode(text).into_vec().ok())
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| refuse(400, "signature", "`signature` is not a signature."))?;
        let quoter_text = quoter.map(|key| key.to_string());
        let text = message(&maker.to_string(), name, quoter_text.as_deref(), at);
        if !Signature::from(signature).verify(maker.as_ref(), text.as_bytes()) {
            return Err(refuse(
                403,
                "signature",
                "The signature is not the maker key's signature of this request.",
            ));
        }
        let key = maker.to_string();
        if !self.by_maker.contains_key(&key) && self.by_maker.len() >= APPLICATIONS_MOST {
            return Err(refuse(
                507,
                "full",
                "The test takes no more requests to quote for now.",
            ));
        }
        if !Relayer::within(&mut self.times, now, 3_600, HOURLY_MOST) {
            return Err(refuse(
                429,
                "busy",
                "Too many requests to quote this hour. Try again later.",
            ));
        }
        let kept = json!({"maker": key, "name": name, "quoter": quoter_text, "at": at,
                          "signature": bs58::encode(signature).into_string(), "received": now});
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut file| writeln!(file, "{kept}"))
            .map_err(|error| {
                eprintln!(
                    "perps-relayer: the requests to quote {}: {error}",
                    path.display()
                );
                refuse(
                    503,
                    "unwritten",
                    "The request could not be kept. Try again later.",
                )
            })?;
        self.times.push_back(now);
        self.by_maker.insert(key.clone(), kept);
        Ok(json!({"maker": key, "name": name, "received": now,
                  "next": "The platform reads each request and admits a desk with its own key. \
                           GET maker?address= shows when it has."}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_desk_name_is_a_name_and_nothing_about_a_person() {
        for good in [
            "Northwind Weather",
            "A&B Capital",
            "Desk 7 (test)",
            "O'Neill-Rhodes",
        ] {
            assert!(name_ok(good), "{good}");
        }
        for bad in [
            "",
            " padded",
            "ops@desk.example",
            "https://desk",
            "a..b",
            &"x".repeat(49),
        ] {
            assert!(!name_ok(bad), "{bad}");
        }
        let text = message("Maker", "Desk", None, 7);
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            [
                "whether.market devnet maker application",
                "maker: Maker",
                "name: Desk",
                "quoter: none",
                "at: 7"
            ]
        );
    }
}
