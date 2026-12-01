//! What the browser build of the wallet is tested against (`browser/test/wallet.test.mjs`): a
//! seed, a venue's instance, a grant and two quotes, and what this native build makes of them.
//! The browser's test has the WebAssembly build do the same and expects the same, so the two
//! builds are known to derive the same keys and secrets, to work out the same amounts by the
//! rules, and to show a page the same.
//!
//! The file is committed. This test fails if it is not what the native build gives now. To
//! write it again: `WRITE_FIXTURE=1 cargo test -p whether-perps-ring-wallet --test browser_fixture`.

use std::path::PathBuf;

use serde_json::{json, Value};
use solana_pubkey::Pubkey;
use spr_keypair::{ShieldedKeypair, SigningKey};
use whether_perps_ring_sdk as sdk;
use whether_perps_ring_wallet::{view, AccountWallet, Answer, Body, Instance, Proved, Quoted, Request, Seen, Side};

const SEED: [u8; 32] = [7u8; 32];
const NOW: u64 = 1_794_573_000;
/// Far off, so the browser's own clock never runs a quote out.
const DEADLINE: u64 = 4_102_444_800;
const PRICE: i64 = 1_000_000;

fn instance() -> Instance {
    let venue = ShieldedKeypair::from_keypair(SigningKey::from_ed25519_bytes(&[9u8; 32])).unwrap();
    Instance {
        ring_program: sdk::program_id().to_string(),
        usdc_mint: Pubkey::new_from_array([3u8; 32]).to_string(),
        usdc_asset_id: 2,
        tree: Pubkey::new_from_array([4u8; 32]).to_string(),
        tree_id: 1,
        relayer: Pubkey::new_from_array([5u8; 32]).to_string(),
        venue_viewing_key: hex::encode(venue.viewing_pubkey().as_bytes()),
        till: Pubkey::new_from_array([8u8; 32]).to_string(),
    }
}

/// A quote as the venue answers it: one USDC a point a lot, 8 a lot to open and 4 to stay open,
/// a tenth a lot in fee.
fn quote(side: Side, lots: u64, limit: i64, kind: &str) -> Value {
    let terms = Quoted {
        market: "dallas_tavg".into(),
        tenor: "1W".into(),
        number: 4,
        days: 7,
        maker: Pubkey::new_from_array([6u8; 32]).to_string(),
        side,
        lots,
        limit,
        sequence: 412,
        deadline: DEADLINE,
        point_value: 1_000_000,
        initial_per_lot: 8_000_000,
        maintenance_per_lot: 4_000_000,
        penalty_per_lot: 1_000_000,
        min_close_share: 200,
        min_left: 100,
        fee_per_lot: 100_000,
        funding_index: 0,
        token: "0a0b".into(),
    };
    let mut ring = terms.ring_json();
    ring["kind"] = json!(kind);
    ring["fee"] = json!("0.300000");
    if kind == "open" {
        ring["margin"] = json!("24.000000");
    }
    json!({
        "network": "localnet", "test_tokens": true,
        "market": "dallas_tavg", "tenor": "1W",
        "side": if side == Side::Sell { "sell" } else { "buy" },
        "filled": "3.000", "refused": "0.000", "price": "100.000000", "sequence": 412,
        "ring": ring,
    })
}

fn landed(wallet: &mut AccountWallet, request: &Request) {
    let id = request.rebuild(&instance()).unwrap().id().unwrap();
    wallet
        .settle(&Answer::Done {
            id,
            landed: true,
            signature: Some("a-signature".into()),
        })
        .unwrap();
}

/// Says every note the wallet asks after is in the tree, at leaves from `from` up.
fn locate(wallet: &mut AccountWallet, from: u64) {
    let found: Vec<(String, u64)> = wallet
        .missing()
        .into_iter()
        .enumerate()
        .map(|(index, hash)| (hash, from + index as u64))
        .collect();
    wallet.located(&found);
}

