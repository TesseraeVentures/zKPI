//! What the services' tests share: a bench to run them on, a stage set on it, and the one
//! scenario both benches play.
//!
//! A bench is a chain that can also hand out lamports. One is an SVM in this process
//! (LiteSVM). The other is a local validator over Solana's RPC (`tests/localnet.rs`). The
//! stage is set through transactions alone, a mint and its token accounts included, so the
//! same steps run on both.
//!
//! Every key here is made for the test and holds nothing outside it.

#![allow(dead_code)]

pub mod books;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use litesvm::LiteSVM;
use maker_log::decimal::Price;
use maker_log::{log_files, read_log, Event};
use maker_run::link::{Outbox, Outgoing};
use maker_state::testing::{price_file, row};
use maker_state::Key;
use serde_json::{json, Value};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_signer::Signer;
use solana_transaction::Transaction;
use whether_perps_collateral::processor::{BPF_LOADER_UPGRADEABLE_ID, SYSTEM_PROGRAM_ID};
use whether_perps_collateral::state::{
    Maker, MakerMarket, PositionAccount, TermsAccount, KIND_MARKET,
};
use whether_perps_collateral::token::{ACCOUNT_LEN, MINT_LEN, TOKEN_PROGRAM_ID};
use whether_perps_services::chain::{Account, Chain, Landed};
use whether_perps_services::client::{accounts_of, token_balance, Id, Program};
use whether_perps_services::link::{Journal, Link, Paths};
use whether_perps_services::numbers::{Numbers, Prices, USDC};
use whether_perps_services::registry::Registry;
use whether_perps_services::{keeper, publisher, Res};
use whether_program_core::collateral as rules;
use whether_program_core::{Order, Side, LOT_ONE};

pub const SOL: u64 = 1_000_000_000;

/// A chain that passes everything on and keeps the name of each thing asked of it, in order.
pub struct Counting<'a> {
    pub chain: &'a mut dyn Chain,
    pub asked: Vec<&'static str>,
}

impl<'a> Counting<'a> {
    pub fn new(chain: &'a mut dyn Chain) -> Self {
        Counting {
            chain,
            asked: Vec::new(),
        }
    }

    /// What was asked since this was last called.
    pub fn take(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.asked)
    }
}

impl Chain for Counting<'_> {
    fn slot(&mut self) -> Res<u64> {
        self.asked.push("slot");
        self.chain.slot()
    }
    fn account(&mut self, address: &Address) -> Res<Option<Account>> {
        self.asked.push("account");
        self.chain.account(address)
    }
    fn accounts(&mut self, addresses: &[Address]) -> Res<Vec<Option<Account>>> {
        self.asked.push("accounts");
        self.chain.accounts(addresses)
    }
    fn confirmed(&mut self, signatures: &[String]) -> Res<Vec<bool>> {
        self.asked.push("confirmed");
        self.chain.confirmed(signatures)
    }
    fn program_accounts(
        &mut self,
        program: &Address,
        head: &[u8],
        len: usize,
    ) -> Res<Vec<(Address, Vec<u8>)>> {
        self.asked.push("program_accounts");
        self.chain.program_accounts(program, head, len)
    }
    fn owned(&mut self, program: &Address) -> Res<Vec<(Address, Vec<u8>)>> {
        self.asked.push("owned");
        self.chain.owned(program)
    }
    fn newest(&mut self, address: &Address) -> Res<Option<String>> {
        self.asked.push("newest");
        self.chain.newest(address)
    }
    fn token_accounts(&mut self, owner: &Address, mint: &Address) -> Res<Vec<Address>> {
        self.asked.push("token_accounts");
        self.chain.token_accounts(owner, mint)
    }
    fn blockhash(&mut self) -> Res<solana_hash::Hash> {
        self.asked.push("blockhash");
        self.chain.blockhash()
    }
    fn post(&mut self, transaction: &Transaction) -> Res<String> {
        self.asked.push("post");
        self.chain.post(transaction)
    }
    fn submit(&mut self, transaction: &Transaction) -> Res<Landed> {
        self.asked.push("submit");
        self.chain.submit(transaction)
    }
    fn send(
        &mut self,
        instructions: &[Instruction],
        payer: &Keypair,
        signers: &[&Keypair],
    ) -> Res<Landed> {
        self.asked.push("send");
        self.chain.send(instructions, payer, signers)
    }
    fn mentions(&mut self, address: &Address, from: u64) -> Res<Vec<(String, u64)>> {
        self.asked.push("mentions");
        self.chain.mentions(address, from)
    }
    fn transaction(&mut self, signature: &str) -> Res<Option<Landed>> {
        self.asked.push("transaction");
        self.chain.transaction(signature)
    }
}

/// One pass of a keeper that has not read the chain before.
pub fn keep(
    chain: &mut dyn Chain,
    program: &Program,
    keeper: &Keypair,
    tokens: &Address,
) -> keeper::Did {
    keeper::pass(
        chain,
        program,
        keeper,
        tokens,
        &mut keeper::Watch::default(),
        0,
    )
    .unwrap()
}

