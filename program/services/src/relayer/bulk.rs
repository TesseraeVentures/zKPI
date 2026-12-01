//! One hedge for many end clients, or a list of different ones, in one request.
//!
//! A partner asks for the orders to be prepared and is given a message for each sub-account
//! to sign. Each is a transaction of its own, signed by that sub-account's own key and by no
//! one else's but the relayer's, which pays. The partner sends the signatures back in one
//! request. The relayer checks each against the message it kept and puts the transactions in
//! a row. It sends them one at a time, no faster than the RPC takes them, and looks for all
//! that are waiting with one request.
//!
//! What it says of each is what the chain said and no more: landed, failed (the chain ran it
//! and refused it, so nothing changed), expired (it was never sent), or unconfirmed (it was
//! sent and the chain has not shown it). **Nothing is ever sent a second time.** A hedge that
//! failed or expired is the partner's to place again, after a look at why.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use maker_log::sha256_hex;
use maker_state::Key;
use serde_json::{json, Value};
use solana_address::Address;
use solana_transaction::Transaction;

use super::keyed::not_yours;
use super::{
    chain_down, refuse, text, token_account, trader_of, Answer, Caller, Making, Refusal, Relayer,
    PREPARED_SECS,
};
use crate::chain::{Chain, Landed};
use crate::client::Id;

/// How often the transactions that are waited for are looked for, in milliseconds.
pub const LOOK_EVERY_MS: u64 = 2_000;
/// How long one is looked for. A blockhash lasts about a minute, so after two a transaction
/// the chain has not shown will not land.
pub const GIVE_UP_MS: u64 = 120_000;
/// How many bulk requests are remembered, and for how long.
const BATCHES_MOST: usize = 64;
const BATCH_KEPT_SECS: u64 = 3_600;

enum State {
    /// It was not prepared, and why.
    Refused {
        code: String,
        message: String,
    },
    /// Prepared, and waiting for its signature.
    Waiting {
        id: String,
    },
    /// Signed, and in the row to be sent.
    Queued {
        signature: String,
    },
    Sent {
        signature: String,
    },
    /// The chain ran it. `result` is what [`Relayer::landed`] answers for it.
    Landed {
        signature: String,
        result: Value,
    },
    /// Its time ran out before it was sent. Nothing was sent.
    Expired,
    /// Sent, and the chain did not show it in the time one is looked for.
    Unconfirmed {
        signature: String,
    },
}

struct Item {
    account: String,
    market: Value,
    tenor: Value,
    state: State,
}

pub(super) struct Batch {
    owner: String,
    made: u64,
    items: Vec<Item>,
}

/// A signed transaction in the row.
struct Queued {
    transaction: Transaction,
    signature: String,
    trader: Address,
    maker: Address,
    market: Id,
    named: Key,
    owner: String,
    batch: (String, usize),
    made: u64,
}

/// A transaction that was sent and is looked for.
struct Pending {
    signature: String,
    trader: Address,
    maker: Address,
    market: Id,
    named: Key,
    owner: String,
    batch: Option<(String, usize)>,
    sent_ms: u64,
}

#[derive(Default)]
pub(super) struct Bulk {
    batches: BTreeMap<String, Batch>,
    queue: VecDeque<Queued>,
    pending: Vec<Pending>,
    serial: u64,
    sent_ms: Option<u64>,
    looked_ms: u64,
}

impl Bulk {
    /// Look for a transaction sent for a key's holder, so that the stream can say what became
    /// of it without being asked.
    pub(super) fn watch(
        &mut self,
        signature: &str,
        (trader, maker): (Address, Address),
        market: Id,
        named: Key,
        owner: &str,
        now_ms: u64,
    ) {
        self.pending.push(Pending {
            signature: signature.to_string(),
            trader,
            maker,
            market,
            named,
            owner: owner.to_string(),
            batch: None,
            sent_ms: now_ms,
        });
    }

    /// Whether anything is in the row or looked for.
    pub(super) fn busy(&self) -> bool {
        !self.queue.is_empty() || !self.pending.is_empty()
    }