/// The fixture, and beside it what the wallet makes to show its account to an auditor. That is
/// not in the file: an account note's blinding comes from a seed each request draws anew, so no
/// two runs make the same note, and the browser's test holds its own to the same shape.
fn fixture_and_account() -> (Value, Value) {
    let instance = instance();
    let mut blinding = [1u8; 32];
    blinding[0] = 0;
    let grant = Answer::Grant {
        amount: 500_000_000,
        blinding: hex::encode(blinding),
        signature: "faucet-signature".into(),
    };
    let open = quote(Side::Buy, 3_000, 100 * PRICE + 10_000, "open");
    let exit = quote(Side::Sell, 3_000, 101 * PRICE + 500_000, "close");

    let mut wallet = AccountWallet::create(instance.clone(), SEED).unwrap();
    let empty = view::funds(&wallet);
    wallet.settle(&grant).unwrap();
    let grant_hash = wallet.missing().remove(0);
    let arriving = view::funds(&wallet);
    wallet.located(&[(grant_hash.clone(), 11)]);
    let waiting = view::funds(&wallet);

    let deposit = wallet.deposit(NOW + 180).unwrap();
    landed(&mut wallet, &deposit);
    locate(&mut wallet, 12);
    let funded = view::funds(&wallet);

    let trade = wallet.trade(&open, NOW).unwrap();
    let Body::Trade { close_key, .. } = &trade.body else {
        panic!("a trade is a trade");
    };
    landed(&mut wallet, &trade);
    locate(&mut wallet, 20);
    let traded = view::funds(&wallet);
    let id = wallet.positions()[0].id.clone();
    let held = view::positions(&wallet)[0].clone();
    let value = view::value(&wallet, &id, &exit).unwrap();
    // What the member would hand an auditor who chose this value, to show the position is theirs.
    let challenge = hex::encode([0x5a; 32]);
    let shown = wallet.show_position(&id, &challenge).unwrap();
    // What the wallet asks the venue for, to show the same auditor the whole account, and what
    // it hands over once the venue has answered. The proof here is not one: a proof is checked
    // by the auditor's program, and the wallet only passes it on.
    let asked = wallet.ask_account(&challenge).unwrap();
    let proved = Proved {
        utxo_root: hex::encode([0x11; 32]),
        nullifier_root: hex::encode([0x22; 32]),
        proof: hex::encode([0x33; 128]),
    };
    let shown_all = wallet.shown_account(&asked, &proved).unwrap();
    // Asked again for the same value it is the same ask, and for another value another.
    assert_eq!(wallet.ask_account(&challenge).unwrap(), asked);
    assert_ne!(
        wallet.ask_account(&hex::encode([0x5b; 32])).unwrap().signature,
        asked.signature
    );
    // An answer that is not the venue's answer to this ask is not handed on.
    assert!(wallet
        .shown_account(
            &asked,
            &Proved {
                proof: "33".into(),
                ..proved.clone()
            }
        )
        .is_err());
    let account = json!({"asked": asked, "shown_all": shown_all});

    // A keeper ends the position and leaves 5 test USDC to claim.
    let mut left = [2u8; 32];
    left[0] = 0;
    let ended = Seen::Ended {
        amount: 5_000_000,
        blinding: hex::encode(left),
        leaf: 30,
    };
    wallet.seen(&id, &ended).unwrap();
    let after_keeper = view::positions(&wallet)[0].clone();

    let fixture = json!({
        "seed": hex::encode(SEED),
        "info": {
            "network": "localnet", "test_tokens": true,
            "max_order_lots": "25.000",
            "wallet": instance,
            "notices": {"limit": "You trade at your limit price of {limit}."},
        },
        "address": wallet.address(),
        "grant": {"answer": grant, "hash": grant_hash, "leaf": 11},
        "quote": open,
        "exit": exit,
        "ended": ended,
        "proved": proved,
        "expected": {
            "nullifier_secret": trade.member.nullifier_secret,
            "close_key": close_key,
            "position": id,
            "funds": {
                "empty": empty, "arriving": arriving, "waiting": waiting,
                "funded": funded, "traded": traded,
            },
            "held": held,
            "value": value,
            "challenge": challenge,
            "shown": shown,
            "after_keeper": after_keeper,
        },
    });
    (fixture, account)
}

