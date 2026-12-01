//! What the relayer answers of a maker's vault (`docs/collateral_and_makers_spec.md`, section
//! 20), for the vault's page:
//!
//! - `GET vault`: the house's vault, its tiers, what it holds and what a share is worth now,
//!   and the record of a share's value, sampled from the chain;
//! - `GET vault/receipts?depositor=`: one visitor's receipts, what each would pay now, when each
//!   unlocks and what waits on it;
//! - `POST vault/prepare`: a deposit or a withdrawal as a transaction for the visitor to sign,
//!   which is sent by `POST submit` as any other;
//! - `POST vault/claim`: the claim of a request whose wait is over, which needs no signature but
//!   the relayer's, so the visitor need not wait for the keeper.
//!
//! Every figure comes from the program's own rules, at the chain as last read.
//!
//! The record of a share's value is the relayer's own reading of the chain, at most once every
//! [`RECORD_EVERY_SECS`], kept in a file when one is named. It is what the chain held at each
//! reading, and nothing between two readings.

use std::io::Write as _;
use std::path::PathBuf;

use whether_perps_collateral::state::{Pending, Receipt, VaultAccount, MAKER_TIER};
use whether_program_core::collateral as rules;

use super::*;
use crate::vault::{self as vaults, Worth};

/// What a prepared request of the vault names as its market: none is listed at it.
const NO_MARKET: Id = (u16::MAX, 0);

/// The least time between two readings of a share's value that the record keeps.
pub const RECORD_EVERY_SECS: u64 = 600;
/// The most readings the record keeps: about four months at one every ten minutes.
pub const RECORD_MOST: usize = 20_000;

/// One reading of what a share of the house's vault was worth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    /// When it was read, in seconds since 1970, and the chain's slot then.
    pub time: u64,
    pub slot: u64,
    /// A share's value, in millionths of a unit of test USDC for one share.
    pub per_share: i64,
    /// The pool's value and the shares in issue.
    pub value: i64,
    pub total_shares: i64,
}

impl Sample {
    fn json(&self) -> Value {
        json!({"time": self.time, "slot": self.slot, "per_share": self.per_share,
               "value": self.value, "total_shares": self.total_shares})
    }

    fn read(line: &str) -> Option<Sample> {
        let v: Value = serde_json::from_str(line).ok()?;
        Some(Sample {
            time: v["time"].as_u64()?,
            slot: v["slot"].as_u64()?,
            per_share: v["per_share"].as_i64()?,
            value: v["value"].as_i64()?,
            total_shares: v["total_shares"].as_i64()?,
        })
    }
}

/// The record of a share's value, and the file it is kept in.
#[derive(Debug, Default)]
pub struct Record {
    path: Option<PathBuf>,
    samples: Vec<Sample>,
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
            self.samples = text.lines().filter_map(Sample::read).collect();
            self.samples.sort_by_key(|sample| sample.time);
            let extra = self.samples.len().saturating_sub(RECORD_MOST);
            self.samples.drain(..extra);
        }
    }

    /// Adds a reading, unless the last is younger than [`RECORD_EVERY_SECS`].
    pub fn note(&mut self, sample: Sample) {
        self.load();
        if self
            .samples
            .last()
            .is_some_and(|last| sample.time < last.time.saturating_add(RECORD_EVERY_SECS))
        {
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
                    "perps-relayer: the vault's record {}: {error}",
                    path.display()
                );
            }
        }
        self.samples.push(sample);
        let extra = self.samples.len().saturating_sub(RECORD_MOST);
        self.samples.drain(..extra);
    }

    pub fn samples(&mut self) -> &[Sample] {
        self.load();
        &self.samples
    }
}

fn no_vault() -> Refusal {
    refuse(
        404,
        "no_vault",
        "The house has not opened its pool to depositors.",
    )
}

fn depositor_of(text: Option<&str>) -> Result<Address, Refusal> {
    text.and_then(|text| address(text).ok())
        .ok_or_else(|| refuse(400, "depositor", "`depositor` is not an address."))
}

