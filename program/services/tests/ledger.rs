//! The ledger against the program's SBF build on an SVM in this process: real trades by a
//! direct trader and by one a partner routed, a roll with its funding, a keeper's liquidations
//! and a close, and after each what the ledger wrote, held to what the chain holds. Build the
//! program first (`./build-sbf.sh`). Nothing here touches a cluster.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;

use common::books::Story;
use common::*;
use serde_json::Value;
use solana_address::Address;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;
use solana_transaction::Transaction;
use whether_perps_collateral::token::{ACCOUNT_LEN, TOKEN_PROGRAM_ID};
use whether_perps_services::chain::{Account, Chain, Landed};
use whether_perps_services::client::token_balance;
use whether_perps_services::ledger::events::{Detail, TokenChange, What};
use whether_perps_services::ledger::{Files, History, Ledger};
use whether_perps_services::numbers::USDC;
use whether_perps_services::Res;

/// The SVM as a chain the ledger can read: it keeps each transaction's time and what every
/// token account it named held before and after, as an RPC does, and the name of each thing
/// asked of it.
struct Recording {
    svm: Svm,
    /// The time the next transaction is stamped with, in seconds since 1970.
    clock: i64,
    times: BTreeMap<String, i64>,
    tokens: BTreeMap<String, Vec<TokenChange>>,
    asked: Vec<&'static str>,
}

impl Recording {
    fn take(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.asked)
    }

    fn held(&mut self, address: &Address) -> Option<i64> {
        let account = self.svm.account(address).ok()??;
        (account.owner == TOKEN_PROGRAM_ID && account.data.len() == ACCOUNT_LEN)
            .then(|| token_balance(&account.data).unwrap())
    }
}

impl Chain for Recording {
    fn slot(&mut self) -> Res<u64> {
        self.asked.push("slot");
        self.svm.slot()
    }
    fn account(&mut self, address: &Address) -> Res<Option<Account>> {
        self.asked.push("account");
        self.svm.account(address)
    }
    fn program_accounts(
        &mut self,
        program: &Address,
        head: &[u8],
        len: usize,
    ) -> Res<Vec<(Address, Vec<u8>)>> {
        self.asked.push("program_accounts");
        self.svm.program_accounts(program, head, len)
    }
    fn owned(&mut self, program: &Address) -> Res<Vec<(Address, Vec<u8>)>> {
        self.asked.push("owned");
        self.svm.owned(program)
    }
    fn newest(&mut self, address: &Address) -> Res<Option<String>> {
        self.asked.push("newest");
        self.svm.newest(address)
    }
    fn token_accounts(&mut self, owner: &Address, mint: &Address) -> Res<Vec<Address>> {
        self.asked.push("token_accounts");
        self.svm.token_accounts(owner, mint)
    }
    fn blockhash(&mut self) -> Res<solana_hash::Hash> {
        self.svm.blockhash()
    }
    fn post(&mut self, transaction: &Transaction) -> Res<String> {
        self.submit(transaction).map(|landed| landed.signature)
    }
    fn submit(&mut self, transaction: &Transaction) -> Res<Landed> {
        let keys = transaction.message.account_keys.clone();
        let before: Vec<Option<i64>> = keys.iter().map(|key| self.held(key)).collect();
        let landed = self.svm.submit(transaction)?;
        let mut changes = Vec::new();
        for (key, before) in keys.iter().zip(before) {
            let after = self.held(key);
            if before.is_some() || after.is_some() {
                changes.push(TokenChange {
                    account: *key,
                    before: before.unwrap_or(0),
                    after: after.unwrap_or(0),
                });
            }
        }
        self.times.insert(landed.signature.clone(), self.clock);
        self.tokens.insert(landed.signature.clone(), changes);
        Ok(landed)
    }
    fn send(
        &mut self,
        instructions: &[Instruction],
        payer: &Keypair,
        signers: &[&Keypair],
    ) -> Res<Landed> {
        let message = solana_message::Message::new(instructions, Some(&payer.pubkey()));
        let keys = whether_perps_services::chain::signing(payer, signers);
        let transaction = Transaction::new(&keys, message, self.blockhash()?);
        self.submit(&transaction)
    }
    fn mentions(&mut self, address: &Address, from: u64) -> Res<Vec<(String, u64)>> {
        self.asked.push("mentions");
        self.svm.mentions(address, from)
    }
    fn transaction(&mut self, signature: &str) -> Res<Option<Landed>> {
        self.asked.push("transaction");
        self.svm.transaction(signature)
    }
}

