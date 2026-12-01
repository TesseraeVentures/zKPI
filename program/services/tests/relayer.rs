//! The relayer against the program's SBF build on an SVM in this process: a visitor with a
//! key of their own, no SOL and no tokens, who is given test tokens, trades, changes their
//! margin and closes, with the relayer paying each fee and signing nothing for them. Build
//! the program first (`./build-sbf.sh`). Nothing here touches a cluster.

mod common;

use std::collections::BTreeMap;

use base64::Engine;
use common::*;
use maker_run::http::Request;
use maker_state::Key;
use serde_json::{json, Value};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_message::Message;
use solana_signer::Signer;
use whether_perps_collateral::processor::SYSTEM_PROGRAM_ID;
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_services::chain::Chain;
use whether_perps_services::numbers::USDC;
use whether_perps_services::relayer::{token_account, Refusal, Relayer, Settings, PREPARED_SECS};
use whether_program_core::collateral as rules;
use whether_program_core::{Side, LOT_ONE};

/// What the faucet gives at a time in these tests.
const GIFT: i64 = 1_000 * USDC;

/// A stage with thirty markets listed, published and quoted by the house, and a relayer with
/// lamports and a stock of test tokens. The key is made here and holds nothing outside.
fn ready(name: &str) -> (Stage, Svm, Keypair) {
    let mut stage = Stage::new(name);
    let mut svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
    stage.set(&mut svm, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut svm);
    let relayer = Keypair::new();
    stock(&stage, &mut svm, &relayer.pubkey(), 10 * GIFT);
    (stage, svm, relayer)
}

fn settings(stage: &Stage) -> Settings {
    // each market's unit, as the price file gives it
    let units = stage.folder.join("units.json");
    std::fs::write(
        &units,
        json!({"rows": [
            {"target": "dallas_tavg", "anchor": "1W", "unit": "deg C"},
            {"target": "ercot_west_wind3", "anchor": "1W", "unit": "(m/s)^3"},
        ]})
        .to_string(),
    )
    .unwrap();
    Settings {
        prices: Some(units),
        faucet_tokens: GIFT,
        // every request reads the chain again: a test sees what it has just done
        fresh_secs: 0,
        // the tests' chain takes transactions as fast as they come
        send_gap_ms: 0,
        ..Settings::new("localnet", stage.house.pubkey(), stage.paths().registry)
    }
}

fn code<T: std::fmt::Debug>(answer: Result<T, Refusal>) -> (u16, &'static str) {
    let refusal = answer.expect_err("a refusal");
    (refusal.status, refusal.code)
}

/// A visitor's request to trade, as the page sends it.
fn trade(visitor: &Keypair, tenor: &str, side: &str, lots: i64, limit: Option<i64>) -> Value {
    json!({"trader": visitor.pubkey().to_string(), "kind": "trade", "market": "dallas_tavg",
           "tenor": tenor, "side": side, "lots": lots, "limit": limit})
}

/// What the visitor's browser does with a prepared transaction: sign its message. Then the
/// relayer sends it, and the test reads what it did.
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

fn lamports(svm: &mut Svm, address: &Address) -> u64 {
    svm.account(address).unwrap().map_or(0, |a| a.lamports)
}

