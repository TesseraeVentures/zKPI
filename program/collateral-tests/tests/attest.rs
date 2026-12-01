//! The zk-TEE's attested quoting keys on the SVM (docs/zk_tee.md): the platform's settings, a
//! desk's key registered with a real epoch proof, the bounds and the expiry it is held to, and
//! every way a proof is refused. The proofs are tests/fixtures/attest.json's, made against the
//! circuit's insecure test keys, so this loads the program built with that key
//! (target/deploy/test), never the one that is deployed.

mod attest_keys;
mod common;

use common::*;
use serde_json::Value;
use solana_address::Address;
use solana_instruction::AccountMeta;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::processor::SYSTEM_PROGRAM_ID;
use whether_perps_collateral::PerpsError;
use whether_perps_collateral_tests::{program, program_with_test_key};
use whether_program_core::{Entry, CURVE_ONE, PRICE_ONE};

const EXPIRES: [u64; 2] = [1_000_000, 1_500_000];

struct Fixture {
    desk: Keypair,
    quoter: Keypair,
    json: Value,
}

fn fixture() -> Fixture {
    let json: Value = serde_json::from_str(include_str!("fixtures/attest.json")).unwrap();
    let desk = Keypair::new_from_array(attest_keys::DESK_SECRET);
    let quoter = Keypair::new_from_array(attest_keys::QUOTER_SECRET);
    assert_eq!(json["desk"], desk.pubkey().to_string());
    assert_eq!(json["quoter"], quoter.pubkey().to_string());
    Fixture { desk, quoter, json }
}

fn hex(text: &Value) -> Vec<u8> {
    let text = text.as_str().unwrap();
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn numbers(value: &Value) -> Vec<u64> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect()
}

fn attest_address(w: &World) -> Address {
    Address::find_program_address(&[b"attest"], &w.program_id).0
}

fn quoter_address(w: &World, maker: &Address) -> Address {
    Address::find_program_address(&[b"quoter", maker.as_ref()], &w.program_id).0
}

fn set_attestation(w: &mut World, f: &Fixture, required: bool) -> Sent {
    let mut data = vec![36u8];
    for cap in numbers(&f.json["caps"]) {
        data.extend(cap.to_le_bytes());
    }
    data.extend(f.json["most_epoch_slots"].as_u64().unwrap().to_le_bytes());
    data.push(u8::from(required));
    for field in ["builds_root", "attester_x", "attester_y"] {
        data.extend(hex(&f.json[field]));
    }
    let platform = w.platform.insecure_clone();
    let accounts = vec![
        AccountMeta::new(platform.pubkey(), true),
        AccountMeta::new_readonly(w.config(), false),
        AccountMeta::new(attest_address(w), false),
        AccountMeta::new_readonly(SYSTEM_PROGRAM_ID, false),
    ];
    w.send(&platform, accounts, data)
}

fn register(
    w: &mut World,
    maker: &Keypair,
    quoter: &Address,
    bounds: &[u64],
    proof: &Value,
) -> Sent {
    let mut data = vec![37u8];
    data.extend(quoter.as_ref());
    for bound in bounds {
        data.extend(bound.to_le_bytes());
    }
    data.extend(proof["expires_slot"].as_u64().unwrap().to_le_bytes());
    for part in ["a", "b", "c"] {
        data.extend(hex(&proof[part]));
    }
    let key = maker.pubkey();
    let accounts = vec![
        AccountMeta::new(key, true),
        AccountMeta::new_readonly(w.maker(&key), false),
        AccountMeta::new(quoter_address(w, &key), false),
        AccountMeta::new_readonly(attest_address(w), false),
        AccountMeta::new_readonly(SYSTEM_PROGRAM_ID, false),
    ];
    w.send(maker, accounts, data)
}