    fn set(&mut self, at: &(String, usize), state: State) {
        if let Some(item) = self
            .batches
            .get_mut(&at.0)
            .and_then(|batch| batch.items.get_mut(at.1))
        {
            item.state = state;
        }
    }
}

fn item_json(item: &Item, made: u64, now: u64) -> Value {
    let mut out = json!({"account": item.account, "market": item.market, "tenor": item.tenor});
    let mut put = |name: &str, value: Value| out[name] = value;
    match &item.state {
        State::Refused { code, message } => {
            put("status", json!("refused"));
            put("error", json!(code));
            put("message", json!(message));
        }
        State::Waiting { id } => {
            // one that waited too long for its signature was never sent
            let late = now.saturating_sub(made) >= PREPARED_SECS;
            put("status", json!(if late { "expired" } else { "waiting" }));
            put("id", json!(id));
        }
        State::Queued { signature } => {
            put("status", json!("queued"));
            put("signature", json!(signature));
        }
        State::Sent { signature } => {
            put("status", json!("sent"));
            put("signature", json!(signature));
        }
        State::Landed { signature, result } => {
            let ok = result["ok"] == true;
            put("status", json!(if ok { "landed" } else { "failed" }));
            put("signature", json!(signature));
            for name in ["slot", "reason", "error", "fill"] {
                put(name, result[name].clone());
            }
        }
        State::Expired => put("status", json!("expired")),
        State::Unconfirmed { signature } => {
            put("status", json!("unconfirmed"));
            put("signature", json!(signature));
            put(
                "message",
                json!("It was sent and the chain has not shown it. Look the signature up before placing this again."),
            );
        }
    }
    out
}

fn settled(item: &Item, made: u64, now: u64) -> bool {
    match &item.state {
        State::Waiting { .. } => now.saturating_sub(made) >= PREPARED_SECS,
        State::Queued { .. } | State::Sent { .. } => false,
        _ => true,
    }
}