fn fixture() -> Value {
    fixture_and_account().0
}

/// `value` with every object's keys in order, so the file is the same however the JSON
/// library was built to order them.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            Value::Object(keys.into_iter().map(|key| (key.clone(), sorted(&map[key]))).collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

#[test]
fn the_browsers_fixture_is_what_the_native_wallet_gives() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("browser/test/fixture.json");
    let fixture = fixture();
    if std::env::var_os("WRITE_FIXTURE").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut text = serde_json::to_string_pretty(&sorted(&fixture)).unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();
    }
    let committed: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default()).unwrap_or(Value::Null);
    assert_eq!(
        committed, fixture,
        "browser/test/fixture.json is not what the native wallet gives: write it again (see the top of this file)"
    );
}

#[test]
fn a_page_is_shown_no_secret_of_a_position() {
    let fixture = fixture();
    let shown = [
        &fixture["expected"]["held"],
        &fixture["expected"]["after_keeper"],
        &fixture["expected"]["funds"],
    ];
    for view in shown {
        let text = view.to_string();
        for secret in ["close_secret", "blinding", "seed", "nullifier"] {
            assert!(!text.contains(secret), "a view names `{secret}`: {text}");
        }
    }
    // an open position can be closed or have its margin moved, and one a keeper ended is claimed
    assert_eq!(fixture["expected"]["held"]["can"], json!(["close", "margin"]));
    assert_eq!(fixture["expected"]["after_keeper"]["can"], json!(["claim"]));
    assert_eq!(fixture["expected"]["after_keeper"]["left"], json!("5.000000"));
}

#[test]
fn an_account_is_shown_with_its_list_and_without_its_balance_or_any_secret() {
    let (fixture, account) = fixture_and_account();
    let (sent, shown) = (&account["asked"], &account["shown_all"]);
    // The venue is sent what a proof needs: the note opened and the member's nullifier secret.
    assert_eq!(sent["member"]["address"], fixture["address"]);
    assert_eq!(
        sent["member"]["nullifier_secret"],
        fixture["expected"]["nullifier_secret"]
    );
    assert_eq!(sent["challenge"], fixture["expected"]["challenge"]);
    // What the member hands the auditor names every place of the list and the note's
    // nullifier. It names no amount and none of what the venue was sent to prove with.
    let handed = shown.to_string();
    for kept in ["amount", "blinding", "nullifier_secret", "seed", "close_secret"] {
        assert!(
            !handed.contains(kept),
            "what an auditor is handed names `{kept}`: {handed}"
        );
    }
    for secret in [&sent["member"]["nullifier_secret"], &sent["account"]["blinding"]] {
        assert!(!handed.contains(secret.as_str().unwrap()));
    }
    assert_eq!(shown["kind"], "account");
    assert_eq!(shown["address"], fixture["address"]);
    assert_eq!(shown["challenge"], fixture["expected"]["challenge"]);
    let list = shown["list"].as_array().unwrap();
    assert_eq!(list.len(), 16);
    assert_eq!(
        list[0], fixture["expected"]["position"],
        "the list holds the position the wallet opened"
    );
    assert!(list[1..].iter().all(|place| place == &json!("00".repeat(32))));
    assert_eq!(
        shown["signature"], sent["signature"],
        "the signature handed over is the one the wallet made before it asked"
    );
    // The proof and its roots are the venue's answer, as it gave them.
    for part in ["utxo_root", "nullifier_root", "proof"] {
        assert_eq!(shown[part], fixture["proved"][part]);
    }
}