fn set_quoter(w: &mut World, maker: &Keypair, quoter: &Address) -> Sent {
    let mut data = vec![33u8];
    data.extend(quoter.as_ref());
    let key = maker.pubkey();
    let accounts = vec![
        AccountMeta::new(key, true),
        AccountMeta::new_readonly(w.maker(&key), false),
        AccountMeta::new(quoter_address(w, &key), false),
        AccountMeta::new_readonly(SYSTEM_PROGRAM_ID, false),
        AccountMeta::new_readonly(attest_address(w), false),
    ];
    w.send(maker, accounts, data)
}

fn publish_quoted(
    w: &mut World,
    quoter: &Keypair,
    maker: &Address,
    sequence: u64,
    e: &Entry,
) -> Sent {
    let mut data = vec![34u8];
    data.extend(sequence.to_le_bytes());
    data.push(1);
    data.extend(entry_bytes(e));
    let accounts = vec![
        AccountMeta::new_readonly(quoter.pubkey(), true),
        AccountMeta::new_readonly(quoter_address(w, maker), false),
        AccountMeta::new(w.maker(maker), false),
        AccountMeta::new(w.market(maker, MARKET), false),
    ];
    w.send(quoter, accounts, data)
}

fn pause_quoted(w: &mut World, quoter: &Keypair, maker: &Address, paused: bool) -> Sent {
    let accounts = vec![
        AccountMeta::new_readonly(quoter.pubkey(), true),
        AccountMeta::new_readonly(quoter_address(w, maker), false),
        AccountMeta::new_readonly(w.maker(maker), false),
        AccountMeta::new(w.market(maker, MARKET), false),
    ];
    w.send(quoter, accounts, vec![35u8, u8::from(paused)])
}

/// A curve at `fair` units with a half spread of 0.25 and a staleness of 1,000 slots.
fn curve(fair_millionths: i64) -> Entry {
    Entry {
        stale_after_slots: 1_000,
        ..entry(fair_millionths)
    }
}

/// The world live, with the fixture's desk admitted, funded, its market open and a first curve
/// at 100 published with its own key.
fn world(bytes: &[u8], f: &Fixture) -> World {
    let mut w = World::with_program(bytes);
    // LiteSVM starts at a slot like mainnet's: the fixture's expiries are counted from slot 1,000
    w.svm.warp_to_slot(1_000);
    let (authority, platform) = (w.authority.insecure_clone(), w.platform.insecure_clone());
    w.initialize(&authority).expect("initialize");
    w.list(&platform, MARKET, USDC, None).expect("list");
    w.publish_terms(&platform, MARKET, &terms(100 * PRICE_ONE), &[])
        .expect("terms");
    for key in [&f.desk, &f.quoter] {
        w.svm.airdrop(&key.pubkey(), 100_000_000_000).unwrap();
    }
    w.admit(&platform, &f.desk.pubkey(), true).expect("admit");
    w.fund_pool(&f.desk, &f.desk.pubkey(), 10_000 * USDC)
        .expect("fund the pool");
    w.open_market(&f.desk, MARKET, &settings()).expect("open");
    w.publish(&f.desk, 1, &[(MARKET, curve(100 * PRICE_ONE))])
        .expect("the desk's own first curve");
    w
}