impl Relayer<'_> {
    /// The orders a bulk request asks for, each with the account it is for: a list of
    /// different ones (`orders`, each naming its `account`), or one order for many
    /// (`order` with `accounts`, a list or `"all"`).
    fn orders_of(body: &Value, caller: &Caller) -> Result<Vec<(Value, Value)>, Refusal> {
        let bad = |words: &str| refuse(400, "orders", words);
        if let Some(list) = body["orders"].as_array() {
            return Ok(list
                .iter()
                .map(|order| (order["account"].clone(), order.clone()))
                .collect());
        }
        let order = &body["order"];
        if !order.is_object() {
            return Err(bad(
                "Send `orders`, a list that names an `account` each, or one `order` with `accounts`.",
            ));
        }
        let accounts: Vec<Value> = match &body["accounts"] {
            Value::String(all) if all == "all" => caller
                .account
                .accounts
                .iter()
                .map(|account| json!(account.to_string()))
                .collect(),
            Value::Array(list) => list.clone(),
            _ => return Err(bad("`accounts` is a list of addresses, or \"all\".")),
        };
        Ok(accounts
            .into_iter()
            .map(|account| (account, order.clone()))
            .collect())
    }

    /// Prepare many orders at once. Each account must be one of the key's own. Each order
    /// that can be prepared comes back with its message to sign, and each that cannot with
    /// the reason, so one client's refusal does not hold up another's hedge.
    ///
    /// Orders in one market are previewed one after another, in the order given: the second
    /// client's price is the house's price after the first client's fill.
    pub fn bulk_prepare(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        body: &Value,
        caller: &Caller,
    ) -> Answer {
        let orders = Self::orders_of(body, caller)?;
        let most = self.settings.bulk_most;
        if orders.is_empty() || orders.len() > most {
            return Err(refuse(
                400,
                "orders",
                format!("One request carries from 1 to {most} orders."),
            ));
        }
        // whose it is, before anything is asked of the chain
        let mut asked: Vec<Result<Address, Refusal>> = Vec::with_capacity(orders.len());
        let mut seen: BTreeSet<(Address, String, String)> = BTreeSet::new();
        for (account, order) in &orders {
            asked.push(trader_of(account.as_str()).and_then(|trader| {
                if !caller.account.holds(&trader) {
                    return Err(not_yours(&trader));
                }
                let place = (
                    trader,
                    order["market"].as_str().unwrap_or("").to_string(),
                    order["tenor"].as_str().unwrap_or("").to_string(),
                );
                if !seen.insert(place) {
                    return Err(refuse(
                        400,
                        "duplicate",
                        "One request carries one order for an account in a market and tenor.",
                    ));
                }
                Ok(trader)
            }));
        }
        // which of them hold test tokens: one request for all
        let (mint, token_program) = Self::mint(self.view(chain, now)?);
        let owners: Vec<Address> = asked
            .iter()
            .filter_map(|trader| trader.as_ref().ok().copied())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let tokens: Vec<Address> = owners
            .iter()
            .map(|owner| token_account(owner, &mint, &token_program))
            .collect();
        let found = chain.accounts(&tokens).map_err(chain_down)?;
        let mut making = Making {
            tokens: Some(
                owners
                    .iter()
                    .zip(&found)
                    .filter(|(_, account)| account.is_some())
                    .map(|(owner, _)| owner.to_bytes())
                    .collect(),
            ),
            ..Making::default()
        };

        self.bulk.serial += 1;
        let batch =
            sha256_hex(format!("{}|{now}|{}", caller.account.id, self.bulk.serial).as_bytes())
                [..32]
                .to_string();
        let mut items = Vec::with_capacity(orders.len());
        let mut shown = Vec::with_capacity(orders.len());
        for (index, ((account, order), trader)) in orders.iter().zip(asked).enumerate() {
            let prepared = trader.and_then(|trader| {
                let mut request = order.clone();
                request["trader"] = json!(trader.to_string());
                making.batch = Some((batch.clone(), index));
                self.prepare_in(chain, now, &request, &mut making)
            });
            let account = match account.as_str() {
                Some(account) => account.to_string(),
                None => account.to_string(),
            };
            let (market, tenor) = (order["market"].clone(), order["tenor"].clone());
            let mut line = json!({"account": account, "market": market, "tenor": tenor});
            let state = match prepared {
                Ok(prepared) => {
                    line["ok"] = json!(true);
                    for name in ["id", "message", "preview"] {
                        line[name] = prepared[name].clone();
                    }
                    State::Waiting {
                        id: prepared["id"].as_str().unwrap_or("").to_string(),
                    }
                }
                Err(refusal) => {
                    line["ok"] = json!(false);
                    line["error"] = json!(refusal.code);
                    line["message"] = json!(refusal.message);
                    State::Refused {
                        code: refusal.code.to_string(),
                        message: refusal.message,
                    }
                }
            };
            shown.push(line);
            items.push(Item {
                account,
                market,
                tenor,
                state,
            });
        }

        // room for this one: the oldest that is done with goes first
        let batches = &mut self.bulk.batches;
        batches.retain(|_, kept| now.saturating_sub(kept.made) < BATCH_KEPT_SECS);
        while batches.len() >= BATCHES_MOST {
            let oldest = batches
                .iter()
                .min_by_key(|(_, kept)| kept.made)
                .map(|(id, _)| id.clone())
                .expect("not empty");
            batches.remove(&oldest);
        }
        batches.insert(
            batch.clone(),
            Batch {
                owner: caller.account.id.clone(),
                made: now,
                items,
            },
        );
        Ok(json!({"batch": batch, "expires_in": PREPARED_SECS, "items": shown}))
    }

    fn batch_of(&self, batch: &str, caller: &Caller) -> Result<&Batch, Refusal> {
        self.bulk
            .batches
            .get(batch)
            .filter(|kept| kept.owner == caller.account.id)
            .ok_or_else(|| refuse(404, "batch", "That bulk request is not known here."))
    }

    /// Take the signatures of a prepared bulk request: `{batch, signatures: [{id, signature}]}`,
    /// each `id` a prepared order's. Each signature is checked against the message kept here.
    /// One that is good puts its transaction in the row to be sent. One that is not is said
    /// in `refused`, and its order still waits for the right one until its time runs out.
    /// The answer is the request's state, as [`Relayer::bulk_status`] gives it.
    pub fn bulk_submit(&mut self, now: u64, body: &Value, caller: &Caller) -> Answer {
        let batch = text(body, "batch")?.to_string();
        self.batch_of(&batch, caller)?;
        let signatures = body["signatures"]
            .as_array()
            .ok_or_else(|| refuse(400, "signatures", "`signatures` is a list."))?;
        let mut refused = Vec::new();
        for entry in signatures {
            let id = entry["id"].as_str().unwrap_or("");
            let taken = self.take_signature(now, &batch, id, entry, caller);
            if let Err(refusal) = taken {
                refused.push(json!({"id": id, "error": refusal.code, "message": refusal.message}));
            }
        }
        let mut answer = self.bulk_status(now, &batch, caller)?;
        answer["refused"] = json!(refused);
        Ok(answer)
    }

    fn take_signature(
        &mut self,
        now: u64,
        batch: &str,
        id: &str,
        entry: &Value,
        caller: &Caller,
    ) -> Result<(), Refusal> {
        let place = self
            .prepared
            .get(id)
            .and_then(|waiting| waiting.batch.clone())
            .filter(|(of, _)| of == batch)
            .ok_or_else(|| {
                refuse(
                    410,
                    "expired",
                    "That order is not waiting in this bulk request. Prepare it again.",
                )
            })?;
        let theirs = self.signature_for(now, id, text(entry, "signature")?)?;
        self.may_relay(now, Some(caller))?;
        let waiting = self.prepared.remove(id).expect("found above");
        let (trader, maker, market, named, made) = (
            waiting.trader,
            waiting.maker,
            waiting.market,
            waiting.named.clone(),
            waiting.made,
        );
        let transaction = self.signed(waiting, theirs)?;
        let signature = transaction.signatures[0].to_string();
        self.relayed(now, Some(caller));
        self.bulk.set(
            &place,
            State::Queued {
                signature: signature.clone(),
            },
        );
        self.bulk.queue.push_back(Queued {
            transaction,
            signature,
            trader,
            maker,
            market,
            named,
            owner: caller.account.id.clone(),
            batch: place,
            made,
        });
        Ok(())
    }

    /// What has become of each order of a bulk request. `done` is true once none of them can
    /// change any more.
    pub fn bulk_status(&self, now: u64, batch: &str, caller: &Caller) -> Answer {
        let kept = self.batch_of(batch, caller)?;
        Ok(json!({
            "batch": batch,
            "done": kept.items.iter().all(|item| settled(item, kept.made, now)),
            "items": kept.items.iter().map(|item| item_json(item, kept.made, now))
                .collect::<Vec<_>>(),
        }))
    }

    /// Say on the stream what an order of a key's holder has come to.
    fn say_order(&mut self, owner: &str, at: Option<&(String, usize)>, mut line: Value) {
        line["type"] = json!("order");
        line["batch"] = json!(at.map(|(batch, _)| batch));
        self.hub.say_account(owner, &line);
    }

    fn say_item(&mut self, owner: &str, at: &(String, usize), now: u64) {
        let line = self
            .bulk
            .batches
            .get(&at.0)
            .and_then(|batch| Some(item_json(batch.items.get(at.1)?, batch.made, now)));
        if let Some(line) = line {
            self.say_order(owner, Some(at), line);
        }
    }

    /// Send the next transaction in the row, if the last was sent long enough ago. One that
    /// has waited past its time is not sent at all.
    pub(super) fn send_queued(&mut self, chain: &mut dyn Chain, now_ms: u64) {
        let now = now_ms / 1_000;
        while self
            .bulk
            .queue
            .front()
            .is_some_and(|next| now.saturating_sub(next.made) >= PREPARED_SECS)
        {
            let late = self.bulk.queue.pop_front().expect("a front");
            self.bulk.set(&late.batch, State::Expired);
            self.say_item(&late.owner, &late.batch, now);
        }
        let due = self
            .bulk
            .sent_ms
            .is_none_or(|at| now_ms.saturating_sub(at) >= self.settings.send_gap_ms);
        if !due {
            return;
        }
        let Some(next) = self.bulk.queue.pop_front() else {
            return;
        };
        self.bulk.sent_ms = Some(now_ms);
        // Handed to the chain once. If the RPC does not answer, whether it took the
        // transaction is not known, so it is looked for like any other and never sent again.
        if let Err(error) = chain.post(&next.transaction) {
            eprintln!("perps-relayer: {error}");
        }
        self.bulk.set(
            &next.batch,
            State::Sent {
                signature: next.signature.clone(),
            },
        );
        self.say_item(&next.owner, &next.batch, now);
        self.bulk.pending.push(Pending {
            signature: next.signature,
            trader: next.trader,
            maker: next.maker,
            market: next.market,
            named: next.named,
            owner: next.owner,
            batch: Some(next.batch),
            sent_ms: now_ms,
        });
    }

    /// Look for the transactions that were sent: one request for all of them, and then each
    /// that the chain has confirmed is read once for what it did.
    pub(super) fn look(&mut self, chain: &mut dyn Chain, now_ms: u64) {
        if self.bulk.pending.is_empty()
            || now_ms.saturating_sub(self.bulk.looked_ms) < LOOK_EVERY_MS
        {
            return;
        }
        self.bulk.looked_ms = now_ms;
        let signatures: Vec<String> = self
            .bulk
            .pending
            .iter()
            .map(|pending| pending.signature.clone())
            .collect();
        let confirmed = match chain.confirmed(&signatures) {
            Ok(confirmed) if confirmed.len() == signatures.len() => confirmed,
            Ok(_) => return,
            Err(error) => {
                eprintln!("perps-relayer: {error}");
                return;
            }
        };
        for (signature, confirmed) in signatures.iter().zip(confirmed) {
            if confirmed {
                match chain.transaction(signature) {
                    Ok(Some(landed)) => self.finish(signature, &landed),
                    // confirmed, and the RPC cannot give it yet: the next look will
                    Ok(None) => {}
                    Err(error) => eprintln!("perps-relayer: {error}"),
                }
            }
        }
        // what the chain has not shown in the time one is looked for is given up, and said so
        let now = now_ms / 1_000;
        let (late, still): (Vec<Pending>, Vec<Pending>) = std::mem::take(&mut self.bulk.pending)
            .into_iter()
            .partition(|pending| now_ms.saturating_sub(pending.sent_ms) >= GIVE_UP_MS);
        self.bulk.pending = still;
        for pending in late {
            match &pending.batch {
                Some(at) => {
                    self.bulk.set(
                        at,
                        State::Unconfirmed {
                            signature: pending.signature.clone(),
                        },
                    );
                    self.say_item(&pending.owner, at, now);
                }
                None => self.say_order(
                    &pending.owner,
                    None,
                    json!({"account": pending.trader.to_string(),
                           "market": pending.named.market, "tenor": pending.named.tenor,
                           "status": "unconfirmed", "signature": pending.signature}),
                ),
            }
        }
    }

    /// A transaction that was looked for has landed: its order is marked, and the stream
    /// tells its key's holder what it did. One that no key's holder is waiting on is nothing
    /// here.
    pub(super) fn finish(&mut self, signature: &str, landed: &Landed) {
        let Some(at) = self
            .bulk
            .pending
            .iter()
            .position(|pending| pending.signature == signature)
        else {
            return;
        };
        let pending = self.bulk.pending.remove(at);
        let result = self.landed_json(landed);
        match &pending.batch {
            Some(at) => {
                self.bulk.set(
                    at,
                    State::Landed {
                        signature: signature.to_string(),
                        result,
                    },
                );
                // the time matters only to an order that still waits, which this one does not
                self.say_item(&pending.owner, at, 0);
            }
            None => {
                let ok = result["ok"] == true;
                let mut line = json!({
                    "account": pending.trader.to_string(),
                    "market": pending.named.market, "tenor": pending.named.tenor,
                    "status": if ok { "landed" } else { "failed" }, "signature": signature,
                });
                for name in ["slot", "reason", "error", "fill"] {
                    line[name] = result[name].clone();
                }
                self.say_order(&pending.owner, None, line);
            }
        }
        self.report(
            &pending.owner,
            signature,
            landed,
            (&pending.trader, &pending.maker),
            pending.market,
            &pending.named,
        );
    }
}
