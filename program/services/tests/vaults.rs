//! The services beside `program/vaults` against its SBF build, and the perps program's, on an
//! SVM in this process (`./build-sbf.sh` first): the two vaults made as `vaults-setup` makes
//! them, depositors who come in and leave through the API with keys of their own, and the
//! crank through a vault's whole cycle: a settlement, each holding paid, the vault traded to
//! its rule's target at the moment chosen for it, the index moving, a withdrawal through the
//! gate, and a stray payment collected. Nothing here touches a cluster.
//!
//! The markets are the vault program's own tests': an index of 100, a lot that pays one test
//! USDC a unit, no fee, and a flat curve unless a test says otherwise. So a fill is at the
//! index exactly and every figure here is worked out by hand.

mod common;

use std::collections::BTreeMap;

use base64::Engine;
use common::*;
use maker_run::http::Request;
use serde_json::{json, Value};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::instruction::MakerSettings;
use whether_perps_collateral::processor::SYSTEM_PROGRAM_ID;
use whether_perps_collateral::state::Published;
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_services::chain::Chain;
use whether_perps_services::client::{Id, Snapshot};
use whether_perps_services::numbers::USDC;
use whether_perps_services::relayer::{create_token_account, token_account};
use whether_perps_services::vaults::{
    cap_fits, pass, read, shown, Api, ApiSettings, Did, Vaults, Watch, DUST, PREPARED_SECS,
    READ_AT_LEAST_MS,
};
use whether_program_core::vault::Rule;
use whether_program_core::{Entry, LOT_ONE, PRICE_ONE};
use whether_vaults::instruction::{Instruction as Step, Made};
use whether_vaults::processor::BPF_LOADER_UPGRADEABLE_ID;
use whether_vaults::state::Holding;

const WEEK: i64 = 604_800;
/// A Monday: four days into a settlement epoch, which runs from Thursday 00:00 UTC.
const START: i64 = 1_800_230_400;
const APY: Id = (3, 7);
const BURN: Id = (1, 7);
const TIPS: Id = (2, 7);
/// A million shares: what one test USDC mints at a vault's first settlement.
const SHARES: i64 = 1_000_000;
/// How long after a settlement the tests' vaults trade: the window, and the moment picked.
const WINDOW_MS: u64 = 7_200_000;
const PICKED_MS: u64 = 600_000;

/// The terms of a market at an index: an initial margin of 8 a lot and a maintenance margin
/// of 4, no fee, and a mark that may follow the index wherever a test puts it.
fn terms(index: i64) -> Published {
    Published {
        initial_per_lot: 8 * USDC,
        maintenance_per_lot: 4 * USDC,
        penalty_per_lot: USDC,
        min_close_share: 200,
        min_left: 100,
        mark_max_move: 1_000 * PRICE_ONE,
        roll_per_day: 0,
        skew_scale: 100 * LOT_ONE,
        skew_cap: 0,
        reference_fair: index,
        fee_per_lot: 0,
        issue_day: 20_000,
    }
}

/// A curve at `fair` with a half spread and a slope, in billionths of the market's unit.
fn curve(fair: i64, half_spread: i64, slope: i64) -> Entry {
    Entry {
        fair,
        half_spread,
        slope,
        release_slot: 0,
        release_window_slots: 0,
        stale_after_slots: 0,
    }
}

struct World {
    stage: Stage,
    svm: Svm,
    vaults: Vaults,
    /// The API's own key, which pays.
    service: Keypair,
    /// The house's last update.
    sequence: u64,
    /// The keeper's memory between passes, and each window `pick` was asked for.
    watch: Watch,
    picks: Vec<u64>,
    /// Every token account a test made beside the stage's, for the count of every token.
    made: Vec<Address>,
}

impl World {
    /// Both programs loaded and initialized, the house admitted with a pool of 50,000, and
    /// the staking return's market listed at an index of 100 with a flat curve there.
    fn new(name: &str) -> World {
        let mut stage = Stage::new(name);
        let mut svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
        stage.set(&mut svm, 50_000 * USDC, 0).unwrap();
        let vaults = Vaults {
            id: Keypair::new().pubkey(),
        };
        svm.svm
            .add_program(vaults.id, &whether_vaults_tests::program_bytes())
            .expect("the vault program loads");
        // the upgrade authority, as `solana program deploy` leaves it in the ProgramData
        let data =
            Address::find_program_address(&[vaults.id.as_ref()], &BPF_LOADER_UPGRADEABLE_ID).0;
        let mut account = svm.svm.get_account(&data).expect("the ProgramData");
        account.data[12] = 1;
        account.data[13..45].copy_from_slice(stage.authority.pubkey().as_ref());
        svm.svm.set_account(data, account).unwrap();
        let service = Keypair::new();
        svm.airdrop(&service.pubkey(), 5 * SOL).unwrap();
        let mut world = World {
            stage,
            svm,
            vaults,
            service,
            sequence: 0,
            watch: Watch::default(),
            picks: Vec::new(),
            made: Vec::new(),
        };
        world.at(START);
        let init = world.vaults.initialize(
            &world.stage.authority.pubkey(),
            &world.stage.platform.pubkey(),
            &world.stage.program.id,
        );
        let authority = world.stage.authority.insecure_clone();
        world.send(&[init], &authority);
        world.list(APY, 100 * PRICE_ONE, curve(100 * PRICE_ONE, 0, 0));
        world
    }

    fn send(&mut self, instructions: &[Instruction], by: &Keypair) {
        self.svm
            .send(instructions, by, &[])
            .unwrap()
            .ok()
            .unwrap_or_else(|error| panic!("{error}"));
    }

    /// The cluster's clock set to `now`, in seconds since 1970, and its slot moved on.
    fn at(&mut self, now: i64) {
        let mut clock = self.svm.svm.get_sysvar::<solana_clock::Clock>();
        clock.unix_timestamp = now;
        clock.slot += 1;
        self.svm.svm.set_sysvar(&clock);
        // time has passed: a transaction made now is not one made before
        self.svm.svm.expire_blockhash();
    }

    fn now(&self) -> i64 {
        self.svm
            .svm
            .get_sysvar::<solana_clock::Clock>()
            .unix_timestamp
    }

    /// Lists a market, publishes its terms at `index`, and has the house open it and quote
    /// `quoted` there.
    fn list(&mut self, id: Id, index: i64, quoted: Entry) {
        let (p, platform, house) = (
            self.stage.program,
            self.stage.platform.insecure_clone(),
            self.stage.house.insecure_clone(),
        );
        let listed = p.list_market(
            &platform.pubkey(),
            id,
            USDC,
            None,
            None,
            (1_000 * LOT_ONE, 500 * LOT_ONE),
        );
        self.send(&[listed], &platform);
        let published = p.publish_terms(&platform.pubkey(), id, &terms(index), &[]);
        self.send(&[published], &platform);
        let settings = MakerSettings {
            convex_inventory: 100 * LOT_ONE,
            slot_cap: 50 * LOT_ONE,
            // no surge: with a spread, a fill is at the fair value and the half spread exactly
            surge: 0,
            max_inventory: 20 * LOT_ONE,
        };
        let opened = p.open_market(&house.pubkey(), id, &settings);
        self.send(&[opened], &house);
        self.quote(id, quoted);
    }

    /// The house publishes a curve for a market.
    fn quote(&mut self, id: Id, quoted: Entry) {
        let (p, house) = (self.stage.program, self.stage.house.insecure_clone());
        self.sequence += 1;
        let update = p.publish_update(&house.pubkey(), self.sequence, &[(id, quoted)]);
        self.send(&[update], &house);
    }

    /// The index of a market moves: the house quotes a flat curve there, and the platform
    /// publishes the market's terms there, so the mark is the index too.
    fn set_index(&mut self, id: Id, index: i64) {
        self.quote(id, curve(index, 0, 0));
        let (p, platform) = (self.stage.program, self.stage.platform.insecure_clone());
        let makers = Snapshot::whole(&mut self.svm, &p)
            .unwrap()
            .makers_in_order(&p, id);
        let published = p.publish_terms(&platform.pubkey(), id, &terms(index), &makers);
        self.send(&[published], &platform);
    }

    /// A vault as `vaults-setup create` sends it, signed by the platform.
    fn create(&mut self, made: Made) -> Address {
        let (p, platform) = (self.stage.program, self.stage.platform.insecure_clone());
        let step = self.vaults.create(
            &platform.pubkey(),
            &p,
            &self.stage.mint,
            &TOKEN_PROGRAM_ID,
            &made,
        );
        self.send(&[step], &platform);
        self.vaults.vault(made.number)
    }

