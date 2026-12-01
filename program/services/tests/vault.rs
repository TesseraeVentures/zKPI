//! The house's vault through the services, against the program's SBF build on an SVM in this
//! process: the platform's bounds and the house's vault set up as `perps-setup` sends them, a
//! visitor who deposits and withdraws through the relayer with a key of their own, the keeper
//! claiming a request once its wait is over, and the share's value moved by other people's
//! trades. Build the program first (`./build-sbf.sh`). Nothing here touches a cluster.

mod common;

use base64::Engine;
use common::*;
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::state::{Pending, MAKER_TIER};
use whether_perps_services::chain::Chain;
use whether_perps_services::client::Snapshot;
use whether_perps_services::keeper;
use whether_perps_services::numbers::USDC;
use whether_perps_services::relayer::{Refusal, Relayer, Settings};
use whether_perps_services::vault::{self, count_instructions};
use whether_program_core::{Side, LOT_ONE};

const GIFT: i64 = 1_000 * USDC;
const START: i64 = 1_800_000_000;

fn settings(stage: &Stage) -> Settings {
    Settings {
        faucet_tokens: GIFT,
        // every request reads the chain again: a test sees what it has just done
        fresh_secs: 0,
        // the tests' chain takes transactions as fast as they come
        send_gap_ms: 0,
        ..Settings::new("localnet", stage.house.pubkey(), stage.paths().registry)
    }
}

/// The cluster's clock set to `now`, in seconds since 1970, and its slot moved on.
fn at(svm: &mut Svm, now: i64) {
    let mut clock = svm.svm.get_sysvar::<solana_clock::Clock>();
    clock.unix_timestamp = now;
    clock.slot += 1;
    svm.svm.set_sysvar(&clock);
}

fn code(answer: Result<Value, Refusal>) -> &'static str {
    answer.expect_err("a refusal").code
}

fn sign_and_send(
    relayer: &mut Relayer,
    svm: &mut Svm,
    now: u64,
    visitor: &Keypair,
    prepared: &Value,
) -> Value {
    let message = base64::engine::general_purpose::STANDARD
        .decode(prepared["message"].as_str().unwrap())
        .unwrap();
    let signature = visitor.sign_message(&message);
    let sent = relayer
        .submit(
            svm,
            now,
            &json!({"id": prepared["id"], "signature":
                base64::engine::general_purpose::STANDARD.encode(signature.as_ref())}),
        )
        .unwrap();
    relayer
        .landed(svm, sent["signature"].as_str().unwrap())
        .unwrap()
}

/// The house with thirty markets quoted, a trader long two lots in one of them, and its vault
/// opened, counted and open to deposits with the example's tiers and a wait of ten minutes.
fn vaulted(name: &str) -> (Stage, Svm, Keypair) {
    let mut stage = Stage::new(name);
    let mut svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
    stage.set(&mut svm, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut svm);
    at(&mut svm, START);
    let relayer = Keypair::new();
    stock(&stage, &mut svm, &relayer.pubkey(), 10 * GIFT);
    let p = stage.program;
    let (house, trader) = (stage.house.insecure_clone(), stage.trader.insecure_clone());
    let week = registry(&stage.paths())
        .id(&maker_state::Key::new("dallas_tavg", "1W"))
        .unwrap();
    let tokens = stage.tokens_of(&trader);
    let mint_program = whether_perps_collateral::token::TOKEN_PROGRAM_ID;
    let traded = p.trade(
        &trader.pubkey(),
        &tokens,
        &house.pubkey(),
        week,
        &mint_program,
        Side::Buy,
        2 * LOT_ONE,
        None,
        None,
    );
    svm.send(&[traded], &trader, &[]).unwrap().ok().unwrap();

    // the example's settings, with a wait of ten minutes for the test
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/vault.example.json"))
        .unwrap()
        .replace("\"min_wait_secs\": 3600", "\"min_wait_secs\": 600")
        .replace("\"wait_secs\": 3600", "\"wait_secs\": 600");
    let settings = vault::Settings::parse(&text).unwrap();
    let b = settings.bounds;
    let platform = stage.platform.insecure_clone();
    let bounds = p.set_vault_bounds(
        &platform.pubkey(),
        b.min_wait,
        b.max_share,
        b.max_lockup,
        b.list_required,
    );
    svm.send(&[bounds], &platform, &[]).unwrap().ok().unwrap();
    let opened = p.open_vault(&house.pubkey(), &stage.mint, &mint_program);
    svm.send(&[opened], &house, &[]).unwrap().ok().unwrap();
    // the house's thirty markets, counted in as few transactions as hold them
    let due = Snapshot::whole(&mut svm, &p)
        .unwrap()
        .counts_due(&p, &house.pubkey())
        .unwrap();
    assert_eq!(due.len(), 30);
    assert_eq!(due.iter().filter(|(_, held)| !held.is_empty()).count(), 1);
    let counts = count_instructions(&p, &house.pubkey(), &due, false).unwrap();
    assert!(
        counts.len() < due.len(),
        "{} transactions for {} markets",
        counts.len(),
        due.len()
    );
    for count in counts {
        svm.send(&[count], &house, &[]).unwrap().ok().unwrap();
    }
    let v = settings.vault;
    let tiers = p.set_tiers(&house.pubkey(), true, v.listed, v.wait, &v.tiers);
    svm.send(&[tiers], &house, &[]).unwrap().ok().unwrap();
    (stage, svm, relayer)
}

