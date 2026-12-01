//! Solana's JSON-RPC, as much of it as the services use, over HTTP.
//!
//! Two rules are kept here and nowhere else. The cluster is checked by its genesis hash
//! before anything is sent: Solana devnet, or a local validator, and never mainnet or
//! testnet, whatever address the service was pointed at. And the address is a secret, since
//! a hosted RPC's address carries its key: it is read from the environment, never printed,
//! and cut out of any error that would repeat it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Value};
use solana_address::Address;
use solana_hash::Hash;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_message::Message;
use solana_signer::Signer;
use solana_transaction::Transaction;

use crate::chain::{signing, wire, Account, Chain, Landed};
use crate::Res;

/// The clusters' genesis hashes. Devnet is the one public cluster a service may be on.
pub const DEVNET_GENESIS: &str = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
pub const MAINNET_GENESIS: &str = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
pub const TESTNET_GENESIS: &str = "4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY";

pub const DEVNET: &str = "devnet";
pub const LOCALNET: &str = "localnet";

/// The variable the RPC's address is read from.
pub const RPC_VARIABLE: &str = "WHETHER_RPC_URL";
/// The variable that names several RPCs, in order, separated by commas: a request that cannot
/// reach one goes to the next. Where it is set it is used in place of [`RPC_VARIABLE`].
pub const RPCS_VARIABLE: &str = "WHETHER_RPC_URLS";

/// Whether `genesis` is a cluster a service set up for `network` may send to.
pub fn cluster_allowed(network: &str, genesis: &str) -> Res<()> {
    let public = [DEVNET_GENESIS, MAINNET_GENESIS, TESTNET_GENESIS];
    match network {
        DEVNET if genesis == DEVNET_GENESIS => Ok(()),
        DEVNET => Err(format!(
            "this is set up for {DEVNET} and the RPC is another cluster (genesis {genesis}). \
             Nothing was sent."
        )),
        LOCALNET if !public.contains(&genesis) => Ok(()),
        LOCALNET => Err(format!(
            "this is set up for a {LOCALNET} and the RPC is a public cluster (genesis \
             {genesis}). Nothing was sent."
        )),
        other => Err(format!(
            "`{other}` is not a network: it is {DEVNET} or {LOCALNET}"
        )),
    }
}

/// How long a blockhash is used for before another is asked for. The chain takes one for
/// about a minute, so a transaction signed with one this old still has most of that.
const BLOCKHASH_KEPT: Duration = Duration::from_secs(15);

/// How long after a transaction is sent the chain is asked for it, and how long between
/// asking again. A cluster confirms in about a second, so the first look is usually the only
/// one. While more transactions are still to be sent the looks are further apart: one look
/// asks for everything that is waiting, so it is worth letting a few gather.
const LOOK_EVERY: Duration = Duration::from_millis(900);
const LOOK_WHILE_SENDING: Duration = Duration::from_millis(2_100);

/// The shortest time between two transactions sent in a row. A free plan of a hosted RPC
/// takes one a second.
const SEND_GAP: Duration = Duration::from_millis(1_050);

/// How many transactions sent in a row may be waiting for the chain at once.
const IN_FLIGHT: usize = 24;

/// A transaction the chain has not confirmed is sent again, the same bytes, after this long:
/// a node may drop one it could not pass on. It is never signed again while it could still
/// land, because then both could.
const SEND_AGAIN: Duration = Duration::from_secs(4);

/// Once a transaction has been waited for as long as [`Rpc::patience`], the chain's height is
/// asked for this often, to learn whether its blockhash has run out.
const HEIGHT_EVERY: Duration = Duration::from_secs(5);

/// A transaction is not waited for longer than this, whatever the chain's height.
const LONGEST_WAIT: Duration = Duration::from_secs(180);

/// A node that is behind the chain this client has already seen is asked again this often,
/// and this many times, before the reading fails.
const BEHIND_WAIT: Duration = Duration::from_millis(500);
const BEHIND_TRIES: usize = 4;

/// The longest pause after an RPC says it is asked too often, when it does not say how long.
const LONGEST_PAUSE: Duration = Duration::from_secs(8);

/// What one request costs in a hosted RPC's credits, as Helius's price list had them on 24
/// November 2026: ten for all the accounts of a program, one for anything else asked here.
pub fn credits(method: &str) -> u64 {
    match method {
        "getProgramAccounts" => 10,
        _ => 1,
    }
}

/// What has been asked of an RPC: how often each method, and how often it said "too often".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub by_method: BTreeMap<String, u64>,
    pub throttled: u64,
    /// How often a request moved on to another RPC because the one it asked first did not
    /// answer.
    pub failovers: u64,
}

impl Usage {
    pub fn requests(&self) -> u64 {
        self.by_method.values().sum()
    }

    pub fn credits(&self) -> u64 {
        self.by_method
            .iter()
            .map(|(method, count)| credits(method) * count)
            .sum()
    }

    /// What was asked since `before`, an earlier reading of the same client.
    pub fn since(&self, before: &Usage) -> Usage {
        Usage {
            by_method: self
                .by_method
                .iter()
                .map(|(method, count)| {
                    let earlier = before.by_method.get(method).copied().unwrap_or(0);
                    (method.clone(), count.saturating_sub(earlier))
                })
                .filter(|(_, count)| *count > 0)
                .collect(),
            throttled: self.throttled.saturating_sub(before.throttled),
            failovers: self.failovers.saturating_sub(before.failovers),
        }
    }

    /// One line for a journal: the requests, what they cost, and the methods, the most
    /// asked first.
    pub fn line(&self) -> String {
        let mut methods: Vec<(&String, &u64)> = self.by_method.iter().collect();
        methods.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        let listed: Vec<String> = methods
            .iter()
            .map(|(method, count)| format!("{method} {count}"))
            .collect();
        let throttled = match self.throttled {
            0 => String::new(),
            times => format!(", told to slow down {times} time(s)"),
        } + &match self.failovers {
            0 => String::new(),
            times => format!(", moved to another RPC {times} time(s)"),
        };
        format!(
            "{} request(s), about {} credit(s){}{}",
            self.requests(),
            self.credits(),
            if listed.is_empty() {
                String::new()
            } else {
                format!(" ({})", listed.join(", "))
            },
            throttled,
        )
    }
}

/// The RPCs named in a list separated by commas, blanks left out.
pub fn urls_in(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_string)
        .collect()
}

pub struct Rpc {
    /// The RPCs, in the order they are tried, each checked to be the right cluster, and the one
    /// that answered last, which is asked first.
    urls: Vec<String>,
    active: AtomicUsize,
    agent: ureq::Agent,
    /// How long a transaction is waited for, and how long an RPC that says it is asked too
    /// often is asked again.
    pub patience: Duration,
    /// The shortest time between two transactions sent in a row.
    pub send_gap: Duration,
    usage: Mutex<Usage>,
    /// The blockhash in use, with the transactions signed with it.
    blockhash: Option<Kept>,
    signed: BTreeSet<String>,
    /// The newest slot this client has seen the chain at: the slot of the newest transaction
    /// it was told of, or of one of its own that landed. A hosted RPC answers from several
    /// nodes and one may be behind another, so every reading names this slot and a node that
    /// has not reached it refuses. Without it, a service could be told of a transaction by
    /// one node, read the chain from before it at another, and rest on what it read.
    seen: AtomicU64,
}