    fn yield_lock(&self, cap: i64) -> Made {
        Made {
            number: 1,
            rule: Rule::YIELD_LOCK,
            cap,
            period: WEEK,
            max_age_slots: 0,
            min_deposit: 10 * USDC,
            maker: self.stage.house.pubkey().to_bytes(),
            count: 1,
            markets: [APY, (0, 0), (0, 0)],
        }
    }

    /// A visitor with a key and nothing else but `amount` of test USDC, in the token account
    /// the associated token program gives them (`usual`) or in one at an address of its own.
    fn visitor(&mut self, amount: i64, usual: bool) -> Keypair {
        let visitor = Keypair::new();
        let platform = self.stage.platform.insecure_clone();
        let (who, mint) = (platform.pubkey(), self.stage.mint);
        if usual {
            let account = token_account(&visitor.pubkey(), &mint, &TOKEN_PROGRAM_ID);
            let mut data = vec![7u8];
            data.extend((amount as u64).to_le_bytes());
            let mint_to = Instruction {
                program_id: TOKEN_PROGRAM_ID,
                accounts: vec![
                    AccountMeta::new(mint, false),
                    AccountMeta::new(account, false),
                    AccountMeta::new_readonly(who, true),
                ],
                data,
            };
            let made = create_token_account(&who, &visitor.pubkey(), &mint, &TOKEN_PROGRAM_ID);
            self.send(&[made, mint_to], &platform);
            self.made.push(account);
        } else {
            let account = Keypair::new();
            let made = create_tokens(
                &who,
                &account.pubkey(),
                &mint,
                &visitor.pubkey(),
                &who,
                amount,
            );
            self.svm
                .send(&made, &platform, &[&account])
                .unwrap()
                .ok()
                .unwrap();
            self.made.push(account.pubkey());
        }
        visitor
    }

    fn tokens_of(&mut self, owner: &Address) -> i64 {
        let mint = self.stage.mint;
        let account = whether_perps_services::vaults::tokens_of(
            &mut self.svm,
            owner,
            &mint,
            &TOKEN_PROGRAM_ID,
        )
        .unwrap()
        .expect("a token account");
        balance(&mut self.svm, &account)
    }

    /// Every test token there is: the stage's people and the perps program's four accounts,
    /// every account a test made, and each vault's cash and waiting account.
    fn all_tokens(&mut self) -> i64 {
        let mut total = self.stage.all_money(&mut self.svm);
        for account in self.made.clone() {
            if self.svm.account(&account).unwrap().is_some() {
                total += balance(&mut self.svm, &account);
            }
        }
        for seen in read(&mut self.svm, &self.vaults).unwrap().vaults {
            total += seen.cash + seen.waiting;
        }
        total
    }

    fn api(&self) -> Api {
        let mut settings = ApiSettings::new("localnet");
        // every request reads the chain again: a test sees what it has just done
        settings.hold_secs = 0;
        settings.registry = Some(self.stage.folder.join("registry.json"));
        Api::new(self.vaults, self.service.insecure_clone(), settings)
    }

    /// One request to the API, answered: the JSON, with the status beside it.
    fn ask(&mut self, api: &mut Api, method: &str, name: &str, body: Value) -> Value {
        let (path, query) = match name.split_once('?') {
            Some((path, query)) => (
                path,
                query
                    .split('&')
                    .filter_map(|pair| pair.split_once('='))
                    .map(|(name, value)| (name.to_string(), value.to_string()))
                    .collect(),
            ),
            None => (name, BTreeMap::new()),
        };
        let request = Request {
            method: method.to_string(),
            path: format!("/vaults/api/{path}"),
            query,
            body: if body.is_null() {
                Vec::new()
            } else {
                serde_json::to_vec(&body).unwrap()
            },
        };
        let now = self.now() as u64;
        let response = api.handle(&mut self.svm, now, &request);
        let mut answer: Value = serde_json::from_slice(&response.body).unwrap();
        answer["status"] = json!(response.status);
        answer
    }

    /// A visitor's request prepared by the API, signed by their own key and sent.
    fn request(&mut self, api: &mut Api, visitor: &Keypair, wanted: Value) -> Value {
        let mut body = wanted;
        body["owner"] = json!(visitor.pubkey().to_string());
        let prepared = self.ask(api, "POST", "prepare", body);
        assert_eq!(prepared["status"], 200, "{prepared}");
        let sent = self.sign_and_submit(api, visitor, &prepared);
        assert_eq!(sent["status"], 200, "{sent}");
        prepared
    }

    fn sign_and_submit(&mut self, api: &mut Api, visitor: &Keypair, prepared: &Value) -> Value {
        let message = base64::engine::general_purpose::STANDARD
            .decode(prepared["message"].as_str().unwrap())
            .unwrap();
        let signature = base64::engine::general_purpose::STANDARD
            .encode(visitor.sign_message(&message).as_ref());
        self.ask(
            api,
            "POST",
            "submit",
            json!({"id": prepared["id"], "signature": signature}),
        )
    }

    /// One pass of the crank at `now_ms` on its own clock. A vault's trade is due `PICKED_MS`
    /// after the pass that plans it.
    fn pass(&mut self, now_ms: u64) -> Did {
        let keeper = self.stage.keeper.insecure_clone();
        let picks = &mut self.picks;
        pass(
            &mut self.svm,
            &self.vaults,
            &keeper,
            &mut self.watch,
            now_ms,
            WINDOW_MS,
            &mut |window| {
                picks.push(window);
                PICKED_MS
            },
        )
        .unwrap()
    }

    fn holding(&mut self, vault: &Address, owner: &Address) -> Holding {
        let account = self
            .svm
            .account(&self.vaults.holding(vault, owner))
            .unwrap()
            .expect("a holding");
        Holding::load(&account.data)
    }
}

/// One instruction of a message: its program, its accounts and its data.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Told {
    program: Address,
    accounts: Vec<Address>,
    data: Vec<u8>,
}

/// A prepared transaction's message as a depositor's page reads it, from its bytes: how many
/// sign, how many of those only read, every account it names, and each instruction.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Read {
    signers: u8,
    readonly_signers: u8,
    keys: Vec<Address>,
    instructions: Vec<Told>,
}

/// A length as Solana writes one: seven bits a byte, low bits first.
fn short(bytes: &[u8], at: &mut usize) -> usize {
    let (mut value, mut shift) = (0usize, 0);
    loop {
        let byte = bytes[*at];
        *at += 1;
        value |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return value;
        }
        shift += 7;
    }
}

fn message_of(prepared: &Value) -> Read {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(prepared["message"].as_str().unwrap())
        .unwrap();
    let mut at = 3;
    let mut keys = Vec::new();
    for _ in 0..short(&bytes, &mut at) {
        keys.push(Address::new_from_array(
            bytes[at..at + 32].try_into().unwrap(),
        ));
        at += 32;
    }
    // the blockhash
    at += 32;
    let mut instructions = Vec::new();
    for _ in 0..short(&bytes, &mut at) {
        let program = keys[usize::from(bytes[at])];
        at += 1;
        let count = short(&bytes, &mut at);
        let accounts = bytes[at..at + count]
            .iter()
            .map(|index| keys[usize::from(*index)])
            .collect();
        at += count;
        let length = short(&bytes, &mut at);
        let data = bytes[at..at + length].to_vec();
        at += length;
        instructions.push(Told {
            program,
            accounts,
            data,
        });
    }
    assert_eq!(at, bytes.len(), "nothing after the message's end");
    Read {
        signers: bytes[0],
        readonly_signers: bytes[1],
        keys,
        instructions,
    }
}

