//! What the four programs share: their options, and how each reaches the chain.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use solana_address::Address;
use solana_keypair::Keypair;

use crate::client::Program;
use crate::keys;
use crate::rpc::{Rpc, Usage};
use crate::Res;

/// The options every program takes to reach the chain.
pub const CHAIN_OPTIONS: [&str; 3] = ["network", "program", "keypair"];
pub const CHAIN_USAGE: &str = "\
  --network devnet|localnet   the cluster this is set up for. The RPC's genesis hash is checked
                              against it before anything is sent, and mainnet is never allowed.
  --program ADDRESS           the perps program
  --keypair FILE              the key this signs with, its owner's alone to read
  The RPC's address is read from WHETHER_RPC_URL and never printed. WHETHER_RPC_URLS names
  several, in order, separated by commas: a request that cannot reach one goes to the next.";

pub struct Args {
    values: BTreeMap<String, String>,
    switches: Vec<String>,
}

impl Args {
    /// `--name value` pairs and bare `--switch`es, from the words after the program's name.
    pub fn parse(raw: &[String], options: &[&str], switches: &[&str]) -> Res<Self> {
        let mut args = Args {
            values: BTreeMap::new(),
            switches: Vec::new(),
        };
        let mut words = raw.iter();
        while let Some(word) = words.next() {
            let name = word
                .strip_prefix("--")
                .ok_or(format!("`{word}` is not an option"))?;
            if switches.contains(&name) {
                args.switches.push(name.to_string());
            } else if options.contains(&name) {
                let value = words.next().ok_or(format!("`--{name}` needs a value"))?;
                args.values.insert(name.to_string(), value.clone());
            } else {
                return Err(format!("`--{name}` is not an option of this program"));
            }
        }
        Ok(args)
    }

    pub fn has(&self, switch: &str) -> bool {
        self.switches.iter().any(|have| have == switch)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    pub fn need(&self, name: &str) -> Res<&str> {
        self.get(name).ok_or(format!("`--{name}` is needed"))
    }

    pub fn path(&self, name: &str) -> Res<PathBuf> {
        self.need(name).map(PathBuf::from)
    }

    pub fn address(&self, name: &str) -> Res<Address> {
        address(self.need(name)?).map_err(|error| format!("`--{name}`: {error}"))
    }

    pub fn number<T: std::str::FromStr>(&self, name: &str, default: T) -> Res<T> {
        match self.get(name) {
            Some(text) => text
                .parse()
                .map_err(|_| format!("`--{name} {text}` is not a number")),
            None => Ok(default),
        }
    }

    /// An amount of money in whole units, as raw money.
    pub fn money(&self, name: &str) -> Res<i64> {
        let text = self.need(name)?;
        let units: f64 = text
            .parse()
            .ok()
            .filter(|n: &f64| n.is_finite() && *n >= 0.0)
            .ok_or(format!("`--{name} {text}` is not an amount of money"))?;
        Ok((units * 1e6).round() as i64)
    }
}

pub fn address(text: &str) -> Res<Address> {
    let bytes: [u8; 32] = bs58::decode(text)
        .into_vec()
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(format!("`{text}` is not an address"))?;
    Ok(Address::new_from_array(bytes))
}

/// The chain, the program and the key, from the options every program takes. The cluster is
/// checked before this returns.
pub fn connect(args: &Args) -> Res<(Rpc, Program, Keypair)> {
    let key = keys::load(&args.path("keypair")?)?;
    let (rpc, program) = connect_to_read(args)?;
    Ok((rpc, program, key))
}

/// The chain and the program, for a step that only reads and so needs no key. The cluster
/// is checked before this returns.
pub fn connect_to_read(args: &Args) -> Res<(Rpc, Program)> {
    let program = Program {
        id: args.address("program")?,
    };
    let rpc = Rpc::from_environment(args.need("network")?)?;
    Ok((rpc, program))
}

/// What a service that runs without end says of its errors: each one once. A chain that is
/// down for an hour is one line in the journal and not one a second.
#[derive(Debug, Default)]
pub struct Complaints {
    last: Option<String>,
}

impl Complaints {
    /// Whether this error is news: it is not the one last said.
    pub fn news(&mut self, error: &str) -> bool {
        if self.last.as_deref() == Some(error) {
            return false;
        }
        self.last = Some(error.to_string());
        true
    }

    /// A turn went well. True if the one before it did not, so that can be said once too.
    pub fn over(&mut self) -> bool {
        self.last.take().is_some()
    }
}

/// Says once an hour what a service asked of the RPC since it last said, so that the journal
/// shows what the service costs on an RPC that counts requests.
pub struct Meter {
    every: Duration,
    said: Instant,
    before: Usage,
}

impl Meter {
    pub fn new(rpc: &Rpc) -> Self {
        Self::every(rpc, Duration::from_secs(3_600))
    }

    pub fn every(rpc: &Rpc, every: Duration) -> Self {
        Meter {
            every,
            said: Instant::now(),
            before: rpc.usage(),
        }
    }

    /// The line to say, when one is due.
    pub fn due(&mut self, rpc: &Rpc) -> Option<String> {
        let since = self.said.elapsed();
        if since < self.every {
            return None;
        }
        let now = rpc.usage();
        let used = now.since(&self.before);
        self.before = now;
        self.said = Instant::now();
        Some(format!(
            "the RPC was asked {} in the last {} minute(s)",
            used.line(),
            (since.as_secs() / 60).max(1)
        ))
    }
}

/// The time now, in nanoseconds since 1970.
pub fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64)
}

/// Run a program's `main`: print what stopped it, and exit 2.
pub fn run(name: &str, main: impl FnOnce(&[String]) -> Res<()>) -> std::process::ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    match main(&raw) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{name}: {error}");
            std::process::ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn options_are_read_and_mistakes_are_named() {
        let args = Args::parse(
            &words("--network devnet --amount 2.5 --once --every-secs 30"),
            &["network", "amount", "every-secs", "program"],
            &["once"],
        )
        .unwrap();
        assert_eq!(args.get("network"), Some("devnet"));
        assert!(args.has("once") && !args.has("twice"));
        assert_eq!(args.money("amount"), Ok(2_500_000));
        assert_eq!(args.number("every-secs", 5u64), Ok(30));
        assert_eq!(args.number("absent", 5u64), Ok(5));
        assert!(args.need("program").unwrap_err().contains("is needed"));
        for (raw, says) in [
            ("network devnet", "is not an option"),
            ("--speed 9", "is not an option of this program"),
            ("--network", "needs a value"),
        ] {
            let refused = Args::parse(&words(raw), &["network"], &[]).err().unwrap();
            assert!(refused.contains(says), "{refused}");
        }
        let bad = Args::parse(
            &words("--amount much --program xyz"),
            &["amount", "program"],
            &[],
        )
        .unwrap();
        assert!(bad.money("amount").is_err());
        assert!(bad.address("program").is_err());
        assert_eq!(
            address("11111111111111111111111111111111"),
            Ok(Address::new_from_array([0; 32]))
        );
    }

    #[test]
    fn an_error_is_said_once_until_it_changes_or_is_over() {
        let mut complaints = Complaints::default();
        assert!(!complaints.over());
        assert!(complaints.news("the RPC is down"));
        assert!(!complaints.news("the RPC is down"));
        assert!(complaints.news("the registry cannot be read"));
        assert!(!complaints.news("the registry cannot be read"));
        assert!(complaints.over());
        assert!(!complaints.over());
        assert!(complaints.news("the registry cannot be read"));
    }
}