/// A chain a test can also take lamports from.
pub trait Bench: Chain {
    fn airdrop(&mut self, to: &Address, lamports: u64) -> Res<()>;
    fn chain(&mut self) -> &mut dyn Chain;
}

// ─── the SVM in process ──────────────────────────────────────────────────────

/// LiteSVM as a chain: the program loaded, every transaction kept with the accounts it
/// named, and the slot moved on by one after each.
pub struct Svm {
    pub svm: LiteSVM,
    sent: Vec<(Vec<Address>, Landed)>,
    seen: Vec<Address>,
    /// Every transaction lands in one slot, and an address's transactions are listed in the
    /// order of their signatures and not the order they ran in, as a chain may list those of
    /// one slot.
    pub crowded: bool,
    /// How often every account of a program was asked for: the large request.
    pub reads: usize,
    /// A blockhash stays good after a transaction lands, as it does on a chain for about a
    /// minute. Without this each transaction ends the blockhash it was made with, which
    /// suits a test that sends one at a time and not one that prepares several together.
    pub lasting_blockhash: bool,
}

impl Svm {
    /// The program's SBF build loaded at `program`, with `authority` as its upgrade authority.
    pub fn new(program: &Address, authority: &Address) -> Self {
        let mut svm = LiteSVM::new();
        svm.add_program(*program, &whether_perps_collateral_tests::program())
            .expect("the program loads");
        // the upgrade authority, as `solana program deploy` leaves it in the ProgramData
        let data = Address::find_program_address(&[program.as_ref()], &BPF_LOADER_UPGRADEABLE_ID).0;
        let mut account = svm.get_account(&data).expect("the ProgramData");
        account.data[12] = 1;
        account.data[13..45].copy_from_slice(authority.as_ref());
        svm.set_account(data, account).unwrap();
        Svm {
            svm,
            sent: Vec::new(),
            seen: Vec::new(),
            crowded: false,
            reads: 0,
            lasting_blockhash: false,
        }
    }
}

impl Chain for Svm {
    fn slot(&mut self) -> Res<u64> {
        Ok(self.svm.get_sysvar::<solana_clock::Clock>().slot)
    }

    fn account(&mut self, address: &Address) -> Res<Option<Account>> {
        Ok(self
            .svm
            .get_account(address)
            .filter(|account| account.lamports > 0)
            .map(|account| Account {
                lamports: account.lamports,
                owner: account.owner,
                data: account.data,
            }))
    }

    fn program_accounts(
        &mut self,
        program: &Address,
        head: &[u8],
        len: usize,
    ) -> Res<Vec<(Address, Vec<u8>)>> {
        let mut out = Vec::new();
        for address in self.seen.clone() {
            if let Some(account) = self.account(&address)? {
                if account.owner == *program
                    && account.data.len() == len
                    && account.data.starts_with(head)
                {
                    out.push((address, account.data));
                }
            }
        }
        Ok(out)
    }

    fn owned(&mut self, program: &Address) -> Res<Vec<(Address, Vec<u8>)>> {
        self.reads += 1;
        let mut out = Vec::new();
        for address in self.seen.clone() {
            if let Some(account) = self.account(&address)? {
                if account.owner == *program {
                    out.push((address, account.data));
                }
            }
        }
        Ok(out)
    }

    fn newest(&mut self, address: &Address) -> Res<Option<String>> {
        Ok(self
            .sent
            .iter()
            .rev()
            .find(|(keys, _)| keys.contains(address))
            .map(|(_, landed)| landed.signature.clone()))
    }

    fn token_accounts(&mut self, owner: &Address, mint: &Address) -> Res<Vec<Address>> {
        let mut out = Vec::new();
        for address in self.seen.clone() {
            if let Some(account) = self.account(&address)? {
                if account.owner == TOKEN_PROGRAM_ID
                    && account.data.len() == ACCOUNT_LEN
                    && account.data[..32] == mint.to_bytes()
                    && account.data[32..64] == owner.to_bytes()
                {
                    out.push(address);
                }
            }
        }
        Ok(out)
    }

    fn blockhash(&mut self) -> Res<solana_hash::Hash> {
        Ok(self.svm.latest_blockhash())
    }

    fn post(&mut self, transaction: &Transaction) -> Res<String> {
        self.submit(transaction).map(|landed| landed.signature)
    }

    fn submit(&mut self, transaction: &Transaction) -> Res<Landed> {
        let keys = transaction.message.account_keys.clone();
        let signature = transaction.signatures[0].to_string();
        let slot = self.slot()?;
        let landed = match self.svm.send_transaction(transaction.clone()) {
            Ok(meta) => Landed {
                signature,
                slot,
                error: None,
                logs: meta.logs,
            },
            Err(failed) => Landed {
                signature,
                slot,
                error: Some(format!("{:?}", failed.err)),
                logs: failed.meta.logs,
            },
        };
        if !self.lasting_blockhash {
            self.svm.expire_blockhash();
        }
        if !self.crowded {
            self.svm.warp_to_slot(slot + 1);
        }
        for key in &keys {
            if !self.seen.contains(key) {
                self.seen.push(*key);
            }
        }
        self.sent.push((keys, landed.clone()));
        Ok(landed)
    }