/// The two vaults of the first slate, as `vaults-setup` makes them, and what it says of each
/// before it sends: what the cap buys at the index, and a cap past the maker's bound refused.
#[test]
fn the_set_up_makes_the_two_vaults_and_refuses_a_cap_past_what_the_maker_takes() {
    let mut w = World::new("vaults-setup");
    w.list(BURN, 50 * PRICE_ONE, curve(50 * PRICE_ONE, 0, 0));
    w.list(TIPS, 150 * PRICE_ONE, curve(150 * PRICE_ONE, 0, 0));
    let (p, house) = (w.stage.program, w.stage.house.pubkey());
    // before anything is made, the program holds its config and nothing else
    let empty = read(&mut w.svm, &w.vaults).unwrap();
    assert!(empty.vaults.is_empty() && empty.holdings.is_empty());
    assert_eq!(
        empty.config.unwrap().perps,
        w.stage.program.id.to_bytes(),
        "the perps program the upgrade authority named"
    );
    assert!(shown(&empty).ends_with("0 vault(s), 0 holding(s)"));

    // what a cap buys at the index, by the rule: all of it for the yield lock, a third of it
    // in each market for the basket
    let snapshot = Snapshot::markets(&mut w.svm, &p).unwrap();
    let said = cap_fits(&snapshot, &p, &house, Rule::YieldLock, 1_000 * USDC, &[APY]).unwrap();
    assert_eq!(
        said,
        [
            "market 3 at 7 days: the index is 100.000000, so a lot is worth 100.00 and 1000.00 \
          buys 10.000 lots at 1x. The maker takes 20.000 lots net there."
        ]
    );
    let said = cap_fits(
        &snapshot,
        &p,
        &house,
        Rule::Basket,
        900 * USDC,
        &[APY, BURN, TIPS],
    )
    .unwrap();
    assert_eq!(said.len(), 3);
    for (line, lots) in said.iter().zip(["3.000", "6.000", "2.000"]) {
        assert!(line.contains(&format!("300.00 buys {lots} lots")), "{line}");
    }
    // 2,001 would be more than the 20 lots the house takes in the market: it is not made
    let refused =
        cap_fits(&snapshot, &p, &house, Rule::YieldLock, 2_001 * USDC, &[APY]).unwrap_err();
    assert!(
        refused.contains("buys 20.010 lots") && refused.contains("the cap is too large"),
        "{refused}"
    );
    assert!(cap_fits(&snapshot, &p, &house, Rule::YieldLock, 2_000 * USDC, &[APY]).is_ok());
    // a market the platform has not listed, and one the maker has not opened
    let unlisted = cap_fits(&snapshot, &p, &house, Rule::YieldLock, USDC, &[(9, 7)]).unwrap_err();
    assert!(unlisted.contains("no terms published"), "{unlisted}");
    let stranger = Keypair::new().pubkey();
    let unopened = cap_fits(&snapshot, &p, &stranger, Rule::YieldLock, USDC, &[APY]).unwrap_err();
    assert!(unopened.contains("has not opened"), "{unopened}");

    let lock = w.create(w.yield_lock(1_000 * USDC));
    let basket = w.create(Made {
        number: 2,
        rule: Rule::BASKET,
        cap: 900 * USDC,
        count: 3,
        markets: [APY, BURN, TIPS],
        ..w.yield_lock(0)
    });
    let held = read(&mut w.svm, &w.vaults).unwrap();
    assert_eq!(
        held.vaults
            .iter()
            .map(|seen| seen.address)
            .collect::<Vec<_>>(),
        [lock, basket]
    );
    let (first, second) = (&held.vaults[0], &held.vaults[1]);
    assert_eq!(
        (first.rule(), first.legs.len(), first.vault.cap),
        (Some(Rule::YieldLock), 1, 1_000 * USDC)
    );
    assert_eq!((second.rule(), second.legs.len()), (Some(Rule::Basket), 3));
    assert_eq!(
        second
            .legs
            .iter()
            .map(|leg| leg.index().unwrap().0 / PRICE_ONE)
            .collect::<Vec<_>>(),
        [100, 50, 150]
    );
    // each is worth nothing yet, and may settle once in the epoch it is made in
    assert_eq!((first.value(), second.value()), (Some(0), Some(0)));
    assert!(first.due(held.time) && first.next_settlement() <= held.time);
    assert_eq!(held.time, START);
    let said = shown(&held);
    assert!(
        said.contains(&format!("vault 1 at {lock}: yield-lock, a cap of 1000.00")),
        "{said}"
    );
    assert!(
        said.contains(&format!("vault 2 at {basket}: basket, a cap of 900.00")),
        "{said}"
    );
    assert!(said.ends_with("2 vault(s), 0 holding(s)"), "{said}");
    // a stranger makes no vault: only the platform does
    let stranger = Keypair::new();
    w.svm.airdrop(&stranger.pubkey(), SOL).unwrap();
    let mut third = w.yield_lock(USDC);
    third.number = 3;
    let step = w.vaults.create(
        &stranger.pubkey(),
        &p,
        &w.stage.mint,
        &TOKEN_PROGRAM_ID,
        &third,
    );
    let refused = w.svm.send(&[step], &stranger, &[]).unwrap();
    assert!(refused.error.unwrap().contains("Custom(803)"));
    clear(&w.stage.folder);
}

