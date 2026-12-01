//! A desk quotes beside the house: the platform admits its key, it funds a pool of its own and
//! publishes its curves with `perps-desk`'s code, and the relayer sends each visitor's order to
//! the maker with the better price for it, a close to the maker of the position, and an order
//! that names a maker to that one. Against the program's SBF build on an SVM in this process
//! (`./build-sbf.sh` first). Nothing here touches a cluster.

mod common;

use base64::Engine;
use common::*;
use maker_state::Key;
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_services::chain::Chain;
use whether_perps_services::desk::{self, Curves};
use whether_perps_services::link::Outcome;
use whether_perps_services::numbers::USDC;
use whether_perps_services::relayer::{
    day_of, token_account, QuoteLog, Relayer, Settings, ToxicList,
};
use whether_program_core::{Side, LOT_ONE};

const GIFT: i64 = 1_000 * USDC;

fn settings(stage: &Stage) -> Settings {
    Settings {
        faucet_tokens: GIFT,
        fresh_secs: 0,
        send_gap_ms: 0,
        ..Settings::new("localnet", stage.house.pubkey(), stage.paths().registry)
    }
}

/// The desk's file: Dallas at a week, a little under the house's fair value of 20 and
/// narrower, so it has the better price to buy from and the worse to sell to.
fn file(fair: &str) -> Value {
    json!({
        "settings": {"convex_inventory": 50, "slot_cap": 20, "surge": 0.5, "max_inventory": 200},
        "curves": [{"market": "dallas_tavg", "tenor": "1W", "fair": fair,
                    "half_spread": "0.05", "slope": "0", "stale_after_slots": 0}]
    })
}

fn sign_and_send(relayer: &mut Relayer, svm: &mut Svm, now: u64, who: &Keypair, prepared: &Value) {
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
    let landed = relayer
        .landed(svm, sent["signature"].as_str().unwrap())
        .unwrap();
    assert_eq!(landed["ok"], true, "{landed}");
}

fn order(who: &Keypair, side: &str, lots: i64, maker: Option<&str>) -> Value {
    json!({"trader": who.pubkey().to_string(), "kind": "trade", "market": "dallas_tavg",
           "tenor": "1W", "side": side, "lots": lots, "limit": null, "maker": maker})
}