#[test]
fn a_visitor_with_nothing_is_given_tokens_trades_and_closes() {
    let (stage, mut svm, key) = ready("relayer");
    let p = stage.program;
    let house = stage.house.pubkey();
    let mut relayer = Relayer::new(p, &key, settings(&stage));
    let visitor = Keypair::new();
    let who = visitor.pubkey();
    let week = registry(&stage.paths())
        .id(&Key::new("dallas_tavg", "1W"))
        .unwrap();

    // ── what the page reads first
    let info = relayer.info(&mut svm, 100).unwrap();
    assert_eq!(info["network"], "localnet");
    assert_eq!(info["relayer"], key.pubkey().to_string());
    assert_eq!(info["mint"], stage.mint.to_string());
    assert_eq!(info["faucet_tokens"], GIFT);
    let markets = relayer.markets(&mut svm, 100).unwrap();
    let rows = markets["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 30);
    let row = rows
        .iter()
        .find(|row| row["market"] == "dallas_tavg" && row["tenor"] == "1W")
        .unwrap();
    assert_eq!(row["unit"], "deg C");
    assert_eq!(row["mark"], 20_000_000);
    assert_eq!(row["initial_per_lot"], 120 * USDC);
    assert_eq!(row["maintenance_per_lot"], 60 * USDC);
    // one lot each way: either side of the house's fair value by its half spread
    assert_eq!(
        row["buy"],
        quoted(&mut svm, &p, &house, week, Side::Buy, LOT_ONE, 0)
    );
    assert_eq!(
        row["sell"],
        quoted(&mut svm, &p, &house, week, Side::Sell, LOT_ONE, 0)
    );
    assert!(row["buy"].as_i64() > row["sell"].as_i64());
    // in the order a page lists them: by market, then by how long the tenor is
    let order: Vec<(&str, u64)> = rows
        .iter()
        .map(|row| {
            (
                row["market"].as_str().unwrap(),
                row["days"].as_u64().unwrap(),
            )
        })
        .collect();
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted);

    // ── a visitor with nothing
    let account = relayer.account(&mut svm, 100, &who).unwrap();
    assert_eq!(account["balance"], Value::Null);
    assert_eq!(account["positions"], json!([]));
    assert_eq!(
        code(relayer.prepare(
            &mut svm,
            100,
            &trade(&visitor, "1W", "buy", 2 * LOT_ONE, None)
        )),
        (409, "no_tokens")
    );

    // ── the faucet: once, then not again until it is due and the tokens are spent
    let stock = token_account(&key.pubkey(), &stage.mint, &TOKEN_PROGRAM_ID);
    let gift = relayer.faucet(&mut svm, 100, &who).unwrap();
    assert_eq!(gift["tokens"], GIFT);
    let landed = relayer
        .landed(&mut svm, gift["signature"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        (landed["landed"].clone(), landed["ok"].clone()),
        (json!(true), json!(true))
    );
    let account = relayer.account(&mut svm, 101, &who).unwrap();
    assert_eq!(account["balance"], GIFT);
    let tokens = token_account(&who, &stage.mint, &TOKEN_PROGRAM_ID);
    assert_eq!(account["tokens"], tokens.to_string());
    assert_eq!(balance(&mut svm, &stock), 9 * GIFT);
    assert_eq!(code(relayer.faucet(&mut svm, 200, &who)), (429, "wait"));
    assert_eq!(
        code(relayer.faucet(&mut svm, 100 + 3_600, &who)),
        (409, "funded")
    );
    assert_eq!(
        code(relayer.faucet(&mut svm, 100, &key.pubkey())),
        (400, "trader")
    );
    assert_eq!(
        balance(&mut svm, &stock),
        9 * GIFT,
        "nothing more was given"
    );
    // the visitor holds tokens and still not one lamport
    assert_eq!(lamports(&mut svm, &who), 0);

    // ── a quote, and the trade it describes
    let quote = relayer
        .quote(
            &mut svm,
            110,
            &who,
            &Key::new("dallas_tavg", "1W"),
            Side::Buy,
            2 * LOT_ONE,
            None,
        )
        .unwrap();
    let price = quoted(&mut svm, &p, &house, week, Side::Buy, 2 * LOT_ONE, 0);
    assert_eq!(quote["price"], price);
    assert_eq!(
        (quote["filled"].clone(), quote["refused"].clone()),
        (json!(2 * LOT_ONE), json!(0))
    );
    let now = terms(&mut svm, &p, week);
    let fee = rules::requirement(now.published.fee_per_lot, 2 * LOT_ONE).unwrap();
    assert_eq!(quote["fee"], fee);
    assert_eq!(
        quote["pays"],
        240 * USDC + fee,
        "twelve daily moves a lot, and the fee"
    );
    assert_eq!(quote["receives"], 0);
    assert_eq!(quote["after"]["lots"], 2 * LOT_ONE);
    assert_eq!(quote["after"]["margin"], 240 * USDC);
    let liquidation = quote["after"]["liquidation"].as_i64().unwrap();
    assert!(liquidation < price, "a long is lost below its entry");

    let spent_before = lamports(&mut svm, &key.pubkey());
    // what a position's account must hold, as this chain itself works it out
    let rent = svm.svm.minimum_balance_for_rent_exemption(112);
    let prepared = relayer
        .prepare(
            &mut svm,
            110,
            &trade(&visitor, "1W", "buy", 2 * LOT_ONE, Some(price)),
        )
        .unwrap();
    assert_eq!(prepared["preview"], quote);
    assert_eq!(prepared["expires_in"], PREPARED_SECS);
    // the message the browser is shown: the relayer pays, the two sign, and it holds the
    // rent of the position sent to the visitor and then the visitor's own trade
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(prepared["message"].as_str().unwrap())
        .unwrap();
    let wanted = Message::new_with_blockhash(
        &[
            Instruction {
                program_id: SYSTEM_PROGRAM_ID,
                accounts: vec![
                    AccountMeta::new(key.pubkey(), true),
                    AccountMeta::new(who, false),
                ],
                data: [2u32.to_le_bytes().to_vec(), rent.to_le_bytes().to_vec()].concat(),
            },
            p.trade(
                &who,
                &tokens,
                &house,
                week,
                &TOKEN_PROGRAM_ID,
                Side::Buy,
                2 * LOT_ONE,
                Some(price),
                None,
            ),
        ],
        Some(&key.pubkey()),
        &Default::default(),
    );
    let mut wanted_bytes = wanted.serialize();
    // all but the blockhash, which is the chain's
    let at = 3 + 1 + 32 * wanted.account_keys.len();
    wanted_bytes[at..at + 32].copy_from_slice(&bytes[at..at + 32]);
    assert_eq!(bytes, wanted_bytes);
    assert_eq!(wanted.header.num_required_signatures, 2);
    assert_eq!(wanted.account_keys[0], key.pubkey());

    // a signature by anyone else is refused, and the transaction still waits for the right one
    let stranger = Keypair::new();
    let forged =
        base64::engine::general_purpose::STANDARD.encode(stranger.sign_message(&bytes).as_ref());
    assert_eq!(
        code(relayer.submit(
            &mut svm,
            111,
            &json!({"id": prepared["id"], "signature": forged})
        )),
        (403, "signature")
    );
    let landed = sign_and_send(&mut relayer, &mut svm, 112, &visitor, &prepared);
    assert_eq!(landed["ok"], true, "{landed}");
    assert_eq!(
        landed["fill"],
        json!({"lots": 2 * LOT_ONE, "price": price, "sold": false, "maker": house.to_string()})
    );
    // sent once: the same transaction is not waiting any more
    let again =
        base64::engine::general_purpose::STANDARD.encode(visitor.sign_message(&bytes).as_ref());
    assert_eq!(
        code(relayer.submit(
            &mut svm,
            113,
            &json!({"id": prepared["id"], "signature": again})
        )),
        (410, "expired")
    );

    // ── what is on the chain is what the quote said
    let held = position(&mut svm, &p, &who, &house, week).expect("a position");
    assert_eq!(
        (held.lots, held.entry, held.margin),
        (2 * LOT_ONE, price, 240 * USDC)
    );
    assert_eq!(balance(&mut svm, &tokens), GIFT - 240 * USDC - fee);
    // the visitor paid in test tokens only: the rent came from the relayer and went to the
    // position, and the relayer paid the fee of the transaction
    assert_eq!(lamports(&mut svm, &who), 0);
    assert_eq!(lamports(&mut svm, &p.position(&who, &house, week)), rent);
    let spent = spent_before - lamports(&mut svm, &key.pubkey());
    assert!(spent > rent && spent < rent + 50_000, "{spent}");

    let account = relayer.account(&mut svm, 120, &who).unwrap();
    let mine = account["positions"].as_array().unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0]["market"], "dallas_tavg");
    assert_eq!(mine[0]["tenor"], "1W");
    assert_eq!(mine[0]["lots"], 2 * LOT_ONE);
    assert_eq!(mine[0]["entry"], price);
    assert_eq!(mine[0]["liquidation"], liquidation);
    assert_eq!(mine[0]["liquidatable"], false);
    assert_eq!(mine[0]["maintenance"], 120 * USDC);
    // bought above the mark, so it shows the half spread it paid
    let pnl = rules::pnl(2 * LOT_ONE, price, 0, 20_000_000, 0, now.point_value).unwrap();
    assert_eq!(mine[0]["pnl"], pnl);
    assert_eq!(mine[0]["equity"], 240 * USDC + pnl);
    assert!(pnl < 0);

    // ── more margin, and some of it back
    let margin = |kind: &str, amount: i64| {
        json!({"trader": who.to_string(), "kind": kind, "market": "dallas_tavg",
               "tenor": "1W", "amount": amount})
    };
    let prepared = relayer
        .prepare(&mut svm, 130, &margin("add_margin", 50 * USDC))
        .unwrap();
    let landed = sign_and_send(&mut relayer, &mut svm, 131, &visitor, &prepared);
    assert_eq!(landed["ok"], true, "{landed}");
    let padded = position(&mut svm, &p, &who, &house, week).unwrap();
    assert_eq!(padded.margin, 290 * USDC);
    let account = relayer.account(&mut svm, 132, &who).unwrap();
    assert!(
        account["positions"][0]["liquidation"].as_i64().unwrap() < liquidation,
        "more margin puts the liquidation price further off"
    );
    let prepared = relayer
        .prepare(&mut svm, 133, &margin("remove_margin", 20 * USDC))
        .unwrap();
    let landed = sign_and_send(&mut relayer, &mut svm, 134, &visitor, &prepared);
    assert_eq!(landed["ok"], true, "{landed}");
    assert_eq!(
        position(&mut svm, &p, &who, &house, week).unwrap().margin,
        270 * USDC
    );
    // more than the position may give up is refused by the chain, and the page is told why
    let prepared = relayer
        .prepare(&mut svm, 135, &margin("remove_margin", 200 * USDC))
        .unwrap();
    let landed = sign_and_send(&mut relayer, &mut svm, 136, &visitor, &prepared);
    assert_eq!(landed["ok"], false);
    assert!(
        landed["reason"].as_str().unwrap().contains("margin"),
        "{landed}"
    );
    assert_eq!(
        position(&mut svm, &p, &who, &house, week).unwrap().margin,
        270 * USDC
    );
    assert_eq!(
        code(relayer.prepare(&mut svm, 137, &margin("add_margin", 0))),
        (400, "amount")
    );

    // ── a second trade in the same market needs no rent
    let prepared = relayer
        .prepare(&mut svm, 140, &trade(&visitor, "1W", "buy", LOT_ONE, None))
        .unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(prepared["message"].as_str().unwrap())
        .unwrap();
    // one instruction, the trade: the last byte before its body counts them
    let keys = bytes[3] as usize;
    assert_eq!(bytes[3 + 1 + 32 * keys + 32], 1);
    let landed = sign_and_send(&mut relayer, &mut svm, 141, &visitor, &prepared);
    assert_eq!(landed["ok"], true, "{landed}");
    assert_eq!(
        position(&mut svm, &p, &who, &house, week).unwrap().lots,
        3 * LOT_ONE
    );

    // ── the close: all of it sold, and the margin comes back with what it made or lost
    let before = balance(&mut svm, &tokens);
    let quote = relayer
        .quote(
            &mut svm,
            150,
            &who,
            &Key::new("dallas_tavg", "1W"),
            Side::Sell,
            3 * LOT_ONE,
            None,
        )
        .unwrap();
    assert_eq!(quote["after"], Value::Null);
    let prepared = relayer
        .prepare(
            &mut svm,
            150,
            &trade(&visitor, "1W", "sell", 3 * LOT_ONE, quote["price"].as_i64()),
        )
        .unwrap();
    let landed = sign_and_send(&mut relayer, &mut svm, 151, &visitor, &prepared);
    assert_eq!(landed["ok"], true, "{landed}");
    assert_eq!(landed["fill"]["sold"], true);
    assert_eq!(position(&mut svm, &p, &who, &house, week), None);
    let after = balance(&mut svm, &tokens);
    assert_eq!(
        after - before,
        quote["receives"].as_i64().unwrap() - quote["pays"].as_i64().unwrap()
    );
    let account = relayer.account(&mut svm, 152, &who).unwrap();
    assert_eq!(account["positions"], json!([]));
    assert_eq!(account["balance"], after);
    // bought and sold across the house's spread, with a fee each time: less than was given
    assert!(after < GIFT);
    clear(&stage.folder);
}