/// A yield lock through the keeper's whole cycle. Two depositors come in through the API,
/// the crank settles and pays them, and trades the vault short at the moment picked for it.
/// The index moves against it and the vault follows. One depositor asks for everything and
/// is paid a quarter of the vault through the gate, with the margin freed for it first, and
/// the rest a week on. A payment into another account of the vault's is collected. No token
/// is made or lost on the way, and the crank asks the chain one small thing while there is
/// nothing to do.
#[test]
fn the_crank_runs_a_yield_lock_from_its_first_deposits_to_a_gated_withdrawal() {
    let mut w = World::new("vaults-crank");
    let vault = w.create(w.yield_lock(2_000 * USDC));
    let (alice, bob) = (
        w.visitor(1_000 * USDC, true),
        w.visitor(1_000 * USDC, false),
    );
    let (a, b) = (alice.pubkey(), bob.pubkey());
    let every = w.all_tokens();
    let mut api = w.api();

    // nothing waits and nobody holds a share: the crank has nothing to settle
    let idle = w.pass(0);
    assert!(idle.idle() && idle.read, "{idle:?}");
    assert_eq!(w.picks, [WINDOW_MS], "the vault's first plan was made");

    // two depositors ask to come in, each with a key of their own that holds no SOL
    w.request(
        &mut api,
        &alice,
        json!({"vault": 1, "kind": "deposit", "amount": 600 * USDC}),
    );
    w.request(
        &mut api,
        &bob,
        json!({"vault": 1, "kind": "deposit", "amount": 200 * USDC}),
    );
    assert!(
        w.svm.account(&a).unwrap().is_none(),
        "the visitor paid nothing"
    );
    assert_eq!(w.holding(&vault, &a).waiting, 600 * USDC);

    // the crank settles the vault, which may settle once in the epoch it was made in, and
    // pays both: a million shares a test USDC
    let did = w.pass(1_000);
    assert_eq!(
        (
            did.settled,
            did.paid,
            did.trades,
            did.margins,
            did.failed.len()
        ),
        (1, 2, 0, 0, 0),
        "{did:?}"
    );
    assert_eq!(w.holding(&vault, &a).shares, 600 * SHARES);
    assert_eq!(w.holding(&vault, &b).shares, 200 * SHARES);
    let seen = read(&mut w.svm, &w.vaults).unwrap();
    let lock = &seen.vaults[0];
    assert_eq!(
        (lock.cash, lock.waiting, lock.vault.shares),
        (800 * USDC, 0, 800 * SHARES)
    );
    assert_eq!(
        (lock.value(), lock.target(0)),
        (Some(800 * USDC), Some(-8 * LOT_ONE))
    );
    // The trade waits for its moment: a new one is picked within two hours of the settlement.
    assert_eq!(w.picks, [WINDOW_MS, WINDOW_MS]);
    assert_eq!(w.watch.trade_at(&vault), Some(1_000 + PICKED_MS));
    assert_eq!(lock.legs[0].lots(), 0);

    // Until then a pass reads the chain once more, finds nothing to do, and after that asks
    // one small thing: which transaction last named the program.
    let keeper = w.stage.keeper.insecure_clone();
    {
        // a reading is the newest transaction, everything the vault program owns, what its
        // vaults name in the perps and the token program with the clock, and for each vault
        // the token accounts its authority holds
        let mut counting = Counting::new(&mut w.svm);
        let quiet = pass(
            &mut counting,
            &w.vaults,
            &keeper,
            &mut w.watch,
            2_000,
            WINDOW_MS,
            &mut |_| panic!("no new plan is made"),
        )
        .unwrap();
        assert!(quiet.idle() && quiet.read);
        assert_eq!(
            counting.take(),
            ["newest", "owned", "accounts", "token_accounts"]
        );
    }
    assert!(w.watch.settled());
    for now_ms in [3_000, 300_000, PICKED_MS] {
        let mut counting = Counting::new(&mut w.svm);
        let did = pass(
            &mut counting,
            &w.vaults,
            &keeper,
            &mut w.watch,
            now_ms,
            WINDOW_MS,
            &mut |_| panic!("no new plan is made"),
        )
        .unwrap();
        assert!(!did.read && did.idle());
        assert_eq!(counting.take(), ["newest"], "{now_ms}");
    }
    assert_eq!(w.all_tokens(), every);

    // at its moment the vault sells the 8 lots its value buys at an index of 100, and its
    // margin is its whole value
    let did = w.pass(1_000 + PICKED_MS);
    assert_eq!(
        (did.trades, did.margins, did.failed.len()),
        (1, 0, 0),
        "{did:?}"
    );
    let seen = read(&mut w.svm, &w.vaults).unwrap();
    let lock = &seen.vaults[0];
    let held = lock.legs[0].held.expect("the short");
    assert_eq!(
        (held.lots, held.margin, lock.cash),
        (-8 * LOT_ONE, 800 * USDC, 0)
    );
    assert_eq!(lock.value(), Some(800 * USDC));
    assert_eq!(
        w.watch.trade_at(&vault),
        None,
        "traded, with its margin at 1x"
    );
    let rest = w.pass(2_000 + PICKED_MS);
    assert!(rest.idle());

    // the index goes to 125: the short has lost 200. The crank sees the new terms at its
    // hourly reading and plans the trade again: 600 buys 4.8 lots at 125.
    w.set_index(APY, 125 * PRICE_ONE);
    let hour = 2_000 + PICKED_MS + READ_AT_LEAST_MS;
    let seen_at = w.pass(hour);
    assert!(seen_at.idle() && seen_at.read);
    assert_eq!(w.watch.trade_at(&vault), Some(hour + PICKED_MS));
    let did = w.pass(hour + PICKED_MS);
    assert_eq!((did.trades, did.margins), (1, 0), "{did:?}");
    let seen = read(&mut w.svm, &w.vaults).unwrap();
    let lock = &seen.vaults[0];
    let held = lock.legs[0].held.unwrap();
    assert_eq!(held.lots, -4_800);
    assert_eq!(
        (lock.value(), lock.legs[0].equity(), lock.cash),
        (Some(600 * USDC), Some(600 * USDC), 0)
    );
    assert_eq!(w.all_tokens(), every);

    // A week on, Alice asks for all her shares back. They are worth 450 and a quarter of the
    // vault is 150: the settlement burns 200 million of them, the margin gives up the 150,
    // and she is paid it. The rest of her mark waits.
    w.at(START + WEEK);
    w.request(
        &mut api,
        &alice,
        json!({"vault": 1, "kind": "withdraw", "shares": 600 * SHARES}),
    );
    let week = hour + PICKED_MS + 10_000;
    let did = w.pass(week);
    assert_eq!(
        (
            did.settled,
            did.margins,
            did.paid,
            did.trades,
            did.failed.len()
        ),
        (1, 1, 1, 0, 0),
        "{did:?}"
    );
    assert_eq!(w.tokens_of(&a), 400 * USDC + 150 * USDC);
    let hers = w.holding(&vault, &a);
    assert_eq!(
        (hers.shares, hers.asked, hers.round),
        (400 * SHARES, 400 * SHARES, 3)
    );
    let seen = read(&mut w.svm, &w.vaults).unwrap();
    let lock = &seen.vaults[0];
    assert_eq!(lock.vault.value_per_share, 750_000);
    assert_eq!(
        (lock.vault.shares, lock.vault.owed_out, lock.vault.unsettled),
        (600 * SHARES, 0, 0)
    );
    assert_eq!(lock.value(), Some(450 * USDC));
    // the vault still holds its 4.8 lots until its moment, and then the 3.6 that 450 buys
    assert_eq!(lock.legs[0].lots(), -4_800);
    assert_eq!(w.watch.trade_at(&vault), Some(week + PICKED_MS));
    let did = w.pass(week + PICKED_MS);
    assert_eq!(did.trades, 1, "{did:?}");
    let seen = read(&mut w.svm, &w.vaults).unwrap();
    assert_eq!(seen.vaults[0].legs[0].lots(), -3_600);
    assert_eq!(seen.vaults[0].legs[0].equity(), Some(450 * USDC));
    assert_eq!(w.all_tokens(), every);

    // The perps program pays a liquidated trader into any token account they hold. One such
    // account of the vault's authority with 5 in it is gathered into the cash at the next
    // reading, and so is what was sent to the waiting account beyond the deposits that wait.
    let authority = w.vaults.authority(&vault);
    let platform = w.stage.platform.insecure_clone();
    let stray = Keypair::new();
    let made = create_tokens(
        &platform.pubkey(),
        &stray.pubkey(),
        &w.stage.mint,
        &authority,
        &platform.pubkey(),
        5 * USDC,
    );
    w.svm
        .send(&made, &platform, &[&stray])
        .unwrap()
        .ok()
        .unwrap();
    w.made.push(stray.pubkey());
    let every = every + 5 * USDC;
    let later = week + PICKED_MS + READ_AT_LEAST_MS;
    let did = w.pass(later);
    assert_eq!((did.collected, did.failed.len()), (1, 0), "{did:?}");
    assert_eq!(balance(&mut w.svm, &stray.pubkey()), 0);
    assert_eq!(
        read(&mut w.svm, &w.vaults).unwrap().vaults[0].cash,
        5 * USDC
    );
    assert_eq!(w.all_tokens(), every);

    // The next week: her 400 million are worth 303.33 of the vault's 455, and a quarter of
    // that is 113.75. Bob stays, and a share of his is worth what it was.
    w.at(START + 2 * WEEK);
    let did = w.pass(later + 10_000);
    assert_eq!(
        (did.settled, did.paid, did.failed.len()),
        (1, 1, 0),
        "{did:?}"
    );
    let seen = read(&mut w.svm, &w.vaults).unwrap();
    let lock = &seen.vaults[0];
    assert_eq!(lock.vault.record.value, 455 * USDC);
    let burned = 600 * SHARES - lock.vault.shares;
    assert_eq!(
        burned,
        150 * SHARES,
        "a quarter of 455 pays for 150 million shares"
    );
    assert_eq!(w.tokens_of(&a), 550 * USDC + 113_750_000);
    assert_eq!(w.tokens_of(&b), 800 * USDC);
    assert_eq!(w.holding(&vault, &b).shares, 200 * SHARES);
    // she takes the rest of her mark away, and nothing waits any more
    w.request(
        &mut api,
        &alice,
        json!({"vault": 1, "kind": "withdraw", "shares": 0}),
    );
    assert_eq!(
        read(&mut w.svm, &w.vaults).unwrap().vaults[0]
            .vault
            .requests,
        0
    );
    assert_eq!(w.all_tokens(), every);
    clear(&w.stage.folder);
}

/// A basket is traded one market at a time, as far as each maker's curve fills within a
/// hundredth of the index: whole where the curve is flat, in part where its slope carries the
/// price past the limit, and not at all where its half spread is already past it. What is
/// not bought stays in the vault's cash, and the crank says why once and looks again in an
/// hour.
#[test]
fn a_basket_is_bought_as_far_as_each_curve_fills_within_a_hundredth_of_the_index() {
    let mut w = World::new("vaults-basket");
    // the burn at 50 with a slope of 0.3 a lot, and the tips at 150 with a half spread of 2
    w.list(BURN, 50 * PRICE_ONE, curve(50 * PRICE_ONE, 0, 300_000_000));
    w.list(
        TIPS,
        150 * PRICE_ONE,
        curve(150 * PRICE_ONE, 2_000_000_000, 0),
    );
    let basket = w.create(Made {
        number: 2,
        rule: Rule::BASKET,
        cap: 900 * USDC,
        count: 3,
        markets: [APY, BURN, TIPS],
        ..w.yield_lock(0)
    });
    let carol = w.visitor(1_000 * USDC, true);
    let every = w.all_tokens();
    let mut api = w.api();
    w.request(
        &mut api,
        &carol,
        json!({"vault": 2, "kind": "deposit", "amount": 900 * USDC}),
    );
    let did = w.pass(0);
    assert_eq!((did.settled, did.paid), (1, 1), "{did:?}");
    let seen = read(&mut w.svm, &w.vaults).unwrap();
    // the settlement set the targets: 300 in each, which is 3, 6 and 2 lots
    assert_eq!(
        (0..3)
            .map(|place| seen.vaults[0].target(place))
            .collect::<Vec<_>>(),
        [Some(3 * LOT_ONE), Some(6 * LOT_ONE), Some(2 * LOT_ONE)]
    );

    let did = w.pass(PICKED_MS);
    // the staking return's 3 lots in one step, and of the burn's 6 the most the curve fills
    // at an average inside 50.5, which is a little over 3: after it the house's own position
    // has carried its price past the limit, and nothing more of the burn fills
    assert_eq!(did.trades, 2, "{did:?}");
    assert_eq!(did.failed.len(), 2, "{did:?}");
    for (said, market) in did.failed.iter().zip(["market 1", "market 2"]) {
        assert!(
            said.contains(market)
                && said.contains("fills nothing of it within a hundredth of the index"),
            "{said}"
        );
    }
    let seen = read(&mut w.svm, &w.vaults).unwrap();
    let held = &seen.vaults[0];
    assert_eq!(held.address, basket);
    assert_eq!(held.legs[0].lots(), 3 * LOT_ONE);
    let burn = held.legs[1].lots();
    assert!(burn > LOT_ONE && burn < 6 * LOT_ONE, "{burn}");
    // every fill of the burn was inside the limit: its entry is no more than 50.5
    assert!(held.legs[1].held.unwrap().entry <= 50_500_000);
    assert_eq!(
        held.legs[2].lots(),
        0,
        "a half spread of 2 at 150 is past a hundredth"
    );
    // what was not bought is cash, and each position's margin is what it is worth
    assert_eq!(held.legs[0].held.unwrap().margin, 300 * USDC);
    assert!(held.cash >= 300 * USDC, "{}", held.cash);
    let value = held.value().unwrap();
    assert!(value <= 900 * USDC && value > 895 * USDC, "{value}");
    assert_eq!(w.all_tokens(), every);

    // the same is not said again on the next pass, nor traded: it is looked at in an hour
    let again = w.pass(PICKED_MS + 10_000);
    assert!(again.idle(), "{again:?}");
    let hour = w.pass(PICKED_MS + 10_000 + READ_AT_LEAST_MS);
    assert_eq!(hour.failed.len(), 2, "{hour:?}");
    assert_eq!(hour.trades, 0);

    // once the tips' curve is inside the limit, the next look buys what the cash still pays
    w.quote(TIPS, curve(150 * PRICE_ONE, 500_000_000, 0));
    let did = w.pass(PICKED_MS + 20_000 + 2 * READ_AT_LEAST_MS);
    assert!(did.trades >= 1, "{did:?}");
    let seen = read(&mut w.svm, &w.vaults).unwrap();
    let tips = seen.vaults[0].legs[2].lots();
    assert!(tips > LOT_ONE && tips <= 2 * LOT_ONE, "{tips}");
    // within a hundredth of a lot of what its means buy, the rest is left as dust
    let gap = seen.vaults[0].target(2).unwrap() - tips;
    assert!(gap.abs() < DUST, "{gap}");
    assert_eq!(w.all_tokens(), every);
    clear(&w.stage.folder);
}