#[test]
fn a_visitor_deposits_and_withdraws_through_the_relayer_and_the_keeper_claims() {
    let (stage, mut svm, key) = vaulted("vault-relayer");
    let p = stage.program;
    let house = stage.house.pubkey();
    let mut relayer = Relayer::new(p, &key, settings(&stage));
    let visitor = Keypair::new();
    let who = visitor.pubkey();
    let mut now = START as u64;

    // the vault as the page reads it: the house's pool as its shares, the genesis tier
    let info = relayer.vault_info(&mut svm, now).unwrap();
    assert_eq!(info["open"], true);
    assert_eq!(info["counted"], 30);
    assert_eq!(info["tiers"][0]["cap"], 25_000_000 * USDC);
    assert_eq!(info["tiers"][0]["share"], 850);
    assert_eq!(info["tiers"][0]["lockup_secs"], 182 * 86_400);
    let own = Snapshot::whole(&mut svm, &p).unwrap();
    let house_receipt = own.receipts.iter().find(|r| r.tier == MAKER_TIER).unwrap();
    assert_eq!(info["total_shares"], house_receipt.shares);
    assert_eq!(info["record"].as_array().unwrap().len(), 1);

    // no tokens yet
    let deposit =
        json!({"depositor": who.to_string(), "kind": "deposit", "tier": 0, "amount": 500 * USDC});
    assert_eq!(
        code(relayer.vault_prepare(&mut svm, now, &deposit)),
        "no_tokens"
    );
    let gift = relayer.faucet(&mut svm, now, &who).unwrap();
    relayer
        .landed(&mut svm, gift["signature"].as_str().unwrap())
        .unwrap();
    // the maker's own tier is not a visitor's, and no tier beyond the vault's
    let own_tier =
        json!({"depositor": who.to_string(), "kind": "deposit", "tier": MAKER_TIER, "amount": 1});
    assert_eq!(
        code(relayer.vault_prepare(&mut svm, now, &own_tier)),
        "tier"
    );
    let prepared = relayer.vault_prepare(&mut svm, now, &deposit).unwrap();
    assert_eq!(prepared["preview"]["kind"], "deposit");
    let landed = sign_and_send(&mut relayer, &mut svm, now, &visitor, &prepared);
    assert_eq!(landed["ok"], true, "{landed}");

    // it waits: the relayer will not claim it early, and the receipt says when it can be
    let receipts = relayer.vault_receipts(&mut svm, now, &who).unwrap();
    assert_eq!(receipts["receipts"][0]["pending"]["kind"], "deposit");
    assert_eq!(receipts["balance"], GIFT - 500 * USDC);
    let claim = json!({"depositor": who.to_string(), "tier": 0});
    assert_eq!(
        code(relayer.vault_claim(&mut svm, now, &claim)),
        "not_ready"
    );

    // the keeper claims it once the wait is over, at the value then
    now += 600;
    at(&mut svm, now as i64);
    let keeper_tokens = stage.tokens_of(&stage.keeper);
    let mut watch = keeper::Watch::default();
    let did = keeper::pass(&mut svm, &p, &stage.keeper, &keeper_tokens, &mut watch, 0).unwrap();
    assert_eq!(did.claims, 1, "{did:?}");
    let receipts = relayer.vault_receipts(&mut svm, now, &who).unwrap();
    let held = &receipts["receipts"][0];
    assert!(held["pending"].is_null());
    let shares = held["shares"].as_i64().unwrap();
    assert!(shares > 0);
    assert_eq!(held["cost"], 500 * USDC);
    assert_eq!(held["locked"], true);
    assert_eq!(held["unlock"], now as i64 + 182 * 86_400);

    // locked: the relayer refuses to prepare it, as the program would
    let withdraw =
        json!({"depositor": who.to_string(), "kind": "withdraw", "tier": 0, "shares": shares});
    assert_eq!(
        code(relayer.vault_prepare(&mut svm, now, &withdraw)),
        "locked"
    );

    // the trader closes at a loss to the house's curve's spread: the share's value moves
    let before = relayer.vault_info(&mut svm, now).unwrap()["per_share"]
        .as_i64()
        .unwrap();
    let trader = stage.trader.insecure_clone();
    let week = registry(&stage.paths())
        .id(&maker_state::Key::new("dallas_tavg", "1W"))
        .unwrap();
    let close = p.trade(
        &trader.pubkey(),
        &stage.tokens_of(&trader),
        &house,
        week,
        &whether_perps_collateral::token::TOKEN_PROGRAM_ID,
        Side::Sell,
        2 * LOT_ONE,
        None,
        None,
    );
    svm.send(&[close], &trader, &[]).unwrap().ok().unwrap();
    let after = relayer.vault_info(&mut svm, now + 700).unwrap();
    assert!(
        after["per_share"].as_i64().unwrap() > before,
        "{before} to {}",
        after["per_share"]
    );
    // read at the start, after the claim, and now: ten minutes apart at least
    assert_eq!(after["record"].as_array().unwrap().len(), 3);

    // after the lockup: a withdrawal, claimed by the visitor through the relayer
    now += 182 * 86_400;
    at(&mut svm, now as i64);
    let prepared = relayer.vault_prepare(&mut svm, now, &withdraw).unwrap();
    let paid = prepared["preview"]["now"]["to_depositor"].as_i64().unwrap();
    let landed = sign_and_send(&mut relayer, &mut svm, now, &visitor, &prepared);
    assert_eq!(landed["ok"], true, "{landed}");
    now += 600;
    at(&mut svm, now as i64);
    let tokens_before = relayer.vault_receipts(&mut svm, now, &who).unwrap()["balance"]
        .as_i64()
        .unwrap();
    let treasury_before = balance(&mut svm, &p.treasury());
    let sent = relayer.vault_claim(&mut svm, now, &claim).unwrap();
    let landed = relayer
        .landed(&mut svm, sent["signature"].as_str().unwrap())
        .unwrap();
    assert_eq!(landed["ok"], true, "{landed}");
    let receipts = relayer.vault_receipts(&mut svm, now, &who).unwrap();
    let received = receipts["balance"].as_i64().unwrap() - tokens_before;
    assert_eq!(received, paid);
    assert!(
        received > 500 * USDC,
        "the house's spread is a gain: {received}"
    );
    let to_treasury = balance(&mut svm, &p.treasury()) - treasury_before;
    let gain = received + to_treasury - 500 * USDC;
    assert_eq!(to_treasury, (gain * 150 + 999) / 1_000);
    assert_eq!(receipts["receipts"][0]["shares"], 0);
    let snapshot = Snapshot::whole(&mut svm, &p).unwrap();
    assert!(snapshot
        .receipts
        .iter()
        .all(|receipt| receipt.pending == Pending::Nothing));
}