/// A blockhash, when it was read, and the last block height a transaction signed with it can
/// land at.
#[derive(Debug, Clone, Copy)]
struct Kept {
    hash: [u8; 32],
    read: Instant,
    last_valid: Option<u64>,
}

/// A transaction that was sent and is waited for.
struct Sent {
    /// Which of the caller's transactions it is.
    index: usize,
    signature: String,
    /// The signed bytes, as they are sent.
    wire: String,
    first: Instant,
    last: Instant,
    last_valid: Option<u64>,
    /// Its blockhash has run out. One more look, and it is given up.
    expired: bool,
}

impl Rpc {
    /// A client for the cluster at `url`, once the cluster has been checked against
    /// `network`. Nothing can be sent through a client this refuses to make.
    pub fn connect(url: &str, network: &str) -> Res<Self> {
        Self::connect_any(&[url.to_string()], network)
    }

    /// A client for several RPCs, tried in order, once each has been checked against
    /// `network`. One that cannot be reached is left out and said; one that is another cluster
    /// refuses the whole list, since it means the list is wrong. At least one must answer.
    pub fn connect_any(urls: &[String], network: &str) -> Res<Self> {
        let mut good = Vec::new();
        let mut missed = 0;
        for url in urls {
            let one = Self::at(url);
            match one.call("getGenesisHash", json!([])) {
                Ok(genesis) => {
                    cluster_allowed(
                        network,
                        genesis.as_str().ok_or("an RPC gave no genesis hash")?,
                    )?;
                    good.push(url.clone());
                }
                Err(error) => {
                    missed += 1;
                    eprintln!("RPC {} of {} is not answering: {error}", missed, urls.len());
                }
            }
        }
        if good.is_empty() {
            return Err(format!("none of the {} RPC(s) answered", urls.len()));
        }
        let mut rpc = Self::at(&good[0]);
        rpc.urls = good;
        Ok(rpc)
    }