/// What the API tells a page, and every transaction it prepares, read instruction by
/// instruction: a first deposit is the service's payment of the holding's rent and the
/// program's `AskDeposit` and nothing else, and a later deposit, a cancel and a withdrawal
/// are one instruction each. With each refusal, and the limits.
#[test]
fn the_api_prepares_only_what_was_asked_for_and_refuses_the_rest() {
    let mut w = World::new("vaults-api");
    let lock = w.create(w.yield_lock(2_000 * USDC));
    // the platform's registry names the market, as the publisher keeps it on a host
    std::fs::write(
        w.stage.folder.join("registry.json"),
        json!({"markets": {"SOL-APY-PERP": 3}, "tenors": {"7E": 7}}).to_string(),
    )
    .unwrap();
    let dana = w.visitor(1_000 * USDC, true);
    let d = dana.pubkey();
    let who = d.to_string();
    let mut api = w.api();
    w.svm.lasting_blockhash = true;

    // what a page is told before anything is asked for
    let seen = w.ask(&mut api, "GET", "vaults", Value::Null);
    assert_eq!(seen["status"], 200, "{seen}");
    assert_eq!(
        (
            &seen["network"],
            &seen["test_tokens"],
            &seen["prepared_secs"]
        ),
        (&json!("localnet"), &json!(true), &json!(PREPARED_SECS))
    );
    assert_eq!(seen["program"], w.vaults.id.to_string());
    assert_eq!(seen["relayer"], w.service.pubkey().to_string());
    assert_eq!(seen["perps"], w.stage.program.id.to_string());
    assert_eq!(seen["time"], START);
    let row = &seen["vaults"][0];
    assert_eq!(
        (&row["vault"], &row["number"], &row["rule"]),
        (&json!(lock.to_string()), &json!(1), &json!("yield-lock"))
    );
    assert_eq!(
        (&row["cap"], &row["min_deposit"], &row["period"]),
        (&json!(2_000 * USDC), &json!(10 * USDC), &json!(WEEK))
    );
    assert_eq!(
        (&row["shares"], &row["value_per_share"]),
        (&json!(0), &json!(1_000_000))
    );
    assert_eq!(
        (&row["due"], &row["last"], &row["value"]),
        (&json!(true), &Value::Null, &json!(0))
    );
    // a week's epoch runs from a Thursday at 00:00 UTC: the vault may settle since the last
    let next = row["next_settlement"].as_i64().unwrap();
    assert_eq!((next % WEEK, START - next), (0, 4 * 86_400));
    let market = &row["markets"][0];
    assert_eq!(
        (
            &market["market"],
            &market["tenor"],
            &market["number"],
            &market["days"]
        ),
        (&json!("SOL-APY-PERP"), &json!("7E"), &json!(3), &json!(7))
    );
    assert_eq!(
        (
            &market["index"],
            &market["point_value"],
            &market["lots"],
            &market["target"]
        ),
        (&json!(100 * PRICE_ONE), &json!(USDC), &json!(0), &json!(0))
    );

    // ── a first deposit: the rent of the holding, paid by the service, and the request
    let wanted = json!({"owner": who, "vault": 1, "kind": "deposit", "amount": 250 * USDC});
    let first = w.ask(&mut api, "POST", "prepare", wanted.clone());
    assert_eq!(first["status"], 200, "{first}");
    assert_eq!(
        (
            &first["kind"],
            &first["vault"],
            &first["amount"],
            &first["expires_in"]
        ),
        (
            &json!("deposit"),
            &json!(lock.to_string()),
            &json!(250 * USDC),
            &json!(PREPARED_SECS)
        )
    );
    let rent = w.svm.svm.minimum_balance_for_rent_exemption(Holding::LEN);
    assert_eq!(first["rent"], rent);
    let message = message_of(&first);
    assert_eq!((message.signers, message.readonly_signers), (2, 0));
    assert_eq!(
        (message.keys[0], message.keys[1]),
        (w.service.pubkey(), d),
        "the service pays"
    );
    assert_eq!(message.instructions.len(), 2);
    let (pays, asks) = (&message.instructions[0], &message.instructions[1]);
    assert_eq!(pays.program, SYSTEM_PROGRAM_ID);
    assert_eq!(
        pays.accounts,
        [w.service.pubkey(), d],
        "from the service to the depositor"
    );
    let mut transfer = 2u32.to_le_bytes().to_vec();
    transfer.extend(rent.to_le_bytes());
    assert_eq!(pays.data, transfer);
    assert_eq!(asks.program, w.vaults.id);
    assert_eq!(
        Step::parse(&asks.data).unwrap(),
        Step::AskDeposit { amount: 250 * USDC }
    );
    assert_eq!(
        asks.accounts,
        [
            d,
            lock,
            w.vaults.holding(&lock, &d),
            token_account(&d, &w.stage.mint, &TOKEN_PROGRAM_ID),
            w.vaults.waiting(&lock),
            TOKEN_PROGRAM_ID,
            SYSTEM_PROGRAM_ID,
        ]
    );
    // the same request prepared again is the same transaction, under the same name
    let again = w.ask(&mut api, "POST", "prepare", wanted.clone());
    assert_eq!(
        (&again["id"], &again["message"]),
        (&first["id"], &first["message"])
    );

    // a signature that is not the depositor's, or of another message, sends nothing
    let stranger = Keypair::new();
    let forged = w.sign_and_submit(&mut api, &stranger, &first);
    assert_eq!(
        (&forged["status"], &forged["error"]),
        (&json!(403), &json!("signature"))
    );
    assert!(w
        .svm
        .account(&w.vaults.holding(&lock, &d))
        .unwrap()
        .is_none());
    let unknown = w.ask(
        &mut api,
        "POST",
        "submit",
        json!({"id": "00", "signature": base64::engine::general_purpose::STANDARD.encode([0u8; 64])}),
    );
    assert_eq!(
        (&unknown["status"], &unknown["error"]),
        (&json!(410), &json!("gone"))
    );
    // signed by its depositor it lands, once
    let before = w
        .svm
        .account(&w.service.pubkey())
        .unwrap()
        .unwrap()
        .lamports;
    let sent = w.sign_and_submit(&mut api, &dana, &first);
    assert_eq!(sent["status"], 200, "{sent}");
    assert!(sent["signature"].is_string() && sent["slot"].is_u64());
    let spent = before
        - w.svm
            .account(&w.service.pubkey())
            .unwrap()
            .unwrap()
            .lamports;
    assert_eq!(
        spent,
        rent + 10_000,
        "the rent and the fee of two signatures"
    );
    assert!(
        w.svm.account(&d).unwrap().is_none(),
        "the depositor holds no lamports"
    );
    let twice = w.sign_and_submit(&mut api, &dana, &first);
    assert_eq!(
        (&twice["status"], &twice["error"]),
        (&json!(410), &json!("gone"))
    );
    assert_eq!(w.holding(&lock, &d).waiting, 250 * USDC);

    // what the page is told of it: one address's holdings, and every holder of the vault
    let mine = w.ask(
        &mut api,
        "GET",
        &format!("holdings?owner={who}"),
        Value::Null,
    );
    assert_eq!(mine["holdings"].as_array().unwrap().len(), 1);
    let held = &mine["holdings"][0];
    assert_eq!(
        (
            &held["number"],
            &held["shares"],
            &held["waiting"],
            &held["asked"],
            &held["due"]
        ),
        (
            &json!(1),
            &json!(0),
            &json!(250 * USDC),
            &json!(0),
            &json!(false)
        )
    );
    assert_eq!(held["worth"], Value::Null, "no share yet");
    let all = w.ask(&mut api, "GET", "holders?vault=1", Value::Null);
    assert_eq!(
        (&all["holdings"], &all["holders"][0]["owner"]),
        (&json!(1), &json!(who))
    );
    let nobody = Keypair::new().pubkey();
    let none = w.ask(
        &mut api,
        "GET",
        &format!("holdings?owner={nobody}"),
        Value::Null,
    );
    assert_eq!(none["holdings"], json!([]));

    // ── a second deposit is the one instruction: the holding is there
    let more = json!({"owner": who, "vault": 1, "kind": "deposit", "amount": 50 * USDC});
    let second = w.ask(&mut api, "POST", "prepare", more.clone());
    assert_eq!(
        (&second["status"], &second["rent"]),
        (&json!(200), &json!(0))
    );
    let message = message_of(&second);
    assert_eq!(message.instructions.len(), 1);
    assert_eq!(message.instructions[0].program, w.vaults.id);
    assert_eq!(
        Step::parse(&message.instructions[0].data).unwrap(),
        Step::AskDeposit { amount: 50 * USDC }
    );
    assert_eq!(message.instructions[0].accounts.len(), 7);

    // ── a cancel: the whole deposit that waits, back to the depositor's own tokens
    let cancel = w.ask(
        &mut api,
        "POST",
        "prepare",
        json!({"owner": who, "vault": 1, "kind": "cancel"}),
    );
    assert_eq!(
        (&cancel["status"], &cancel["amount"]),
        (&json!(200), &json!(250 * USDC))
    );
    let message = message_of(&cancel);
    // the depositor signs and writes nothing of their own: the service alone pays
    assert_eq!((message.signers, message.readonly_signers), (2, 1));
    assert_eq!(message.instructions.len(), 1);
    let step = &message.instructions[0];
    assert_eq!(step.program, w.vaults.id);
    assert_eq!(Step::parse(&step.data).unwrap(), Step::CancelDeposit);
    assert_eq!(
        step.accounts,
        [
            d,
            lock,
            w.vaults.holding(&lock, &d),
            w.vaults.authority(&lock),
            w.vaults.waiting(&lock),
            token_account(&d, &w.stage.mint, &TOKEN_PROGRAM_ID),
            TOKEN_PROGRAM_ID,
        ]
    );

    // ── a withdrawal: once the deposit is shares
    let early = w.ask(
        &mut api,
        "POST",
        "prepare",
        json!({"owner": who, "vault": 1, "kind": "withdraw", "shares": 1}),
    );
    assert_eq!(
        (&early["status"], &early["error"]),
        (&json!(400), &json!("shares"))
    );
    let did = w.pass(0);
    assert_eq!((did.settled, did.paid), (1, 1), "{did:?}");
    let seen = w.ask(&mut api, "GET", "vaults", Value::Null);
    let row = &seen["vaults"][0];
    assert_eq!(
        (
            &row["shares"],
            &row["value"],
            &row["cash"],
            &row["holders"],
            &row["due"]
        ),
        (
            &json!(250 * SHARES),
            &json!(250 * USDC),
            &json!(250 * USDC),
            &json!(1),
            &json!(false)
        )
    );
    assert_eq!(row["next_settlement"].as_i64().unwrap() - START, 3 * 86_400);
    assert_eq!(
        row["last"],
        json!({"value": 0, "shares": 0, "waiting": 250 * USDC, "take": 250 * USDC,
               "asked": 0, "burn": 0, "value_after": 250 * USDC})
    );
    assert_eq!(row["markets"][0]["target"], json!(-2_500));
    let mine = w.ask(
        &mut api,
        "GET",
        &format!("holdings?owner={who}"),
        Value::Null,
    );
    assert_eq!(
        (
            &mine["holdings"][0]["shares"],
            &mine["holdings"][0]["worth"]
        ),
        (&json!(250 * SHARES), &json!(250 * USDC))
    );
    let withdraw = w.ask(
        &mut api,
        "POST",
        "prepare",
        json!({"owner": who, "vault": 1, "kind": "withdraw", "shares": 100 * SHARES}),
    );
    assert_eq!(
        (&withdraw["status"], &withdraw["shares"]),
        (&json!(200), &json!(100 * SHARES))
    );
    let message = message_of(&withdraw);
    assert_eq!(message.instructions.len(), 1);
    let step = &message.instructions[0];
    assert_eq!(step.program, w.vaults.id);
    assert_eq!(
        Step::parse(&step.data).unwrap(),
        Step::AskWithdraw {
            shares: 100 * SHARES
        }
    );
    assert_eq!(step.accounts, [d, lock, w.vaults.holding(&lock, &d)]);
    assert_eq!(
        message.keys.len(),
        5,
        "the two signers, two accounts and the program"
    );

    // The four as a depositor's page is given them, kept for the page's own tests
    // (`site/test/zkpi-strategies.test.mjs`). Run with `WRITE_FIXTURES=1` to write them
    // again. Every key is this test's, made here and gone with it.
    let kept = json!({
        "program": seen["program"], "relayer": seen["relayer"],
        "owner": who, "vault": lock.to_string(), "number": 1,
        "deposit": {"request": wanted, "prepared": first},
        "second": {"request": more, "prepared": second},
        "cancel": {"request": {"owner": who, "vault": 1, "kind": "cancel"}, "prepared": cancel},
        "withdraw": {"request": {"owner": who, "vault": 1, "kind": "withdraw",
                                 "shares": 100 * SHARES}, "prepared": withdraw},
    });
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../site/test/fixtures/zkpi-vault-requests.json"
    );
    if std::env::var_os("WRITE_FIXTURES").is_some() {
        std::fs::write(path, serde_json::to_string_pretty(&kept).unwrap() + "\n").unwrap();
    }
    // the kept ones are of these requests: the same figures, under the same names
    let on_file: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let names =
        |value: &Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(names(&on_file), names(&kept));
    for kind in ["deposit", "second", "cancel", "withdraw"] {
        assert_eq!(
            on_file[kind]["request"]["kind"],
            kept[kind]["request"]["kind"]
        );
        assert_eq!(
            names(&on_file[kind]["prepared"]),
            names(&kept[kind]["prepared"]),
            "{kind}"
        );
        for name in ["kind", "number", "amount", "shares", "expires_in"] {
            assert_eq!(
                on_file[kind]["prepared"][name], kept[kind]["prepared"][name],
                "{kind} {name}"
            );
        }
        let (theirs, ours) = (
            message_of(&on_file[kind]["prepared"]),
            message_of(&kept[kind]["prepared"]),
        );
        assert_eq!(
            (theirs.signers, theirs.readonly_signers, theirs.keys.len()),
            (ours.signers, ours.readonly_signers, ours.keys.len()),
            "{kind}"
        );
        let shape = |read: &Read| -> Vec<(usize, Vec<u8>)> {
            read.instructions
                .iter()
                .map(|step| (step.accounts.len(), step.data.clone()))
                .collect()
        };
        // the rent a first holding costs is the cluster's own, and the same on both
        assert_eq!(shape(&theirs), shape(&ours), "{kind}");
    }

    // ── what is refused before anything is prepared
    let ask = |w: &mut World, api: &mut Api, body: Value| w.ask(api, "POST", "prepare", body);
    for (body, status, code) in [
        (
            json!({"owner": who, "vault": 9, "kind": "deposit", "amount": USDC}),
            404,
            "vault",
        ),
        (
            json!({"owner": who, "vault": 1, "kind": "stake", "amount": USDC}),
            400,
            "kind",
        ),
        (
            json!({"owner": who, "vault": 1, "kind": "deposit", "amount": 0}),
            400,
            "amount",
        ),
        (
            json!({"owner": who, "vault": 1, "kind": "deposit", "amount": "1"}),
            400,
            "number",
        ),
        (
            json!({"owner": who, "vault": 1, "kind": "deposit"}),
            400,
            "missing",
        ),
        (
            json!({"owner": "me", "vault": 1, "kind": "deposit", "amount": USDC}),
            400,
            "address",
        ),
        (
            json!({"owner": w.service.pubkey().to_string(), "vault": 1, "kind": "deposit",
                "amount": 50 * USDC}),
            400,
            "owner",
        ),
        (
            json!({"owner": who, "vault": 1, "kind": "deposit", "amount": 5_000 * USDC}),
            409,
            "balance",
        ),
        (
            json!({"owner": who, "vault": 1, "kind": "cancel"}),
            409,
            "nothing_waiting",
        ),
        (
            json!({"owner": who, "vault": 1, "kind": "withdraw", "shares": 250 * SHARES + 1}),
            400,
            "shares",
        ),
        (
            json!({"owner": who, "vault": 1, "kind": "withdraw", "shares": -1}),
            400,
            "shares",
        ),
        (
            json!({"owner": nobody.to_string(), "vault": 1, "kind": "deposit", "amount": 50 * USDC}),
            409,
            "no_tokens",
        ),
        (
            json!({"owner": nobody.to_string(), "vault": 1, "kind": "withdraw", "shares": 0}),
            400,
            "shares",
        ),
    ] {
        let refused = ask(&mut w, &mut api, body.clone());
        assert_eq!(
            (&refused["status"], &refused["error"]),
            (&json!(status), &json!(code)),
            "{body}"
        );
        assert!(refused["message"]
            .as_str()
            .is_some_and(|said| said.ends_with('.')));
    }
    // a first deposit below the least the vault takes, and one that tops a waiting one up
    let poor = w.visitor(1_000 * USDC, false);
    let small = json!({"owner": poor.pubkey().to_string(), "vault": 1, "kind": "deposit",
                       "amount": 9 * USDC});
    assert_eq!(ask(&mut w, &mut api, small)["error"], "small");
    // a request the last settlement has dealt and the keeper has not paid waits for the keeper
    w.request(
        &mut api,
        &dana,
        json!({"vault": 1, "kind": "withdraw", "shares": 100 * SHARES}),
    );
    w.at(START + WEEK);
    let keeper = w.stage.keeper.insecure_clone();
    let settle = w
        .vaults
        .settle(&lock, &read(&mut w.svm, &w.vaults).unwrap().vaults[0].vault);
    w.send(&[settle], &keeper);
    let dealt = ask(
        &mut w,
        &mut api,
        json!({"owner": who, "vault": 1, "kind": "deposit", "amount": 50 * USDC}),
    );
    assert_eq!(
        (&dealt["status"], &dealt["error"]),
        (&json!(409), &json!("unsettled"))
    );
    let mine = w.ask(
        &mut api,
        "GET",
        &format!("holdings?owner={who}"),
        Value::Null,
    );
    assert_eq!(mine["holdings"][0]["due"], true);
    let seen = w.ask(&mut api, "GET", "vaults", Value::Null);
    assert_eq!(
        (
            &seen["vaults"][0]["unsettled"],
            &seen["vaults"][0]["owed_out"]
        ),
        (&json!(1), &json!(62_500_000))
    );

    // ── the limits: so many prepared in a minute, and so many first holdings in an hour
    let mut tight = w.api();
    let limited = |w: &World, requests: usize, holdings: usize| {
        let mut settings = ApiSettings::new("localnet");
        settings.hold_secs = 0;
        settings.requests_per_minute = requests;
        settings.holdings_per_hour = holdings;
        Api::new(w.vaults, w.service.insecure_clone(), settings)
    };
    let fresh = json!({"owner": poor.pubkey().to_string(), "vault": 1, "kind": "deposit",
                       "amount": 20 * USDC});
    assert_eq!(ask(&mut w, &mut tight, fresh.clone())["status"], 200);
    let mut two = limited(&w, 2, 60);
    assert_eq!(ask(&mut w, &mut two, fresh.clone())["status"], 200);
    assert_eq!(ask(&mut w, &mut two, fresh.clone())["status"], 200);
    let third = ask(&mut w, &mut two, fresh.clone());
    assert_eq!(
        (&third["status"], &third["error"]),
        (&json!(429), &json!("busy"))
    );
    // a minute on there is room again
    w.at(START + WEEK + 61);
    assert_eq!(ask(&mut w, &mut two, fresh.clone())["status"], 200);
    // one first holding an hour: the first is opened, and the next depositor waits
    let mut one = limited(&w, 60, 1);
    w.request(
        &mut one,
        &poor,
        json!({"vault": 1, "kind": "deposit", "amount": 20 * USDC}),
    );
    let other = w.visitor(100 * USDC, true);
    let next = json!({"owner": other.pubkey().to_string(), "vault": 1, "kind": "deposit",
                      "amount": 20 * USDC});
    let waits = ask(&mut w, &mut one, next.clone());
    assert_eq!(
        (&waits["status"], &waits["error"]),
        (&json!(429), &json!("busy"))
    );
    w.at(START + WEEK + 3_700);
    assert_eq!(ask(&mut w, &mut one, next)["status"], 200);

    // a prepared transaction is kept a minute and no longer
    let late = ask(
        &mut w,
        &mut tight,
        json!({"owner": other.pubkey().to_string(), "vault": 1,
                                           "kind": "deposit", "amount": 20 * USDC}),
    );
    assert_eq!(late["status"], 200, "{late}");
    w.at(START + WEEK + 3_700 + PREPARED_SECS as i64);
    let gone = w.sign_and_submit(&mut tight, &other, &late);
    assert_eq!(
        (&gone["status"], &gone["error"]),
        (&json!(410), &json!("gone"))
    );

    // and nothing else is at this address
    for (method, name, status) in [
        ("GET", "prepare", 405),
        ("POST", "vaults", 405),
        ("GET", "stakes", 404),
    ] {
        assert_eq!(
            w.ask(&mut api, method, name, Value::Null)["status"],
            status,
            "{name}"
        );
    }
    assert_eq!(w.ask(&mut api, "GET", "health", Value::Null)["ok"], true);
    assert_eq!(
        w.ask(&mut api, "GET", "holders?vault=7", Value::Null)["status"],
        404
    );
    assert_eq!(
        w.ask(&mut api, "GET", "holdings?owner=x", Value::Null)["error"],
        "address"
    );
    clear(&w.stage.folder);
}