fn tier_of(value: &Value) -> Result<u8, Refusal> {
    value["tier"]
        .as_u64()
        .and_then(|tier| u8::try_from(tier).ok())
        .filter(|tier| *tier != MAKER_TIER)
        .ok_or_else(|| refuse(400, "tier", "`tier` is not one of the vault's tiers."))
}

fn vault_refusal(error: rules::Error) -> Refusal {
    match error {
        rules::Error::PoolShort => refuse(
            409,
            "pool_short",
            "The pool must keep what it holds against open positions, so this waits until it can pay.",
        ),
        rules::Error::VaultEmpty => refuse(
            409,
            "vault_empty",
            "A share is worth nothing now, so none is bought or sold back.",
        ),
        rules::Error::TooSmall => refuse(409, "too_small", "That amount buys no share, or the shares pay nothing."),
        rules::Error::TierFull => refuse(409, "tier_full", "This tier has no room for that amount."),
        other => refuse(409, "rule", format!("The vault's rules refuse this ({other:?}).")),
    }
}

/// What a tier is, as the page shows it.
fn tier_json(index: usize, tier: &whether_perps_collateral::state::Tier) -> Value {
    json!({
        "tier": index,
        "cap": tier.cap,
        "share": tier.share,
        "lockup_secs": tier.lockup,
        "held": tier.held,
        "waiting": tier.waiting,
        "room": (tier.cap as i128 - tier.held as i128 - tier.waiting as i128).max(0) as i64,
    })
}

fn pending_json(receipt: &Receipt) -> Value {
    match receipt.pending {
        Pending::Nothing => Value::Null,
        Pending::Deposit => json!({"kind": "deposit", "amount": receipt.pending_amount,
                                   "ready_at": receipt.ready_at}),
        Pending::Withdrawal => json!({"kind": "withdrawal", "shares": receipt.pending_amount,
                                      "ready_at": receipt.ready_at}),
    }
}

impl<'a> Relayer<'a> {
    /// The house's vault and what it is worth, from the reading in use.
    fn vault_now(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
    ) -> Result<(VaultAccount, Worth, Maker), Refusal> {
        let maker = self.settings.maker;
        let view = self.view(chain, now)?;
        let (vault, worth) =
            vaults::worth(&view.all, &maker, view.pool_of(&maker)).ok_or_else(no_vault)?;
        let owner = *view.maker(&maker).ok_or_else(no_vault)?;
        Ok((vault, worth, owner))
    }

    /// `GET vault`.
    pub fn vault_info(&mut self, chain: &mut dyn Chain, now: u64) -> Answer {
        let (vault, worth, owner) = self.vault_now(chain, now)?;
        let slot = self.view.as_ref().map_or(0, |view| view.slot);
        if let Some(per_share) = worth.per_share() {
            self.vault_record.note(Sample {
                time: now,
                slot,
                per_share,
                value: worth.value,
                total_shares: worth.total_shares,
            });
        }
        let bounds = self.view.as_ref().and_then(|view| view.all.bounds);
        let record: Vec<Value> = self
            .vault_record
            .samples()
            .iter()
            .map(Sample::json)
            .collect();
        let tracking = owner.tracking.expect("a maker with a vault keeps a total");
        Ok(json!({
            "maker": self.settings.maker.to_string(),
            "open": vault.open,
            "started": vault.started,
            "listed": vault.listed,
            "admitted": owner.admitted,
            "counted": tracking.counted,
            "markets": owner.markets,
            "wait_secs": vault.wait,
            "pool": worth.pool,
            "value": worth.value,
            "traders_ahead": rules::pool_value(0, worth.ahead, false).map(|v| -v).ok(),
            "total_shares": worth.total_shares,
            "per_share": worth.per_share(),
            "required": owner.required_total,
            "free": (worth.pool as i128 - owner.required_total as i128).max(0) as i64,
            "tiers": vault.tiers[..vault.count as usize]
                .iter()
                .enumerate()
                .map(|(index, tier)| tier_json(index, tier))
                .collect::<Vec<_>>(),
            "bounds": bounds.map(|b| json!({"min_wait_secs": b.min_wait, "max_share": b.max_share,
                                            "max_lockup_secs": b.max_lockup,
                                            "list_required": b.list_required})),
            "record": record,
            "record_every_secs": RECORD_EVERY_SECS,
            "slot": slot,
            "time": now,
        }))
    }