    /// A client for `url`, with the cluster not yet checked.
    fn at(url: &str) -> Self {
        Rpc {
            urls: vec![url.to_string()],
            active: AtomicUsize::new(0),
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(30))
                .build(),
            patience: Duration::from_secs(60),
            send_gap: SEND_GAP,
            usage: Mutex::new(Usage::default()),
            blockhash: None,
            signed: BTreeSet::new(),
            seen: AtomicU64::new(0),
        }
    }

    /// A client for the address in [`RPC_VARIABLE`].
    pub fn from_environment(network: &str) -> Res<Self> {
        if let Some(listed) = std::env::var(RPCS_VARIABLE)
            .ok()
            .map(|text| urls_in(&text))
            .filter(|urls| !urls.is_empty())
        {
            return Self::connect_any(&listed, network);
        }
        let url = std::env::var(RPC_VARIABLE)
            .ok()
            .filter(|url| !url.trim().is_empty())
            .ok_or(format!(
                "{RPC_VARIABLE} is not set: the RPC's address is read from it"
            ))?;
        Self::connect(url.trim(), network)
    }

    /// An error's words, with the RPC's address cut out of them.
    fn hide(&self, words: String) -> String {
        self.urls
            .iter()
            .fold(words, |words, url| words.replace(url, "the RPC"))
    }

    /// How many RPCs this client can move between.
    pub fn rpcs(&self) -> usize {
        self.urls.len()
    }

    /// What has been asked of the RPC since this client was made.
    pub fn usage(&self) -> Usage {
        self.usage
            .lock()
            .map(|usage| usage.clone())
            .unwrap_or_default()
    }

    fn count(&self, note: impl FnOnce(&mut Usage)) {
        if let Ok(mut usage) = self.usage.lock() {
            note(&mut usage);
        }
    }

    /// One request. An RPC that answers "too many requests" is waited on, for as long as it
    /// says or a little longer each time, and asked again until [`Rpc::patience`] is spent.
    /// Each asking counts: a hosted RPC counts the ones it turns away too.
    ///
    /// With several RPCs, one that cannot be reached, or answers with a server's error, is
    /// passed over for the next, and the one that answers is asked first from then on. An
    /// answer the chain gave, an error in it included, is never asked again elsewhere.
    pub fn call(&self, method: &str, params: Value) -> Res<Value> {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let first = self.active.load(Ordering::Relaxed);
        let mut last_error = String::new();
        let mut answer = None;
        for turn in 0..self.urls.len() {
            let at = (first + turn) % self.urls.len();
            match self.call_one(&self.urls[at], method, &request) {
                Ok(value) => {
                    if at != first {
                        self.active.store(at, Ordering::Relaxed);
                        self.count(|usage| usage.failovers += 1);
                    }
                    answer = Some(value);
                    break;
                }
                Err(error) => last_error = error,
            }
        }
        let answer = answer.ok_or_else(|| self.hide(last_error))?;
        if let Some(error) = answer.get("error").filter(|error| !error.is_null()) {
            return Err(self.hide(format!("{method}: {error}")));
        }
        Ok(answer["result"].clone())
    }

    /// One request to one RPC, waited on while it says it is asked too often. An error is one
    /// of the RPC itself: it could not be reached, or it failed as a server.
    fn call_one(&self, url: &str, method: &str, request: &Value) -> Res<Value> {
        let asked = Instant::now();
        let mut pause = Duration::from_secs(1);
        loop {
            self.count(|usage| *usage.by_method.entry(method.to_string()).or_insert(0) += 1);
            match self.agent.post(url).send_json(request) {
                Ok(response) => {
                    return response
                        .into_json()
                        .map_err(|error| self.hide(format!("{method}: {error}")))
                }
                Err(ureq::Error::Status(429, response)) if asked.elapsed() < self.patience => {
                    self.count(|usage| usage.throttled += 1);
                    let told = response
                        .header("Retry-After")
                        .and_then(|seconds| seconds.trim().parse::<u64>().ok())
                        .map(Duration::from_secs);
                    std::thread::sleep(told.unwrap_or(pause).min(self.patience));
                    pause = (pause * 2).min(LONGEST_PAUSE);
                }
                Err(error) => return Err(self.hide(format!("{method}: {error}"))),
            }
        }
    }

    /// Notes that the chain has reached `slot`.
    fn saw(&self, slot: u64) {
        self.seen.fetch_max(slot, Ordering::Relaxed);
    }

    /// A reading's options, with the newest slot this client has seen: the answer must not
    /// be from before it.
    fn fresh(&self, mut options: Value) -> Value {
        let seen = self.seen.load(Ordering::Relaxed);
        if seen > 0 {
            options["minContextSlot"] = json!(seen);
        }
        options
    }

    /// A request whose answer must not be older than what this client has seen. A node that
    /// has not reached that slot says so, and is asked again a few times: it is usually a
    /// slot or two behind. If it stays behind the reading fails, and the caller's next turn
    /// tries again.
    fn read(&self, method: &str, params: Value) -> Res<Value> {
        let mut tries = 0;
        loop {
            match self.call(method, params.clone()) {
                Err(error) if error.contains("-32016") && tries < BEHIND_TRIES => {
                    tries += 1;
                    std::thread::sleep(BEHIND_WAIT);
                }
                Err(error) if error.contains("-32016") => {
                    return Err(format!(
                        "{method}: the RPC is behind the chain it showed a moment ago"
                    ))
                }
                other => return other,
            }
        }
    }

    /// What a status says of a transaction: nothing until the chain has confirmed it, then
    /// that it ran, or its error. A status is a small answer where the transaction itself is
    /// a large one, so it is what is asked while waiting. A transaction the chain ran comes
    /// back without its logs. One it refused is read whole, because its logs say why.
    fn outcome(&self, signature: &str, status: &Value) -> Res<Option<Landed>> {
        if !matches!(
            status["confirmationStatus"].as_str(),
            Some("confirmed" | "finalized")
        ) {
            return Ok(None);
        }
        let slot = status["slot"].as_u64().ok_or("a status with no slot")?;
        self.saw(slot);
        if status["err"].is_null() {
            return Ok(Some(Landed {
                signature: signature.to_string(),
                slot,
                error: None,
                logs: Vec::new(),
            }));
        }
        Ok(Some(match self.landed(signature)? {
            Some(landed) => landed,
            // confirmed, and the RPC cannot give the transaction yet: its error is enough
            None => Landed {
                signature: signature.to_string(),
                slot,
                error: Some(status["err"].to_string()),
                logs: Vec::new(),
            },
        }))
    }

    /// The statuses of several transactions, in one request for each 256 of them. `history`
    /// has the RPC look past its recent statuses, which it keeps for a couple of minutes.
    fn statuses(&self, signatures: &[&str], history: bool) -> Res<Vec<Value>> {
        let mut all = Vec::with_capacity(signatures.len());
        for some in signatures.chunks(256) {
            let found = self.call(
                "getSignatureStatuses",
                json!([some, {"searchTransactionHistory": history}]),
            )?;
            let statuses = found["value"]
                .as_array()
                .filter(|statuses| statuses.len() == some.len())
                .ok_or("the RPC gave no status for a transaction it was asked about")?;
            all.extend(statuses.iter().cloned());
        }
        Ok(all)
    }

    /// Hands the chain a transaction's signed bytes. The same bytes may be handed over more
    /// than once: they are one transaction.
    fn broadcast(&self, wire: &str) -> Res<()> {
        // not simulated first: a transaction the chain refuses must land and say why, since
        // its refusal is what the caller acts on
        self.call(
            "sendTransaction",
            json!([wire, {"encoding": "base64", "skipPreflight": true,
                          "preflightCommitment": "confirmed", "maxRetries": 5}]),
        )
        .map(|_| ())
    }

    /// The instructions as a signed transaction, and the last block height it can land at.
    fn sign(
        &mut self,
        instructions: &[Instruction],
        payer: &Keypair,
        keys: &[&Keypair],
    ) -> Res<(Transaction, Option<u64>)> {
        let message = Message::new(instructions, Some(&payer.pubkey()));
        let mut transaction = Transaction::new(keys, message.clone(), self.blockhash()?);
        let known = |transaction: &Transaction| {
            transaction
                .signatures
                .first()
                .map(|signature| signature.to_string())
        };
        // The same instructions under the same blockhash are the same transaction, and the
        // chain would answer with what became of the first. A second asking is a new one.
        if known(&transaction).is_some_and(|signature| self.signed.contains(&signature)) {
            self.blockhash = None;
            transaction = Transaction::new(keys, message, self.blockhash()?);
        }
        Ok((transaction, self.blockhash.and_then(|kept| kept.last_valid)))
    }

    /// Sends a signed transaction and gives what is needed to wait for it.
    fn launch(
        &mut self,
        index: usize,
        transaction: &Transaction,
        last_valid: Option<u64>,
    ) -> Res<Sent> {
        let signature = transaction
            .signatures
            .first()
            .ok_or("a transaction with no signature")?
            .to_string();
        let wire = base64::engine::general_purpose::STANDARD.encode(wire(transaction));
        self.broadcast(&wire)?;
        self.signed.insert(signature.clone());
        let now = Instant::now();
        Ok(Sent {
            index,
            signature,
            wire,
            first: now,
            last: now,
            last_valid,
            expired: false,
        })
    }

    /// One look at every transaction that is waited for: one request for all their statuses.
    /// Each one the chain has answered for is put in `results`. One that is still waiting is
    /// sent again, the same bytes, if it has waited long enough, and is given up once its
    /// blockhash has run out and a last look still does not find it. Returns those still
    /// waiting.
    fn look(
        &mut self,
        waiting: Vec<Sent>,
        results: &mut [Option<Res<Landed>>],
        height_asked: &mut Option<Instant>,
    ) -> Vec<Sent> {
        // a transaction about to be given up is looked for in the RPC's history too
        let history = waiting.iter().any(|sent| sent.expired);
        let signatures: Vec<&str> = waiting.iter().map(|sent| sent.signature.as_str()).collect();
        let found = match self.statuses(&signatures, history) {
            Ok(found) => found,
            Err(error) => {
                for sent in &waiting {
                    results[sent.index] = Some(Err(error.clone()));
                }
                return Vec::new();
            }
        };
        let mut still = Vec::new();
        for (sent, status) in waiting.into_iter().zip(found) {
            match self.outcome(&sent.signature, &status) {
                Ok(Some(landed)) => results[sent.index] = Some(Ok(landed)),
                Ok(None) => still.push(sent),
                Err(error) => results[sent.index] = Some(Err(error)),
            }
        }
        if still.is_empty() {
            return still;
        }
        // has any blockhash run out? Asked only once something has waited a long time.
        let patience = self.patience;
        let long = still
            .iter()
            .any(|sent| sent.last_valid.is_some() && sent.first.elapsed() >= patience);
        let height = if long && height_asked.is_none_or(|at| at.elapsed() >= HEIGHT_EVERY) {
            *height_asked = Some(Instant::now());
            self.call("getBlockHeight", json!([{"commitment": "confirmed"}]))
                .ok()
                .and_then(|height| height.as_u64())
        } else {
            None
        };
        let mut waiting = Vec::new();
        let mut again = 0;
        for mut sent in still {
            let waited = sent.first.elapsed();
            if sent.expired {
                results[sent.index] = Some(Err(format!(
                    "{} was sent and the chain did not take it in {} seconds",
                    sent.signature,
                    waited.as_secs()
                )));
                continue;
            }
            sent.expired = waited > LONGEST_WAIT
                || match (sent.last_valid, height) {
                    (Some(last), Some(height)) => waited >= patience && height > last,
                    (Some(_), None) => false,
                    (None, _) => waited > patience,
                };
            // sent again while it can still land: a few at a look, so that a look stays short
            if !sent.expired && sent.last.elapsed() >= SEND_AGAIN && again < 3 {
                again += 1;
                let _ = self.broadcast(&sent.wire);
                sent.last = Instant::now();
            }
            waiting.push(sent);
        }
        waiting
    }

    /// A transaction as the chain holds it, once it does.
    fn landed(&self, signature: &str) -> Res<Option<Landed>> {
        let found = self.call(
            "getTransaction",
            json!([signature, {"encoding": "json", "commitment": "confirmed",
                               "maxSupportedTransactionVersion": 0}]),
        )?;
        if found.is_null() {
            return Ok(None);
        }
        let meta = &found["meta"];
        let slot = found["slot"].as_u64().ok_or("a transaction with no slot")?;
        self.saw(slot);
        Ok(Some(Landed {
            signature: signature.to_string(),
            slot,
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
        }))
    }
}

