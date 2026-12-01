//! The house's guards on its book, put on chain by `perps-desk`'s code: its tags on the traders
//! its flow adapter lists as toxic (`desk::sync_tags`), and its limits in a market
//! (`desk::set_limits`). The chain refuses what they forbid whatever relays the trade, and the
//! relayer says why in words. Against the program's SBF build on an SVM in this process
//! (`./build-sbf.sh` first). Nothing here touches a cluster.

mod common;

use base64::Engine;
use common::*;
use maker_state::Key;
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_signer::Signer;
use std::collections::BTreeSet;
use whether_perps_services::desk;
use whether_perps_services::numbers::USDC;
use whether_perps_services::relayer::{Relayer, Settings};
use whether_program_core::LOT_ONE;

fn settings(stage: &Stage) -> Settings {
    Settings {
        faucet_tokens: 1_000 * USDC,
        fresh_secs: 0,
        send_gap_ms: 0,
        ..Settings::new("localnet", stage.house.pubkey(), stage.paths().registry)
    }
}

fn order(who: &Keypair, side: &str, lots: i64) -> Value {
    json!({"trader": who.pubkey().to_string(), "kind": "trade", "market": "dallas_tavg",
           "tenor": "1W", "side": side, "lots": lots, "limit": null, "maker": null})
}

/// Prepares, signs and sends a visitor's order, and says what became of it.
fn traded(
    relayer: &mut Relayer,
    svm: &mut Svm,
    now: u64,
    who: &Keypair,
    side: &str,
    lots: i64,
) -> Value {
    let prepared = relayer.prepare(svm, now, &order(who, side, lots)).unwrap();
    let message = base64::engine::general_purpose::STANDARD
        .decode(prepared["message"].as_str().unwrap())
        .unwrap();
    let signature = who.sign_message(&message);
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

#[test]
fn the_houses_tags_and_limits_hold_on_chain_whatever_relays_the_trade() {
    let mut stage = Stage::new("guards");
    let mut svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
    stage.set(&mut svm, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut svm);
    let p = stage.program;
    let relayer_key = Keypair::new();
    stock(&stage, &mut svm, &relayer_key.pubkey(), 10_000 * USDC);
    let paths = stage.paths();
    let registry = registry(&paths);
    let house = stage.house.insecure_clone();
    let mut relayer = Relayer::new(p, &relayer_key, settings(&stage));
    let visitor = Keypair::new();
    let gift = relayer.faucet(&mut svm, 100, &visitor.pubkey()).unwrap();
    relayer
        .landed(&mut svm, gift["signature"].as_str().unwrap())
        .unwrap();
    let opened = traded(&mut relayer, &mut svm, 101, &visitor, "buy", 2 * LOT_ONE);
    assert_eq!(opened["ok"], true, "{opened}");

    // ── the flow adapter lists the visitor: the house tags them on chain
    let listed: BTreeSet<[u8; 32]> = [visitor.pubkey().to_bytes()].into();
    let done = desk::sync_tags(&mut svm, &p, &house, &listed).unwrap();
    assert_eq!(
        (done.tagged, done.cleared.len()),
        (vec![visitor.pubkey()], 0)
    );
    assert_eq!(
        desk::tagged_on_chain(&mut svm, &p, &house.pubkey()).unwrap(),
        listed
    );
    // the same list again changes nothing
    let again = desk::sync_tags(&mut svm, &p, &house, &listed).unwrap();
    assert!(again.tagged.is_empty() && again.cleared.is_empty());
    // this relayer has no toxic list of its own, and still the chain refuses an add, in words
    let refused = traded(&mut relayer, &mut svm, 102, &visitor, "buy", LOT_ONE);
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        refused.to_string().contains("only trades that reduce"),
        "{refused}"
    );
    let reduced = traded(&mut relayer, &mut svm, 103, &visitor, "sell", LOT_ONE);
    assert_eq!(reduced["ok"], true, "{reduced}");
    // ── off the list: the tag is cleared, and the visitor trades as before
    let done = desk::sync_tags(&mut svm, &p, &house, &BTreeSet::new()).unwrap();
    assert_eq!(done.cleared, vec![visitor.pubkey()]);
    let back = traded(&mut relayer, &mut svm, 104, &visitor, "buy", LOT_ONE);
    assert_eq!(back["ok"], true, "{back}");

    // ── the house caps one trader at two lots in Dallas at a week
    let week = [Key::new("dallas_tavg", "1W")];
    assert_eq!(
        desk::set_limits(&mut svm, &p, &house, &registry, Some(&week), 2 * LOT_ONE, 0).unwrap(),
        1
    );
    let past = traded(&mut relayer, &mut svm, 105, &visitor, "buy", LOT_ONE);
    assert_eq!(past["ok"], false, "{past}");
    assert!(past.to_string().contains("past the most"), "{past}");
    // a market that is not listed has no limits to set
    let nowhere = [Key::new("atlantis_tavg", "1W")];
    let said = desk::set_limits(&mut svm, &p, &house, &registry, Some(&nowhere), 1, 0).unwrap_err();
    assert!(said.contains("not listed"), "{said}");
    assert!(desk::set_limits(&mut svm, &p, &house, &registry, None, -1, 0).is_err());
}