/// What the pages are answered from: one look at the chain for as long as the service holds
/// it, then one small request, and the whole reading only once a transaction has named the
/// program.
#[test]
fn the_api_answers_many_pages_from_one_reading_of_the_chain() {
    let mut w = World::new("vaults-api-reads");
    w.create(w.yield_lock(2_000 * USDC));
    let mut settings = ApiSettings::new("localnet");
    settings.hold_secs = 20;
    let mut api = Api::new(w.vaults, w.service.insecure_clone(), settings);
    let request = |path: &str| Request {
        method: "GET".into(),
        path: format!("/vaults/api/{path}"),
        query: [("owner".to_string(), Keypair::new().pubkey().to_string())].into(),
        body: Vec::new(),
    };
    let now = START as u64;
    let mut counting = Counting::new(&mut w.svm);
    assert_eq!(
        api.handle(&mut counting, now, &request("vaults")).status,
        200
    );
    // the newest transaction, everything the program owns, and what its vaults name
    assert_eq!(counting.take(), ["newest", "owned", "accounts"]);
    for name in ["vaults", "holdings", "vaults"] {
        assert_eq!(
            api.handle(&mut counting, now + 19, &request(name)).status,
            200
        );
    }
    assert!(counting.take().is_empty(), "held for twenty seconds");
    assert_eq!(
        api.handle(&mut counting, now + 20, &request("vaults"))
            .status,
        200
    );
    assert_eq!(
        counting.take(),
        ["newest"],
        "nothing has named the program since"
    );
    // after five minutes it is read again whatever the chain says: an index may have moved
    assert_eq!(
        api.handle(&mut counting, now + 320, &request("vaults"))
            .status,
        200
    );
    assert_eq!(counting.take(), ["newest", "owned", "accounts"]);
    clear(&w.stage.folder);
}

