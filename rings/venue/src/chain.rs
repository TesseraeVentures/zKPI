//! The chain, as the venue reads it and sends to it: Solana's RPC, the pool's indexer and the
//! pool's prover, behind Helius's client.
//!
//! Two rules are kept here and nowhere else. The cluster is checked by its genesis hash before
//! anything is sent: an instance is on Solana devnet or on a localnet, and never on mainnet or
//! testnet, whatever address it was pointed at. And the RPC's address is a secret, because a
//! hosted one carries its key: it is read from the environment and never printed, and an error
//! that would repeat it has it cut out.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::{json, Value};
use solana_address::Address;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use solana_signature::Signature;
use solana_signer::Signer;
use solana_transaction::versioned::VersionedTransaction;
use spr_client::{
    ComputeBudgetConfig, IndexerPollConfig, IndexerRpcConfig, MerkleProof, NonInclusionProof, ProverClient,
    RingHistoryOptions, Rpc, ShieldedTransaction, SolanaRpc, SprClient, SprIndexer,
};

use spr_interface::{pda, SHIELDED_POOL_PROGRAM_ID};
use spr_tree::TreeAccount;

use crate::instance::{DEVNET, LOCALNET};

/// The clusters' genesis hashes. Devnet is the one public cluster an instance may be on.
pub const DEVNET_GENESIS: &str = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
pub const MAINNET_GENESIS: &str = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
pub const TESTNET_GENESIS: &str = "4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY";

/// The variables the addresses are read from. The first carries a key on a hosted RPC.
pub const RPC_VARIABLE: &str = "WHETHER_RPC_URL";
pub const INDEXER_VARIABLE: &str = "WHETHER_INDEXER_URL";
pub const PROVER_VARIABLE: &str = "WHETHER_PROVER_URL";

/// Every transaction's compute ceiling: a trade or a close forwards a whole pool transaction.
pub const COMPUTE_UNIT_LIMIT: u32 = 1_400_000;

pub fn address(key: &Pubkey) -> Address {
    Address::new_from_array(key.to_bytes())
}

pub fn pubkey(address: &Address) -> Pubkey {
    Pubkey::new_from_array(address.to_bytes())
}

/// Whether `genesis` is a cluster an instance named `network` may be on.
pub fn cluster_allowed(network: &str, genesis: &str) -> Result<()> {
    match network {
        DEVNET => ensure!(
            genesis == DEVNET_GENESIS,
            "the instance is for {DEVNET} and the RPC is another cluster (genesis {genesis}). Nothing was sent."
        ),
        LOCALNET => ensure!(
            ![DEVNET_GENESIS, MAINNET_GENESIS, TESTNET_GENESIS].contains(&genesis),
            "the instance is for a {LOCALNET} and the RPC is a public cluster (genesis {genesis}). Nothing was sent."
        ),
        other => bail!("`{other}` is not a network an instance may be on"),
    }
    Ok(())
}

/// What a tree account of the pool holds of its two trees' pasts: every root in the history of
/// the tree of notes, and every root in the history of the nullifier tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRoots {
    pub tree_id: u16,
    pub utxo: Vec<[u8; 32]>,
    pub nullifier: Vec<[u8; 32]>,
}

/// The roots in a tree account's data. `tree` is the account's address.
pub fn tree_roots_of(tree: &Pubkey, mut data: Vec<u8>) -> Result<TreeRoots> {
    let account = TreeAccount::from_bytes(&mut data, tree.to_bytes())
        .map_err(|error| anyhow!("{tree} is not a tree account of the pool: {error:?}"))?;
    // Each history is a ring of slots: a slot that was never written, or is past the ring, has
    // no root.
    let utxo = (0..=u16::MAX)
        .filter_map(|index| account.get_utxo_tree_root(index).ok())
        .collect();
    let nullifier = (0..=u16::MAX)
        .filter_map(|index| account.get_nullifier_tree_root(index).ok())
        .collect();
    Ok(TreeRoots {
        tree_id: account.tree_id(),
        utxo,
        nullifier,
    })
}

/// What every connection of this process has asked of the RPC and of the pool's indexer, by
/// the name of the request. A service has several connections, and what it costs is their sum.
static ASKED: Mutex<BTreeMap<&'static str, u64>> = Mutex::new(BTreeMap::new());