#[test]
fn an_attested_key_registers_with_its_proof_and_keeps_to_its_bounds() {
    let f = fixture();
    let mut w = world(&program_with_test_key(), &f);
    let (desk, quoter) = (f.desk.pubkey(), f.quoter.pubkey());
    let bounds = numbers(&f.json["bounds"]);
    let proofs = f.json["proofs"].as_array().unwrap().clone();
    assert_eq!(
        numbers(&Value::from(vec![
            proofs[0]["expires_slot"].clone(),
            proofs[1]["expires_slot"].clone()
        ])),
        EXPIRES
    );

    // with no settings there is nothing to prove against
    let refused = register(&mut w, &f.desk, &quoter, &bounds, &proofs[0]).unwrap_err();
    assert_eq!(refused.0, custom(PerpsError::BadAccount));
    set_attestation(&mut w, &f, false).expect("the platform's settings");
    // only the platform sets them
    let stranger = w.other.insecure_clone();
    let mut data = vec![36u8];
    data.extend([0u8; 129]);
    data[1] = 1;
    let accounts = vec![
        AccountMeta::new(stranger.pubkey(), true),
        AccountMeta::new_readonly(w.config(), false),
        AccountMeta::new(attest_address(&w), false),
        AccountMeta::new_readonly(SYSTEM_PROGRAM_ID, false),
    ];
    assert_eq!(
        w.send(&stranger, accounts, data).unwrap_err().0,
        custom(PerpsError::NotPlatform)
    );

    // a proof for other bounds than those registered, or for another key, does not verify
    let mut wider = bounds.clone();
    wider[0] += 1;
    assert_eq!(
        register(&mut w, &f.desk, &quoter, &wider, &proofs[0])
            .unwrap_err()
            .0,
        custom(PerpsError::ProofFailed)
    );
    let other_key = Keypair::new().pubkey();
    assert_eq!(
        register(&mut w, &f.desk, &other_key, &bounds, &proofs[0])
            .unwrap_err()
            .0,
        custom(PerpsError::ProofFailed)
    );
    // the nonce-1 proof is for the second registration, not the first
    assert_eq!(
        register(&mut w, &f.desk, &quoter, &bounds, &proofs[1])
            .unwrap_err()
            .0,
        custom(PerpsError::ProofFailed)
    );

    // the right one registers, and the chain says what it cost
    let landed = register(&mut w, &f.desk, &quoter, &bounds, &proofs[0]).expect("registered");
    println!(
        "RegisterAttestedQuoter: {} compute units",
        landed.compute_units_consumed
    );
    assert!(
        landed.compute_units_consumed < 200_000,
        "{}",
        landed.compute_units_consumed
    );
    let account = w.svm.get_account(&quoter_address(&w, &desk)).unwrap();
    assert_eq!(account.data.len(), 152);
    assert_eq!(&account.data[40..72], quoter.as_ref());
    assert_eq!(account.data[72], 1, "live");
    assert_eq!(
        u64::from_le_bytes(account.data[104..112].try_into().unwrap()),
        EXPIRES[0]
    );
    assert_eq!(
        u64::from_le_bytes(account.data[112..120].try_into().unwrap()),
        1,
        "nonce"
    );
    // the same proof again is a replay: the nonce has moved on
    assert_eq!(
        register(&mut w, &f.desk, &quoter, &bounds, &proofs[0])
            .unwrap_err()
            .0,
        custom(PerpsError::ProofFailed)
    );

    // within its bounds the key publishes; past them it does not. The half spread before is
    // 0.25, so a move of 0.375 is the most (1,500 thousandths), and 0.15 the narrowest (600)
    let quarter = CURVE_ONE / 4;
    publish_quoted(
        &mut w,
        &f.quoter,
        &desk,
        2,
        &curve(100 * PRICE_ONE + 375_000),
    )
    .expect("a move at its bound");
    for (refused, why) in [
        (
            curve(100 * PRICE_ONE + 375_000 + 375_001),
            "a jump past its bound",
        ),
        (
            Entry {
                half_spread: quarter * 6 / 10 - 1,
                ..curve(100 * PRICE_ONE + 375_000)
            },
            "a spread narrowed too far",
        ),
        (
            Entry {
                stale_after_slots: 54_001,
                ..curve(100 * PRICE_ONE + 375_000)
            },
            "too long a staleness",
        ),
        (
            Entry {
                stale_after_slots: 0,
                ..curve(100 * PRICE_ONE + 375_000)
            },
            "no staleness",
        ),
    ] {
        let sent = publish_quoted(&mut w, &f.quoter, &desk, 3, &refused);
        let Err((error, _)) = sent else {
            panic!("{why} was published");
        };
        assert_eq!(error, custom(PerpsError::OutsideAttestedBounds), "{why}");
    }
    // the maker's own key is not held to them: it is the maker's
    w.publish(&f.desk, 3, &[(MARKET, curve(110 * PRICE_ONE))])
        .expect("the maker's own key");

    // past its expiry the key publishes nothing, and may pause but not resume
    w.svm.warp_to_slot(EXPIRES[0] + 1);
    assert_eq!(
        publish_quoted(&mut w, &f.quoter, &desk, 4, &curve(110 * PRICE_ONE))
            .unwrap_err()
            .0,
        custom(PerpsError::QuoterExpired)
    );
    pause_quoted(&mut w, &f.quoter, &desk, true).expect("a pause past the expiry");
    assert_eq!(
        pause_quoted(&mut w, &f.quoter, &desk, false).unwrap_err().0,
        custom(PerpsError::QuoterExpired)
    );

    // a proof whose expiry is already past, or beyond the longest epoch, is refused before it is
    // checked; the second proof, made for nonce 1, registers the key again
    let landed = register(&mut w, &f.desk, &quoter, &bounds, &proofs[1]).expect("again");
    assert!(landed.compute_units_consumed < 200_000);
    pause_quoted(&mut w, &f.quoter, &desk, false).expect("live again");
    w.svm.warp_to_slot(EXPIRES[1] + 1);
    assert_eq!(
        register(&mut w, &f.desk, &quoter, &bounds, &proofs[1])
            .unwrap_err()
            .0,
        custom(PerpsError::QuoterExpired)
    );
}

