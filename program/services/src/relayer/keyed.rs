//! Requests with an API key: who asks, how often they may, and what a partner reads of its
//! own. A key says who is asking. It signs nothing and moves nothing: every trade of a
//! sub-account is still signed by that sub-account's own key, which the relayer never holds.

use std::collections::BTreeMap;

use maker_run::http::Request;
use serde_json::{json, Value};
use solana_address::Address;

use super::{chain_down, refuse, token_account, Answer, Refusal, Relayer};
use crate::chain::Chain;
use crate::client::token_balance;
use crate::partners::Account;

/// Who asks with a key: the partner or the desk it was issued to, and the key's hash, which
/// its limits are counted under. The key itself is not kept past the request.
#[derive(Debug, Clone, PartialEq)]
pub struct Caller {
    pub account: Account,
    pub key: String,
}

impl Caller {
    /// Whether `address` is one of this caller's own.
    pub fn owns(&self, address: &Address) -> Result<(), Refusal> {
        if self.account.holds(address) {
            Ok(())
        } else {
            Err(not_yours(address))
        }
    }
}

pub(super) fn not_yours(address: &Address) -> Refusal {
    refuse(
        403,
        "not_yours",
        format!("{address} is not one of this key's accounts."),
    )
}

fn unknown_key() -> Refusal {
    refuse(401, "key", "That API key is not known.")
}