/// How long the pool's indexer is given before it is asked again for what it did not have.
const INDEXER_AGAIN: Duration = Duration::from_millis(500);

/// The name the pool's indexer is counted under.
pub const INDEXER: &str = "the pool's indexer";
/// The name a transaction is counted under. The pool's client asks for a blockhash, sends,
/// and asks for the transaction's status until it is confirmed.
pub const SENT: &str = "a transaction sent";

/// What one request costs in a hosted RPC's credits, as Helius's price list had them on 24
/// November 2026: ten for a read of the pool's indexer and one for a request to the RPC. A
/// transaction is counted as the four requests it usually is.
pub fn credits(name: &str) -> u64 {
    match name {
        INDEXER => 10,
        SENT => 4,
        _ => 1,
    }
}

fn asked(name: &'static str) {
    if let Ok(mut all) = ASKED.lock() {
        *all.entry(name).or_insert(0) += 1;
    }
}

/// What has been asked since the process started.
pub fn usage() -> BTreeMap<&'static str, u64> {
    ASKED.lock().map(|all| all.clone()).unwrap_or_default()
}

/// One line for a journal: what was asked between two readings of [`usage`], what it costs,
/// and the requests, the most asked first.
pub fn usage_line(before: &BTreeMap<&'static str, u64>, now: &BTreeMap<&'static str, u64>) -> String {
    let mut used: Vec<(&str, u64)> = now
        .iter()
        .map(|(name, count)| (*name, count.saturating_sub(before.get(name).copied().unwrap_or(0))))
        .filter(|(_, count)| *count > 0)
        .collect();
    used.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let requests: u64 = used.iter().map(|(_, count)| count).sum();
    let cost: u64 = used.iter().map(|(name, count)| credits(name) * count).sum();
    let listed: Vec<String> = used.iter().map(|(name, count)| format!("{name} {count}")).collect();
    if listed.is_empty() {
        return "0 request(s), about 0 credit(s)".to_string();
    }
    format!("{requests} request(s), about {cost} credit(s) ({})", listed.join(", "))
}

/// A node that is behind the chain this connection has already seen is asked again this
/// often, and this many times, before the reading fails.
const BEHIND_WAIT: Duration = Duration::from_millis(500);
const BEHIND_TRIES: usize = 4;

/// A reading's options, with the newest slot the chain has been seen at: the answer must not
/// be from before it.
fn fresh_options(seen: u64, mut options: Value) -> Value {
    if seen > 0 {
        options["minContextSlot"] = json!(seen);
    }
    options
}

/// Whether an RPC's error says its node has not reached the slot a reading named.
fn is_behind(error: &str) -> bool {
    error.contains("-32016")
}

/// An account's data, from one entry of the RPC's answer for several: none for an account
/// that does not exist.
fn account_data_of(item: &Value) -> Result<Option<Vec<u8>>> {
    use base64::Engine;
    if item.is_null() {
        return Ok(None);
    }
    let text = item["data"][0]
        .as_str()
        .ok_or_else(|| anyhow!("the RPC gave an account with no data"))?;
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map(Some)
        .map_err(|_| anyhow!("the RPC gave an account whose data is not base64"))
}

pub struct Chain {
    pub client: SprClient<SolanaRpc>,
    http: reqwest::blocking::Client,
    rpc_url: String,
    pub genesis: String,
    /// The newest slot this connection has seen the chain at: the slot of the newest
    /// transaction it was told of. A hosted RPC answers from several nodes and one may be
    /// behind another, so the keeper's reading of the accounts names this slot and a node
    /// that has not reached it refuses. Without it the keeper could be told of a transaction
    /// by one node, read the accounts from before it at another, and rest on what it read.
    seen: AtomicU64,
}

fn variable(name: &str) -> Result<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("{name} is not set"))
}

impl Chain {
    /// Connects with the addresses in the environment, and checks the cluster is one `network`
    /// may be on.
    pub fn from_environment(network: &str) -> Result<Self> {
        let rpc = variable(RPC_VARIABLE)?;
        let indexer = variable(INDEXER_VARIABLE).unwrap_or_else(|_| rpc.clone());
        let prover = variable(PROVER_VARIABLE).unwrap_or_default();
        Self::connect(network, &rpc, &indexer, &prover)
    }