#[test]
fn a_keeper_on_an_unchanged_chain_reads_again_when_a_request_comes_due() {
    let (stage, mut svm, key) = vaulted("vault-keeper");
    let p = stage.program;
    let mut relayer = Relayer::new(p, &key, settings(&stage));
    let visitor = Keypair::new();
    let who = visitor.pubkey();
    let now = START as u64;
    let gift = relayer.faucet(&mut svm, now, &who).unwrap();
    relayer
        .landed(&mut svm, gift["signature"].as_str().unwrap())
        .unwrap();
    let deposit =
        json!({"depositor": who.to_string(), "kind": "deposit", "tier": 0, "amount": 100 * USDC});
    let prepared = relayer.vault_prepare(&mut svm, now, &deposit).unwrap();
    sign_and_send(&mut relayer, &mut svm, now, &visitor, &prepared);

    let tokens = stage.tokens_of(&stage.keeper);
    let mut watch = keeper::Watch::default();
    // a pass before the wait is over claims nothing and settles, to read again when it is due
    let did = keeper::pass(&mut svm, &p, &stage.keeper, &tokens, &mut watch, 0).unwrap();
    assert_eq!(did.claims, 0);
    assert!(watch.settled());
    let quiet = keeper::pass(&mut svm, &p, &stage.keeper, &tokens, &mut watch, 1_000).unwrap();
    assert!(!quiet.read, "nothing has changed and nothing is due yet");
    at(&mut svm, START + 600);
    let due = keeper::pass(&mut svm, &p, &stage.keeper, &tokens, &mut watch, 601_000).unwrap();
    assert!(due.read);
    assert_eq!(due.claims, 1);
}