    /// `GET vault/receipts`: a visitor's receipts in the house's vault.
    pub fn vault_receipts(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        depositor: &Address,
    ) -> Answer {
        let (vault, worth, owner) = self.vault_now(chain, now)?;
        let maker = self.settings.maker;
        let view = self.view.as_ref().expect("just read");
        let listed = view.all.depositors.iter().any(|entry| {
            entry.maker == maker.to_bytes()
                && entry.depositor == depositor.to_bytes()
                && entry.admitted
        });
        let receipts: Vec<Value> = view
            .all
            .receipts
            .iter()
            .filter(|r| r.maker == maker.to_bytes() && r.depositor == depositor.to_bytes())
            .map(|receipt| {
                let sale = (receipt.shares > 0).then(|| {
                    vaults::sale(
                        &worth,
                        &vault,
                        receipt,
                        receipt.shares,
                        owner.required_total,
                    )
                });
                json!({
                    "tier": receipt.tier,
                    "shares": receipt.shares,
                    "cost": receipt.cost,
                    "worth": worth.of(receipt.shares),
                    "unlock": receipt.unlock,
                    "locked": rules::locked(receipt.unlock, now as i64, owner.admitted),
                    "sale": sale.map(|sale| match sale {
                        Ok(out) => json!({"paid": out.paid, "to_depositor": out.to_depositor,
                                          "to_treasury": out.to_treasury}),
                        Err(error) => json!({"refused": vault_refusal(error).message}),
                    }),
                    "pending": pending_json(receipt),
                })
            })
            .collect();
        let (mint, token_program) = Self::mint(view);
        let tokens = token_account(depositor, &mint, &token_program);
        let slot = view.slot;
        let balance = match chain.account(&tokens).map_err(chain_down)? {
            Some(account) => Some(token_balance(&account.data).map_err(chain_down)?),
            None => None,
        };
        Ok(json!({
            "depositor": depositor.to_string(),
            "listed": listed,
            "balance": balance,
            "receipts": receipts,
            "slot": slot,
            "time": now,
        }))
    }