#[test]
fn what_the_relayer_will_not_do() {
    let (stage, mut svm, key) = ready("refusals");
    let mut tight = settings(&stage);
    tight.max_positions = 2;
    tight.relays_per_minute = 3;
    tight.max_lots = 5 * LOT_ONE;
    let mut relayer = Relayer::new(stage.program, &key, tight);
    let visitor = Keypair::new();
    let who = visitor.pubkey();
    let gift = relayer.faucet(&mut svm, 0, &who).unwrap();
    assert!(gift["signature"].is_string());

    // sizes, sides, markets and kinds it does not take
    for (request, wanted) in [
        (trade(&visitor, "1W", "buy", 0, None), (400, "size")),
        (
            trade(&visitor, "1W", "buy", 6 * LOT_ONE, None),
            (400, "size"),
        ),
        (trade(&visitor, "1W", "hold", LOT_ONE, None), (400, "side")),
        (trade(&visitor, "9Y", "buy", LOT_ONE, None), (404, "market")),
        (
            json!({"trader": who.to_string(), "kind": "withdraw", "market": "dallas_tavg",
                   "tenor": "1W"}),
            (400, "kind"),
        ),
        (
            json!({"trader": "nobody", "kind": "trade", "market": "dallas_tavg", "tenor": "1W"}),
            (400, "trader"),
        ),
        (
            json!({"trader": key.pubkey().to_string(), "kind": "trade", "market": "dallas_tavg",
                   "tenor": "1W", "side": "buy", "lots": LOT_ONE}),
            (400, "trader"),
        ),
        (
            json!({"trader": who.to_string(), "kind": "add_margin", "market": "dallas_tavg",
                   "tenor": "1W", "amount": USDC}),
            (409, "no_position"),
        ),
    ] {
        assert_eq!(
            code(relayer.prepare(&mut svm, 1, &request)),
            wanted,
            "{request}"
        );
    }
    // a limit the price is already past is refused before anything is signed
    assert_eq!(
        code(relayer.prepare(&mut svm, 1, &trade(&visitor, "1W", "buy", LOT_ONE, Some(1)))),
        (409, "limit")
    );
    // a trade that waits too long for its signature is gone
    let late = relayer
        .prepare(&mut svm, 2, &trade(&visitor, "1W", "buy", LOT_ONE, None))
        .unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(late["message"].as_str().unwrap())
        .unwrap();
    let signed =
        base64::engine::general_purpose::STANDARD.encode(visitor.sign_message(&bytes).as_ref());
    assert_eq!(
        code(relayer.submit(
            &mut svm,
            2 + PREPARED_SECS,
            &json!({"id": late["id"], "signature": signed})
        )),
        (410, "expired")
    );
    assert_eq!(
        code(relayer.submit(&mut svm, 3, &json!({"id": "none", "signature": signed}))),
        (410, "expired")
    );
    assert_eq!(
        code(relayer.submit(
            &mut svm,
            3,
            &json!({"id": late["id"], "signature": "short"})
        )),
        (400, "signature")
    );

    // it pays the rent of two markets for one visitor and not of a third
    for (at, tenor) in [(200u64, "1W"), (201, "2W")] {
        let prepared = relayer
            .prepare(&mut svm, at, &trade(&visitor, tenor, "buy", LOT_ONE, None))
            .unwrap();
        let landed = sign_and_send(&mut relayer, &mut svm, at, &visitor, &prepared);
        assert_eq!(landed["ok"], true, "{landed}");
    }
    assert_eq!(
        code(relayer.prepare(&mut svm, 202, &trade(&visitor, "1M", "buy", LOT_ONE, None))),
        (409, "positions")
    );
    // a market it has opened already is still the visitor's to trade
    let third = relayer
        .prepare(&mut svm, 203, &trade(&visitor, "1W", "sell", LOT_ONE, None))
        .unwrap();
    let landed = sign_and_send(&mut relayer, &mut svm, 203, &visitor, &third);
    assert_eq!(landed["ok"], true, "{landed}");
    // and that was the third it sent in this minute: the fourth waits for the next
    let fourth = relayer
        .prepare(&mut svm, 204, &trade(&visitor, "2W", "sell", LOT_ONE, None))
        .unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(fourth["message"].as_str().unwrap())
        .unwrap();
    let signed =
        base64::engine::general_purpose::STANDARD.encode(visitor.sign_message(&bytes).as_ref());
    let request = json!({"id": fourth["id"], "signature": signed});
    assert_eq!(code(relayer.submit(&mut svm, 204, &request)), (429, "busy"));
    // refused for being busy, it still waits, and goes when the minute has passed
    let sent = relayer.submit(&mut svm, 261, &request).unwrap();
    assert!(sent["signature"].is_string());

    // the faucet stops at what it gives in an hour, whoever asks
    let mut few = settings(&stage);
    few.faucet_hourly = 2;
    let mut relayer = Relayer::new(stage.program, &key, few);
    for at in [0u64, 1] {
        relayer
            .faucet(&mut svm, at, &Keypair::new().pubkey())
            .unwrap();
    }
    let third = Keypair::new().pubkey();
    assert_eq!(code(relayer.faucet(&mut svm, 2, &third)), (429, "busy"));
    assert!(relayer.faucet(&mut svm, 3_601, &third).is_ok());
    // and at an empty stock
    let mut large = settings(&stage);
    large.faucet_tokens = 1_000_000 * USDC;
    let mut relayer = Relayer::new(stage.program, &key, large);
    assert_eq!(
        code(relayer.faucet(&mut svm, 0, &Keypair::new().pubkey())),
        (503, "empty")
    );
    clear(&stage.folder);
}