impl Relayer<'_> {
    /// Who a request is from, if it carries a key. A key that is not known is refused whatever
    /// was asked, so that a partner with a mistyped key is told so and is not answered as a
    /// visitor.
    pub(super) fn caller(
        &mut self,
        now: u64,
        bearer: Option<&str>,
    ) -> Result<Option<Caller>, Refusal> {
        match bearer {
            Some(key) => self.caller_of(now, key).map(Some),
            None => Ok(None),
        }
    }

    /// Whose key this is. Each asking counts toward what the key may ask in a minute.
    pub fn caller_of(&mut self, now: u64, key: &str) -> Result<Caller, Refusal> {
        let book = self.book.as_mut().ok_or_else(unknown_key)?;
        book.refresh(now);
        let (account, hash) = book.who(key).ok_or_else(unknown_key)?;
        let asked = self.key_asks.entry(hash.clone()).or_default();
        if !Self::within(asked, now, 60, self.settings.key_requests_per_minute) {
            return Err(refuse(
                429,
                "key_busy",
                "This API key has asked as much as it may in a minute. Try again shortly.",
            ));
        }
        asked.push_back(now);
        Ok(Caller { account, key: hash })
    }

    /// What is under `/api/partner/`: all of it needs a key.
    pub(super) fn partner(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        request: &Request,
        name: &str,
        caller: &Caller,
    ) -> Answer {
        match (request.method.as_str(), name) {
            ("GET", "me") => Ok(self.me(caller)),
            ("GET", "accounts") => self.accounts(chain, now, caller),
            ("GET", "statement") => self.statement(caller),
            ("POST", "bulk/prepare") => {
                let body = Self::body(request)?;
                self.bulk_prepare(chain, now, &body, caller)
            }
            ("POST", "bulk/submit") => {
                let body = Self::body(request)?;
                self.bulk_submit(now, &body, caller)
            }
            ("GET", "bulk") => {
                let batch = request
                    .query
                    .get("batch")
                    .ok_or_else(|| refuse(400, "query", "`batch` is missing."))?;
                self.bulk_status(now, batch, caller)
            }
            (_, "me" | "accounts" | "statement" | "bulk/prepare" | "bulk/submit" | "bulk") => Err(
                refuse(405, "method", "That address does not take this method."),
            ),
            _ => Err(refuse(
                404,
                "not_found",
                "There is nothing at this address.",
            )),
        }
    }

    /// Who the key's holder is here, and what the key may do.
    pub fn me(&self, caller: &Caller) -> Value {
        let account = &caller.account;
        let partner = account.partner.as_ref();
        json!({
            "id": account.id,
            "kind": account.kind(),
            "share": partner.map(|partner| partner.share),
            "fee_holiday_until": partner.and_then(|partner| partner.fee_holiday_until.clone()),
            "accounts": account.accounts.iter().map(Address::to_string).collect::<Vec<_>>(),
            "network": self.settings.network,
            "limits": {
                "requests_per_minute": self.settings.key_requests_per_minute,
                "relays_per_minute": self.settings.key_relays_per_minute,
                "bulk_most": self.settings.bulk_most,
                "max_lots": self.settings.max_lots,
                "max_positions": self.settings.max_positions,
            },
        })
    }

    /// What each of the caller's accounts holds: its test tokens and its positions, and the
    /// positions added up by market across all of them. The positions are from the reading
    /// of the chain in use. The balances are one request for all the accounts, used for as
    /// long as a reading is.
    pub fn accounts(&mut self, chain: &mut dyn Chain, now: u64, caller: &Caller) -> Answer {
        let fresh = self.settings.fresh_secs;
        let (mint, token_program) = Self::mint(self.view(chain, now)?);
        let owners = &caller.account.accounts;
        let tokens: Vec<Address> = owners
            .iter()
            .map(|owner| token_account(owner, &mint, &token_program))
            .collect();
        let kept = self
            .balances
            .get(&caller.account.id)
            .filter(|(read, held)| now.saturating_sub(*read) < fresh && held.len() == owners.len())
            .map(|(_, held)| held.clone());
        let balances = match kept {
            Some(balances) => balances,
            None => {
                let read = chain.accounts(&tokens).map_err(chain_down)?;
                let mut balances = Vec::with_capacity(read.len());
                for account in read {
                    balances.push(match account {
                        Some(account) => Some(token_balance(&account.data).map_err(chain_down)?),
                        None => None,
                    });
                }
                self.balances
                    .insert(caller.account.id.clone(), (now, balances.clone()));
                balances
            }
        };

        let view = self.view.as_ref().expect("read above");
        let mut rows = Vec::with_capacity(owners.len());
        let mut by_market: BTreeMap<(String, u64), Value> = BTreeMap::new();
        let mut totals = json!({"balance": 0i64, "margin": 0i64, "pnl": 0i64, "equity": 0i64,
                                "positions": 0u64});
        let add = |to: &mut Value, name: &str, amount: i64| {
            to[name] = json!(to[name].as_i64().unwrap_or(0).saturating_add(amount));
        };
        for ((owner, tokens), balance) in owners.iter().zip(&tokens).zip(&balances) {
            let positions: Vec<Value> = view
                .positions_of(owner)
                .filter_map(|position| {
                    let days = u64::from(position.days);
                    Self::position_json(view, position).map(|json| (days, json))
                })
                .map(|(days, position)| {
                    let lots = position["lots"].as_i64().unwrap_or(0);
                    let market = position["market"].as_str().unwrap_or("").to_string();
                    let sum = by_market.entry((market, days)).or_insert_with(|| {
                        json!({"market": position["market"], "tenor": position["tenor"],
                               "accounts": 0u64, "long": 0i64, "short": 0i64, "net": 0i64,
                               "margin": 0i64, "pnl": 0i64, "equity": 0i64})
                    });
                    add(sum, "accounts", 1);
                    add(sum, if lots > 0 { "long" } else { "short" }, lots.abs());
                    add(sum, "net", lots);
                    for name in ["margin", "pnl", "equity"] {
                        let amount = position[name].as_i64().unwrap_or(0);
                        add(sum, name, amount);
                        add(&mut totals, name, amount);
                    }
                    add(&mut totals, "positions", 1);
                    position
                })
                .collect();
            add(&mut totals, "balance", balance.unwrap_or(0));
            rows.push(json!({
                "account": owner.to_string(),
                "tokens": tokens.to_string(),
                "balance": balance,
                "positions": positions,
            }));
        }
        Ok(json!({
            "id": caller.account.id,
            "slot": view.slot,
            "accounts": rows,
            "markets": by_market.into_values().collect::<Vec<_>>(),
            "totals": totals,
        }))
    }

    /// The partner's statement of rebates and revenue share, as the fee ledger last wrote it:
    /// `partners/<id>.json` in the ledger's folder. It is read for the partner whose key asks
    /// and for no one else: the file's name is made from the key's own partner and from
    /// nothing in the request.
    pub fn statement(&self, caller: &Caller) -> Answer {
        let none = |words: &str| refuse(404, "no_statement", words);
        if caller.account.partner.is_none() {
            return Err(none("A desk has no statement: it has no share of any fee."));
        }
        let folder = self
            .settings
            .ledger
            .as_ref()
            .ok_or_else(|| none("This relayer is not given the fee ledger's statements."))?;
        let id = &caller.account.id;
        // an id is lower-case letters, digits and hyphens: it names a file and nothing else
        crate::partners::valid_id(id)
            .map_err(|error| chain_down(format!("a partner's id: {error}")))?;
        let path = folder.join("partners").join(format!("{id}.json"));
        let bytes = std::fs::read(&path).map_err(|_| {
            none("The fee ledger has not written a statement for this partner yet.")
        })?;
        let unreadable = |why: String| {
            eprintln!("perps-relayer: {}: {why}", path.display());
            refuse(
                502,
                "statement",
                "The fee ledger's statement for this partner cannot be read.",
            )
        };
        let statement: Value =
            serde_json::from_slice(&bytes).map_err(|error| unreadable(error.to_string()))?;
        if statement["partner"].as_str() != Some(id.as_str()) {
            return Err(unreadable("it is not this partner's statement".into()));
        }
        let written = std::fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|since| since.as_secs());
        Ok(json!({"statement": statement, "written": written}))
    }
}