    pub fn connect(network: &str, rpc_url: &str, indexer_url: &str, prover_url: &str) -> Result<Self> {
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .context("the HTTP client")?;
        let rpc = SolanaRpc::new(rpc_url.to_string());
        let client = SprClient::new(
            rpc,
            SprIndexer::new(indexer_url),
            ProverClient::new(prover_url.to_string()),
        );
        let mut chain = Chain {
            client,
            http,
            rpc_url: rpc_url.to_string(),
            genesis: String::new(),
            seen: AtomicU64::new(0),
        };
        let genesis = chain.call("getGenesisHash", json!([]))?;
        chain.genesis = genesis
            .as_str()
            .ok_or_else(|| anyhow!("the RPC gave no genesis hash"))?
            .to_string();
        cluster_allowed(network, &chain.genesis)?;
        Ok(chain)
    }

    /// An error's text with the RPC's address cut out of it.
    fn discreet(&self, error: impl std::fmt::Display) -> anyhow::Error {
        anyhow!("{}", error.to_string().replace(&self.rpc_url, "<the RPC>"))
    }

    fn call(&self, method: &'static str, params: Value) -> Result<Value> {
        asked(method);
        let response: Value = self
            .http
            .post(&self.rpc_url)
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .send()
            .and_then(|response| response.json())
            .map_err(|error| self.discreet(format!("{method}: {}", error.without_url())))?;
        if let Some(error) = response.get("error") {
            bail!("{method}: {error}");
        }
        Ok(response["result"].clone())
    }

    pub fn account(&self, key: &Pubkey) -> Result<Option<Vec<u8>>> {
        asked("getAccountInfo");
        Ok(self
            .client
            .rpc()
            .get_account(address(key))
            .map_err(|error| self.discreet(error))?
            .map(|account| account.data))
    }

    /// A request whose answer must not be older than what this connection has seen. A node
    /// that has not reached that slot says so, and is asked again a few times: it is usually
    /// a slot or two behind. If it stays behind the reading fails, and the next pass tries
    /// again.
    fn read(&self, method: &'static str, params: Value) -> Result<Value> {
        let mut tries = 0;
        loop {
            match self.call(method, params.clone()) {
                Err(error) if is_behind(&format!("{error:#}")) && tries < BEHIND_TRIES => {
                    tries += 1;
                    std::thread::sleep(BEHIND_WAIT);
                }
                Err(error) if is_behind(&format!("{error:#}")) => {
                    bail!("{method}: the RPC is behind the chain it showed a moment ago")
                }
                other => return other,
            }
        }
    }

    /// Several accounts' data in one read, in the order asked. The read is not taken from
    /// before the newest transaction [`Chain::newest`] has told of.
    pub fn accounts(&self, keys: &[Pubkey]) -> Result<Vec<Option<Vec<u8>>>> {
        let mut out = Vec::with_capacity(keys.len());
        let seen = self.seen.load(Ordering::Relaxed);
        for chunk in keys.chunks(100) {
            let named: Vec<String> = chunk.iter().map(Pubkey::to_string).collect();
            let found = self.read(
                "getMultipleAccounts",
                json!([
                    named,
                    fresh_options(seen, json!({"encoding": "base64", "commitment": "confirmed"}))
                ]),
            )?;
            let listed = found["value"]
                .as_array()
                .filter(|listed| listed.len() == chunk.len())
                .ok_or_else(|| anyhow!("the RPC answered for fewer accounts than asked"))?;
            for item in listed {
                out.push(account_data_of(item)?);
            }
        }
        Ok(out)
    }

    /// The newest transaction that names `address`, by its signature, or none. A failed
    /// transaction counts. It is one small request, and it is how the keeper learns whether
    /// it must read the chain again: nothing a program holds changes without a transaction
    /// that names it.
    pub fn newest(&self, address: &Pubkey) -> Result<Option<String>> {
        let seen = self.seen.load(Ordering::Relaxed);
        let listed = self.read(
            "getSignaturesForAddress",
            json!([
                address.to_string(),
                fresh_options(seen, json!({"limit": 1, "commitment": "confirmed"}))
            ]),
        )?;
        let first = listed
            .as_array()
            .ok_or_else(|| anyhow!("the RPC gave no list of signatures"))?
            .first();
        match first {
            None => Ok(None),
            Some(item) => {
                // what is read next must hold this transaction
                if let Some(slot) = item["slot"].as_u64() {
                    self.seen.fetch_max(slot, Ordering::Relaxed);
                }
                Ok(Some(
                    item["signature"]
                        .as_str()
                        .ok_or_else(|| anyhow!("the RPC listed a transaction with no signature"))?
                        .to_string(),
                ))
            }
        }
    }