impl Bench for Recording {
    fn airdrop(&mut self, to: &Address, lamports: u64) -> Res<()> {
        self.svm.airdrop(to, lamports)
    }
    fn chain(&mut self) -> &mut dyn Chain {
        self
    }
}

impl History for Recording {
    fn chain(&mut self) -> &mut dyn Chain {
        self
    }
    fn detail(&mut self, signature: &str) -> Res<Option<Detail>> {
        self.asked.push("detail");
        Ok(self.svm.transaction(signature)?.map(|landed| Detail {
            time: self.times.get(signature).copied(),
            tokens: self.tokens.get(signature).cloned().unwrap_or_default(),
            signature: landed.signature,
            slot: landed.slot,
            error: landed.error,
            logs: landed.logs,
        }))
    }
}

/// Midday on 25 November 2026, in seconds.
const NOON: i64 = 1_795_608_000;
const HOUR: i64 = 3_600;

fn set(name: &str) -> (Stage, Recording) {
    let mut stage = Stage::new(name);
    let svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
    let mut chain = Recording {
        svm,
        clock: NOON,
        times: BTreeMap::new(),
        tokens: BTreeMap::new(),
        asked: Vec::new(),
    };
    stage.set(&mut chain, 50_000 * USDC, 0).unwrap();
    (stage, chain)
}

fn schedule_file() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../deploy/perps/fee-schedule.json")
}

fn files(stage: &Stage, name: &str) -> Files {
    let paths = stage.paths();
    Files {
        state: stage.folder.join(name).join("state"),
        out: stage.folder.join(name).join("out"),
        schedule: schedule_file(),
        partners: Some(stage.folder.join("partners.json")),
        registry: Some(paths.registry),
        prices: Some(paths.prices),
    }
}

fn read(path: PathBuf) -> Value {
    serde_json::from_slice(&std::fs::read(&path).unwrap_or_else(|_| panic!("{}", path.display())))
        .unwrap()
}

/// One pass of the ledger at the chain's own time.
fn pass(ledger: &mut Ledger, chain: &mut Recording) -> Res<whether_perps_services::ledger::Did> {
    let now = chain.clock;
    ledger.pass(chain, now)
}

fn whole(value: &Value) -> i64 {
    value
        .as_i64()
        .unwrap_or_else(|| panic!("{value} is not whole"))
}