#[test]
fn a_desk_quotes_beside_the_house_and_each_order_meets_the_better_price() {
    let mut stage = Stage::new("desk");
    let mut svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
    stage.set(&mut svm, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut svm);
    let p = stage.program;
    let (house, relayer_key, desk_key) = (stage.house.pubkey(), Keypair::new(), Keypair::new());
    let desk = desk_key.pubkey();
    stock(&stage, &mut svm, &relayer_key.pubkey(), 10 * GIFT);
    stock(&stage, &mut svm, &desk, 30_000 * USDC);
    let paths = stage.paths();
    let registry = registry(&paths);
    let week = registry.id(&Key::new("dallas_tavg", "1W")).unwrap();

    // ── a key that is not admitted publishes nothing
    let curves = Curves::from_json(&file("19.9")).unwrap();
    match desk::publish(&mut svm, &p, &desk_key, None, &registry, &curves).unwrap() {
        Outcome::Failed {
            reason, published, ..
        } => {
            assert!(reason.contains("not admitted"), "{reason}");
            assert_eq!(published, None);
        }
        landed => panic!("{landed:?}"),
    }

    // ── the platform admits the desk, and the desk funds its own pool
    let config = whether_perps_services::client::Snapshot::config_of(&mut svm, &p)
        .unwrap()
        .unwrap();
    let mint = solana_address::Address::new_from_array(config.mint);
    svm.send(
        &[p.admit_maker(
            &stage.platform.pubkey(),
            &desk,
            true,
            &mint,
            &TOKEN_PROGRAM_ID,
        )],
        &stage.platform,
        &[],
    )
    .unwrap()
    .ok()
    .unwrap();
    let from = token_account(&desk, &stage.mint, &TOKEN_PROGRAM_ID);
    svm.send(
        &[p.fund_pool(&desk, &desk, &from, &TOKEN_PROGRAM_ID, 20_000 * USDC)],
        &desk_key,
        &[],
    )
    .unwrap()
    .ok()
    .unwrap();

    // ── a file with no settings cannot open a market; with them, it opens and publishes
    let mut bare = file("19.9");
    bare.as_object_mut().unwrap().remove("settings");
    let reason = desk::publish(
        &mut svm,
        &p,
        &desk_key,
        None,
        &registry,
        &Curves::from_json(&bare).unwrap(),
    )
    .unwrap_err();
    assert!(reason.contains("settings"), "{reason}");
    match desk::publish(&mut svm, &p, &desk_key, None, &registry, &curves).unwrap() {
        Outcome::Landed { first, last, .. } => assert_eq!((first, last), (1, 1)),
        failed => panic!("{failed:?}"),
    }
    let shown = desk::status(&mut svm, &p, &desk, &registry).unwrap();
    assert_eq!(shown["admitted"], true);
    assert_eq!(shown["pool"], 20_000 * USDC);
    assert_eq!(shown["sequence"], 1);
    assert_eq!(shown["markets"].as_array().unwrap().len(), 1);
    let mine = &shown["markets"][0];
    assert_eq!(
        (
            mine["market"].clone(),
            mine["tenor"].clone(),
            mine["fair"].clone()
        ),
        (json!("dallas_tavg"), json!("1W"), json!("19.900000"))
    );
    assert_eq!(mine["paused"], false);

    // ── the relayer lists both makers, and the best price each way; the operator has
    // named the desk, and a maker without a name has none in the row
    let named = Settings {
        maker_names: Some([(desk.to_string(), "Forecasts".to_string())].into()),
        ..settings(&stage)
    };
    let mut relayer = Relayer::new(p, &relayer_key, named);
    // the quote log, for the house swarm to score its members' quotes against
    let quote_log = std::env::temp_dir().join(format!("quote-log-{}", desk));
    relayer.keep_quote_log(QuoteLog::in_folder(quote_log.clone()));
    let registry_served = relayer.registry(&mut svm, 100).unwrap();
    assert_eq!(registry_served, registry.to_json());
    let markets = relayer.markets(&mut svm, 100).unwrap();
    let row = markets["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["market"] == "dallas_tavg" && row["tenor"] == "1W")
        .unwrap()
        .clone();
    let makers = row["makers"].as_array().unwrap();
    assert_eq!(makers.len(), 2);
    // the house first
    assert_eq!(makers[0]["maker"], house.to_string());
    assert_eq!(makers[0]["house"], true);
    assert_eq!(makers[1]["maker"], desk.to_string());
    assert_eq!(makers[0]["name"], Value::Null);
    assert_eq!(makers[1]["name"], "Forecasts");
    let desk_buy = quoted(&mut svm, &p, &desk, week, Side::Buy, LOT_ONE, 0);
    let house_buy = quoted(&mut svm, &p, &house, week, Side::Buy, LOT_ONE, 0);
    let house_sell = quoted(&mut svm, &p, &house, week, Side::Sell, LOT_ONE, 0);
    let desk_sell = quoted(&mut svm, &p, &desk, week, Side::Sell, LOT_ONE, 0);
    assert!(desk_buy < house_buy && house_sell > desk_sell);
    assert_eq!(
        (row["buy"].as_i64(), row["sell"].as_i64()),
        (Some(desk_buy), Some(house_sell))
    );
    // a market only the house quotes has the house alone
    let other = markets["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["market"] == "dallas_tavg" && row["tenor"] == "1M")
        .unwrap();
    assert_eq!(other["makers"].as_array().unwrap().len(), 1);

    // ── a visitor buys: the desk has the better price, so the order goes to the desk
    let visitor = Keypair::new();
    let who = visitor.pubkey();
    let gift = relayer.faucet(&mut svm, 101, &who).unwrap();
    relayer
        .landed(&mut svm, gift["signature"].as_str().unwrap())
        .unwrap();
    let quote = relayer
        .quote(
            &mut svm,
            102,
            &who,
            &Key::new("dallas_tavg", "1W"),
            Side::Buy,
            2 * LOT_ONE,
            None,
        )
        .unwrap();
    assert_eq!(quote["maker"], desk.to_string());
    let prepared = relayer
        .prepare(&mut svm, 103, &order(&visitor, "buy", 2 * LOT_ONE, None))
        .unwrap();
    assert_eq!(prepared["maker"], desk.to_string());
    assert_eq!(prepared["preview"]["price"], quote["price"]);
    // the quote and the order are each a line, with the house's book as it stood, though the
    // desk met them, and no trader's address
    let text = std::fs::read_to_string(quote_log.join(format!("{}.jsonl", day_of(103)))).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        (lines[0]["kind"].clone(), lines[1]["kind"].clone()),
        (json!("quote"), json!("order"))
    );
    for line in &lines {
        assert_eq!(line["v"], 2);
        assert_eq!(line["refused"], Value::Null);
        assert_eq!(line["unfilled"], 0);
        assert_eq!(
            (line["market"].clone(), line["tenor"].clone()),
            (json!("dallas_tavg"), json!("1W"))
        );
        assert_eq!(
            (line["side"].clone(), line["lots"].clone()),
            (json!("buy"), json!(2 * LOT_ONE))
        );
        assert_eq!(line["maker"], desk.to_string());
        assert_eq!(line["filled"], 2 * LOT_ONE);
        assert!(!text.contains(&who.to_string()));
        let book = &line["house"];
        assert_eq!(book["inventory"], 0);
        assert_eq!(book["fair"], 20_000_000);
        assert!(book["half_spread"].as_i64().unwrap() > 0);
        assert!(book["max_inventory"].as_i64().unwrap() > 0);
        assert_eq!(book["paused"], false);
    }
    assert_eq!(lines[0]["price"], quote["price"]);
    sign_and_send(&mut relayer, &mut svm, 104, &visitor, &prepared);
    assert_eq!(
        position(&mut svm, &p, &who, &desk, week).unwrap().lots,
        2 * LOT_ONE
    );
    assert!(position(&mut svm, &p, &who, &house, week).is_none());
    let account = relayer.account(&mut svm, 105, &who).unwrap();
    assert_eq!(account["positions"][0]["maker"], desk.to_string());

    // ── the flow adapter tags the visitor: nothing more opens or adds for it, and it may still
    // reduce what it holds
    let toxic = quote_log.join("toxic.json");
    std::fs::write(
        &toxic,
        format!(r#"{{"traders": [{{"trader": "{who}", "fills": 30}}]}}"#),
    )
    .unwrap();
    relayer.keep_toxic_list(ToxicList::from_file(toxic.clone()));
    for (side, lots) in [(Side::Buy, LOT_ONE), (Side::Sell, 3 * LOT_ONE)] {
        let refused = relayer
            .quote(
                &mut svm,
                105,
                &who,
                &Key::new("dallas_tavg", "1W"),
                side,
                lots,
                None,
            )
            .unwrap_err();
        assert_eq!((refused.status, refused.code), (403, "toxic"));
    }
    let refused = relayer
        .prepare(&mut svm, 105, &order(&visitor, "buy", LOT_ONE, None))
        .unwrap_err();
    assert_eq!(refused.code, "toxic");
    // a market it holds nothing in is refused too
    let elsewhere = json!({"trader": who.to_string(), "kind": "trade", "market": "dallas_tavg",
                           "tenor": "1M", "side": "sell", "lots": LOT_ONE, "limit": null,
                           "maker": null});
    assert_eq!(
        relayer.prepare(&mut svm, 105, &elsewhere).unwrap_err().code,
        "toxic"
    );
    // a lot too large is refused before any maker is chosen
    let too_large = relayer
        .quote(
            &mut svm,
            105,
            &who,
            &Key::new("dallas_tavg", "1W"),
            Side::Buy,
            1_000_000 * LOT_ONE,
            None,
        )
        .unwrap_err();
    assert_eq!(too_large.code, "size");
    // a market that is not listed is refused and not logged: there is no book to log
    assert_eq!(
        relayer
            .quote(
                &mut svm,
                105,
                &who,
                &Key::new("atlantis_tavg", "1W"),
                Side::Buy,
                LOT_ONE,
                None
            )
            .unwrap_err()
            .code,
        "market"
    );
    // every refused lot is a line, with its code, no price, the house's book, and no address
    let text = std::fs::read_to_string(quote_log.join(format!("{}.jsonl", day_of(105)))).unwrap();
    let refused: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|line| !line["refused"].is_null())
        .collect();
    let codes: Vec<(String, String, String)> = refused
        .iter()
        .map(|line| {
            (
                line["kind"].as_str().unwrap().to_string(),
                line["tenor"].as_str().unwrap().to_string(),
                line["refused"]["code"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let of = |kind: &str, tenor: &str, code: &str| (kind.into(), tenor.into(), code.into());
    assert_eq!(
        codes,
        vec![
            of("quote", "1W", "toxic"),
            of("quote", "1W", "toxic"),
            of("order", "1W", "toxic"),
            of("order", "1M", "toxic"),
            of("quote", "1W", "size"),
        ]
    );
    for line in &refused {
        assert_eq!(
            (line["price"].clone(), line["filled"].clone()),
            (Value::Null, json!(0))
        );
        assert_eq!(line["unfilled"], line["lots"]);
        assert_eq!(
            line["refused"]["status"],
            if line["refused"]["code"] == "size" {
                400
            } else {
                403
            }
        );
        assert_eq!(line["house"]["paused"], false);
    }
    // the toxic refusals came once a maker was chosen; the size before
    assert_eq!(refused[0]["maker"], desk.to_string());
    assert_eq!(refused[3]["maker"], house.to_string());
    assert_eq!(refused[4]["maker"], Value::Null);
    assert!(!text.contains(&who.to_string()));

    // ── a sale closes against the desk, the maker of the position, though the house bids more
    let prepared = relayer
        .prepare(&mut svm, 106, &order(&visitor, "sell", LOT_ONE, None))
        .unwrap();
    assert_eq!(prepared["maker"], desk.to_string());
    sign_and_send(&mut relayer, &mut svm, 107, &visitor, &prepared);
    assert_eq!(
        position(&mut svm, &p, &who, &desk, week).unwrap().lots,
        LOT_ONE
    );
    // the flow adapter takes the tag off: it trades as before
    std::fs::write(&toxic, r#"{"traders": []}"#).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&toxic)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();

    // ── an order that names the house goes to the house, as a position of its own
    let house_text = house.to_string();
    let prepared = relayer
        .prepare(
            &mut svm,
            108,
            &order(&visitor, "buy", LOT_ONE, Some(&house_text)),
        )
        .unwrap();
    assert_eq!(prepared["maker"], house_text);
    sign_and_send(&mut relayer, &mut svm, 109, &visitor, &prepared);
    assert_eq!(
        position(&mut svm, &p, &who, &house, week).unwrap().lots,
        LOT_ONE
    );
    // with positions in one market with two makers, an order has to name one
    let refused = relayer
        .prepare(&mut svm, 110, &order(&visitor, "sell", LOT_ONE, None))
        .expect_err("ambiguous");
    assert_eq!((refused.status, refused.code), (409, "maker"));
    let desk_text = desk.to_string();
    let prepared = relayer
        .prepare(
            &mut svm,
            111,
            &order(&visitor, "sell", LOT_ONE, Some(&desk_text)),
        )
        .unwrap();
    sign_and_send(&mut relayer, &mut svm, 112, &visitor, &prepared);
    assert_eq!(
        position(&mut svm, &p, &who, &desk, week).map_or(0, |held| held.lots),
        0
    );
    // a maker that has not opened the market cannot be named
    let stranger = Keypair::new().pubkey().to_string();
    let refused = relayer
        .prepare(
            &mut svm,
            113,
            &order(&visitor, "buy", LOT_ONE, Some(&stranger)),
        )
        .expect_err("not open");
    assert_eq!((refused.status, refused.code), (409, "not_open"));

    // a hedger holds two lots with the desk before it pauses
    let hedger = Keypair::new();
    let hedger_who = hedger.pubkey();
    let gift = relayer.faucet(&mut svm, 113, &hedger_who).unwrap();
    relayer
        .landed(&mut svm, gift["signature"].as_str().unwrap())
        .unwrap();
    let prepared = relayer
        .prepare(
            &mut svm,
            113,
            &order(&hedger, "buy", 2 * LOT_ONE, Some(&desk_text)),
        )
        .unwrap();
    sign_and_send(&mut relayer, &mut svm, 113, &hedger, &prepared);

    // ── the desk pauses: its curve stops adding exposure, and the best buy is the house's
    assert_eq!(
        desk::set_paused(&mut svm, &p, &desk_key, None, &registry, None, true).unwrap(),
        1
    );
    assert_eq!(
        desk::set_paused(&mut svm, &p, &desk_key, None, &registry, None, true).unwrap(),
        0
    );
    let markets = relayer.markets(&mut svm, 114).unwrap();
    let row = markets["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["market"] == "dallas_tavg" && row["tenor"] == "1W")
        .unwrap()
        .clone();
    assert_eq!(row["makers"][1]["paused"], true);
    assert_eq!(row["paused"], false, "the house still quotes it");
    // a paused curve fills nothing that adds to the desk's exposure, so the buy is the house's
    let house_buy_now = quoted(&mut svm, &p, &house, week, Side::Buy, LOT_ONE, 0);
    assert_eq!(row["buy"].as_i64(), Some(house_buy_now));
    assert_eq!(row["makers"][1]["buy"], Value::Null);
    // the hedger adds: not to its position with the paused desk, which would refuse it, but
    // with the house, which is quoting (docs/house_swarm.md)
    let prepared = relayer
        .prepare(&mut svm, 114, &order(&hedger, "buy", LOT_ONE, None))
        .unwrap();
    assert_eq!(prepared["maker"], house_text);
    sign_and_send(&mut relayer, &mut svm, 114, &hedger, &prepared);
    assert_eq!(
        position(&mut svm, &p, &hedger_who, &house, week)
            .unwrap()
            .lots,
        LOT_ONE
    );
    // a sale only takes a position toward zero, and goes first to the paused desk's, which
    // winds down, though the hedger holds with two makers
    let prepared = relayer
        .prepare(&mut svm, 114, &order(&hedger, "sell", LOT_ONE, None))
        .unwrap();
    assert_eq!(prepared["maker"], desk.to_string());
    sign_and_send(&mut relayer, &mut svm, 114, &hedger, &prepared);
    assert_eq!(
        position(&mut svm, &p, &hedger_who, &desk, week)
            .unwrap()
            .lots,
        LOT_ONE
    );
    // a sale larger than the desk's position adds the other way, so it goes to the house's
    let prepared = relayer
        .prepare(&mut svm, 114, &order(&hedger, "sell", 3 * LOT_ONE, None))
        .unwrap();
    assert_eq!(prepared["maker"], house_text);
    // and a change of margin with two positions still names its maker
    let margin = json!({"trader": hedger_who.to_string(), "kind": "add_margin",
                        "market": "dallas_tavg", "tenor": "1W", "amount": 1_000_000,
                        "maker": null});
    assert_eq!(
        relayer.prepare(&mut svm, 114, &margin).unwrap_err().code,
        "maker"
    );

    let other_visitor = Keypair::new();
    let gift = relayer
        .faucet(&mut svm, 115, &other_visitor.pubkey())
        .unwrap();
    relayer
        .landed(&mut svm, gift["signature"].as_str().unwrap())
        .unwrap();
    let prepared = relayer
        .prepare(&mut svm, 116, &order(&other_visitor, "buy", LOT_ONE, None))
        .unwrap();
    assert_eq!(prepared["maker"], house_text);
    assert_eq!(
        desk::set_paused(&mut svm, &p, &desk_key, None, &registry, None, false).unwrap(),
        1
    );
}

/// A desk admitted beside the house, with its pool funded and its first curve published by its
/// own key.
fn admitted_desk(stage: &Stage, svm: &mut Svm) -> Keypair {
    let p = stage.program;
    let desk_key = Keypair::new();
    let desk = desk_key.pubkey();
    stock(stage, svm, &desk, 30_000 * USDC);
    svm.send(
        &[p.admit_maker(
            &stage.platform.pubkey(),
            &desk,
            true,
            &stage.mint,
            &TOKEN_PROGRAM_ID,
        )],
        &stage.platform,
        &[],
    )
    .unwrap()
    .ok()
    .unwrap();
    let from = token_account(&desk, &stage.mint, &TOKEN_PROGRAM_ID);
    svm.send(
        &[p.fund_pool(&desk, &desk, &from, &TOKEN_PROGRAM_ID, 20_000 * USDC)],
        &desk_key,
        &[],
    )
    .unwrap()
    .ok()
    .unwrap();
    let registry = registry(&stage.paths());
    let curves = Curves::from_json(&file("19.9")).unwrap();
    assert!(matches!(
        desk::publish(svm, &p, &desk_key, None, &registry, &curves).unwrap(),
        Outcome::Landed { .. }
    ));
    desk_key
}

#[test]
fn a_quoting_key_publishes_and_pauses_for_its_maker_and_can_do_nothing_else() {
    let mut stage = Stage::new("quoter");
    let mut svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
    stage.set(&mut svm, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut svm);
    let p = stage.program;
    let desk_key = admitted_desk(&stage, &mut svm);
    let desk = desk_key.pubkey();
    let registry = registry(&stage.paths());
    let week = registry.id(&Key::new("dallas_tavg", "1W")).unwrap();
    // the key a desk would make inside its TEE: it holds lamports for fees and nothing else
    let quoter_key = Keypair::new();
    let quoter = quoter_key.pubkey();
    svm.airdrop(&quoter, SOL).unwrap();

    // ── before the maker names it, the key speaks for no one
    let moved = Curves::from_json(&file("20.05")).unwrap();
    let refused = desk::publish(&mut svm, &p, &quoter_key, Some(&desk), &registry, &moved);
    assert!(
        matches!(refused, Ok(Outcome::Failed { .. }) | Err(_)),
        "{refused:?}"
    );
    assert_eq!(market(&mut svm, &p, &desk, week).state.fair, 19_900_000);

    // ── the maker names it; it cannot name itself
    assert!(svm
        .send(&[p.set_quoter(&desk, Some(&desk))], &desk_key, &[])
        .unwrap()
        .ok()
        .is_err());
    desk::set_quoter(&mut svm, &p, &desk_key, Some(&quoter)).unwrap();
    assert_eq!(
        desk::status(&mut svm, &p, &desk, &registry).unwrap()["quoter"],
        quoter.to_string()
    );

    // ── the quoting key publishes the maker's curve, under the maker's next sequence
    match desk::publish(&mut svm, &p, &quoter_key, Some(&desk), &registry, &moved).unwrap() {
        Outcome::Landed { first, last, .. } => assert_eq!((first, last), (2, 2)),
        failed => panic!("{failed:?}"),
    }
    let held = market(&mut svm, &p, &desk, week);
    assert_eq!((held.state.fair, held.state.sequence), (20_050_000, 2));
    // and pauses and resumes its markets
    assert_eq!(
        desk::set_paused(
            &mut svm,
            &p,
            &quoter_key,
            Some(&desk),
            &registry,
            None,
            true
        )
        .unwrap(),
        1
    );
    assert!(market(&mut svm, &p, &desk, week).state.paused);
    assert_eq!(
        desk::set_paused(
            &mut svm,
            &p,
            &quoter_key,
            Some(&desk),
            &registry,
            None,
            false
        )
        .unwrap(),
        1
    );

    // ── it cannot open a market: only the maker's own key does
    let wider = Curves::from_json(&json!({
        "settings": {"convex_inventory": 50, "slot_cap": 20, "surge": 0.5, "max_inventory": 200},
        "curves": [{"market": "dallas_tavg", "tenor": "1M", "fair": "20", "half_spread": "0.1"}]
    }))
    .unwrap();
    match desk::publish(&mut svm, &p, &quoter_key, Some(&desk), &registry, &wider).unwrap() {
        Outcome::Failed { reason, .. } => assert!(reason.contains("cannot"), "{reason}"),
        landed => panic!("{landed:?}"),
    }
    // nor speak for another maker
    let house = stage.house.pubkey();
    let refused = svm
        .send(
            &[p.set_paused_quoted(&quoter, &house, week, true)],
            &quoter_key,
            &[],
        )
        .unwrap();
    assert!(refused.error.is_some());

    // ── it cannot take the maker's money: the program asks for the maker's own key
    let pool_before = balance(&mut svm, &p.pool(&desk));
    let desk_tokens = token_account(&desk, &stage.mint, &TOKEN_PROGRAM_ID);
    let mut withdraw = vec![7u8];
    withdraw.extend((1_000 * USDC).to_le_bytes());
    let take = solana_instruction::Instruction {
        program_id: p.id,
        accounts: vec![
            solana_instruction::AccountMeta::new_readonly(quoter, true),
            solana_instruction::AccountMeta::new_readonly(p.config(), false),
            solana_instruction::AccountMeta::new_readonly(p.maker(&desk), false),
            solana_instruction::AccountMeta::new(p.pool(&desk), false),
            solana_instruction::AccountMeta::new(desk_tokens, false),
            solana_instruction::AccountMeta::new_readonly(TOKEN_PROGRAM_ID, false),
        ],
        data: withdraw,
    };
    let refused = svm.send(&[take], &quoter_key, &[]).unwrap();
    assert!(refused.error.is_some());
    assert_eq!(balance(&mut svm, &p.pool(&desk)), pool_before);
    // nor name another quoter in the maker's place
    let refused = svm
        .send(&[p.set_quoter(&quoter, Some(&quoter))], &quoter_key, &[])
        .unwrap();
    assert!(refused.error.is_some());

    // ── the maker takes it away, and at once it can do nothing
    desk::set_quoter(&mut svm, &p, &desk_key, None).unwrap();
    assert_eq!(
        desk::status(&mut svm, &p, &desk, &registry).unwrap()["quoter"],
        Value::Null
    );
    let again = Curves::from_json(&file("20.2")).unwrap();
    let refused = desk::publish(&mut svm, &p, &quoter_key, Some(&desk), &registry, &again);
    assert!(
        matches!(refused, Ok(Outcome::Failed { .. }) | Err(_)),
        "{refused:?}"
    );
    assert_eq!(market(&mut svm, &p, &desk, week).state.fair, 20_050_000);
    // the maker's own key still publishes
    assert!(matches!(
        desk::publish(&mut svm, &p, &desk_key, None, &registry, &again).unwrap(),
        Outcome::Landed { .. }
    ));
}