    /// Who owns an account, if it exists.
    pub fn owner(&self, key: &Pubkey) -> Result<Option<Pubkey>> {
        asked("getAccountInfo");
        Ok(self
            .client
            .rpc()
            .get_account(address(key))
            .map_err(|error| self.discreet(error))?
            .map(|account| pubkey(&account.owner)))
    }

    pub fn lamports(&self, key: &Pubkey) -> Result<u64> {
        asked("getBalance");
        self.client
            .rpc()
            .get_balance(address(key))
            .map_err(|error| self.discreet(error))
    }

    /// The chain's clock, unix seconds, with the slot it was read at.
    pub fn clock(&self) -> Result<(u64, i64)> {
        const CLOCK: Pubkey = Pubkey::from_str_const("SysvarC1ock11111111111111111111111111111111");
        let data = self.account(&CLOCK)?.ok_or_else(|| anyhow!("the chain has no clock"))?;
        ensure!(data.len() >= 40, "the chain's clock is too short");
        Ok((
            u64::from_le_bytes(data[..8].try_into()?),
            i64::from_le_bytes(data[32..40].try_into()?),
        ))
    }

    /// A token account's balance, or none if it does not exist.
    pub fn token_balance(&self, account: &Pubkey) -> Result<Option<u64>> {
        Ok(match self.account(account)? {
            Some(data) if data.len() >= 72 => Some(u64::from_le_bytes(data[64..72].try_into()?)),
            Some(_) => bail!("{account} is not a token account"),
            None => None,
        })
    }

    /// Sends `instructions` in one version 1 transaction and waits for it to land.
    pub fn send(&self, instructions: &[Instruction], payer: &Keypair, signers: &[&Keypair]) -> Result<Signature> {
        asked(SENT);
        let signers: Vec<&dyn Signer> = signers.iter().map(|key| *key as &dyn Signer).collect();
        self.client
            .rpc()
            .create_and_send_transaction(
                instructions,
                address(&payer.pubkey()),
                &signers,
                ComputeBudgetConfig::new(COMPUTE_UNIT_LIMIT),
            )
            .map_err(|error| self.discreet(error))
    }

    /// The roots the pool's tree account at `tree` holds now. A proof that a note is in the
    /// tree and unspent is checked against roots from here and from nowhere else.
    pub fn tree_roots(&self, tree: &Pubkey) -> Result<TreeRoots> {
        let account = self
            .client
            .rpc()
            .get_account(address(tree))
            .map_err(|error| self.discreet(error))?
            .ok_or_else(|| anyhow!("the chain holds no account at {tree}, which the instance names as its tree"))?;
        ensure!(
            account.owner.to_bytes() == SHIELDED_POOL_PROGRAM_ID,
            "{tree} is not an account of the pool's program"
        );
        tree_roots_of(tree, account.data)
    }

    /// Whether the note with `nullifier` in `tree` has been spent, by the pool's own mark of it:
    /// the nullifier's account. A spend makes that account at once, while its nullifier may wait
    /// a long time to enter the nullifier tree. The pool closes the account only once every root
    /// the tree account holds has the nullifier in it. An address someone only sent SOL to is no
    /// such account: it has no data and is the system program's.
    pub fn nullifier_spent(&self, tree: &Pubkey, nullifier: &[u8; 32]) -> Result<bool> {
        let (mark, _) = pda::nullifier_pda(&address(tree), nullifier);
        let found = self
            .client
            .rpc()
            .get_account(mark)
            .map_err(|error| self.discreet(error))?;
        Ok(found.is_some_and(|account| account.owner != Address::default() || !account.data.is_empty()))
    }