    /// `POST vault/prepare`: `{depositor, kind: "deposit", tier, amount}` or
    /// `{depositor, kind: "withdraw", tier, shares}`, as a transaction for the visitor to sign.
    pub fn vault_prepare(&mut self, chain: &mut dyn Chain, now: u64, request: &Value) -> Answer {
        let me = self.key.pubkey();
        let maker = self.settings.maker;
        let depositor = depositor_of(request["depositor"].as_str())?;
        if depositor == me || depositor == maker {
            return Err(refuse(400, "depositor", "That address is not a visitor's."));
        }
        let tier = tier_of(request)?;
        let kind = text(request, "kind")?;
        let rent = self.receipt_rent(chain)?;
        let (vault, worth, owner) = self.vault_now(chain, now)?;
        let view = self.view.as_ref().expect("just read");
        let (mint, token_program) = Self::mint(view);
        let tokens = token_account(&depositor, &mint, &token_program);
        let receipt = view
            .all
            .receipts
            .iter()
            .find(|r| {
                r.maker == maker.to_bytes() && r.depositor == depositor.to_bytes() && r.tier == tier
            })
            .copied();
        if receipt.is_some_and(|r| r.pending != Pending::Nothing) {
            return Err(refuse(
                409,
                "waiting",
                "A request already waits on this receipt. Claim it first.",
            ));
        }
        let listed = view.all.depositors.iter().any(|entry| {
            entry.maker == maker.to_bytes()
                && entry.depositor == depositor.to_bytes()
                && entry.admitted
        });
        let mut instructions = Vec::new();
        let preview = match kind {
            "deposit" => {
                let amount = whole(request, "amount")?;
                if amount <= 0 {
                    return Err(refuse(400, "amount", "The amount is more than zero."));
                }
                if !vault.started || !vault.open {
                    return Err(refuse(409, "closed", "The vault takes no deposits now."));
                }
                if !owner.admitted {
                    return Err(refuse(
                        409,
                        "not_admitted",
                        "The house is not admitted, so its vault takes no deposits.",
                    ));
                }
                if vault.listed && !listed {
                    return Err(refuse(
                        403,
                        "not_listed",
                        "This vault takes deposits only from addresses the platform has listed.",
                    ));
                }
                let chosen = vault
                    .tier(tier)
                    .ok_or_else(|| refuse(404, "tier", "The vault has no such tier."))?;
                if !rules::tier_takes(chosen.held, chosen.waiting, amount, chosen.cap) {
                    return Err(vault_refusal(rules::Error::TierFull));
                }
                let shares = rules::vault_deposit(
                    amount,
                    worth.pool,
                    worth.ahead,
                    worth.total_shares,
                    chosen.held,
                    chosen.cap,
                )
                .map_err(vault_refusal)?;
                match chain.account(&tokens).map_err(chain_down)? {
                    None => {
                        return Err(refuse(
                            409,
                            "no_tokens",
                            "This address has no test tokens yet. Ask the faucet first.",
                        ))
                    }
                    Some(account) if token_balance(&account.data).map_err(chain_down)? < amount => {
                        return Err(refuse(409, "funds", "You do not hold that much test USDC."))
                    }
                    Some(_) => {}
                }
                if receipt.is_none() {
                    // the program takes a first receipt's rent from the depositor
                    instructions.push(lamports_transfer(&me, &depositor, rent));
                }
                instructions.push(self.program.deposit(
                    &depositor,
                    &tokens,
                    &maker,
                    tier,
                    &token_program,
                    amount,
                ));
                json!({"kind": "deposit", "amount": amount, "shares_now": shares,
                       "ready_at": now as i64 + vault.wait, "lockup_secs": chosen.lockup})
            }
            "withdraw" => {
                let shares = whole(request, "shares")?;
                let held = receipt
                    .ok_or_else(|| refuse(409, "no_receipt", "You hold no shares in this tier."))?;
                if shares <= 0 || shares > held.shares {
                    return Err(refuse(
                        400,
                        "shares",
                        "That is more shares than the receipt holds, or none.",
                    ));
                }
                if rules::locked(held.unlock, now as i64, owner.admitted) {
                    return Err(refuse(409, "locked", "These shares are still locked."));
                }
                let sale = vaults::sale(&worth, &vault, &held, shares, owner.required_total);
                instructions.push(self.program.withdraw(&depositor, &maker, tier, shares));
                json!({"kind": "withdraw", "shares": shares, "ready_at": now as i64 + vault.wait,
                "now": match sale {
                    Ok(out) => json!({"paid": out.paid, "to_depositor": out.to_depositor,
                                      "to_treasury": out.to_treasury}),
                    Err(error) => json!({"refused": vault_refusal(error).message}),
                }})
            }
            _ => return Err(refuse(400, "kind", "`kind` is `deposit` or `withdraw`.")),
        };
        self.hold(chain, now, &instructions, depositor, preview)
    }