    fn mentions(&mut self, address: &Address, from: u64) -> Res<Vec<(String, u64)>> {
        let mut found: Vec<(String, u64)> = self
            .sent
            .iter()
            .filter(|(keys, landed)| landed.slot >= from && keys.contains(address))
            .map(|(_, landed)| (landed.signature.clone(), landed.slot))
            .collect();
        if self.crowded {
            found.sort();
        }
        found.sort_by_key(|(_, slot)| *slot);
        Ok(found)
    }

    fn transaction(&mut self, signature: &str) -> Res<Option<Landed>> {
        Ok(self
            .sent
            .iter()
            .find(|(_, landed)| landed.signature == signature)
            .map(|(_, landed)| landed.clone()))
    }
}

impl Bench for Svm {
    fn airdrop(&mut self, to: &Address, lamports: u64) -> Res<()> {
        self.svm
            .airdrop(to, lamports)
            .map(|_| ())
            .map_err(|failed| format!("{:?}", failed.err))
    }

    fn chain(&mut self) -> &mut dyn Chain {
        self
    }
}

// ─── the token program, as much of it as a stage needs ───────────────────────

fn create_account(
    from: &Address,
    new: &Address,
    lamports: u64,
    space: usize,
    owner: &Address,
) -> Instruction {
    let mut data = vec![0u8; 4];
    data.extend(lamports.to_le_bytes());
    data.extend((space as u64).to_le_bytes());
    data.extend(owner.to_bytes());
    Instruction {
        program_id: SYSTEM_PROGRAM_ID,
        accounts: vec![AccountMeta::new(*from, true), AccountMeta::new(*new, true)],
        data,
    }
}

/// A mint of six decimals, as USDC has, whose tokens `authority` makes.
pub fn create_mint(payer: &Address, mint: &Address, authority: &Address) -> [Instruction; 2] {
    let mut data = vec![20u8, 6];
    data.extend(authority.to_bytes());
    data.push(0);
    [
        create_account(payer, mint, SOL / 100, MINT_LEN, &TOKEN_PROGRAM_ID),
        Instruction {
            program_id: TOKEN_PROGRAM_ID,
            accounts: vec![AccountMeta::new(*mint, false)],
            data,
        },
    ]
}

/// A token account of `mint` that holds for `owner`, with `amount` minted into it.
pub fn create_tokens(
    payer: &Address,
    account: &Address,
    mint: &Address,
    owner: &Address,
    authority: &Address,
    amount: i64,
) -> Vec<Instruction> {
    let mut open = vec![18u8];
    open.extend(owner.to_bytes());
    let mut out = vec![
        create_account(payer, account, SOL / 100, ACCOUNT_LEN, &TOKEN_PROGRAM_ID),
        Instruction {
            program_id: TOKEN_PROGRAM_ID,
            accounts: vec![
                AccountMeta::new(*account, false),
                AccountMeta::new_readonly(*mint, false),
            ],
            data: open,
        },
    ];
    if amount > 0 {
        let mut mint_to = vec![7u8];
        mint_to.extend((amount as u64).to_le_bytes());
        out.push(Instruction {
            program_id: TOKEN_PROGRAM_ID,
            accounts: vec![
                AccountMeta::new(*mint, false),
                AccountMeta::new(*account, false),
                AccountMeta::new_readonly(*authority, true),
            ],
            data: mint_to,
        });
    }
    out
}

// ─── the stage ───────────────────────────────────────────────────────────────

/// Everyone a scenario needs, each with a key made here, lamports, and test tokens.
pub struct Stage {
    pub program: Program,
    pub authority: Keypair,
    pub platform: Keypair,
    pub house: Keypair,
    pub keeper: Keypair,
    pub trader: Keypair,
    pub mint: Address,
    /// Each one's token account, by their key.
    pub tokens: BTreeMap<[u8; 32], Address>,
    /// A folder of the test's own, for the registry, the outbox, the link's log and journal.
    pub folder: PathBuf,
}

/// The insurance fund's target in the tests, and its share of the fee: a fifth.
pub const FUND_TARGET: i64 = 1_000 * USDC;
pub const FUND_SHARE: i64 = 200;