/// A vault's settlement waits while a market's terms are older than the vault takes, and an
/// owner who has closed their token account is paid into one the keeper makes for them, so
/// that no later settlement waits on them.
#[test]
fn a_settlement_waits_for_fresh_terms_and_no_owner_stalls_the_next_one() {
    let mut w = World::new("vaults-stale");
    let mut made = w.yield_lock(2_000 * USDC);
    made.max_age_slots = 40;
    let vault = w.create(made);
    let erin = w.visitor(100 * USDC, false);
    let e = erin.pubkey();
    let mut api = w.api();
    w.request(
        &mut api,
        &erin,
        json!({"vault": 1, "kind": "deposit", "amount": 100 * USDC}),
    );

    // Erin empties her token account and closes it: she has none to be paid into
    let account = w.made.pop().unwrap();
    let rest = balance(&mut w.svm, &account);
    assert_eq!(rest, 0, "all of it waits in the vault");
    w.svm.airdrop(&e, SOL).unwrap();
    let close = Instruction {
        program_id: TOKEN_PROGRAM_ID,
        accounts: vec![
            AccountMeta::new(account, false),
            AccountMeta::new(e, false),
            AccountMeta::new_readonly(e, true),
        ],
        data: vec![9],
    };
    w.send(&[close], &erin);
    assert!(w.svm.account(&account).unwrap().is_none());

    // the terms were published more than forty slots ago: the crank says so and sends nothing
    let slot = w.svm.slot().unwrap();
    w.svm.svm.warp_to_slot(slot + 60);
    let waits = w.pass(0);
    assert_eq!((waits.settled, waits.failed.len()), (0, 1), "{waits:?}");
    assert!(
        waits.failed[0].contains("vault 1: the settlement waits")
            && waits.failed[0].contains("slots old"),
        "{}",
        waits.failed[0]
    );
    // it is not said again until it is tried again, five minutes on
    assert!(w.pass(10_000).idle());
    // published again, the terms are fresh: the vault settles, and Erin is paid into the
    // token account the keeper made for her
    w.set_index(APY, 100 * PRICE_ONE);
    let did = w.pass(400_000);
    assert_eq!(
        (did.settled, did.paid, did.failed.len()),
        (1, 1, 0),
        "{did:?}"
    );
    assert_eq!(w.holding(&vault, &e).shares, 100 * SHARES);
    let hers = token_account(&e, &w.stage.mint, &TOKEN_PROGRAM_ID);
    assert_eq!(
        balance(&mut w.svm, &hers),
        0,
        "her shares took the whole deposit"
    );
    assert_eq!(
        read(&mut w.svm, &w.vaults).unwrap().vaults[0]
            .vault
            .unsettled,
        0
    );
    clear(&w.stage.folder);
}