#[test]
fn the_same_over_http() {
    let (stage, mut svm, key) = ready("http");
    let site = stage.folder.join("site");
    std::fs::create_dir_all(site.join("perps")).unwrap();
    std::fs::write(
        site.join("perps/index.html"),
        "<!doctype html><title>test</title>",
    )
    .unwrap();
    std::fs::write(site.join("perps/app.js"), "export {};").unwrap();
    let mut with_site = settings(&stage);
    with_site.site = Some(site);
    let mut relayer = Relayer::new(stage.program, &key, with_site);
    let visitor = Keypair::new();

    let mut ask = |method: &str, path: &str, query: &[(&str, &str)], body: Value| {
        let request = Request {
            method: method.into(),
            path: path.into(),
            query: query
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect::<BTreeMap<_, _>>(),
            body: if body.is_null() {
                Vec::new()
            } else {
                body.to_string().into_bytes()
            },
        };
        let response = relayer.handle(&mut svm, 10, &request);
        let json = serde_json::from_slice::<Value>(&response.body).unwrap_or(Value::Null);
        (response.status, response.content_type, json)
    };

    let (status, kind, health) = ask("GET", "/perps/api/health", &[], Value::Null);
    assert_eq!((status, health["ok"].clone()), (200, json!(true)));
    assert!(kind.starts_with("application/json"));
    let (status, _, markets) = ask("GET", "/perps/api/markets", &[], Value::Null);
    assert_eq!(
        (status, markets["rows"].as_array().unwrap().len()),
        (200, 30)
    );
    let who = visitor.pubkey().to_string();
    let (status, _, gift) = ask("POST", "/perps/api/faucet", &[], json!({"trader": who}));
    assert_eq!(status, 200, "{gift}");
    let signature = gift["signature"].as_str().unwrap().to_string();
    let (status, _, landed) = ask(
        "GET",
        "/perps/api/landed",
        &[("signature", &signature)],
        Value::Null,
    );
    assert_eq!((status, landed["ok"].clone()), (200, json!(true)));
    let (_, _, unknown) = ask(
        "GET",
        "/perps/api/landed",
        &[("signature", "none")],
        Value::Null,
    );
    assert_eq!(unknown, json!({"landed": false}));
    let (status, _, account) = ask(
        "GET",
        "/perps/api/account",
        &[("trader", &who)],
        Value::Null,
    );
    assert_eq!((status, account["balance"].clone()), (200, json!(GIFT)));
    let (status, _, quote) = ask(
        "GET",
        "/perps/api/quote",
        &[
            ("trader", &who),
            ("market", "dallas_tavg"),
            ("tenor", "1W"),
            ("side", "sell"),
            ("lots", "1000"),
        ],
        Value::Null,
    );
    assert_eq!(status, 200, "{quote}");
    assert!(quote["after"]["lots"].as_i64().unwrap() < 0);
    assert!(
        quote["after"]["liquidation"].as_i64() > quote["price"].as_i64(),
        "a short is lost above its entry"
    );
    let (status, _, prepared) = ask(
        "POST",
        "/perps/api/prepare",
        &[],
        trade(&visitor, "1W", "sell", LOT_ONE, None),
    );
    assert_eq!(status, 200, "{prepared}");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(prepared["message"].as_str().unwrap())
        .unwrap();
    let signed =
        base64::engine::general_purpose::STANDARD.encode(visitor.sign_message(&bytes).as_ref());
    let (status, _, sent) = ask(
        "POST",
        "/perps/api/submit",
        &[],
        json!({"id": prepared["id"], "signature": signed}),
    );
    assert_eq!(status, 200, "{sent}");

    // what is not there, and what is asked the wrong way
    for (method, path, query, body, wanted) in [
        (
            "GET",
            "/perps/api/nothing",
            vec![],
            Value::Null,
            (404, "not_found"),
        ),
        (
            "POST",
            "/perps/api/markets",
            vec![],
            json!({}),
            (405, "method"),
        ),
        (
            "GET",
            "/perps/api/faucet",
            vec![],
            Value::Null,
            (405, "method"),
        ),
        (
            "GET",
            "/perps/api/account",
            vec![],
            Value::Null,
            (400, "trader"),
        ),
        (
            "GET",
            "/perps/api/quote",
            vec![("trader", who.as_str())],
            Value::Null,
            (400, "query"),
        ),
        (
            "POST",
            "/perps/api/prepare",
            vec![],
            Value::Null,
            (400, "body"),
        ),
    ] {
        let (status, _, refused) = ask(method, path, &query, body);
        assert_eq!(
            (status, refused["error"].as_str().unwrap()),
            wanted,
            "{method} {path}"
        );
        assert!(refused["message"].is_string());
    }

    // the screen's own files, and nothing outside its folder
    let (status, kind, _) = ask("GET", "/perps/", &[], Value::Null);
    assert_eq!((status, kind), (200, "text/html; charset=utf-8"));
    let (status, kind, _) = ask("GET", "/perps/app.js", &[], Value::Null);
    assert_eq!((status, kind), (200, "text/javascript; charset=utf-8"));
    for path in ["/perps/../registry.json", "/perps/missing.js", "/.hidden"] {
        assert_eq!(ask("GET", path, &[], Value::Null).0, 404, "{path}");
    }
    assert_eq!(ask("POST", "/perps/", &[], json!({})).0, 404);
    clear(&stage.folder);
}