impl Stage {
    /// The keys, before anything is on a chain. A bench is made for `program` and
    /// `authority` and then [`Stage::set`] on it.
    pub fn new(name: &str) -> Self {
        let folder =
            std::env::temp_dir().join(format!("perps-services-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Stage {
            program: Program {
                id: Keypair::new().pubkey(),
            },
            authority: Keypair::new(),
            platform: Keypair::new(),
            house: Keypair::new(),
            keeper: Keypair::new(),
            trader: Keypair::new(),
            mint: Address::default(),
            tokens: BTreeMap::new(),
            folder,
        }
    }

    pub fn tokens_of(&self, who: &Keypair) -> Address {
        self.tokens[&who.pubkey().to_bytes()]
    }

    /// Lamports for everyone, a mint, a token account each with test tokens, the program
    /// initialized, the house admitted with `pool` in its pool, and `insurance` in the fund.
    pub fn set(&mut self, bench: &mut dyn Bench, pool: i64, insurance: i64) -> Res<()> {
        for key in [
            &self.authority,
            &self.platform,
            &self.house,
            &self.keeper,
            &self.trader,
        ] {
            bench.airdrop(&key.pubkey(), 20 * SOL)?;
        }
        let chain = bench.chain();
        let platform = self.platform.pubkey();
        let mint = Keypair::new();
        self.mint = mint.pubkey();
        chain
            .send(
                &create_mint(&platform, &self.mint, &platform),
                &self.platform,
                &[&mint],
            )?
            .ok()?;
        for (who, amount) in [
            (&self.platform, 100_000 * USDC),
            (&self.house, 100_000 * USDC),
            (&self.keeper, 0),
            (&self.trader, 10_000 * USDC),
        ] {
            let account = Keypair::new();
            let made = create_tokens(
                &platform,
                &account.pubkey(),
                &self.mint,
                &who.pubkey(),
                &platform,
                amount,
            );
            chain.send(&made, &self.platform, &[&account])?.ok()?;
            self.tokens
                .insert(who.pubkey().to_bytes(), account.pubkey());
        }
        let p = self.program;
        chain
            .send(
                &[p.initialize(
                    &self.authority.pubkey(),
                    &platform,
                    &self.mint,
                    &TOKEN_PROGRAM_ID,
                    FUND_TARGET,
                    FUND_SHARE,
                )],
                &self.authority,
                &[],
            )?
            .ok()?;
        let house = self.house.pubkey();
        chain
            .send(
                &[p.admit_maker(&platform, &house, true, &self.mint, &TOKEN_PROGRAM_ID)],
                &self.platform,
                &[],
            )?
            .ok()?;
        if pool > 0 {
            let from = self.tokens_of(&self.house);
            chain
                .send(
                    &[p.fund_pool(&house, &house, &from, &TOKEN_PROGRAM_ID, pool)],
                    &self.house,
                    &[],
                )?
                .ok()?;
        }
        if insurance > 0 {
            let from = self.tokens_of(&self.platform);
            chain
                .send(
                    &[p.fund_insurance(&platform, &from, &TOKEN_PROGRAM_ID, insurance)],
                    &self.platform,
                    &[],
                )?
                .ok()?;
        }
        Ok(())
    }

    pub fn paths(&self) -> Paths {
        Paths {
            outbox: self.folder.join("outbox"),
            log: self.folder.join("chain"),
            journal: self.folder.join("link.json"),
            registry: self.folder.join("registry.json"),
            prices: self.folder.join("fair_values.json"),
        }
    }

    pub fn link(&self) -> Link<'_> {
        Link {
            program: self.program,
            house: &self.house,
            paths: self.paths(),
        }
    }

    /// Every token the stage's people and the program hold, added up.
    pub fn all_money(&self, chain: &mut dyn Chain) -> i64 {
        let house = self.house.pubkey();
        let mut accounts: Vec<Address> = self.tokens.values().copied().collect();
        accounts.extend([
            self.program.pool(&house),
            self.program.margin(&house),
            self.program.insurance(),
            self.program.treasury(),
        ]);
        accounts.iter().map(|address| balance(chain, address)).sum()
    }
}

// ─── readers ─────────────────────────────────────────────────────────────────

pub fn balance(chain: &mut dyn Chain, address: &Address) -> i64 {
    let account = chain
        .account(address)
        .unwrap()
        .unwrap_or_else(|| panic!("{address}: no token account"));
    token_balance(&account.data).unwrap()
}

pub fn terms(chain: &mut dyn Chain, program: &Program, id: Id) -> TermsAccount {
    let account = chain
        .account(&program.terms(id))
        .unwrap()
        .expect("a listed market");
    TermsAccount::load(&account.data)
}

pub fn maker(chain: &mut dyn Chain, program: &Program, key: &Address) -> Maker {
    let account = chain
        .account(&program.maker(key))
        .unwrap()
        .expect("a maker");
    Maker::load(&account.data)
}

pub fn market(chain: &mut dyn Chain, program: &Program, key: &Address, id: Id) -> MakerMarket {
    let account = chain
        .account(&program.market(key, id))
        .unwrap()
        .expect("a market opened");
    MakerMarket::load(&account.data)
}

pub fn position(
    chain: &mut dyn Chain,
    program: &Program,
    trader: &Address,
    key: &Address,
    id: Id,
) -> Option<rules::Position> {
    chain
        .account(&program.position(trader, key, id))
        .unwrap()
        .and_then(|account| PositionAccount::load(&account.data).held())
}

/// The price the house's curve gives an order now, in a slot of its own: what the fill rule
/// says, with nothing else having traded in the slot.
pub fn quoted(
    chain: &mut dyn Chain,
    program: &Program,
    key: &Address,
    id: Id,
    side: Side,
    lots: i64,
    position: i64,
) -> i64 {
    let held = market(chain, program, key, id);
    let slot = chain.slot().unwrap() + 1_000;
    let order = Order {
        side,
        lots,
        limit_price: None,
        expected_sequence: None,
        position,
    };
    held.state
        .quote(slot, &order)
        .expect("the curve fills it")
        .price
}