    /// Where each note sits in the pool's tree, by its hash: none for a note the indexer has not
    /// seen. One read for all of them, answered from what the indexer holds now.
    pub fn leaves(&self, tree: &Pubkey, hashes: &[[u8; 32]]) -> Result<Vec<Option<u64>>> {
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        // Asked with no slot, Helius's client waits up to a minute for every note to appear,
        // which is right for a note about to be spent and wrong for the question "is it there?".
        // Naming a slot the indexer is always past has it ask once and answer with what it has.
        let now = IndexerRpcConfig {
            poll: IndexerPollConfig::new(0, 0, 0),
            require_slot: Some(0),
        };
        asked(INDEXER);
        let found: Vec<MerkleProof> =
            match self
                .client
                .indexer()
                .get_merkle_proofs(address(tree), hashes.to_vec(), Some(now))
            {
                Ok(response) => response.proofs,
                // The indexer answers with an error when it knows none of them yet.
                Err(_) if hashes.len() == 1 => Vec::new(),
                Err(_) => {
                    return hashes
                        .iter()
                        .map(|hash| Ok(self.leaves(tree, std::slice::from_ref(hash))?[0]))
                        .collect();
                }
            };
        Ok(hashes
            .iter()
            .map(|hash| {
                found
                    .iter()
                    .find(|proof| &proof.leaf == hash)
                    .map(|proof| proof.leaf_index)
            })
            .collect())
    }

    /// The state proofs for `hashes`, all against one root, waiting up to `patience` for the
    /// indexer to hold every one.
    pub fn state_proofs(&self, tree: &Pubkey, hashes: &[[u8; 32]], patience: Duration) -> Result<Vec<MerkleProof>> {
        if hashes.is_empty() {
            return Ok(Vec::new());
        }
        self.patiently(patience, "the notes' places in the tree", || {
            asked(INDEXER);
            let response = self
                .client
                .indexer()
                .get_merkle_proofs(address(tree), hashes.to_vec(), None)
                .ok()?;
            in_order(hashes, response.proofs, |proof| proof.leaf)
        })
    }

    /// The proofs that `nullifiers` are unspent, all against one root.
    pub fn unspent_proofs(
        &self,
        tree: &Pubkey,
        nullifiers: &[[u8; 32]],
        patience: Duration,
    ) -> Result<Vec<NonInclusionProof>> {
        self.patiently(patience, "the proofs that the notes are unspent", || {
            asked(INDEXER);
            let response = self
                .client
                .indexer()
                .get_non_inclusion_proofs(address(tree), nullifiers.to_vec(), None)
                .ok()?;
            in_order(nullifiers, response.proofs, |proof| proof.leaf)
        })
    }

    /// Every shielded transaction of the ring `ring`, oldest first, as the pool's indexer holds
    /// them: what each published of its outputs, and the nullifiers of what it spent. It is the
    /// whole record or an error, never part of it.
    pub fn ring_history(&self, ring: &Pubkey) -> Result<Vec<ShieldedTransaction>> {
        const PAGE: u32 = 500;
        const MOST_PAGES: usize = 10_000;
        let mut all = Vec::new();
        let mut pagination_token = None;
        for _ in 0..MOST_PAGES {
            asked(INDEXER);
            let page = self
                .client
                .indexer()
                .get_shielded_transactions_by_ring(
                    RingHistoryOptions {
                        ring_program_id: address(ring),
                        pagination_token,
                        limit: Some(PAGE),
                        filters: Default::default(),
                    },
                    None,
                )
                .map_err(|error| self.discreet(error))
                .context("the pool's indexer did not give the ring's record")?;
            for transaction in page.data {
                all.extend(transaction.events);
            }
            match page.pagination_token {
                Some(next) => pagination_token = Some(next),
                None => {
                    // The indexer pages newest first or oldest first as it pleases: a note's
                    // spend is told by its nullifier, whatever the order, and the order here is
                    // only for whoever reads the list.
                    all.sort_by_key(|transaction| transaction.slot);
                    return Ok(all);
                }
            }
        }
        bail!("the ring's record did not end in {MOST_PAGES} pages")
    }

    /// What a transaction that landed asked of `program`: the data and the accounts of each of
    /// its instructions for it, among those the transaction named and those other programs
    /// called. A transaction that failed did nothing, and gives none.
    pub fn instructions_for(&self, signature: &Signature, program: &Pubkey) -> Result<Vec<(Vec<u8>, Vec<Pubkey>)>> {
        let found = self.call(
            "getTransaction",
            json!([
                signature.to_string(),
                {"encoding": "base64", "commitment": "confirmed", "maxSupportedTransactionVersion": 1}
            ]),
        )?;
        ensure!(!found.is_null(), "the RPC does not hold transaction {signature}");
        instructions_of(&found, program).with_context(|| format!("transaction {signature}"))
    }