#[test]
fn the_books_of_real_trades_a_roll_a_liquidation_and_a_close() {
    let (stage, mut chain) = set("ledger");
    let story = Story::open(&stage, &mut chain);
    std::fs::write(
        stage.folder.join("partners.json"),
        story.partners().to_string(),
    )
    .unwrap();
    let p = stage.program;
    let house = stage.house.pubkey();
    let mut ledger = Ledger::open(p, "localnet", files(&stage, "live")).unwrap();
    let out = ledger.files.out.clone();

    // ── before anyone has traded: the program's own setting up is read, and is nothing
    chain.take();
    let did = pass(&mut ledger, &mut chain).unwrap();
    assert!(did.read);
    assert_eq!(did.records, 0);
    let first = chain.take();
    println!("the first pass asked: {first:?}");
    assert!(
        !first.contains(&"owned"),
        "no position, so no reading of every account"
    );
    let summary = read(out.join("public/summary.json"));
    assert_eq!(summary["history"]["records"], 0);
    assert_eq!(summary["open_interest"]["notional"], 0);
    assert_eq!(summary["periods"]["to_date"]["computed"]["gross_fees"], 0);
    assert_eq!(summary["measured"]["turnover_daily"], Value::Null);
    // and a chain where nothing has happened since is asked one thing
    pass(&mut ledger, &mut chain).unwrap();
    assert_eq!(chain.take(), vec!["newest"]);

    // the platform publishes again and no one has traded: the two lists, and nothing more
    let moved = prices("2026-11-21", 20.0625);
    assert_eq!(publish(&stage, &mut chain, &moved).published, 10);
    chain.take();
    let did = pass(&mut ledger, &mut chain).unwrap();
    assert!(did.read && did.transactions == 0 && did.records == 0);
    assert_eq!(chain.take(), vec!["newest", "mentions", "mentions"]);
    // put the first file's prices back, as the story's own figures expect
    let first = prices("2026-11-21", 20.0);
    assert_eq!(publish(&stage, &mut chain, &first).published, 10);

    // ── two trades: two lots direct, one lot through the partner
    story.trades(&stage, &mut chain);
    chain.take();
    chain.clock += HOUR;
    let did = pass(&mut ledger, &mut chain).unwrap();
    assert_eq!((did.transactions, did.records, did.funding), (2, 2, 0));
    let asked = chain.take();
    println!("the pass after two trades asked: {asked:?}");
    assert_eq!(
        asked,
        vec![
            "newest", "mentions", "mentions", "detail", "detail", "owned", "account", "account",
            "mentions"
        ],
        "one look, the two lists, the two trades, the program's accounts, the two balances, \
         and the traded market's history for a roll"
    );
    let summary = read(out.join("public/summary.json"));
    let all = &summary["periods"]["to_date"];
    // a daily move of a half at a point value of 20 is worth 10 a lot: 1,000 of notional a lot
    assert_eq!(all["volume"]["notional"], 3_000 * USDC);
    assert_eq!(all["volume"]["by_source"]["direct"], 2_000 * USDC);
    assert_eq!(all["volume"]["by_source"]["partner"], 1_000 * USDC);
    assert_eq!(summary["open_interest"]["notional"], 3_000 * USDC);
    assert_eq!(
        summary["open_interest"]["by_source"]["partner"]["lots"],
        1_000
    );
    // collected: the program's fee of two hundredths of a daily move a lot, a fifth to the fund
    assert_eq!(all["collected"]["taker_fees"], 600_000);
    assert_eq!(all["collected"]["to_treasury"], 480_000);
    assert_eq!(all["collected"]["to_insurance_fund"], 120_000);
    assert_eq!(all["collected"]["split_not_known"], 0);
    assert_eq!(
        whole(&all["collected"]["to_treasury"]),
        balance(&mut chain, &p.treasury())
    );
    // computed: 7 bps of 3,000, a rebate of 1 bps, and a quarter of the routed lot's fee
    assert_eq!(all["computed"]["gross_fees"], 2_100_000);
    assert_eq!(all["computed"]["maker_rebates"], 300_000);
    assert_eq!(all["computed"]["partner_share"], 175_000);
    assert_eq!(all["computed"]["fee_holidays"], 0);
    assert_eq!(all["computed"]["net_trading_fees"], 1_625_000);
    assert_eq!(summary["history"]["positions_agree_with_chain"], true);
    assert_eq!(summary["on_chain"]["treasury"], 480_000);
    let statement = read(out.join("partners/example-broker.json"));
    assert_eq!(statement["volume"], 1_000 * USDC);
    assert_eq!(statement["gross_fees"], 700_000);
    assert_eq!(statement["revenue_share"], 175_000);
    assert_eq!(
        statement["accounts"][0]["account"],
        story.routed.pubkey().to_string()
    );

    // ── the next day: the roll's funding, the price eight daily moves lower, a keeper
    chain.clock += 23 * HOUR;
    assert_eq!(
        story.roll_and_liquidate(&stage, &mut chain),
        2,
        "both positions, in part"
    );
    chain.take();
    chain.clock += HOUR;
    let did = pass(&mut ledger, &mut chain).unwrap();
    assert_eq!(
        (did.records, did.funding),
        (3, 1),
        "two liquidations and the roll"
    );
    println!(
        "the pass after a roll and two liquidations asked: {:?}",
        chain.take()
    );
    let summary = read(out.join("public/summary.json"));
    let all = &summary["periods"]["to_date"];
    // three lots long were paid a quarter of a unit at a point value of 20
    assert_eq!(all["measured"]["funding_accrued"], 15 * USDC);
    assert_eq!(all["measured"]["funding_to_traders"], 15 * USDC);
    // the schedule's cut of funding is nothing by default; the daily fee on open interest is
    // three lots of 1,000 of notional at half a basis point, computed and not charged
    assert_eq!(all["computed"]["funding_cut"], 0);
    assert_eq!(all["computed"]["daily_fee"], 150_000);
    assert_eq!(all["collected"]["daily_fee"], 0);
    // the penalties, as the chain paid them
    let to_keepers = whole(&all["collected"]["penalties_to_keepers"]);
    let to_fund = whole(&all["collected"]["penalties_to_insurance_fund"]);
    assert!(to_keepers > 0);
    assert_eq!(
        to_keepers,
        balance(&mut chain, &stage.tokens_of(&stage.keeper))
    );
    assert_eq!(
        whole(&all["measured"]["liquidation_penalties"]),
        to_keepers + to_fund
    );
    assert_eq!(
        whole(&all["computed"]["liquidation_cut"]),
        (to_keepers + to_fund + 5) / 10
    );
    assert_eq!(all["volume"]["liquidations"], 2);
    assert_eq!(
        all["volume"]["notional"],
        3_000 * USDC,
        "a liquidation is not a trade"
    );
    assert_eq!(summary["history"]["positions_agree_with_chain"], true);
    let left_direct = position(&mut chain, &p, &stage.trader.pubkey(), &house, story.week)
        .unwrap()
        .lots;
    let left_routed = position(&mut chain, &p, &story.routed.pubkey(), &house, story.week)
        .unwrap()
        .lots;
    assert!(left_direct > 0 && left_direct < 2_000 && left_routed > 0 && left_routed < 1_000);
    assert_eq!(
        whole(&summary["open_interest"]["lots"]),
        left_direct + left_routed
    );

    // ── the direct trader closes what is left
    assert_eq!(story.close(&stage, &mut chain), left_direct);
    chain.take();
    chain.clock += HOUR;
    let did = pass(&mut ledger, &mut chain).unwrap();
    assert_eq!((did.transactions, did.records), (1, 1));
    println!("the pass after a close asked: {:?}", chain.take());
    let summary = read(out.join("public/summary.json"));
    let all = &summary["periods"]["to_date"];
    assert_eq!(whole(&all["volume"]["lots"]), 3_000 + left_direct);
    assert_eq!(whole(&summary["open_interest"]["lots"]), left_routed);
    assert_eq!(summary["open_interest"]["by_source"]["direct"]["lots"], 0);
    assert_eq!(
        whole(&summary["open_interest"]["by_source"]["partner"]["lots"]),
        left_routed
    );
    // every token the protocol's two accounts hold is in the books
    let treasury = balance(&mut chain, &p.treasury());
    let fund = balance(&mut chain, &p.insurance());
    assert_eq!(whole(&all["collected"]["to_treasury"]), treasury);
    assert_eq!(
        whole(&all["collected"]["to_insurance_fund"]) + to_fund
            - whole(&all["measured"]["insurance_fund_paid_out"]),
        fund
    );
    assert_eq!(whole(&summary["on_chain"]["treasury"]), treasury);
    assert_eq!(whole(&summary["on_chain"]["insurance_fund"]), fund);
    assert_eq!(
        whole(&summary["net_protocol_revenue"]["collected_to_date"]),
        treasury
    );
    assert_eq!(summary["history"]["positions_agree_with_chain"], true);
    // measured, not set: volume over the open interest held, and the take rate
    let turnover = all["rates"]["turnover_daily"].as_f64().unwrap();
    assert!(turnover > 0.5 && turnover < 2.0, "{turnover}");
    let take = all["rates"]["net_take_rate_bps"].as_f64().unwrap();
    assert!(
        take > 5.0 && take < 6.0,
        "7 less the rebate and the partner's share: {take}"
    );
    assert_eq!(all["rates"]["gross_fee_bps"], 7.0);
    assert_eq!(all["rates"]["collected_fee_bps"], 2.0);
    assert!(summary["run_rate"]["computed_a_year"].as_i64().unwrap() > 0);
    assert_eq!(
        summary["measured"]["turnover_daily"],
        all["rates"]["turnover_daily"]
    );
    // the market's own row
    let markets = read(out.join("public/markets.json"));
    let rows = markets["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["market"], "dallas_tavg");
    assert_eq!(rows[0]["tenor"], "1W");
    assert_eq!(rows[0]["periods"]["to_date"]["computed"], all["computed"]);
    assert_eq!(rows[0]["move_value"], 10 * USDC);

    // ── nothing new: one request, and the files are written again all the same
    chain.take();
    chain.clock += HOUR;
    let did = pass(&mut ledger, &mut chain).unwrap();
    assert!(!did.read);
    assert_eq!(chain.take(), vec!["newest"]);
    let later = read(out.join("public/summary.json"));
    assert_ne!(later["as_of"], summary["as_of"]);
    assert_eq!(later["periods"]["to_date"]["computed"], all["computed"]);

    // ── a ledger that starts again carries on from its own files and reads nothing twice
    let records = ledger.store.events.clone();
    drop(ledger);
    let mut again = Ledger::open(p, "localnet", files(&stage, "live")).unwrap();
    assert_eq!(again.store.events, records);
    pass(&mut again, &mut chain).unwrap();
    assert_eq!(chain.take(), vec!["newest"]);

    // ── and one that starts with nothing reads the whole history to the same books
    let mut fresh = Ledger::open(p, "localnet", files(&stage, "fresh")).unwrap();
    let did = pass(&mut fresh, &mut chain).unwrap();
    println!(
        "a ledger with no files of its own asked: {:?}",
        chain.take()
    );
    assert_eq!(did.records, records.len());
    assert_eq!(fresh.store.events, records);
    let rolls: Vec<&What> = fresh
        .store
        .events
        .iter()
        .map(|event| &event.what)
        .filter(|what| matches!(what, What::Funding { .. }))
        .collect();
    assert_eq!(rolls.len(), 1);
    assert!(matches!(
        rolls[0],
        What::Funding {
            delta: -250_000,
            ..
        }
    ));
    let rebuilt = read(fresh.files.out.join("public/summary.json"));
    assert_eq!(rebuilt["periods"], later["periods"]);
    assert_eq!(rebuilt["open_interest"], later["open_interest"]);
    clear(&stage.folder);
}

#[test]
fn a_roll_after_the_first_look_is_read_from_the_one_transaction_that_published_it() {
    let (stage, mut chain) = set("ledger-roll");
    let story = Story::open(&stage, &mut chain);
    let mut ledger = Ledger::open(stage.program, "localnet", files(&stage, "live")).unwrap();
    story.trades(&stage, &mut chain);
    // two looks while nothing rolls: the second settles the market the first began to follow
    pass(&mut ledger, &mut chain).unwrap();
    let third = prices("2026-11-21", 20.5);
    assert_eq!(
        publish(&stage, &mut chain, &third).published,
        10,
        "Dallas alone moved"
    );
    pass(&mut ledger, &mut chain).unwrap();
    assert!(ledger.store.cursor.watched[&story.week].settled);
    // the next day's file rolls every market
    chain.clock += 24 * HOUR;
    let second = prices("2026-11-22", 20.5);
    assert_eq!(publish(&stage, &mut chain, &second).published, 30);
    chain.take();
    let did = pass(&mut ledger, &mut chain).unwrap();
    assert_eq!((did.records, did.funding), (1, 1));
    let asked = chain.take();
    assert_eq!(
        asked,
        vec!["newest", "mentions", "mentions", "owned", "account", "account", "mentions", "detail"],
        "the roll is one transaction read"
    );
    let summary = read(ledger.files.out.join("public/summary.json"));
    assert_eq!(
        summary["periods"]["to_date"]["measured"]["funding_accrued"],
        15 * USDC
    );
    // the same file again rolls nothing, and the ledger reads no transaction for it
    assert_eq!(publish(&stage, &mut chain, &second).transactions, 0);
    chain.take();
    pass(&mut ledger, &mut chain).unwrap();
    assert_eq!(chain.take(), vec!["newest"]);
    clear(&stage.folder);
}

#[test]
fn a_partners_file_that_cannot_be_read_stops_the_pass_and_says_why() {
    let (stage, mut chain) = set("ledger-partners");
    let story = Story::open(&stage, &mut chain);
    let mut twice = story.partners();
    let mut other = twice["partners"][0].clone();
    other["id"] = "second-broker".into();
    twice["partners"].as_array_mut().unwrap().push(other);
    std::fs::write(stage.folder.join("partners.json"), twice.to_string()).unwrap();
    let mut ledger = Ledger::open(stage.program, "localnet", files(&stage, "live")).unwrap();
    let refused = pass(&mut ledger, &mut chain).unwrap_err();
    assert!(refused.contains("one partner's only"), "{refused}");
    assert!(!ledger.files.out.join("public/summary.json").exists());
    // with no partners file at all there are no partners, and the books are written
    std::fs::remove_file(stage.folder.join("partners.json")).unwrap();
    pass(&mut ledger, &mut chain).unwrap();
    assert!(ledger.files.out.join("public/summary.json").exists());
    clear(&stage.folder);
}

/// The cluster's clock, and the ledger's, set to `now` in seconds since 1970.
fn at(chain: &mut Recording, now: i64) {
    let mut clock = chain.svm.svm.get_sysvar::<solana_clock::Clock>();
    clock.unix_timestamp = now;
    clock.slot += 1;
    chain.svm.svm.set_sysvar(&clock);
    chain.clock = now;
}

#[test]
fn the_risk_vaults_share_of_a_depositors_gain_is_collected_and_its_money_is_not_volume() {
    use whether_perps_collateral::state::Pending;
    use whether_perps_services::client::Snapshot;
    use whether_perps_services::vault::{self, count_instructions};
    use whether_program_core::{Side, LOT_ONE};

    let (stage, mut chain) = set("ledger-vault");
    let story = Story::open(&stage, &mut chain);
    std::fs::write(
        stage.folder.join("partners.json"),
        story.partners().to_string(),
    )
    .unwrap();
    let p = stage.program;
    let (house, platform) = (
        stage.house.insecure_clone(),
        stage.platform.insecure_clone(),
    );
    let mint_program = TOKEN_PROGRAM_ID;
    at(&mut chain, NOON);
    story.trades(&stage, &mut chain);

    // the house's vault as `perps-setup` opens it: the example's tiers, a wait of ten minutes
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/vault.example.json"))
        .unwrap()
        .replace("\"min_wait_secs\": 3600", "\"min_wait_secs\": 600")
        .replace("\"wait_secs\": 3600", "\"wait_secs\": 600");
    let settings = vault::Settings::parse(&text).unwrap();
    let b = settings.bounds;
    let bounds = p.set_vault_bounds(
        &platform.pubkey(),
        b.min_wait,
        b.max_share,
        b.max_lockup,
        b.list_required,
    );
    chain.send(&[bounds], &platform, &[]).unwrap().ok().unwrap();
    let opened = p.open_vault(&house.pubkey(), &stage.mint, &mint_program);
    chain.send(&[opened], &house, &[]).unwrap().ok().unwrap();
    let due = Snapshot::whole(&mut chain, &p)
        .unwrap()
        .counts_due(&p, &house.pubkey())
        .unwrap();
    for count in count_instructions(&p, &house.pubkey(), &due, false).unwrap() {
        chain.send(&[count], &house, &[]).unwrap().ok().unwrap();
    }
    let v = settings.vault;
    let tiers = p.set_tiers(&house.pubkey(), true, v.listed, v.wait, &v.tiers);
    chain.send(&[tiers], &house, &[]).unwrap().ok().unwrap();

    let mut ledger = Ledger::open(p, "localnet", files(&stage, "live")).unwrap();
    let out = ledger.files.out.clone();
    pass(&mut ledger, &mut chain).unwrap();
    let before = read(out.join("public/summary.json"));
    let traded = before["periods"]["to_date"]["volume"].clone();
    assert_eq!(traded["notional"], 3_000 * USDC);
    let shown = &before["risk_vault"]["vaults"][0];
    assert_eq!(shown["maker"], house.pubkey().to_string());
    assert_eq!(
        (shown["counted"].as_bool(), shown["open"].as_bool()),
        (Some(true), Some(true))
    );
    assert_eq!(shown["pool"], balance(&mut chain, &p.pool(&house.pubkey())));

    // the partner's own trader deposits 500: a deposit, claimed once the wait is over
    let depositor = story.routed.insecure_clone();
    let deposit = p.deposit(
        &depositor.pubkey(),
        &story.routed_tokens,
        &house.pubkey(),
        0,
        &mint_program,
        500 * USDC,
    );
    chain
        .send(&[deposit], &depositor, &[])
        .unwrap()
        .ok()
        .unwrap();
    at(&mut chain, NOON + 600);
    let claim = p.claim(
        &house.pubkey(),
        &depositor.pubkey(),
        0,
        &story.routed_tokens,
        &mint_program,
    );
    chain
        .send(std::slice::from_ref(&claim), &stage.keeper, &[])
        .unwrap()
        .ok()
        .unwrap();

    // the direct trader closes into the house's spread: the pool gains
    let tokens = stage.tokens_of(&stage.trader);
    let close = p.trade(
        &stage.trader.pubkey(),
        &tokens,
        &house.pubkey(),
        story.week,
        &mint_program,
        Side::Sell,
        2 * LOT_ONE,
        None,
        None,
    );
    chain
        .send(&[close], &stage.trader, &[])
        .unwrap()
        .ok()
        .unwrap();

    // after the lockup the depositor withdraws every share, and the claim pays the treasury
    let later = NOON + 600 + 182 * 86_400;
    at(&mut chain, later);
    let receipt = *Snapshot::whole(&mut chain, &p)
        .unwrap()
        .receipts
        .iter()
        .find(|receipt| receipt.depositor == depositor.pubkey().to_bytes() && receipt.tier == 0)
        .expect("the depositor's receipt");
    let withdraw = p.withdraw(&depositor.pubkey(), &house.pubkey(), 0, receipt.shares);
    chain
        .send(&[withdraw], &depositor, &[])
        .unwrap()
        .ok()
        .unwrap();
    at(&mut chain, later + 600);
    let treasury_before = balance(&mut chain, &p.treasury());
    chain
        .send(&[claim], &stage.keeper, &[])
        .unwrap()
        .ok()
        .unwrap();
    let paid_in = balance(&mut chain, &p.treasury()) - treasury_before;
    assert!(paid_in > 0, "a gain, and the protocol's share of it");
    assert!(Snapshot::whole(&mut chain, &p)
        .unwrap()
        .receipts
        .iter()
        .all(|receipt| receipt.pending == Pending::Nothing));

    chain.clock = later + 700;
    let did = pass(&mut ledger, &mut chain).unwrap();
    assert_eq!(did.records, 3, "the close, the deposit and the withdrawal");
    let summary = read(out.join("public/summary.json"));
    let all = &summary["periods"]["to_date"];
    // collected: what the claim paid the treasury, apart from the trade fees
    assert_eq!(all["collected"]["risk_vault_share"], paid_in);
    assert_eq!(all["computed"]["risk_vault_share"], paid_in);
    assert_eq!(
        whole(&summary["net_protocol_revenue"]["collected_to_date"]),
        balance(&mut chain, &p.treasury()),
        "every token the treasury holds is in the books"
    );
    assert_eq!(
        whole(&all["collected"]["to_treasury"]) + paid_in,
        balance(&mut chain, &p.treasury())
    );
    // the vault's money is neither volume nor open interest, and no partner's flow
    assert_eq!(all["volume"]["trades"], 3, "two trades and the close");
    assert_eq!(all["volume"]["notional"], 5_000 * USDC);
    assert_eq!(whole(&summary["open_interest"]["lots"]), LOT_ONE);
    assert_eq!(
        all["computed"]["partner_share"],
        before["periods"]["to_date"]["computed"]["partner_share"]
    );
    let vault_money = &summary["risk_vault"];
    assert_eq!(
        (
            vault_money["deposits"].as_i64(),
            vault_money["deposited"].as_i64()
        ),
        (Some(1), Some(500 * USDC))
    );
    assert_eq!(vault_money["withdrawals"], 1);
    assert!(whole(&vault_money["withdrawn"]) > 500 * USDC);
    assert_eq!(vault_money["protocol_share_of_gains"], paid_in);
    // its size, read with the books: the shares in issue and the pool's value at the marks
    let snapshot = Snapshot::whole(&mut chain, &p).unwrap();
    let held = snapshot.vault_of(&house.pubkey()).unwrap();
    let shown = &vault_money["vaults"][0];
    assert_eq!(shown["total_shares"], held.total_shares);
    assert_eq!(shown["pool"], balance(&mut chain, &p.pool(&house.pubkey())));
    assert!(
        shown["value"].as_i64().unwrap() > 0 && shown["per_share"].as_i64().unwrap() > 1_000_000
    );
    assert_eq!(summary["history"]["positions_agree_with_chain"], true);
    // the trade was in November, half a year before the withdrawal: that month's statement
    let statement = read(out.join("partners/example-broker/2026-11.json"));
    assert_eq!(
        statement["volume"],
        1_000 * USDC,
        "the deposit is not the partner's flow"
    );
    assert_eq!(read(out.join("partners/example-broker.json"))["volume"], 0);

    // a ledger that starts with nothing reads the same books
    let mut fresh = Ledger::open(p, "localnet", files(&stage, "fresh")).unwrap();
    pass(&mut fresh, &mut chain).unwrap();
    let rebuilt = read(fresh.files.out.join("public/summary.json"));
    assert_eq!(rebuilt["periods"]["to_date"]["collected"], all["collected"]);
    assert_eq!(rebuilt["risk_vault"]["protocol_share_of_gains"], paid_in);
    clear(&stage.folder);
}