/// Every event the link has written, in order.
pub fn link_log(paths: &Paths) -> Vec<Event> {
    log_files(&paths.log)
        .unwrap()
        .iter()
        .flat_map(|path| read_log(path).unwrap())
        .collect()
}

pub fn of_kind<'a>(events: &'a [Event], kind: &str) -> Vec<&'a Event> {
    events.iter().filter(|event| event.kind == kind).collect()
}

// ─── the prices and the numbers ──────────────────────────────────────────────

pub const TENORS: [(&str, u64); 10] = [
    ("1D", 1),
    ("3D", 3),
    ("1W", 7),
    ("2W", 14),
    ("1M", 30),
    ("3M", 91),
    ("6M", 182),
    ("1Y", 365),
    ("2Y", 730),
    ("5Y", 1826),
];

/// Three markets at ten tenors. Dallas has a daily move of a half at every tenor and a roll
/// of a quarter that longs are paid. `dallas` is its fair value.
pub fn prices(issue: &str, dallas: f64) -> Vec<u8> {
    let mut rows = Vec::new();
    for (tenor, days) in TENORS {
        rows.push(row("dallas_tavg", tenor, days, dallas, 0.5, -0.25));
        rows.push(row("phoenix_tavg", tenor, days, 30.0, 0.4, 0.0));
        rows.push(row("ercot_west_wind3", tenor, days, 371.25, 21.5, 3.5));
    }
    price_file(issue, rows)
}

pub fn numbers() -> Numbers {
    Numbers::from_json(&numbers_json()).unwrap()
}

/// The house's update for a price file: every row at its fair value, with a half spread of an
/// eighth of a unit and no slope, never stale.
pub fn update(bytes: &[u8]) -> BTreeMap<Key, maker_state::Entry> {
    Prices::parse(bytes)
        .unwrap()
        .rows
        .iter()
        .map(|row| {
            (
                row.key.clone(),
                maker_state::Entry {
                    fair: Price(row.fair),
                    half_spread: 125_000_000,
                    slope: 0,
                    release_slot: 0,
                    release_window_slots: 0,
                    stale_after_slots: 0,
                },
            )
        })
        .collect()
}

/// Publish a price file as the platform: one pass, with the registry kept in the stage's
/// folder as the publisher's own program keeps it.
pub fn publish(stage: &Stage, chain: &mut dyn Chain, bytes: &[u8]) -> publisher::Report {
    publish_with(stage, chain, bytes, &numbers_json())
}

/// [`publish`] on numbers of the test's own.
pub fn publish_with(
    stage: &Stage,
    chain: &mut dyn Chain,
    bytes: &[u8],
    numbers: &Value,
) -> publisher::Report {
    let paths = stage.paths();
    std::fs::write(&paths.prices, bytes).unwrap();
    let numbers_path = stage.folder.join("numbers.json");
    std::fs::write(&numbers_path, numbers.to_string()).unwrap();
    publisher::pass_from_files(
        chain,
        &stage.program,
        &stage.platform,
        &paths.prices,
        &numbers_path,
        &paths.registry,
    )
    .unwrap()
}

pub fn numbers_json() -> Value {
    json!({
        "move_value": 10,
        "margins": {"1D": [24, 12], "3D": [16, 8], "1W": [12, 6], "default": [8, 4]},
        "penalty": 0.5, "min_close_share": 0.2, "min_left": 0.1,
        "mark_max_move": 20, "fee": 0.02,
        "skew_scale": 100, "skew_cap": 0,
        "bound_max_inventory": 1000, "bound_slot_cap": 500,
    })
}

/// Leave an update in the maker's outbox, as `maker run` does, and return its file.
pub fn leave(paths: &Paths, outgoing: &Outgoing) -> PathBuf {
    let counter = paths.outbox.with_file_name("outbox.counter");
    Outbox::open(&paths.outbox, &counter)
        .unwrap()
        .put(outgoing)
        .unwrap()
}

pub fn registry(paths: &Paths) -> Registry {
    Registry::load(&paths.registry).unwrap()
}

pub fn journal(paths: &Paths) -> Journal {
    Journal::load(&paths.journal).unwrap()
}

/// Thirty markets and tenors a visitor can trade: the platform's first price file listed and
/// published, and the house's first update on the chain.
pub fn open_for_trading(stage: &Stage, chain: &mut dyn Chain) {
    let first = prices("2026-11-21", 20.0);
    assert_eq!(publish(stage, chain, &first).published, 30);
    leave(
        &stage.paths(),
        &Outgoing::Update {
            sequence: 1,
            entries: update(&first),
        },
    );
    assert_eq!(stage.link().step(chain, T0, true).unwrap().0, 1);
}