    /// A prepared transaction kept for its visitor's signature, as `prepare` keeps one.
    fn hold(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        instructions: &[Instruction],
        trader: Address,
        preview: Value,
    ) -> Answer {
        let me = self.key.pubkey();
        let blockhash = chain.blockhash().map_err(chain_down)?;
        let message = Message::new_with_blockhash(instructions, Some(&me), &blockhash);
        let bytes = message.serialize();
        let id = sha256_hex(&bytes)[..32].to_string();
        self.prepared
            .retain(|_, waiting| now.saturating_sub(waiting.made) < PREPARED_SECS);
        while self.prepared.len() >= MOST_PREPARED {
            let oldest = self
                .prepared
                .iter()
                .min_by_key(|(_, waiting)| waiting.made)
                .map(|(id, _)| id.clone())
                .expect("not empty");
            self.prepared.remove(&oldest);
        }
        self.prepared.insert(
            id.clone(),
            Prepared {
                message,
                trader,
                maker: self.settings.maker,
                // a request of the vault trades in no market: these name none, so a stream
                // watching a key's fills finds nothing of it
                market: NO_MARKET,
                named: Key::new("", ""),
                made: now,
                batch: None,
            },
        );
        Ok(json!({
            "id": id,
            "message": base64::engine::general_purpose::STANDARD.encode(&bytes),
            "expires_in": PREPARED_SECS,
            "preview": preview,
        }))
    }

    /// What a receipt's account must hold to pay no rent, asked of the chain once.
    fn receipt_rent(&mut self, chain: &mut dyn Chain) -> Result<u64, Refusal> {
        let record = chain
            .account(&known(RENT_SYSVAR))
            .map_err(chain_down)?
            .ok_or_else(|| chain_down("the chain has no rent record".into()))?;
        rent_for(&record.data, Receipt::LEN).map_err(chain_down)
    }

    /// `POST vault/claim`: `{depositor, tier}`. The relayer sends the claim of a request whose
    /// wait is over. It moves only what the request asked, to the receipt's own depositor.
    pub fn vault_claim(&mut self, chain: &mut dyn Chain, now: u64, request: &Value) -> Answer {
        let me = self.key.pubkey();
        let maker = self.settings.maker;
        let depositor = depositor_of(request["depositor"].as_str())?;
        let tier = request["tier"]
            .as_u64()
            .and_then(|tier| u8::try_from(tier).ok())
            .ok_or_else(|| refuse(400, "tier", "`tier` is not one of the vault's tiers."))?;
        let (vault, worth, owner) = self.vault_now(chain, now)?;
        let view = self.view.as_ref().expect("just read");
        let receipt = view
            .all
            .receipts
            .iter()
            .find(|r| {
                r.maker == maker.to_bytes() && r.depositor == depositor.to_bytes() && r.tier == tier
            })
            .copied()
            .ok_or_else(|| refuse(404, "no_receipt", "There is no such receipt."))?;
        if receipt.pending == Pending::Nothing {
            return Err(refuse(409, "nothing", "Nothing waits on this receipt."));
        }
        if (now as i64) < receipt.ready_at {
            return Err(refuse(
                409,
                "not_ready",
                format!(
                    "This request may be claimed in {} seconds.",
                    receipt.ready_at - now as i64
                ),
            ));
        }
        // a sale the program would refuse now waits, and is not sent to be refused
        if receipt.pending == Pending::Withdrawal {
            match vaults::sale(
                &worth,
                &vault,
                &receipt,
                receipt.pending_amount,
                owner.required_total,
            ) {
                Ok(_) | Err(rules::Error::TooSmall) => {}
                Err(error) => return Err(vault_refusal(error)),
            }
        }
        let (mint, token_program) = Self::mint(view);
        let tokens = token_account(&depositor, &mint, &token_program);
        let per_minute = self.settings.relays_per_minute;
        if !Self::within(&mut self.relay_times, now, 60, per_minute) {
            return Err(refuse(
                429,
                "busy",
                "The relayer is sending as much as it sends in a minute. Try again shortly.",
            ));
        }
        let instruction = self
            .program
            .claim(&maker, &depositor, tier, &tokens, &token_program);
        let blockhash = chain.blockhash().map_err(chain_down)?;
        let message = Message::new_with_blockhash(&[instruction], Some(&me), &blockhash);
        let transaction = Transaction::new(&[self.key], message, blockhash);
        let signature = chain.post(&transaction).map_err(chain_down)?;
        self.relay_times.push_back(now);
        Ok(json!({"signature": signature}))
    }