fn address_of(text: &str) -> Res<Address> {
    let bytes: [u8; 32] = bs58::decode(text)
        .into_vec()
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(format!("`{text}` is not an address"))?;
    Ok(Address::new_from_array(bytes))
}

fn data_of(value: &Value) -> Res<Vec<u8>> {
    let text = value[0].as_str().ok_or("an account with no data")?;
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|_| "an account whose data is not base64".to_string())
}

fn account_of(value: &Value) -> Res<Account> {
    Ok(Account {
        lamports: value["lamports"]
            .as_u64()
            .ok_or("an account with no lamports")?,
        owner: address_of(value["owner"].as_str().ok_or("an account with no owner")?)?,
        data: data_of(&value["data"])?,
    })
}

impl Chain for Rpc {
    fn slot(&mut self) -> Res<u64> {
        let slot = self
            .read(
                "getSlot",
                json!([self.fresh(json!({"commitment": "confirmed"}))]),
            )?
            .as_u64()
            .ok_or("the RPC gave no slot")?;
        self.saw(slot);
        Ok(slot)
    }

    fn account(&mut self, address: &Address) -> Res<Option<Account>> {
        let found = self.read(
            "getAccountInfo",
            json!([
                address.to_string(),
                self.fresh(json!({"encoding": "base64", "commitment": "confirmed"}))
            ]),
        )?;
        match &found["value"] {
            Value::Null => Ok(None),
            value => account_of(value).map(Some),
        }
    }

    fn accounts(&mut self, addresses: &[Address]) -> Res<Vec<Option<Account>>> {
        let mut all = Vec::with_capacity(addresses.len());
        // a hundred to a request, which is what the RPC takes
        for some in addresses.chunks(100) {
            let named: Vec<String> = some.iter().map(Address::to_string).collect();
            let found = self.read(
                "getMultipleAccounts",
                json!([
                    named,
                    self.fresh(json!({"encoding": "base64", "commitment": "confirmed"}))
                ]),
            )?;
            let values = found["value"]
                .as_array()
                .filter(|values| values.len() == some.len())
                .ok_or("the RPC did not answer for every account it was asked about")?;
            for value in values {
                all.push(if value.is_null() {
                    None
                } else {
                    Some(account_of(value)?)
                });
            }
        }
        Ok(all)
    }

    fn program_accounts(
        &mut self,
        program: &Address,
        head: &[u8],
        len: usize,
    ) -> Res<Vec<(Address, Vec<u8>)>> {
        let found = self.read(
            "getProgramAccounts",
            json!([
                program.to_string(),
                self.fresh(json!({
                    "encoding": "base64", "commitment": "confirmed",
                    "filters": [
                        {"dataSize": len},
                        {"memcmp": {"offset": 0, "bytes": bs58::encode(head).into_string()}},
                    ],
                }))
            ]),
        )?;
        found
            .as_array()
            .ok_or("the RPC gave no list of accounts")?
            .iter()
            .map(|item| {
                Ok((
                    address_of(
                        item["pubkey"]
                            .as_str()
                            .ok_or("an account with no address")?,
                    )?,
                    data_of(&item["account"]["data"])?,
                ))
            })
            .collect()
    }

    fn owned(&mut self, program: &Address) -> Res<Vec<(Address, Vec<u8>)>> {
        let found = self.read(
            "getProgramAccounts",
            json!([
                program.to_string(),
                self.fresh(json!({"encoding": "base64", "commitment": "confirmed"}))
            ]),
        )?;
        found
            .as_array()
            .ok_or("the RPC gave no list of accounts")?
            .iter()
            .map(|item| {
                Ok((
                    address_of(
                        item["pubkey"]
                            .as_str()
                            .ok_or("an account with no address")?,
                    )?,
                    data_of(&item["account"]["data"])?,
                ))
            })
            .collect()
    }

    fn newest(&mut self, address: &Address) -> Res<Option<String>> {
        let listed = self.read(
            "getSignaturesForAddress",
            json!([
                address.to_string(),
                self.fresh(json!({"limit": 1, "commitment": "confirmed"}))
            ]),
        )?;
        let first = listed
            .as_array()
            .ok_or("the RPC gave no list of signatures")?
            .first();
        match first {
            None => Ok(None),
            Some(item) => {
                // what is read next must hold this transaction
                if let Some(slot) = item["slot"].as_u64() {
                    self.saw(slot);
                }
                Ok(Some(
                    item["signature"]
                        .as_str()
                        .ok_or("the RPC listed a transaction with no signature")?
                        .to_string(),
                ))
            }
        }
    }

    fn token_accounts(&mut self, owner: &Address, mint: &Address) -> Res<Vec<Address>> {
        let found = self.read(
            "getTokenAccountsByOwner",
            json!([
                owner.to_string(),
                {"mint": mint.to_string()},
                self.fresh(json!({"encoding": "base64", "commitment": "confirmed"}))
            ]),
        )?;
        found["value"]
            .as_array()
            .ok_or("the RPC gave no list of token accounts")?
            .iter()
            .map(|item| {
                address_of(
                    item["pubkey"]
                        .as_str()
                        .ok_or("an account with no address")?,
                )
            })
            .collect()
    }

    fn blockhash(&mut self) -> Res<Hash> {
        if let Some(kept) = self.blockhash {
            if kept.read.elapsed() < BLOCKHASH_KEPT {
                return Ok(Hash::new_from_array(kept.hash));
            }
        }
        let found = self.call("getLatestBlockhash", json!([{"commitment": "confirmed"}]))?;
        let text = found["value"]["blockhash"]
            .as_str()
            .ok_or("the RPC gave no blockhash")?;
        let bytes: [u8; 32] = bs58::decode(text)
            .into_vec()
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or("the RPC's blockhash is not one")?;
        self.blockhash = Some(Kept {
            hash: bytes,
            read: Instant::now(),
            last_valid: found["value"]["lastValidBlockHeight"].as_u64(),
        });
        self.signed.clear();
        Ok(Hash::new_from_array(bytes))
    }