    fn patiently<T>(&self, patience: Duration, what: &str, mut attempt: impl FnMut() -> Option<T>) -> Result<T> {
        let started = std::time::Instant::now();
        loop {
            if let Some(found) = attempt() {
                return Ok(found);
            }
            if started.elapsed() >= patience {
                bail!("the indexer did not give {what} within {} seconds", patience.as_secs());
            }
            // a hosted indexer counts each asking and takes two a second
            std::thread::sleep(INDEXER_AGAIN);
        }
    }
}

/// The instructions for `program` in a transaction as the RPC's `getTransaction` gives it with
/// the transaction in base64: the data and the accounts of each, among those the transaction
/// named and those other programs called, in that order. The accounts are the message's own and
/// then those it loaded from address tables. A transaction that failed gives none.
///
/// The ring's transactions are version 1, which the RPC does not give as JSON, so the message is
/// read from its bytes. What other programs called is in the RPC's own record of the run.
pub fn instructions_of(transaction: &Value, program: &Pubkey) -> Result<Vec<(Vec<u8>, Vec<Pubkey>)>> {
    use base64::Engine;
    let meta = &transaction["meta"];
    ensure!(meta.is_object(), "the RPC gave no record of what the transaction did");
    if !meta["err"].is_null() {
        return Ok(Vec::new());
    }
    let bytes = transaction["transaction"][0]
        .as_str()
        .and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok())
        .ok_or_else(|| anyhow!("the RPC gave no transaction in base64"))?;
    let sent: VersionedTransaction =
        wincode::deserialize(&bytes).map_err(|error| anyhow!("the transaction does not parse: {error:?}"))?;
    let listed = |list: &Value, what: &str| -> Result<Vec<Pubkey>> {
        let Some(list) = list.as_array() else {
            return Ok(Vec::new());
        };
        list.iter()
            .map(|key| {
                key.as_str()
                    .and_then(|key| key.parse().ok())
                    .ok_or_else(|| anyhow!("{what} holds something that is no address"))
            })
            .collect()
    };
    let mut keys: Vec<Pubkey> = sent.message.static_account_keys().iter().map(pubkey).collect();
    keys.extend(listed(&meta["loadedAddresses"]["writable"], "the loaded accounts")?);
    keys.extend(listed(&meta["loadedAddresses"]["readonly"], "the loaded accounts")?);
    let key_at = |index: u64| -> Result<Pubkey> {
        usize::try_from(index)
            .ok()
            .and_then(|index| keys.get(index))
            .copied()
            .ok_or_else(|| anyhow!("an instruction names an account the transaction does not hold"))
    };
    let mut found = Vec::new();
    // What the transaction named.
    for instruction in sent.message.instructions() {
        if key_at(u64::from(instruction.program_id_index))? != *program {
            continue;
        }
        let accounts = instruction
            .accounts
            .iter()
            .map(|index| key_at(u64::from(*index)))
            .collect::<Result<Vec<_>>>()?;
        found.push((instruction.data.clone(), accounts));
    }
    // What other programs called, as the RPC recorded the run.
    let index_of = |index: &Value| -> Result<Pubkey> {
        key_at(
            index
                .as_u64()
                .ok_or_else(|| anyhow!("an instruction names an account by no number"))?,
        )
    };
    let called = meta["innerInstructions"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| group["instructions"].as_array().into_iter().flatten());
    for instruction in called {
        if index_of(&instruction["programIdIndex"])? != *program {
            continue;
        }
        let data = instruction["data"]
            .as_str()
            .and_then(|data| bs58::decode(data).into_vec().ok())
            .ok_or_else(|| anyhow!("an instruction's data is not base58"))?;
        let accounts = instruction["accounts"]
            .as_array()
            .ok_or_else(|| anyhow!("an instruction names no list of accounts"))?
            .iter()
            .map(index_of)
            .collect::<Result<Vec<_>>>()?;
        found.push((data, accounts));
    }
    Ok(found)
}

/// The custom error a program answered with, if the send's error names one: as the runtime
/// reports an instruction's error (`Custom(608)`), or as an RPC reports a failed simulation
/// (`custom program error: 0x260`).
pub fn custom_code(text: &str) -> Option<u32> {
    if let Some(at) = text.find("custom program error: 0x") {
        let hex: String = text[at + 24..].chars().take_while(char::is_ascii_hexdigit).collect();
        return u32::from_str_radix(&hex, 16).ok();
    }
    let at = text.find("Custom(")?;
    text[at + 7..].split(')').next()?.trim().parse().ok()
}