    /// The vault's requests, over HTTP: `name` is what follows `/api/`.
    pub(super) fn vault_answer(
        &mut self,
        chain: &mut dyn Chain,
        now: u64,
        request: &Request,
        name: &str,
    ) -> Answer {
        match (request.method.as_str(), name) {
            ("GET", "vault") => self.vault_info(chain, now),
            ("GET", "vault/receipts") => {
                let depositor = depositor_of(request.query.get("depositor").map(String::as_str))?;
                self.vault_receipts(chain, now, &depositor)
            }
            ("POST", "vault/prepare") => {
                let body = Self::body(request)?;
                self.vault_prepare(chain, now, &body)
            }
            ("POST", "vault/claim") => {
                let body = Self::body(request)?;
                self.vault_claim(chain, now, &body)
            }
            (_, "vault" | "vault/receipts" | "vault/prepare" | "vault/claim") => Err(refuse(
                405,
                "method",
                "That address does not take this method.",
            )),
            _ => Err(refuse(
                404,
                "not_found",
                "There is nothing at this address.",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(time: u64, per_share: i64) -> Sample {
        Sample {
            time,
            slot: time,
            per_share,
            value: per_share,
            total_shares: 1,
        }
    }

    /// The vault page's tests check a prepared deposit from its bytes (`site/test`). This is the
    /// same message made here, as `vault_prepare` makes one: what both must agree on.
    #[test]
    fn the_deposit_the_pages_tests_read_is_the_one_made_here() {
        let key = |n: u8| Address::new_from_array([n; 32]);
        let (relayer, visitor, maker, mint) = (key(1), key(2), key(3), key(4));
        let program = Program { id: key(9) };
        let token_program = known("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
        let tokens = token_account(&visitor, &mint, &token_program);
        let request = json!({"kind": "deposit", "tier": 0, "amount": 500_000_000});
        let message = Message::new_with_blockhash(
            &[
                lamports_transfer(&relayer, &visitor, 1_781_760),
                program.deposit(&visitor, &tokens, &maker, 0, &token_program, 500_000_000),
            ],
            Some(&relayer),
            &solana_hash::Hash::new_from_array([5; 32]),
        );
        let made = json!({
            "relayer": relayer.to_string(),
            "me": visitor.to_string(),
            "program": program.id.to_string(),
            "request": request,
            "message": base64::engine::general_purpose::STANDARD.encode(message.serialize()),
        });
        let kept: Value = serde_json::from_str(include_str!(
            "../../../../site/test/fixtures/vault-prepared.json"
        ))
        .expect("the fixture is JSON");
        assert_eq!(
            kept, made,
            "site/test/fixtures/vault-prepared.json should hold:\n{made:#}"
        );
    }

    #[test]
    fn the_record_keeps_a_reading_every_ten_minutes_in_its_file() {
        let dir = std::env::temp_dir().join(format!("vault-record-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("record.jsonl");
        let _ = std::fs::remove_file(&path);
        let mut record = Record::kept_in(path.clone());
        record.note(sample(1_000, 1_000_000));
        record.note(sample(1_100, 1_000_500));
        record.note(sample(1_000 + RECORD_EVERY_SECS, 1_000_700));
        assert_eq!(record.samples().len(), 2);
        // read back when the relayer starts again
        let mut again = Record::kept_in(path.clone());
        assert_eq!(again.samples(), record.samples());
        // a line that is not a reading is passed over
        std::fs::write(&path, "not json\n{\"time\": 5}\n").unwrap();
        assert!(Record::kept_in(path).samples().is_empty());
        let mut memory = Record::default();
        memory.note(sample(0, 1));
        assert_eq!(memory.samples().len(), 1);
    }
}