#[test]
fn while_the_platform_requires_attestation_a_plain_key_is_refused_and_one_may_still_be_removed() {
    let f = fixture();
    let mut w = world(&program_with_test_key(), &f);
    let plain = Keypair::new().pubkey();
    // before the platform has settings, a plain quoting key is named as before
    set_quoter(&mut w, &f.desk, &plain).expect("a plain key, with no settings");
    set_attestation(&mut w, &f, true).expect("required");
    assert_eq!(
        set_quoter(&mut w, &f.desk, &plain).unwrap_err().0,
        custom(PerpsError::NotAttested)
    );
    set_quoter(&mut w, &f.desk, &Address::new_from_array([0; 32])).expect("taken away");
    // a quoter account of section 21's size grows when its key is attested
    let bounds = numbers(&f.json["bounds"]);
    let proofs = f.json["proofs"].as_array().unwrap().clone();
    assert_eq!(
        w.svm
            .get_account(&quoter_address(&w, &f.desk.pubkey()))
            .unwrap()
            .data
            .len(),
        72
    );
    register(&mut w, &f.desk, &f.quoter.pubkey(), &bounds, &proofs[0]).expect("registered");
    assert_eq!(
        w.svm
            .get_account(&quoter_address(&w, &f.desk.pubkey()))
            .unwrap()
            .data
            .len(),
        152
    );
    // naming a plain key after it, where allowed, keeps the nonce for the next proof
    set_attestation(&mut w, &f, false).expect("not required");
    set_quoter(&mut w, &f.desk, &plain).expect("plain again");
    let data = w
        .svm
        .get_account(&quoter_address(&w, &f.desk.pubkey()))
        .unwrap()
        .data;
    assert_eq!(
        (
            data[72],
            u64::from_le_bytes(data[112..120].try_into().unwrap())
        ),
        (0, 1)
    );
    // the plain key is held to nothing of the attestation
    let plain_key = Keypair::new();
    set_quoter(&mut w, &f.desk, &plain_key.pubkey()).expect("a plain key it holds");
    w.svm.airdrop(&plain_key.pubkey(), 1_000_000_000).unwrap();
    publish_quoted(
        &mut w,
        &plain_key,
        &f.desk.pubkey(),
        2,
        &curve(150 * PRICE_ONE),
    )
    .expect("a plain key's jump");
}

#[test]
fn the_program_that_is_deployed_has_no_test_key_and_takes_no_proof() {
    let f = fixture();
    let mut w = world(&program(), &f);
    set_attestation(&mut w, &f, false).expect("settings");
    let proofs = f.json["proofs"].as_array().unwrap().clone();
    assert_eq!(
        register(
            &mut w,
            &f.desk,
            &f.quoter.pubkey(),
            &numbers(&f.json["bounds"]),
            &proofs[0]
        )
        .unwrap_err()
        .0,
        custom(PerpsError::NotAttested)
    );
}