#[test]
fn a_reading_of_the_chain_stands_while_no_transaction_names_the_program() {
    let (stage, mut svm, key) = ready("standing");
    let p = stage.program;
    let mut kept = settings(&stage);
    kept.fresh_secs = 10;
    let mut relayer = Relayer::new(p, &key, kept);
    let week = registry(&stage.paths())
        .id(&Key::new("dallas_tavg", "1W"))
        .unwrap();
    let mut chain = Counting::new(&mut svm);

    // the first request reads the chain: every account of the program in one request, what
    // every maker's pool and the fund hold in one more, and the slot
    let first = relayer.markets(&mut chain, 100).unwrap();
    assert_eq!(chain.take(), ["newest", "owned", "accounts", "slot"]);
    // for ten seconds the reading is used as it is
    assert_eq!(relayer.markets(&mut chain, 109).unwrap(), first);
    assert!(chain.take().is_empty());
    // after that it is asked whether anything has named the program. Nothing has, so the
    // reading stands, and only the slot is read again.
    for now in [110, 120, 130] {
        assert_eq!(
            relayer.markets(&mut chain, now).unwrap()["rows"],
            first["rows"]
        );
        assert_eq!(chain.take(), ["newest", "slot"]);
    }

    // someone trades past the relayer: the next request after ten seconds reads it all again
    let buy = p.trade(
        &stage.trader.pubkey(),
        &stage.tokens_of(&stage.trader),
        &stage.house.pubkey(),
        week,
        &TOKEN_PROGRAM_ID,
        Side::Buy,
        LOT_ONE,
        None,
        None,
    );
    chain
        .chain
        .send(&[buy], &stage.trader, &[])
        .unwrap()
        .ok()
        .unwrap();
    let after = relayer.markets(&mut chain, 140).unwrap();
    assert_eq!(chain.take(), ["newest", "owned", "accounts", "slot"]);
    assert_ne!(
        after["rows"], first["rows"],
        "the house's quotes moved with its inventory"
    );
    // and a reading is not used for more than five minutes whatever the chain says
    assert_eq!(
        relayer.markets(&mut chain, 430).unwrap()["rows"],
        after["rows"]
    );
    assert_eq!(chain.take(), ["newest", "slot"]);
    relayer.markets(&mut chain, 440).unwrap();
    assert_eq!(chain.take(), ["newest", "owned", "accounts", "slot"]);
    clear(&stage.folder);
}