    fn send(
        &mut self,
        instructions: &[Instruction],
        payer: &Keypair,
        signers: &[&Keypair],
    ) -> Res<Landed> {
        self.send_each(&[instructions.to_vec()], payer, signers)
            .pop()
            .unwrap_or(Err("nothing was sent".into()))
    }

    /// The transactions are sent in a row, no faster than [`Rpc::send_gap`], and waited for
    /// together: one request asks for the statuses of all that are waiting. That is about
    /// half the requests of sending and waiting for each in turn.
    fn send_each(
        &mut self,
        batches: &[Vec<Instruction>],
        payer: &Keypair,
        signers: &[&Keypair],
    ) -> Vec<Res<Landed>> {
        let keys = signing(payer, signers);
        let mut results: Vec<Option<Res<Landed>>> = batches.iter().map(|_| None).collect();
        let mut waiting: Vec<Sent> = Vec::new();
        let mut next = 0;
        let mut sent_at: Option<Instant> = None;
        let mut looked_at = Instant::now();
        let mut height_asked = None;
        loop {
            let room = next < batches.len() && waiting.len() < IN_FLIGHT;
            if !room && waiting.is_empty() {
                break;
            }
            let send_in = match (room, sent_at) {
                (false, _) => None,
                (true, None) => Some(Duration::ZERO),
                (true, Some(at)) => Some(self.send_gap.saturating_sub(at.elapsed())),
            };
            let every = if next < batches.len() {
                LOOK_WHILE_SENDING
            } else {
                LOOK_EVERY
            };
            let look_in = (!waiting.is_empty()).then(|| every.saturating_sub(looked_at.elapsed()));
            match (send_in, look_in) {
                (Some(wait), look) if look.is_none_or(|look| wait <= look) => {
                    std::thread::sleep(wait);
                    let launched = self.sign(&batches[next], payer, &keys).and_then(
                        |(transaction, last_valid)| self.launch(next, &transaction, last_valid),
                    );
                    match launched {
                        Ok(sent) => {
                            // the first look at it is a look's wait from now
                            if waiting.is_empty() {
                                looked_at = Instant::now();
                            }
                            waiting.push(sent);
                        }
                        Err(error) => results[next] = Some(Err(error)),
                    }
                    sent_at = Some(Instant::now());
                    next += 1;
                }
                (_, Some(wait)) => {
                    std::thread::sleep(wait);
                    waiting = self.look(waiting, &mut results, &mut height_asked);
                    looked_at = Instant::now();
                }
                (_, None) => break,
            }
        }
        results
            .into_iter()
            .map(|result| result.unwrap_or(Err("the transaction was not sent".into())))
            .collect()
    }

    fn post(&mut self, transaction: &Transaction) -> Res<String> {
        self.launch(0, transaction, None).map(|sent| sent.signature)
    }

    fn submit(&mut self, transaction: &Transaction) -> Res<Landed> {
        // the height it can land at is known if it was signed with the blockhash in use
        let last_valid = self
            .blockhash
            .filter(|kept| kept.hash == transaction.message.recent_blockhash.to_bytes())
            .and_then(|kept| kept.last_valid);
        let mut waiting = vec![self.launch(0, transaction, last_valid)?];
        let mut results = [None];
        let mut height_asked = None;
        while !waiting.is_empty() {
            std::thread::sleep(LOOK_EVERY);
            waiting = self.look(waiting, &mut results, &mut height_asked);
        }
        let [result] = results;
        result.unwrap_or(Err("the transaction was not sent".into()))
    }

    fn mentions(&mut self, address: &Address, from: u64) -> Res<Vec<(String, u64)>> {
        // newest first, a thousand at a time, back to the first slot wanted
        let mut found: Vec<(String, u64)> = Vec::new();
        let mut before: Option<String> = None;
        loop {
            let mut options = json!({"limit": 1000, "commitment": "confirmed"});
            if let Some(before) = &before {
                options["before"] = json!(before);
            }
            let listed = self.call(
                "getSignaturesForAddress",
                json!([address.to_string(), options]),
            )?;
            let page = listed
                .as_array()
                .ok_or("the RPC gave no list of signatures")?;
            let mut reached = page.len() < 1000;
            for item in page {
                let (Some(signature), Some(slot)) =
                    (item["signature"].as_str(), item["slot"].as_u64())
                else {
                    return Err("the RPC listed a transaction with no signature or no slot".into());
                };
                before = Some(signature.to_string());
                if slot < from {
                    reached = true;
                } else {
                    found.push((signature.to_string(), slot));
                }
            }
            if reached {
                break;
            }
        }
        found.reverse();
        found.sort_by_key(|(_, slot)| *slot); // stable: the chain's own order within a slot
        Ok(found)
    }

    fn transaction(&mut self, signature: &str) -> Res<Option<Landed>> {
        self.landed(signature)
    }