/// The zKPI price file of epoch 1098, with the house's quoting settings of the cards.
const PRICES: &[u8] = include_bytes!("../../../tests/fixtures/zkpi/fair_values.json");

/// A perp of the zKPI price file as the house quotes it with nothing on its book: its index,
/// what a lot pays a unit, and its curve from the cards' quoting settings.
fn quoted_perp(market: &str) -> (i64, i64, whether_program_core::Market) {
    use whether_perps_services::numbers::{Numbers, Prices};
    let prices = Prices::parse(PRICES).unwrap();
    let raw: Value = serde_json::from_slice(PRICES).unwrap();
    let numbers = Numbers::from_json(&json!({
        "move_value": 10,
        "margins": {"default": [20, 5]},
        "penalty": 0.5, "min_close_share": 0.2, "min_left": 0.1,
        "mark_max_move": 20, "fee_of_notional": 0.0008,
        "skew_scale": 100, "skew_cap": 0,
        "bound_max_inventory": 1000, "bound_slot_cap": 500,
    }))
    .unwrap();
    let row = prices
        .rows
        .iter()
        .find(|row| row.key.market == market)
        .unwrap();
    let daily_move = raw["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["market"] == market)
        .unwrap()["daily_move"]
        .as_f64()
        .unwrap();
    let (half_spread, slope) = maker_pricing::curve(daily_move, &prices.quoting).unwrap();
    let settings = whether_perps_services::link::maker_settings(&prices.quoting).unwrap();
    let curve = whether_program_core::Market {
        settings: whether_program_core::Settings {
            convex_inventory: settings.convex_inventory,
            slot_cap: settings.slot_cap,
            surge: settings.surge,
            max_inventory: settings.max_inventory,
            floor: row.floor,
            cap: row.cap,
        },
        fair: row.fair,
        half_spread,
        slope,
        sequence: 1,
        updated_slot: 1,
        release_slot: 0,
        release_window_slots: 0,
        stale_after_slots: 0,
        inventory: 0,
        slot: 0,
        slot_flow: 0,
        slot_exposure: 0,
        open_long: 0,
        open_short: 0,
        paused: false,
    };
    (row.fair, numbers.point_value(row).unwrap(), curve)
}

/// The caps of the first slate's two vaults, as the runbook has them, on the indices and the
/// house's quoting settings of epoch 1098: what each cap buys, that it is inside the 20 lots
/// the house takes in a market, and how much of it the house's curve fills within a
/// hundredth of the index. `docs/zkpi_services.md`, section 10, says these figures.
#[test]
fn the_first_slates_caps_fit_the_houses_bound_and_the_curve_fills_this_much_of_each() {
    use whether_perps_services::vaults::largest_fill;
    use whether_program_core::vault::{limit, lots_at_1x, notional};
    use whether_program_core::Side;
    let bound = 20 * LOT_ONE;

    // ── the Validator Yield Lock, with a cap of 10,000
    let (index, point_value, curve) = quoted_perp("SOL-APY-PERP");
    assert_eq!(curve.settings.max_inventory, bound);
    assert_eq!(index, 5_044_975);
    // a lot is worth 1,000.01 at today's index, so the cap buys just under ten lots
    assert_eq!(
        notional(LOT_ONE, index, point_value).unwrap(),
        1_000_014_868
    );
    let short = lots_at_1x(10_000 * USDC, index, point_value).unwrap();
    assert_eq!(short, 9_999);
    assert!(short <= bound / 2, "half of what the house takes");
    // At the collar's floor of 4.1 the short has made 18.7% and a lot is worth less: a vault
    // at its cap would then hold 14.6 lots, still inside the bound.
    let floor = curve.settings.floor.unwrap();
    assert_eq!(floor, 4_100_000);
    let gained = 10_000 * USDC + notional(short, index - floor, point_value).unwrap();
    let at_floor = lots_at_1x(gained, floor, point_value).unwrap();
    assert_eq!((gained / USDC, at_floor), (11_872, 14_609));
    assert!(at_floor <= bound);
    // the house's curve fills all of it within a hundredth of the index: eight lots in one
    // slot, which is the most it takes in a slot, and the rest in the next
    let sells = limit(index, false);
    let first = largest_fill(&curve, 5, Side::Sell, short, sells, 0, false);
    assert_eq!(first, 8 * LOT_ONE);
    let mut after = curve;
    let order = |lots: i64, position: i64| whether_program_core::Order {
        side: Side::Sell,
        lots,
        limit_price: Some(sells),
        expected_sequence: None,
        position,
    };
    let filled = after.trade(5, &order(first, 0)).unwrap();
    assert!(filled.price >= sells && filled.price < index);
    assert_eq!(
        largest_fill(&after, 6, Side::Sell, short - first, sells, -first, false),
        short - first
    );

    // ── the basket on the three live perps, with a cap of 3,000: a third in each
    let mut bought = Vec::new();
    for market in ["SOL-REV-PERP", "JITO-MEV-PERP", "SOL-APY-PERP"] {
        let (index, point_value, curve) = quoted_perp(market);
        let target = lots_at_1x(1_000 * USDC, index, point_value).unwrap();
        assert!(target <= bound, "{market}");
        let buys = limit(index, true);
        let first = largest_fill(&curve, 5, Side::Buy, target, buys, 0, false);
        // once the house is short what the vault bought, its price for more is past the limit
        let mut after = curve;
        let buy = whether_program_core::Order {
            side: Side::Buy,
            lots: first,
            limit_price: Some(buys),
            expected_sequence: None,
            position: 0,
        };
        after.trade(5, &buy).unwrap();
        let more = largest_fill(&after, 6, Side::Buy, target - first, buys, first, false);
        let worth = notional(first + more, index, point_value).unwrap() / USDC;
        bought.push((market, target, first, more, worth));
    }
    // The house's half spread is a quarter of a daily move: 0.03% of the staking return's
    // index, 0.64% of the burn's and 0.96% of the tips'. So the staking return's part is
    // bought whole, 1.564 of the burn's 2.579 lots, and 0.128 of the tips' 3.848, and of the
    // 3,000 about 1,638 is in positions and the rest stays cash.
    assert_eq!(
        bought,
        [
            ("SOL-REV-PERP", 2_579, 1_564, 0, 606),
            ("JITO-MEV-PERP", 3_848, 128, 0, 33),
            ("SOL-APY-PERP", 999, 999, 0, 999),
        ]
    );
}