/// Lamports for a relayer, and a stock of test tokens in its own token account, minted by the
/// platform as the stage's other tokens are.
pub fn stock(stage: &Stage, bench: &mut dyn Bench, relayer: &Address, tokens: i64) {
    use whether_perps_services::relayer::{create_token_account, token_account};
    bench.airdrop(relayer, 5 * SOL).unwrap();
    let platform = stage.platform.pubkey();
    let account = token_account(relayer, &stage.mint, &TOKEN_PROGRAM_ID);
    let mut mint_to = vec![7u8];
    mint_to.extend((tokens as u64).to_le_bytes());
    bench
        .chain()
        .send(
            &[
                create_token_account(&platform, relayer, &stage.mint, &TOKEN_PROGRAM_ID),
                Instruction {
                    program_id: TOKEN_PROGRAM_ID,
                    accounts: vec![
                        AccountMeta::new(stage.mint, false),
                        AccountMeta::new(account, false),
                        AccountMeta::new_readonly(platform, true),
                    ],
                    data: mint_to,
                },
            ],
            &stage.platform,
            &[],
        )
        .unwrap()
        .ok()
        .unwrap();
}

/// The time the scenario's events are stamped with: midday on 21 November 2026, and on.
pub const T0: u64 = 1_795_262_400_000_000_000;

// ─── the scenario ────────────────────────────────────────────────────────────