    fn confirmed(&mut self, signatures: &[String]) -> Res<Vec<bool>> {
        let asked: Vec<&str> = signatures.iter().map(String::as_str).collect();
        Ok(self
            .statuses(&asked, false)?
            .iter()
            .map(|status| {
                if let Some(slot) = status["slot"].as_u64() {
                    self.saw(slot);
                }
                matches!(
                    status["confirmationStatus"].as_str(),
                    Some("confirmed" | "finalized")
                )
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_devnet_or_a_local_validator_is_sent_to() {
        assert!(cluster_allowed(DEVNET, DEVNET_GENESIS).is_ok());
        assert!(cluster_allowed(LOCALNET, "87H27aEYSHNw8m2Fnh98uaPTGgf1B6VSBgS76Z3ZtwrU").is_ok());
        for (network, genesis) in [
            (DEVNET, MAINNET_GENESIS),
            (DEVNET, TESTNET_GENESIS),
            (DEVNET, "87H27aEYSHNw8m2Fnh98uaPTGgf1B6VSBgS76Z3ZtwrU"),
            (LOCALNET, MAINNET_GENESIS),
            (LOCALNET, DEVNET_GENESIS),
            (LOCALNET, TESTNET_GENESIS),
            ("mainnet", MAINNET_GENESIS),
            ("mainnet-beta", MAINNET_GENESIS),
            ("", DEVNET_GENESIS),
        ] {
            let refused = cluster_allowed(network, genesis).unwrap_err();
            assert!(
                refused.contains("Nothing was sent") || refused.contains("is not a network"),
                "{refused}"
            );
        }
    }

    #[test]
    fn an_account_is_read_from_the_rpcs_answer() {
        let answer = json!({"lamports": 5, "owner": "11111111111111111111111111111111",
                            "data": ["AQID", "base64"]});
        let account = account_of(&answer).unwrap();
        assert_eq!(account.lamports, 5);
        assert_eq!(account.owner, Address::new_from_array([0; 32]));
        assert_eq!(account.data, vec![1, 2, 3]);
        assert!(account_of(&json!({"lamports": 5})).is_err());
        assert!(address_of("not an address").is_err());
    }

    #[test]
    fn the_rpcs_address_is_cut_from_an_error() {
        let rpc = Rpc::at("https://example.invalid/?api-key=SECRET");
        let said = rpc.hide("getSlot: https://example.invalid/?api-key=SECRET: refused".into());
        assert_eq!(said, "getSlot: the RPC: refused");
    }

    /// An RPC for a test: `answer` gives each request a status and a body, and says whether
    /// that was the last. What it was asked is handed back, each request's method and its
    /// parameters.
    fn answering(
        mut answer: impl FnMut(&Value) -> Option<((u16, String), bool)> + Send + 'static,
    ) -> (String, std::thread::JoinHandle<Vec<Value>>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let serving = std::thread::spawn(move || {
            let mut asked = Vec::new();
            loop {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let line = line.trim().to_ascii_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(value) = line.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut sent = vec![0; length];
                reader.read_exact(&mut sent).unwrap();
                let request: Value = serde_json::from_slice(&sent).unwrap();
                let Some(((status, body), last)) = answer(&request) else {
                    return asked;
                };
                asked.push(request);
                let reason = if status == 200 {
                    "OK"
                } else {
                    "Too Many Requests"
                };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n\
                     Retry-After: 0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let mut stream = reader.into_inner();
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(body.as_bytes()).unwrap();
                if last {
                    return asked;
                }
            }
        });
        (url, serving)
    }

    /// An RPC for a test: it gives each request the next of `answers`, a status and a body,
    /// and hands back what it was asked, each request's method and its parameters. It ends
    /// with its last answer.
    fn scripted(answers: Vec<(u16, String)>) -> (String, std::thread::JoinHandle<Vec<Value>>) {
        let mut answers = answers.into_iter().peekable();
        answering(move |_| {
            let answer = answers.next()?;
            Some((answer, answers.peek().is_none()))
        })
    }

    fn result(value: Value) -> (u16, String) {
        (
            200,
            json!({"jsonrpc": "2.0", "id": 1, "result": value}).to_string(),
        )
    }

    /// An address nothing listens at: a port that was taken and let go.
    fn nowhere() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        drop(listener);
        url
    }

    #[test]
    fn a_request_moves_to_the_next_rpc_and_stays_with_the_one_that_answers() {
        let (up, serving) = scripted(vec![result(json!(7)), result(json!(8))]);
        let mut rpc = Rpc::at(&nowhere());
        rpc.urls.push(up.clone());
        assert_eq!(rpc.call("getSlot", json!([])).unwrap(), json!(7));
        assert_eq!(rpc.usage().failovers, 1);
        // the next request goes to the one that answered, first
        assert_eq!(rpc.call("getSlot", json!([])).unwrap(), json!(8));
        assert_eq!(rpc.usage().failovers, 1);
        assert_eq!(methods(&serving.join().unwrap()), ["getSlot", "getSlot"]);
        assert!(rpc
            .usage()
            .line()
            .contains("moved to another RPC 1 time(s)"));
    }

    #[test]
    fn an_answer_with_an_error_is_the_chains_and_is_not_asked_again_elsewhere() {
        let refused = (
            200,
            json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32002, "message": "no"}})
                .to_string(),
        );
        let (first, serving) = scripted(vec![refused]);
        let mut rpc = Rpc::at(&first);
        rpc.urls.push(nowhere());
        assert!(rpc
            .call("sendTransaction", json!([]))
            .unwrap_err()
            .contains("-32002"));
        assert_eq!(rpc.usage().failovers, 0);
        assert_eq!(serving.join().unwrap().len(), 1);
    }

    #[test]
    fn every_rpc_of_a_list_is_checked_to_be_the_cluster_and_one_down_is_left_out() {
        let (up, serving) = scripted(vec![result(json!(DEVNET_GENESIS))]);
        let rpc = Rpc::connect_any(&[nowhere(), up], DEVNET).unwrap();
        assert_eq!(rpc.rpcs(), 1);
        serving.join().unwrap();
        // one of another cluster refuses the whole list
        let (main, serving) = scripted(vec![result(json!(MAINNET_GENESIS))]);
        let (dev, other) = scripted(vec![result(json!(DEVNET_GENESIS))]);
        let said = Rpc::connect_any(&[dev, main], DEVNET).err().unwrap();
        assert!(said.contains("another cluster"), "{said}");
        serving.join().unwrap();
        other.join().unwrap();
        assert!(Rpc::connect_any(&[nowhere(), nowhere()], DEVNET)
            .err()
            .unwrap()
            .contains("none of the 2"));
    }

    #[test]
    fn a_list_of_rpcs_is_read_and_every_address_is_cut_from_an_error() {
        assert_eq!(
            urls_in(" https://a.invalid/?k=1 ,, https://b.invalid/ "),
            vec![
                "https://a.invalid/?k=1".to_string(),
                "https://b.invalid/".to_string()
            ]
        );
        let mut rpc = Rpc::at("https://a.invalid/?k=1");
        rpc.urls.push("https://b.invalid/?k=2".into());
        let said = rpc.hide("x: https://a.invalid/?k=1, then https://b.invalid/?k=2".into());
        assert_eq!(said, "x: the RPC, then the RPC");
    }