/// `found` in the order of `asked`, or none while any is missing.
fn in_order<P>(asked: &[[u8; 32]], found: Vec<P>, leaf: impl Fn(&P) -> [u8; 32]) -> Option<Vec<P>> {
    if found.len() != asked.len() {
        return None;
    }
    let mut left: Vec<Option<P>> = found.into_iter().map(Some).collect();
    asked
        .iter()
        .map(|wanted| {
            let at = left
                .iter()
                .position(|proof| proof.as_ref().is_some_and(|proof| &leaf(proof) == wanted))?;
            left[at].take()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_names_the_newest_slot_seen_and_a_node_behind_it_is_known() {
        // before anything is known of the chain a reading names no slot
        let plain = json!({"encoding": "base64", "commitment": "confirmed"});
        assert_eq!(fresh_options(0, plain.clone()), plain);
        let fresh = fresh_options(500, plain);
        assert_eq!(fresh["minContextSlot"], 500);
        assert_eq!(fresh["commitment"], "confirmed");
        let refusal = r#"getMultipleAccounts: {"code":-32016,"message":"Minimum context slot has not been reached"}"#;
        assert!(is_behind(refusal));
        assert!(!is_behind(
            r#"getMultipleAccounts: {"code":-32602,"message":"Invalid params"}"#
        ));
    }

    #[test]
    fn an_accounts_data_is_read_from_the_rpcs_answer_for_several() {
        let there = json!({"lamports": 5, "owner": "11111111111111111111111111111111",
                           "data": ["AQID", "base64"]});
        assert_eq!(account_data_of(&there).unwrap(), Some(vec![1, 2, 3]));
        assert_eq!(account_data_of(&Value::Null).unwrap(), None);
        assert!(account_data_of(&json!({"lamports": 5})).is_err());
        assert!(account_data_of(&json!({"data": ["not base64!", "base64"]})).is_err());
    }

    #[test]
    fn what_was_asked_is_one_line_with_what_it_costs() {
        let before = BTreeMap::from([("getAccountInfo", 5), (INDEXER, 1)]);
        let now = BTreeMap::from([
            ("getAccountInfo", 7),
            (INDEXER, 4),
            (SENT, 1),
            ("getSignaturesForAddress", 20),
        ]);
        // an indexer read is ten, a transaction the four requests it usually is, the rest one
        assert_eq!(
            usage_line(&before, &now),
            "26 request(s), about 56 credit(s) (getSignaturesForAddress 20, the pool's indexer 3, \
             getAccountInfo 2, a transaction sent 1)"
        );
        assert_eq!(usage_line(&now, &now), "0 request(s), about 0 credit(s)");
    }

    #[test]
    fn a_programs_instructions_are_found_among_those_named_and_those_called() {
        use base64::Engine;
        use solana_instruction::AccountMeta;
        use solana_message::{v1, VersionedMessage};

        let key = |fill: u8| Pubkey::new_from_array([fill; 32]);
        let (payer, ring, pool) = (key(1), key(2), key(3));
        // A version 1 transaction, as the ring's are: one instruction for the pool and one for
        // the ring program.
        let named = [
            Instruction {
                program_id: pool,
                accounts: vec![AccountMeta::new(payer, true), AccountMeta::new(key(4), false)],
                data: vec![1, 1],
            },
            Instruction {
                program_id: ring,
                accounts: vec![
                    AccountMeta::new(payer, true),
                    AccountMeta::new(key(4), false),
                    AccountMeta::new_readonly(key(5), false),
                ],
                data: vec![9, 1, 2],
            },
        ];
        let message = v1::Message::try_compile(&address(&payer), &named, Default::default()).unwrap();
        let place = |key: Pubkey| {
            message
                .account_keys
                .iter()
                .position(|held| pubkey(held) == key)
                .unwrap()
        };
        let sent = VersionedTransaction {
            signatures: vec![Signature::default()],
            message: VersionedMessage::V1(message.clone()),
        };
        let encoded = base64::engine::general_purpose::STANDARD.encode(wincode::serialize(&sent).unwrap());
        let landed = json!({
            "meta": {
                "err": null,
                "loadedAddresses": {"writable": [], "readonly": []},
                "innerInstructions": [{
                    "index": 1,
                    "instructions": [
                        {"programIdIndex": place(pool), "accounts": [place(payer)], "data": bs58::encode([7u8]).into_string()},
                        {"programIdIndex": place(ring), "accounts": [place(key(5))], "data": bs58::encode([12u8, 0, 255]).into_string()},
                    ],
                }],
            },
            "transaction": [encoded, "base64"],
            "version": 1,
        });
        // the one the transaction named, then the one another program called, each with its
        // accounts
        assert_eq!(
            instructions_of(&landed, &ring).unwrap(),
            vec![
                (vec![9, 1, 2], vec![payer, key(4), key(5)]),
                (vec![12, 0, 255], vec![key(5)]),
            ]
        );
        assert_eq!(instructions_of(&landed, &pool).unwrap().len(), 2);
        assert!(instructions_of(&landed, &key(9)).unwrap().is_empty());

        // A transaction that failed did nothing.
        let mut failed = landed.clone();
        failed["meta"]["err"] = json!({"InstructionError": [1, {"Custom": 624}]});
        assert!(instructions_of(&failed, &ring).unwrap().is_empty());
        // What cannot be read whole is an error, never part of an answer.
        let mut beyond = landed.clone();
        beyond["meta"]["innerInstructions"][0]["instructions"][1]["accounts"] = json!([64]);
        assert!(instructions_of(&beyond, &ring).is_err());
        let mut garbled = landed.clone();
        garbled["meta"]["innerInstructions"][0]["instructions"][1]["data"] = json!("0OIl");
        assert!(instructions_of(&garbled, &ring).is_err());
        let mut cut = landed.clone();
        cut["transaction"][0] = json!(base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3]));
        assert!(instructions_of(&cut, &ring).is_err());
        let mut as_json = landed.clone();
        as_json["transaction"] = json!({"message": {"accountKeys": []}});
        assert!(instructions_of(&as_json, &ring).is_err());
        let mut unrecorded = landed.clone();
        unrecorded["meta"] = Value::Null;
        assert!(instructions_of(&unrecorded, &ring).is_err());
    }

    #[test]
    fn a_programs_own_error_is_read_from_either_way_a_send_reports_it() {
        assert_eq!(custom_code("InstructionError(0, Custom(7009))"), Some(7009));
        assert_eq!(
            custom_code("Transaction simulation failed: custom program error: 0x1b61"),
            Some(7009)
        );
        assert_eq!(custom_code("Custom(x)"), None);
        assert_eq!(custom_code("the transaction was not confirmed in 30 seconds"), None);
    }

    #[test]
    fn an_instance_is_on_devnet_or_a_localnet_and_never_on_another_public_cluster() {
        cluster_allowed(DEVNET, DEVNET_GENESIS).unwrap();
        cluster_allowed(LOCALNET, "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin").unwrap();
        for genesis in [
            MAINNET_GENESIS,
            TESTNET_GENESIS,
            "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin",
        ] {
            let error = cluster_allowed(DEVNET, genesis).unwrap_err().to_string();
            assert!(error.contains("Nothing was sent"), "{error}");
        }
        for genesis in [MAINNET_GENESIS, TESTNET_GENESIS, DEVNET_GENESIS] {
            assert!(cluster_allowed(LOCALNET, genesis).is_err(), "{genesis}");
        }
        for network in ["solana-mainnet", "mainnet-beta", "", "devnet"] {
            assert!(cluster_allowed(network, DEVNET_GENESIS).is_err(), "{network}");
        }
    }

    #[test]
    fn proofs_come_back_in_the_order_asked_or_not_at_all() {
        let asked = [[1u8; 32], [2u8; 32], [3u8; 32]];
        let found = vec![([3u8; 32], 'c'), ([1u8; 32], 'a'), ([2u8; 32], 'b')];
        let ordered = in_order(&asked, found, |proof| proof.0).unwrap();
        assert_eq!(ordered.iter().map(|proof| proof.1).collect::<String>(), "abc");
        assert!(in_order(&asked, vec![([1u8; 32], 'a')], |proof| proof.0).is_none());
        let wrong = vec![([1u8; 32], 'a'), ([2u8; 32], 'b'), ([9u8; 32], 'x')];
        assert!(in_order(&asked, wrong, |proof| proof.0).is_none());
    }
}