/// Two price files a day apart, the three services between them, and one trader who opens,
/// is funded at the roll, is liquidated in part after the price falls, and closes. Every
/// amount the chain ends with is held to the rules in `program/core`.
pub fn scenario(stage: &Stage, bench: &mut dyn Bench) {
    let chain = bench.chain();
    let p = stage.program;
    let paths = stage.paths();
    let (house, trader) = (stage.house.pubkey(), stage.trader.pubkey());
    let link = stage.link();
    let start = stage.all_money(chain);

    // ── the first price file: the platform lists thirty markets and tenors and publishes
    let first = prices("2026-11-21", 20.0);
    let report = publish(stage, chain, &first);
    assert_eq!(
        (report.listed, report.published),
        (30, 30),
        "{:?}",
        report.failed
    );
    assert!(
        report.failed.is_empty() && report.transactions < 30,
        "packed, not one each"
    );
    let week = registry(&paths)
        .id(&Key::new("dallas_tavg", "1W"))
        .expect("listed");
    let listed = terms(chain, &p, week);
    assert_eq!(
        listed.point_value,
        20 * USDC,
        "a daily move of a half is worth ten units"
    );
    assert_eq!(listed.published.initial_per_lot, 120 * USDC);
    assert_eq!(
        (listed.mark, listed.funding_day),
        (Some(20_000_000), 20_778)
    );
    // a second pass has nothing to send: the chain is the record
    let again = publish(stage, chain, &first);
    assert_eq!((again.listed, again.published, again.unchanged), (0, 0, 30));
    assert_eq!(again.transactions, 0);

    // ── the maker's first update: thirty entries, more than one transaction holds
    assert_eq!(
        link.step(chain, T0, true).unwrap(),
        (0, 0),
        "nothing waiting, nothing filled"
    );
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 1,
            entries: update(&first),
        },
    );
    assert_eq!(link.step(chain, T0 + 1, true).unwrap().0, 1);
    let on_chain = maker(chain, &p, &house);
    assert!(
        on_chain.sequence > 1,
        "one update of the maker's, several of the chain's"
    );
    assert_eq!(
        on_chain.markets, 30,
        "the link opened every market the house quotes"
    );
    let opened: Vec<MakerMarket> = accounts_of(chain, &p, KIND_MARKET, MakerMarket::LEN)
        .unwrap()
        .iter()
        .map(|(_, data)| MakerMarket::load(data))
        .collect();
    assert!(opened
        .iter()
        .all(|m| m.state.sequence >= 1 && m.state.sequence <= on_chain.sequence));
    let events = link_log(&paths);
    let landed = of_kind(&events, "chain.update_landed");
    assert_eq!(landed.len(), 1);
    assert_eq!(
        landed[0].body["sequence"], 1,
        "under the maker's own sequence"
    );
    assert!(!of_kind(&events, "chain.slot").is_empty());
    assert!(
        std::fs::read_dir(&paths.outbox).unwrap().next().is_none(),
        "answered and removed"
    );
    assert_eq!(journal(&paths).updates, vec![(1, on_chain.sequence, 1)]);

    // nothing for a keeper to do: every mark is where the rule puts it
    let idle = keep(chain, &p, &stage.keeper, &stage.tokens_of(&stage.keeper));
    assert!(idle.idle(), "{idle:?}");

    // ── the trader buys two lots of Dallas at a week
    let before = (
        balance(chain, &stage.tokens_of(&stage.trader)),
        balance(chain, &p.insurance()),
        balance(chain, &p.treasury()),
    );
    let trade = |side: Side, lots: i64| {
        p.trade(
            &trader,
            &stage.tokens_of(&stage.trader),
            &house,
            week,
            &TOKEN_PROGRAM_ID,
            side,
            lots,
            None,
            None,
        )
    };
    let entry = quoted(chain, &p, &house, week, Side::Buy, 2 * LOT_ONE, 0);
    assert!(
        entry > 20_125_000,
        "past the house's fair value and its half spread"
    );
    chain
        .send(&[trade(Side::Buy, 2 * LOT_ONE)], &stage.trader, &[])
        .unwrap()
        .ok()
        .unwrap();
    let held = position(chain, &p, &trader, &house, week).expect("a position");
    let now = terms(chain, &p, week);
    let opened =
        rules::increase(None, 2 * LOT_ONE, held.entry, 20_000_000, 0, &now.terms()).unwrap();
    assert_eq!(held, opened.0, "as the rules open it");
    assert_eq!(held.margin, 240 * USDC, "twelve daily moves a lot");
    assert_eq!(held.entry, entry, "at the price the fill rule gives");
    // the fee: two hundredths of a daily move a lot, a fifth of it to the fund
    let fee = rules::requirement(now.published.fee_per_lot, 2 * LOT_ONE).unwrap();
    let to_fund = rules::revenue_share(fee, 0, FUND_TARGET, FUND_SHARE, 0).unwrap();
    assert_eq!((fee, to_fund), (2 * USDC / 5, 2 * USDC / 25));
    assert_eq!(
        balance(chain, &stage.tokens_of(&stage.trader)),
        before.0 - held.margin - fee
    );
    assert_eq!(balance(chain, &p.insurance()), before.1 + to_fund);
    assert_eq!(balance(chain, &p.treasury()), before.2 + fee - to_fund);
    assert_eq!(balance(chain, &p.margin(&house)), held.margin);

    // the link reports it once, under the maker's sequence, and not again
    assert_eq!(link.step(chain, T0 + 2, true).unwrap(), (0, 1));
    assert_eq!(link.step(chain, T0 + 3, true).unwrap(), (0, 0));
    let events = link_log(&paths);
    let fills = of_kind(&events, "chain.fill");
    assert_eq!(fills.len(), 1);
    let fill = &fills[0].body;
    assert_eq!(
        (fill["market"].as_str(), fill["tenor"].as_str()),
        (Some("dallas_tavg"), Some("1W"))
    );
    assert_eq!(
        (fill["side"].as_str(), fill["lots"].as_str()),
        (Some("buy"), Some("2.000"))
    );
    assert_eq!(
        fill["price"].as_str(),
        Some(Price(entry).to_string().as_str())
    );
    assert_eq!(fill["trader"].as_str(), Some(trader.to_string().as_str()));
    assert_eq!(fill["sequence"], 1);

    // ── the next day's price file: Dallas has fallen eight daily moves
    let second = prices("2026-11-22", 16.0);
    let report = publish(stage, chain, &second);
    assert_eq!(
        (report.listed, report.published),
        (0, 30),
        "{:?}",
        report.failed
    );
    let rolled = terms(chain, &p, week);
    // funding went with the roll: the quarter a day the first file published, paid to longs
    assert_eq!(
        (rolled.funding_index, rolled.funding_day),
        (-250_000, 20_779)
    );
    // the mark is between the platform's new value and the house's old one
    assert_eq!(rolled.mark, Some(18_000_000));
    // published again, the same file adds no funding and sends nothing
    assert_eq!(publish(stage, chain, &second).transactions, 0);
    assert_eq!(terms(chain, &p, week).funding_index, -250_000);
    // and yesterday's file is never published over today's
    let stale = publish(stage, chain, &first);
    assert_eq!(
        (stale.newer_on_chain, stale.published, stale.transactions),
        (30, 0, 0)
    );
    std::fs::write(&paths.prices, &second).unwrap();

    // the position is still above maintenance at that mark, so the keeper leaves it
    let waits = keep(chain, &p, &stage.keeper, &stage.tokens_of(&stage.keeper));
    assert_eq!(
        (waits.liquidations, waits.marks),
        (0, 0),
        "{:?}",
        waits.failed
    );

    // ── the maker's second update, and then a keeper
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 2,
            entries: update(&second),
        },
    );
    assert_eq!(link.step(chain, T0 + 4, true).unwrap().0, 1);
    let funded = terms(chain, &p, week);
    let open = position(chain, &p, &trader, &house, week).unwrap();
    let money_before = (
        balance(chain, &stage.tokens_of(&stage.trader)),
        balance(chain, &stage.tokens_of(&stage.keeper)),
        balance(chain, &p.insurance()),
        balance(chain, &p.pool(&house)),
    );
    let mut curve = market(chain, &p, &house, week).state;
    let later = chain.slot().unwrap() + 1_000;
    let did = keep(chain, &p, &stage.keeper, &stage.tokens_of(&stage.keeper));
    assert!(did.failed.is_empty(), "{:?}", did.failed);
    // the ten Dallas marks moved to the house's new fair value, and one position was liquidated
    assert_eq!((did.marks, did.liquidations, did.reductions), (10, 1, 0));
    let marked = terms(chain, &p, week);
    assert_eq!(marked.mark, Some(16_000_000));
    // the liquidation, by the rules: the size from the mark, the exit at the house's curve
    let size =
        rules::size_to_close(&open, 16_000_000, funded.funding_index, &funded.terms()).unwrap();
    assert!(size < 2 * LOT_ONE, "in part");
    let exit = rules::exit_on_market(&mut curve, later, open.lots, size, 16_000_000).unwrap();
    assert!(
        exit <= 16_000_000 - 125_000,
        "no better than the house's bid"
    );
    let (rest, flows, closed) = rules::liquidate(
        &open,
        16_000_000,
        exit,
        funded.funding_index,
        &funded.terms(),
        money_before.2,
    )
    .unwrap();
    assert_eq!(closed, size);
    assert_eq!(position(chain, &p, &trader, &house, week), rest);
    let rest = rest.expect("some of it is left");
    assert_eq!(
        balance(chain, &stage.tokens_of(&stage.keeper)),
        money_before.1 + flows.to_keeper
    );
    assert_eq!(
        balance(chain, &p.insurance()),
        money_before.2 + flows.to_insurance
    );
    assert_eq!(
        balance(chain, &p.pool(&house)),
        money_before.3 + flows.to_pool
    );
    assert_eq!(
        balance(chain, &stage.tokens_of(&stage.trader)),
        money_before.0,
        "nothing back yet"
    );
    assert!(flows.to_keeper > 0 && flows.to_pool > 0);
    // a second pass finds it healthy
    let after = keep(chain, &p, &stage.keeper, &stage.tokens_of(&stage.keeper));
    assert!(after.idle(), "{after:?}");

    // the link reports the liquidation as the sale it was
    assert_eq!(link.step(chain, T0 + 5, true).unwrap().1, 1);
    let events = link_log(&paths);
    let fills = of_kind(&events, "chain.fill");
    assert_eq!(fills.len(), 2);
    assert_eq!(fills[1].body["side"].as_str(), Some("sell"));
    assert_eq!(
        fills[1].body["lots"].as_str(),
        Some(maker_log::decimal::Lots(closed).to_string().as_str())
    );
    assert_eq!(
        fills[1].body["price"].as_str(),
        Some(Price(exit).to_string().as_str())
    );
    assert_eq!(
        fills[1].body["sequence"], 2,
        "the maker's sequence then in force"
    );
    assert_eq!(of_kind(&events, "chain.update_landed").len(), 2);

    // ── the trader closes what is left
    let fund = balance(chain, &p.insurance());
    let wallet = balance(chain, &stage.tokens_of(&stage.trader));
    let exit = quoted(chain, &p, &house, week, Side::Sell, rest.lots, rest.lots);
    chain
        .send(&[trade(Side::Sell, rest.lots)], &stage.trader, &[])
        .unwrap()
        .ok()
        .unwrap();
    assert_eq!(position(chain, &p, &trader, &house, week), None);
    let (none, flows) = rules::decrease(
        &rest,
        rest.lots,
        exit,
        funded.funding_index,
        &funded.terms(),
        fund,
    )
    .unwrap();
    assert_eq!(none, None);
    let fee = rules::requirement(funded.published.fee_per_lot, rest.lots).unwrap();
    assert_eq!(
        balance(chain, &stage.tokens_of(&stage.trader)),
        wallet + flows.to_trader - fee
    );
    assert_eq!(link.step(chain, T0 + 6, true).unwrap().1, 1);

    // ── at the end: the house is flat, nothing is held for anyone, and no token was made
    let flat = market(chain, &p, &house, week);
    assert_eq!((flat.state.inventory, flat.net_lots, flat.basis), (0, 0, 0));
    assert_eq!(balance(chain, &p.margin(&house)), 0);
    let totals = maker(chain, &p, &house);
    assert_eq!(
        (totals.required_total, totals.floor_total, totals.owed_total),
        (0, 0, 0)
    );
    assert_eq!(stage.all_money(chain), start, "every token is somewhere");
    // the maker's own log of it: three fills that net to nothing
    let events = link_log(&paths);
    let net: i64 = of_kind(&events, "chain.fill")
        .iter()
        .map(|event| {
            let lots = maker_log::decimal::Lots::parse(event.body["lots"].as_str().unwrap())
                .unwrap()
                .0;
            if event.body["side"] == "buy" {
                lots
            } else {
                -lots
            }
        })
        .sum();
    assert_eq!((of_kind(&events, "chain.fill").len(), net), (3, 0));

    // the maker's own state takes every event of the link's log as one of its own: none is
    // refused, the house's book is flat, and the trader holds nothing
    let mut state = maker_state::State::new();
    let none = maker_state::testing::MemoryFiles::new();
    for event in &events {
        state.apply(event, &none);
    }
    assert_eq!((state.bad_events, state.last_bad_event.clone()), (0, None));
    let key = Key::new("dallas_tavg", "1W");
    assert_eq!(state.inventory(&key), 0);
    assert_eq!(state.position(&trader.to_string(), &key), 0);
    assert_eq!(state.books[&key].fills, 3);
    assert_eq!(state.counts["chain.update_landed"], 2);
    assert!(state.slot > 0, "it has been told the chain's slot");
}

/// The folder a stage worked in, removed.
pub fn clear(folder: &Path) {
    let _ = std::fs::remove_dir_all(folder);
}