    fn methods(asked: &[Value]) -> Vec<&str> {
        asked
            .iter()
            .map(|request| request["method"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn every_request_is_counted_and_all_of_a_programs_accounts_cost_ten() {
        let (url, serving) = scripted(vec![
            result(json!(7)),
            result(json!([])),
            result(json!([{"signature": "abc", "slot": 7}])),
            result(json!([])),
        ]);
        let mut rpc = Rpc::at(&url);
        let before = rpc.usage();
        assert_eq!(rpc.slot().unwrap(), 7);
        assert!(rpc
            .owned(&Address::new_from_array([3; 32]))
            .unwrap()
            .is_empty());
        let named = Address::new_from_array([4; 32]);
        assert_eq!(rpc.newest(&named).unwrap().as_deref(), Some("abc"));
        assert_eq!(rpc.newest(&named).unwrap(), None);
        let asked = serving.join().unwrap();
        assert_eq!(
            methods(&asked),
            [
                "getSlot",
                "getProgramAccounts",
                "getSignaturesForAddress",
                "getSignaturesForAddress"
            ]
        );
        // every account of the program, with no filter: one request for all its kinds
        assert!(asked[1]["params"][1].get("filters").is_none());
        // the newest transaction alone
        assert_eq!(asked[2]["params"][1]["limit"], 1);
        let used = rpc.usage().since(&before);
        assert_eq!(used.requests(), 4);
        assert_eq!(used.credits(), 13);
        assert_eq!(
            used.line(),
            "4 request(s), about 13 credit(s) (getSignaturesForAddress 2, getProgramAccounts 1, getSlot 1)"
        );
        assert_eq!(
            rpc.usage().since(&rpc.usage()).line(),
            "0 request(s), about 0 credit(s)"
        );
    }

    #[test]
    fn several_accounts_and_several_statuses_are_one_request_each() {
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD.encode([7u8; 4]);
        let held = json!({"lamports": 5, "owner": Address::new_from_array([2; 32]).to_string(),
                          "data": [data, "base64"]});
        let (url, serving) = scripted(vec![
            result(json!({"context": {"slot": 9}, "value": [held, null, held]})),
            result(json!({"context": {"slot": 9}, "value": [
                {"slot": 9, "confirmationStatus": "confirmed", "err": null},
                null,
                {"slot": 9, "confirmationStatus": "processed", "err": null},
                {"slot": 8, "confirmationStatus": "finalized", "err": {"InstructionError": [0, "x"]}},
            ]})),
            result(json!({"context": {"slot": 9}, "value": [held]})),
        ]);
        let mut rpc = Rpc::at(&url);
        let named: Vec<Address> = (1..=3).map(|n| Address::new_from_array([n; 32])).collect();
        let found = rpc.accounts(&named).unwrap();
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].as_ref().unwrap().data, [7u8; 4]);
        assert!(found[1].is_none() && found[2].is_some());
        // confirmed is confirmed whether the chain ran it or refused it: what it did is read
        // from the transaction itself
        let signatures: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        assert_eq!(
            rpc.confirmed(&signatures).unwrap(),
            [true, false, false, true]
        );
        // an answer for fewer accounts than were asked about is not taken
        assert!(rpc.accounts(&named).is_err());
        assert!(rpc.accounts(&[]).unwrap().is_empty());
        let asked = serving.join().unwrap();
        assert_eq!(
            methods(&asked),
            [
                "getMultipleAccounts",
                "getSignatureStatuses",
                "getMultipleAccounts"
            ]
        );
        assert_eq!(asked[0]["params"][0].as_array().unwrap().len(), 3);
        assert_eq!(asked[1]["params"][0], json!(["a", "b", "c", "d"]));
        assert_eq!(rpc.usage().credits(), 3);
    }

    #[test]
    fn an_rpc_that_is_asked_too_often_is_waited_on_and_asked_again() {
        let slow_down = (429, json!({"error": "too many requests"}).to_string());
        let (url, serving) = scripted(vec![slow_down.clone(), slow_down, result(json!(9))]);
        let mut rpc = Rpc::at(&url);
        assert_eq!(rpc.slot().unwrap(), 9);
        assert_eq!(serving.join().unwrap().len(), 3);
        let used = rpc.usage();
        // the ones turned away were asked too, and a hosted RPC counts them
        assert_eq!((used.requests(), used.throttled), (3, 2));
        assert!(
            used.line().ends_with("told to slow down 2 time(s)"),
            "{}",
            used.line()
        );

        // and not for ever: once its patience is spent the refusal is the answer
        let (url, serving) = scripted(vec![(429, "{}".into())]);
        let mut rpc = Rpc::at(&url);
        rpc.patience = Duration::ZERO;
        let refused = rpc.slot().unwrap_err();
        assert!(
            refused.contains("429") && !refused.contains(&url),
            "{refused}"
        );
        serving.join().unwrap();
    }

    #[test]
    fn a_blockhash_is_kept_and_a_transaction_is_waited_for_by_its_status() {
        let hash = bs58::encode([5u8; 32]).into_string();
        let other = bs58::encode([6u8; 32]).into_string();
        let blockhash = |hash: &str| result(json!({"value": {"blockhash": hash}}));
        let status = |level: Value, err: Value| {
            result(json!({"value": [{"slot": 40, "confirmationStatus": level, "err": err}]}))
        };
        let (url, serving) = scripted(vec![
            // the first transaction: a blockhash, the send, not yet confirmed, then confirmed
            blockhash(&hash),
            result(json!("sent")),
            result(json!({"value": [null]})),
            status(json!("processed"), Value::Null),
            status(json!("confirmed"), Value::Null),
            // other instructions a moment later: the blockhash is not asked for again
            result(json!("sent")),
            status(json!("finalized"), Value::Null),
            // the first instructions again: a new blockhash, so that it is a new transaction.
            // The chain refuses this one, and it is read whole for its logs.
            blockhash(&other),
            result(json!("sent")),
            status(
                json!("confirmed"),
                json!({"InstructionError": [0, {"Custom": 7}]}),
            ),
            result(
                json!({"slot": 41, "meta": {"err": {"InstructionError": [0, {"Custom": 7}]},
                                              "logMessages": ["Program log: no"]}}),
            ),
        ]);
        let mut rpc = Rpc::at(&url);
        let payer = Keypair::new();
        let program = Address::new_from_array([9; 32]);
        let one = [Instruction::new_with_bytes(program, &[1], vec![])];
        let two = [Instruction::new_with_bytes(program, &[2], vec![])];

        let first = rpc.send(&one, &payer, &[]).unwrap();
        assert_eq!((first.slot, &first.error), (40, &None));
        let second = rpc.send(&two, &payer, &[]).unwrap();
        assert_ne!(second.signature, first.signature);
        let again = rpc.send(&one, &payer, &[]).unwrap();
        assert_ne!(again.signature, first.signature);
        assert_eq!(again.slot, 41);
        assert!(again
            .error
            .as_deref()
            .is_some_and(|error| error.contains("Custom")));
        assert_eq!(again.logs, ["Program log: no"]);

        let asked = serving.join().unwrap();
        assert_eq!(
            methods(&asked),
            [
                "getLatestBlockhash",
                "sendTransaction",
                "getSignatureStatuses",
                "getSignatureStatuses",
                "getSignatureStatuses",
                "sendTransaction",
                "getSignatureStatuses",
                "getLatestBlockhash",
                "sendTransaction",
                "getSignatureStatuses",
                "getTransaction",
            ]
        );
        assert_eq!(asked[2]["params"][0][0], first.signature);
    }

    fn refusal(code: i64, message: &str) -> (u16, String) {
        let error = json!({"code": code, "message": message});
        (
            200,
            json!({"jsonrpc": "2.0", "id": 1, "error": error}).to_string(),
        )
    }

    #[test]
    fn a_reading_is_not_taken_from_before_the_newest_transaction_the_client_was_told_of() {
        let behind = || refusal(-32016, "Minimum context slot has not been reached");
        let (url, serving) = scripted(vec![
            // before anything is known of the chain, a reading names no slot
            result(json!([])),
            // the newest transaction, in slot 500
            result(json!([{"signature": "abc", "slot": 500}])),
            // a node that has not reached slot 500 says so, and is asked again
            behind(),
            behind(),
            result(json!([])),
            // one that stays behind fails the reading
            behind(),
            behind(),
            behind(),
            behind(),
            behind(),
        ]);
        let mut rpc = Rpc::at(&url);
        let program = Address::new_from_array([3; 32]);
        assert!(rpc.owned(&program).unwrap().is_empty());
        assert_eq!(rpc.newest(&program).unwrap().as_deref(), Some("abc"));
        assert!(rpc.owned(&program).unwrap().is_empty());
        let failed = rpc.owned(&program).unwrap_err();
        assert!(failed.contains("is behind the chain"), "{failed}");
        let asked = serving.join().unwrap();
        assert_eq!(asked.len(), 10);
        assert!(asked[0]["params"][1].get("minContextSlot").is_none());
        for request in &asked[2..] {
            assert_eq!(request["method"], "getProgramAccounts");
            assert_eq!(request["params"][1]["minContextSlot"], 500);
        }
    }

    #[test]
    fn transactions_sent_in_a_row_are_waited_for_with_one_request() {
        let hash = bs58::encode([5u8; 32]).into_string();
        let status =
            |err: Value| json!({"slot": 40, "confirmationStatus": "confirmed", "err": err});
        let refused = json!({"InstructionError": [0, {"Custom": 7}]});
        let (url, serving) = scripted(vec![
            result(json!({"value": {"blockhash": hash, "lastValidBlockHeight": 900}})),
            result(json!("sent")),
            result(json!("sent")),
            result(json!("sent")),
            // one look for all three: the first ran, the second is not there yet, and the
            // third was refused, so it is read whole for its logs
            result(json!({"value": [status(Value::Null), null, status(refused.clone())]})),
            result(
                json!({"slot": 40, "meta": {"err": refused, "logMessages": ["Program log: no"]}}),
            ),
            // the next look asks for the one still waiting
            result(json!({"value": [status(Value::Null)]})),
        ]);
        let mut rpc = Rpc::at(&url);
        rpc.send_gap = Duration::ZERO;
        let payer = Keypair::new();
        let program = Address::new_from_array([9; 32]);
        let batches: Vec<Vec<Instruction>> = (1..=3u8)
            .map(|tag| vec![Instruction::new_with_bytes(program, &[tag], vec![])])
            .collect();
        let answers = rpc.send_each(&batches, &payer, &[]);
        let landed: Vec<&Landed> = answers
            .iter()
            .map(|answer| answer.as_ref().unwrap())
            .collect();
        assert_eq!(landed[0].error, None);
        assert_eq!(landed[1].error, None);
        assert!(landed[2]
            .error
            .as_deref()
            .is_some_and(|error| error.contains("Custom")));
        assert_eq!(landed[2].logs, ["Program log: no"]);

        let asked = serving.join().unwrap();
        assert_eq!(
            methods(&asked),
            [
                "getLatestBlockhash",
                "sendTransaction",
                "sendTransaction",
                "sendTransaction",
                "getSignatureStatuses",
                "getTransaction",
                "getSignatureStatuses",
            ]
        );
        let signatures = |request: &Value| request["params"][0].as_array().unwrap().len();
        assert_eq!((signatures(&asked[4]), signatures(&asked[6])), (3, 1));
        assert_eq!(asked[6]["params"][0][0], landed[1].signature);
        // seven requests for three transactions, where one at a time is ten or more
        assert_eq!(rpc.usage().requests(), 7);
        // and what is read next must hold them: they landed in slot 40
        assert_eq!(rpc.fresh(json!({}))["minContextSlot"], 40);
    }

    #[test]
    fn a_transaction_is_sent_again_while_it_can_land_and_given_up_only_when_it_cannot() {
        let hash = bs58::encode([5u8; 32]).into_string();
        // ── the chain does not show it until it has been sent a second time
        let mut sends = 0;
        let (url, serving) = answering(move |request| {
            let method = request["method"].as_str().unwrap_or_default();
            let (answer, last) = match method {
                "getLatestBlockhash" => (
                    json!({"value": {"blockhash": hash, "lastValidBlockHeight": 900}}),
                    false,
                ),
                "sendTransaction" => {
                    sends += 1;
                    (json!("sent"), false)
                }
                "getSignatureStatuses" if sends < 2 => (json!({"value": [null]}), false),
                "getSignatureStatuses" => (
                    json!({"value": [{"slot": 41, "confirmationStatus": "confirmed", "err": null}]}),
                    true,
                ),
                other => panic!("the client asked for {other}"),
            };
            Some((result(answer), last))
        });
        let mut rpc = Rpc::at(&url);
        let payer = Keypair::new();
        let one = [Instruction::new_with_bytes(
            Address::new_from_array([9; 32]),
            &[1],
            vec![],
        )];
        let landed = rpc.send(&one, &payer, &[]).unwrap();
        assert_eq!((landed.slot, landed.error), (41, None));
        let asked = serving.join().unwrap();
        let sent: Vec<&Value> = asked
            .iter()
            .filter(|request| request["method"] == "sendTransaction")
            .collect();
        assert_eq!(sent.len(), 2);
        assert_eq!(
            sent[0]["params"][0], sent[1]["params"][0],
            "the same bytes, not signed again"
        );
        assert_eq!(
            methods(&asked)
                .iter()
                .filter(|m| **m == "getLatestBlockhash")
                .count(),
            1
        );

        // ── its blockhash runs out: it is looked for once more, in the RPC's history too,
        // and then given up. It is never signed again here.
        let hash = bs58::encode([6u8; 32]).into_string();
        let found_late =
            json!({"value": [{"slot": 42, "confirmationStatus": "finalized", "err": null}]});
        for last_look in [json!({"value": [null]}), found_late] {
            let landed_late = !last_look["value"][0].is_null();
            let (url, serving) = scripted(vec![
                result(json!({"value": {"blockhash": hash, "lastValidBlockHeight": 900}})),
                result(json!("sent")),
                result(json!({"value": [null]})),
                // the chain is past the last height the blockhash is good for
                result(json!(901)),
                result(last_look),
            ]);
            let mut rpc = Rpc::at(&url);
            rpc.patience = Duration::ZERO;
            let answer = rpc.send(&one, &payer, &[]);
            match answer {
                Ok(landed) => assert!(landed_late && landed.slot == 42, "{landed:?}"),
                Err(error) => {
                    assert!(!landed_late && error.contains("did not take it"), "{error}")
                }
            }
            let asked = serving.join().unwrap();
            assert_eq!(
                methods(&asked),
                [
                    "getLatestBlockhash",
                    "sendTransaction",
                    "getSignatureStatuses",
                    "getBlockHeight",
                    "getSignatureStatuses",
                ]
            );
            assert_eq!(asked[2]["params"][1]["searchTransactionHistory"], false);
            assert_eq!(asked[4]["params"][1]["searchTransactionHistory"], true);
        }
    }
}
