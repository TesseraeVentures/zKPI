//! A partner at the relayer, against the program's SBF build on an SVM in this process: an
//! API key, sub-accounts whose keys the test holds as their owners would, one hedge prepared
//! for all of them in one request and signed by each, the stream that tells what happened,
//! and the statement the fee ledger wrote. Build the program first (`./build-sbf.sh`).
//! Nothing here touches a cluster, and every key is made here and holds nothing.

mod common;

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;
use std::rc::Rc;

use base64::Engine;
use common::*;
use maker_run::http::Request;
use maker_run::link::Outgoing;
use maker_state::Key;
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_services::chain::Chain;
use whether_perps_services::net::{Asked, Reply};
use whether_perps_services::numbers::USDC;
use whether_perps_services::partner_admin;
use whether_perps_services::relayer::{Relayer, Settings, GIVE_UP_MS, PREPARED_SECS};
use whether_perps_services::ws;
use whether_program_core::{Side, LOT_ONE};

const GIFT: i64 = 1_000 * USDC;

/// A stage with thirty markets the house quotes and a relayer with a stock of test tokens.
fn ready(name: &str) -> (Stage, Svm, Keypair) {
    let mut stage = Stage::new(name);
    let mut svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
    stage.set(&mut svm, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut svm);
    let relayer = Keypair::new();
    stock(&stage, &mut svm, &relayer.pubkey(), 40 * GIFT);
    // orders prepared together share a blockhash, which a chain keeps good for about a minute
    svm.lasting_blockhash = true;
    (stage, svm, relayer)
}

/// The folder the operator's command writes, and the one the fee ledger writes: here a
/// fixture of the shape the ledger's statements have.
fn folders(stage: &Stage) -> (PathBuf, PathBuf) {
    let partners = stage.folder.join("partners");
    std::fs::create_dir_all(&partners).unwrap();
    let ledger = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ledger");
    (partners, ledger)
}

fn settings(stage: &Stage) -> Settings {
    let (partners, ledger) = folders(stage);
    Settings {
        faucet_tokens: GIFT,
        // every request reads the chain again: a test sees what it has just done
        fresh_secs: 0,
        // the tests' chain takes transactions as fast as they come
        send_gap_ms: 0,
        partners: Some(partners),
        ledger: Some(ledger),
        ..Settings::new("localnet", stage.house.pubkey(), stage.paths().registry)
    }
}

/// The operator's command, as `perps-partner` runs it. Returns its last line, which is the
/// key where one was issued.
fn operator(stage: &Stage, command: &str) -> String {
    let dir = folders(stage).0;
    let words: Vec<String> = command
        .replace("DIR", dir.to_str().unwrap())
        .split_whitespace()
        .map(str::to_string)
        .collect();
    partner_admin::run(&words, 1_795_000_000)
        .unwrap_or_else(|error| panic!("{command}: {error}"))
        .pop()
        .unwrap()
}

fn addresses(keys: &[Keypair]) -> String {
    keys.iter()
        .map(|key| key.pubkey().to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// One request over HTTP, with a key if one is given: its status and its answer.
fn ask(
    relayer: &mut Relayer,
    chain: &mut dyn Chain,
    now: u64,
    key: Option<&str>,
    method: &str,
    path: &str,
    body: Value,
) -> (u16, Value) {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let request = Request {
        method: method.into(),
        path: format!("/perps/api/{path}"),
        query: query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect::<BTreeMap<_, _>>(),
        body: if body.is_null() {
            Vec::new()
        } else {
            body.to_string().into_bytes()
        },
    };
    let mut asked = Asked::plain(request);
    if let Some(key) = key {
        asked = asked.with("Authorization", &format!("Bearer {key}"));
    }
    match relayer.handle_asked(chain, now, &asked) {
        Reply::Answer(response) => (
            response.status,
            serde_json::from_slice(&response.body).unwrap_or(Value::Null),
        ),
        Reply::Stream => panic!("{path} became a stream"),
    }
}

/// What an end client's key does with a message prepared for it: sign it.
fn sign(key: &Keypair, prepared: &Value) -> String {
    let message = base64::engine::general_purpose::STANDARD
        .decode(prepared["message"].as_str().expect("a message"))
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(key.sign_message(&message).as_ref())
}

// ─── a stream's two ends, in this process ────────────────────────────────────

#[derive(Clone, Default)]
struct Wire {
    to_relayer: Rc<RefCell<VecDeque<u8>>>,
    to_client: Rc<RefCell<Vec<u8>>>,
    /// The client has gone: the relayer's end reads the end of the stream.
    hung_up: Rc<RefCell<bool>>,
}

/// The relayer's end: a socket that does not block.
struct RelayerEnd(Wire);

impl Read for RelayerEnd {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let mut waiting = self.0.to_relayer.borrow_mut();
        if waiting.is_empty() {
            return if *self.0.hung_up.borrow() {
                Ok(0)
            } else {
                Err(ErrorKind::WouldBlock.into())
            };
        }
        let count = into.len().min(waiting.len());
        for (at, byte) in waiting.drain(..count).enumerate() {
            into[at] = byte;
        }
        Ok(count)
    }
}

impl Write for RelayerEnd {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.to_client.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The client's end: what a browser's or a desk's WebSocket does.
struct Client {
    wire: Wire,
    reader: ws::Reader,
}

impl Client {
    fn connect(relayer: &mut Relayer, now_ms: u64) -> Self {
        let wire = Wire::default();
        relayer.attach(Box::new(RelayerEnd(wire.clone())), now_ms);
        Client {
            wire,
            reader: ws::Reader::new(false, 1 << 22),
        }
    }

    fn say(&self, value: Value) {
        let frame = ws::frame(ws::TEXT, value.to_string().as_bytes(), Some([7, 1, 8, 2]));
        self.wire.to_relayer.borrow_mut().extend(frame);
    }

    /// Everything the relayer has said since this was last asked.
    fn heard(&mut self) -> Vec<Value> {
        let bytes: Vec<u8> = std::mem::take(&mut self.wire.to_client.borrow_mut());
        self.reader.push(&bytes);
        let mut out = Vec::new();
        while let Some(message) = self.reader.message().expect("frames") {
            if let ws::Message::Text(text) = message {
                out.push(serde_json::from_str(&text).expect("JSON"));
            }
        }
        out
    }
}

fn of_type<'a>(heard: &'a [Value], kind: &str) -> Vec<&'a Value> {
    heard.iter().filter(|line| line["type"] == kind).collect()
}

// ─── the tests ───────────────────────────────────────────────────────────────

#[test]
fn a_partner_places_one_hedge_for_three_clients_in_one_request() {
    let (stage, mut svm, key) = ready("bulk");
    let p = stage.program;
    let house = stage.house.pubkey();
    let week = registry(&stage.paths())
        .id(&Key::new("dallas_tavg", "1W"))
        .unwrap();
    // The house's curve with a slope, so that the price moves as its inventory does: three
    // clients buying one after another do not all get the first one's price.
    let mut sloped = update(&prices("2026-11-21", 20.0));
    for entry in sloped.values_mut() {
        entry.slope = 2_000_000;
    }
    leave(
        &stage.paths(),
        &Outgoing::Update {
            sequence: 2,
            entries: sloped,
        },
    );
    assert_eq!(stage.link().step(&mut svm, T0 + 1, true).unwrap().0, 1);

    // ── the operator takes the partner on: one command, and the key it prints
    let clients: Vec<Keypair> = (0..3).map(|_| Keypair::new()).collect();
    let api_key = operator(
        &stage,
        &format!(
            "add --dir DIR --id example-mga --kind mga --accounts {}",
            addresses(&clients)
        ),
    );
    let key_of = Some(api_key.as_str());
    let mut relayer = Relayer::new(p, &key, settings(&stage));
    for (at, client) in clients.iter().enumerate() {
        relayer
            .faucet(&mut svm, 100 + at as u64, &client.pubkey())
            .unwrap();
    }

    // ── who the key says it is, and what it may do
    let (status, me) = ask(
        &mut relayer,
        &mut svm,
        200,
        key_of,
        "GET",
        "partner/me",
        Value::Null,
    );
    assert_eq!(status, 200, "{me}");
    assert_eq!(
        (me["id"].clone(), me["kind"].clone(), me["share"].clone()),
        (json!("example-mga"), json!("mga"), json!(0.3))
    );
    assert_eq!(me["accounts"].as_array().unwrap().len(), 3);
    assert_eq!(me["limits"]["bulk_most"], 20);

    // ── the stream: the partner's key, and the market it is about to hedge in
    let mut stream = Client::connect(&mut relayer, 200_000);
    stream.say(json!({"op": "auth", "key": api_key}));
    stream.say(json!({"op": "subscribe",
                      "markets": [{"market": "dallas_tavg", "tenor": "1W"}]}));
    relayer.tick(&mut svm, 200_500);
    let heard = stream.heard();
    assert_eq!(heard[0]["type"], "hello");
    assert_eq!(heard[0]["network"], "localnet");
    let authenticated = of_type(&heard, "authenticated")[0];
    assert_eq!(authenticated["id"], "example-mga");
    assert_eq!(authenticated["accounts"].as_array().unwrap().len(), 3);
    assert_eq!(of_type(&heard, "subscribed")[0]["markets"], 1);
    let marks = of_type(&heard, "mark");
    assert_eq!(marks.len(), 1, "the one market subscribed to, as it stands");
    assert_eq!(
        (marks[0]["market"].clone(), marks[0]["tenor"].clone()),
        (json!("dallas_tavg"), json!("1W"))
    );
    assert_eq!(marks[0]["mark"], 20_000_000);
    let first_buy = marks[0]["buy"].as_i64().unwrap();
    assert!(first_buy > marks[0]["sell"].as_i64().unwrap());
    assert!(
        of_type(&heard, "position").is_empty(),
        "no one holds anything yet"
    );

    // ── one hedge for all three, prepared in one request
    let order = json!({"kind": "trade", "market": "dallas_tavg", "tenor": "1W",
                       "side": "buy", "lots": 2 * LOT_ONE, "limit": null});
    let (status, prepared) = ask(
        &mut relayer,
        &mut svm,
        201,
        key_of,
        "POST",
        "partner/bulk/prepare",
        json!({"order": order, "accounts": "all"}),
    );
    assert_eq!(status, 200, "{prepared}");
    assert_eq!(prepared["expires_in"], PREPARED_SECS);
    let batch = prepared["batch"].as_str().unwrap().to_string();
    let items = prepared["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 3);
    let mut previews = Vec::new();
    for (item, client) in items.iter().zip(&clients) {
        assert_eq!(item["ok"], true, "{item}");
        assert_eq!(item["account"], client.pubkey().to_string());
        assert_eq!(item["preview"]["filled"], 2 * LOT_ONE);
        previews.push(item["preview"]["price"].as_i64().unwrap());
    }
    // each client's price is the house's after the client before: none is shown the first's
    assert!(
        previews[0] < previews[1] && previews[1] < previews[2],
        "{previews:?}"
    );
    assert_eq!(
        previews[0],
        quoted(&mut svm, &p, &house, week, Side::Buy, 2 * LOT_ONE, 0)
    );
    // each message is one client's own: the relayer pays, that client signs, and no other
    for (item, client) in items.iter().zip(&clients) {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(item["message"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            bytes[0], 2,
            "two signatures: the relayer's and the client's"
        );
        assert_eq!(&bytes[4..36], key.pubkey().as_ref());
        assert_eq!(&bytes[36..68], client.pubkey().as_ref());
    }
    let (_, status_now) = ask(
        &mut relayer,
        &mut svm,
        202,
        key_of,
        "GET",
        &format!("partner/bulk?batch={batch}"),
        Value::Null,
    );
    assert_eq!(status_now["done"], false);
    assert!(status_now["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["status"] == "waiting"));

    // ── each client signs its own, and one request submits the batch
    let signatures: Vec<Value> = items
        .iter()
        .zip(&clients)
        .map(|(item, client)| json!({"id": item["id"], "signature": sign(client, item)}))
        .collect();
    let (status, submitted) = ask(
        &mut relayer,
        &mut svm,
        203,
        key_of,
        "POST",
        "partner/bulk/submit",
        json!({"batch": batch, "signatures": signatures}),
    );
    assert_eq!(status, 200, "{submitted}");
    assert_eq!(submitted["refused"], json!([]));
    assert!(submitted["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["status"] == "queued" && item["signature"].is_string()));
    // nothing has been sent yet: the relayer sends them one at a time between requests
    for client in &clients {
        assert_eq!(position(&mut svm, &p, &client.pubkey(), &house, week), None);
    }
    for step in 0..6u64 {
        relayer.tick(&mut svm, 204_000 + step * 1_000);
    }

    // ── what landed, by sub-account
    let (_, done) = ask(
        &mut relayer,
        &mut svm,
        211,
        key_of,
        "GET",
        &format!("partner/bulk?batch={batch}"),
        Value::Null,
    );
    assert_eq!(done["done"], true, "{done}");
    let landed = done["items"].as_array().unwrap();
    for ((item, client), preview) in landed.iter().zip(&clients).zip(&previews) {
        assert_eq!(item["status"], "landed", "{item}");
        assert_eq!(item["account"], client.pubkey().to_string());
        assert_eq!(
            item["fill"],
            json!({"lots": 2 * LOT_ONE, "price": preview, "sold": false,
                   "maker": stage.house.pubkey().to_string()})
        );
        // on the chain, as the preview said
        let held = position(&mut svm, &p, &client.pubkey(), &house, week).expect("a position");
        assert_eq!((held.lots, held.entry), (2 * LOT_ONE, *preview));
        // and the client paid in test tokens only: it never held a lamport
        assert!(svm.account(&client.pubkey()).unwrap().is_none());
    }

    // ── the stream told all of it: each order sent and landed, each fill, each position
    let heard = stream.heard();
    let orders = of_type(&heard, "order");
    let statuses = |status: &str| {
        orders
            .iter()
            .filter(|line| line["status"] == status && line["batch"] == batch)
            .count()
    };
    assert_eq!((statuses("sent"), statuses("landed")), (3, 3), "{heard:?}");
    let fills = of_type(&heard, "fill");
    assert_eq!(fills.len(), 3, "{heard:?}");
    for ((fill, client), preview) in fills.iter().zip(&clients).zip(&previews) {
        assert_eq!(fill["account"], client.pubkey().to_string());
        assert_eq!(
            (
                fill["market"].clone(),
                fill["tenor"].clone(),
                fill["side"].clone()
            ),
            (json!("dallas_tavg"), json!("1W"), json!("buy"))
        );
        assert_eq!(
            (fill["lots"].clone(), fill["price"].clone()),
            (json!(2 * LOT_ONE), json!(preview))
        );
        assert!(fill["fee"].as_i64().unwrap() > 0 && fill["signature"].is_string());
    }
    let positions = of_type(&heard, "position");
    assert_eq!(positions.len(), 3, "{heard:?}");
    assert!(positions
        .iter()
        .all(|line| line["position"]["lots"] == 2 * LOT_ONE));
    // and the house's price for the next lot, which the three fills moved
    let moved = of_type(&heard, "mark");
    assert!(
        moved.last().unwrap()["buy"].as_i64().unwrap() > first_buy,
        "{moved:?}"
    );
    // more ticks say nothing more: every event is told once
    for step in 0..3u64 {
        relayer.tick(&mut svm, 212_000 + step * 1_000);
    }
    let again = stream.heard();
    assert!(again.iter().all(|line| line["type"] == "mark"), "{again:?}");

    // ── the partner's accounts, and its positions added up across them
    let (status, accounts) = ask(
        &mut relayer,
        &mut svm,
        220,
        key_of,
        "GET",
        "partner/accounts",
        Value::Null,
    );
    assert_eq!(status, 200, "{accounts}");
    let rows = accounts["accounts"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let mut balances = 0;
    for (row, client) in rows.iter().zip(&clients) {
        assert_eq!(row["account"], client.pubkey().to_string());
        assert_eq!(row["positions"].as_array().unwrap().len(), 1);
        let tokens = stage_tokens(&stage, client);
        assert_eq!(row["balance"], balance(&mut svm, &tokens));
        balances += row["balance"].as_i64().unwrap();
    }
    let markets = accounts["markets"].as_array().unwrap();
    assert_eq!(markets.len(), 1);
    assert_eq!(
        (markets[0]["market"].clone(), markets[0]["tenor"].clone()),
        (json!("dallas_tavg"), json!("1W"))
    );
    assert_eq!(markets[0]["accounts"], 3);
    assert_eq!(
        (
            markets[0]["long"].clone(),
            markets[0]["short"].clone(),
            markets[0]["net"].clone()
        ),
        (json!(6 * LOT_ONE), json!(0), json!(6 * LOT_ONE))
    );
    assert_eq!(markets[0]["margin"], 3 * 240 * USDC);
    assert_eq!(accounts["totals"]["margin"], 3 * 240 * USDC);
    assert_eq!(accounts["totals"]["positions"], 3);
    assert_eq!(accounts["totals"]["balance"], balances);

    // ── the statement: what the ledger wrote for this partner, as it wrote it
    let (status, statement) = ask(
        &mut relayer,
        &mut svm,
        221,
        key_of,
        "GET",
        "partner/statement",
        Value::Null,
    );
    assert_eq!(status, 200, "{statement}");
    let fixture: Value = serde_json::from_slice(
        &std::fs::read(folders(&stage).1.join("partners/example-mga.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(statement["statement"], fixture);
    assert_eq!(statement["statement"]["share_rate"], 0.3);
    assert_eq!(statement["statement"]["revenue_share"], 11_040_000);
    assert!(statement["written"].as_u64().unwrap() > 0);
    clear(&stage.folder);
}

/// A client's token account, where the token tools put it.
fn stage_tokens(stage: &Stage, client: &Keypair) -> solana_address::Address {
    whether_perps_services::relayer::token_account(&client.pubkey(), &stage.mint, &TOKEN_PROGRAM_ID)
}

#[test]
fn what_a_key_may_and_may_not_do() {
    let (stage, mut svm, key) = ready("keys");
    let clients: Vec<Keypair> = (0..2).map(|_| Keypair::new()).collect();
    let other_client = Keypair::new();
    let desk_key_pair = Keypair::new();
    let mga = operator(
        &stage,
        &format!(
            "add --dir DIR --id example-mga --kind mga --accounts {}",
            addresses(&clients)
        ),
    );
    let broker = operator(
        &stage,
        &format!(
            "add --dir DIR --id example-broker --kind introducing_broker --accounts {}",
            other_client.pubkey()
        ),
    );
    let desk = operator(
        &stage,
        &format!(
            "add-desk --dir DIR --id a-desk --accounts {}",
            desk_key_pair.pubkey()
        ),
    );
    let mut tight = settings(&stage);
    tight.key_requests_per_minute = 12;
    tight.key_relays_per_minute = 2;
    tight.bulk_most = 3;
    // a ledger folder of the test's own, with a statement that is not the partner's it is
    // filed under
    let ledger = stage.folder.join("ledger");
    std::fs::create_dir_all(ledger.join("partners")).unwrap();
    std::fs::write(
        ledger.join("partners/example-broker.json"),
        json!({"partner": "example-mga", "revenue_share": 1}).to_string(),
    )
    .unwrap();
    tight.ledger = Some(ledger.clone());
    let mut relayer = Relayer::new(stage.program, &key, tight);
    for (at, client) in clients
        .iter()
        .chain([&other_client, &desk_key_pair])
        .enumerate()
    {
        relayer
            .faucet(&mut svm, at as u64, &client.pubkey())
            .unwrap();
    }
    let trade = |who: &Keypair, tenor: &str| {
        json!({"trader": who.pubkey().to_string(), "kind": "trade", "market": "dallas_tavg",
               "tenor": tenor, "side": "buy", "lots": LOT_ONE, "limit": null})
    };
    let mut code = |now: u64, key: Option<&str>, method: &str, path: &str, body: Value| {
        let (status, answer) = ask(&mut relayer, &mut svm, now, key, method, path, body);
        (status, answer["error"].as_str().unwrap_or("").to_string())
    };

    // ── no key, and a key that is not one
    for path in [
        "partner/me",
        "partner/accounts",
        "partner/statement",
        "partner/bulk?batch=x",
    ] {
        assert_eq!(
            code(100, None, "GET", path, Value::Null),
            (401, "key".into()),
            "{path}"
        );
    }
    assert_eq!(
        code(100, None, "POST", "partner/bulk/prepare", json!({})),
        (401, "key".into())
    );
    // a wrong key is refused whatever is asked, the screen's own addresses too
    for wrong in ["wk_guess", "", "nothing", &mga[..mga.len() - 1]] {
        let bearer = Some(wrong).filter(|key| !key.is_empty());
        if bearer.is_some() {
            assert_eq!(
                code(100, bearer, "GET", "markets", Value::Null),
                (401, "key".into()),
                "{wrong}"
            );
        }
    }
    // the screen's addresses answer as before to whoever has no key
    assert_eq!(code(100, None, "GET", "markets", Value::Null).0, 200);
    assert_eq!(
        code(100, None, "GET", "partner/nothing", Value::Null),
        (401, "key".into())
    );
    assert_eq!(
        code(100, Some(&mga), "GET", "partner/nothing", Value::Null),
        (404, "not_found".into())
    );
    assert_eq!(
        code(100, Some(&mga), "POST", "partner/me", json!({})),
        (405, "method".into())
    );

    // ── a key prepares for its own addresses and for no one else's
    assert_eq!(
        code(
            101,
            Some(&mga),
            "POST",
            "prepare",
            trade(&other_client, "1W")
        ),
        (403, "not_yours".into())
    );
    assert_eq!(
        code(101, Some(&mga), "POST", "prepare", trade(&clients[0], "1W")).0,
        200
    );
    assert_eq!(
        code(
            101,
            Some(&desk),
            "POST",
            "prepare",
            trade(&desk_key_pair, "1W")
        )
        .0,
        200
    );
    // without a key the screen prepares for any visitor, as it always did
    assert_eq!(
        code(101, None, "POST", "prepare", trade(&other_client, "1W")).0,
        200
    );

    // ── statements: each partner its own, a desk none
    assert_eq!(
        code(102, Some(&desk), "GET", "partner/statement", Value::Null),
        (404, "no_statement".into())
    );
    assert_eq!(
        code(102, Some(&mga), "GET", "partner/statement", Value::Null),
        (404, "no_statement".into()),
        "the ledger has written none for it here"
    );
    // a file under the broker's name that is another partner's statement is not served
    assert_eq!(
        code(102, Some(&broker), "GET", "partner/statement", Value::Null),
        (502, "statement".into())
    );
    std::fs::write(
        ledger.join("partners/example-broker.json"),
        json!({"partner": "example-broker", "revenue_share": 7}).to_string(),
    )
    .unwrap();
    assert_eq!(
        code(102, Some(&broker), "GET", "partner/statement", Value::Null).0,
        200
    );

    // ── a key's requests are counted for that key alone
    let mut asked = 0;
    while code(103, Some(&desk), "GET", "partner/me", Value::Null).0 == 200 {
        asked += 1;
        assert!(asked < 100, "the key is never stopped");
    }
    assert_eq!(asked, 12 - 2, "twelve a minute, and two were asked above");
    assert_eq!(
        code(103, Some(&desk), "GET", "partner/me", Value::Null),
        (429, "key_busy".into())
    );
    // the other keys are not slowed by it, and neither is the screen
    assert_eq!(
        code(103, Some(&broker), "GET", "partner/me", Value::Null).0,
        200
    );
    assert_eq!(code(103, None, "GET", "markets", Value::Null).0, 200);
    // a minute on, it may ask again
    assert_eq!(
        code(164, Some(&desk), "GET", "partner/me", Value::Null).0,
        200
    );

    // ── bulk: what is refused whole, and what is refused order by order
    let order = json!({"kind": "trade", "market": "dallas_tavg", "tenor": "1W", "side": "buy",
                       "lots": LOT_ONE, "limit": null});
    let with = |account: &Keypair, change: Value| {
        let mut one = order.clone();
        one["account"] = json!(account.pubkey().to_string());
        for (name, value) in change.as_object().unwrap() {
            one[name] = value.clone();
        }
        one
    };
    for (body, wanted) in [
        (json!({}), "orders"),
        (json!({"orders": []}), "orders"),
        (json!({"order": order, "accounts": "everyone"}), "orders"),
        (json!({"orders": [order, order, order, order]}), "orders"),
    ] {
        let (status, answer) = ask(
            &mut relayer,
            &mut svm,
            300,
            Some(&mga),
            "POST",
            "partner/bulk/prepare",
            body.clone(),
        );
        assert_eq!(
            (status, answer["error"].as_str().unwrap()),
            (400, wanted),
            "{body}"
        );
    }
    let (status, mixed) = ask(
        &mut relayer,
        &mut svm,
        300,
        Some(&mga),
        "POST",
        "partner/bulk/prepare",
        json!({"orders": [
            with(&clients[0], json!({})),
            with(&other_client, json!({})),
            with(&clients[0], json!({})),
        ]}),
    );
    assert_eq!(status, 200, "{mixed}");
    let lines = mixed["items"].as_array().unwrap();
    assert_eq!(lines[0]["ok"], true);
    assert_eq!(
        (lines[1]["ok"].clone(), lines[1]["error"].clone()),
        (json!(false), json!("not_yours")),
        "another partner's client"
    );
    assert_eq!(lines[2]["error"], "duplicate");
    let (_, more) = ask(
        &mut relayer,
        &mut svm,
        300,
        Some(&mga),
        "POST",
        "partner/bulk/prepare",
        json!({"orders": [
            with(&clients[1], json!({"side": "hold"})),
            with(&clients[1], json!({"tenor": "9Y"})),
            json!({"account": "nobody", "kind": "trade"}),
        ]}),
    );
    let errors: Vec<&str> = more["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line["error"].as_str().unwrap())
        .collect();
    assert_eq!(errors, ["side", "market", "trader"]);

    // ── a batch is its own partner's, and a signature must be its own client's
    let batch = mixed["batch"].as_str().unwrap();
    let id = lines[0]["id"].clone();
    let (status, _) = ask(
        &mut relayer,
        &mut svm,
        301,
        Some(&broker),
        "GET",
        &format!("partner/bulk?batch={batch}"),
        Value::Null,
    );
    assert_eq!(
        status, 404,
        "another partner's batch is not there for this one"
    );
    let (status, _) = ask(
        &mut relayer,
        &mut svm,
        301,
        Some(&broker),
        "POST",
        "partner/bulk/submit",
        json!({"batch": batch, "signatures": []}),
    );
    assert_eq!(status, 404);
    let (status, forged) = ask(
        &mut relayer,
        &mut svm,
        301,
        Some(&mga),
        "POST",
        "partner/bulk/submit",
        json!({"batch": batch, "signatures": [
            {"id": id, "signature": sign(&clients[1], &lines[0])},
            {"id": "none", "signature": sign(&clients[0], &lines[0])},
            {"id": id, "signature": "short"},
        ]}),
    );
    assert_eq!(status, 200, "{forged}");
    let refused: Vec<&str> = forged["refused"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line["error"].as_str().unwrap())
        .collect();
    assert_eq!(refused, ["signature", "expired", "signature"]);
    assert_eq!(
        forged["items"][0]["status"], "waiting",
        "it still waits for the right one"
    );
    // an order of a bulk request is sent with the others, and not through the screen's submit
    let (status, alone) = ask(
        &mut relayer,
        &mut svm,
        301,
        Some(&mga),
        "POST",
        "submit",
        json!({"id": id, "signature": sign(&clients[0], &lines[0])}),
    );
    assert_eq!((status, alone["error"].as_str().unwrap()), (409, "batch"));
    // the right signature puts it in the row
    let (_, taken) = ask(
        &mut relayer,
        &mut svm,
        302,
        Some(&mga),
        "POST",
        "partner/bulk/submit",
        json!({"batch": batch,
               "signatures": [{"id": id, "signature": sign(&clients[0], &lines[0])}]}),
    );
    assert_eq!(taken["refused"], json!([]));
    assert_eq!(taken["items"][0]["status"], "queued");
    // signed twice is not sent twice: the order is no longer waiting
    let (_, twice) = ask(
        &mut relayer,
        &mut svm,
        302,
        Some(&mga),
        "POST",
        "partner/bulk/submit",
        json!({"batch": batch,
               "signatures": [{"id": id, "signature": sign(&clients[0], &lines[0])}]}),
    );
    assert_eq!(twice["refused"][0]["error"], "expired");
    relayer.tick(&mut svm, 303_000);
    relayer.tick(&mut svm, 306_000);
    let (_, done) = ask(
        &mut relayer,
        &mut svm,
        307,
        Some(&mga),
        "GET",
        &format!("partner/bulk?batch={batch}"),
        Value::Null,
    );
    assert_eq!(done["done"], true, "{done}");
    let statuses: Vec<&str> = done["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["landed", "refused", "refused"]);

    // ── a key's relays are counted for that key: two a minute here
    let (_, three) = ask(
        &mut relayer,
        &mut svm,
        400,
        Some(&mga),
        "POST",
        "partner/bulk/prepare",
        json!({"orders": [
            with(&clients[0], json!({"tenor": "2W"})),
            with(&clients[1], json!({"tenor": "2W"})),
            with(&clients[1], json!({"tenor": "1M"})),
        ]}),
    );
    let lines = three["items"].as_array().unwrap();
    let owners = [&clients[0], &clients[1], &clients[1]];
    let signatures: Vec<Value> = lines
        .iter()
        .zip(owners)
        .map(|(line, owner)| json!({"id": line["id"], "signature": sign(owner, line)}))
        .collect();
    let batch = three["batch"].as_str().unwrap();
    let (_, limited) = ask(
        &mut relayer,
        &mut svm,
        401,
        Some(&mga),
        "POST",
        "partner/bulk/submit",
        json!({"batch": batch, "signatures": signatures}),
    );
    let statuses: Vec<&str> = limited["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["queued", "queued", "waiting"], "{limited}");
    assert_eq!(limited["refused"][0]["error"], "busy");
    // the third is never sent: its time runs out while it waits, and it is said so
    for step in 0..4u64 {
        relayer.tick(&mut svm, 402_000 + step * 2_000);
    }
    let (_, late) = ask(
        &mut relayer,
        &mut svm,
        400 + PREPARED_SECS,
        Some(&mga),
        "GET",
        &format!("partner/bulk?batch={batch}"),
        Value::Null,
    );
    let statuses: Vec<&str> = late["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["landed", "landed", "expired"], "{late}");
    assert_eq!(late["done"], true);
    let (_, too_late) = ask(
        &mut relayer,
        &mut svm,
        400 + PREPARED_SECS,
        Some(&mga),
        "POST",
        "partner/bulk/submit",
        json!({"batch": batch, "signatures": [signatures[2]]}),
    );
    assert_eq!(too_late["refused"][0]["error"], "expired");
    clear(&stage.folder);
}

#[test]
fn nothing_is_sent_twice_and_what_the_chain_does_not_show_is_said_so() {
    let (stage, mut svm, key) = ready("once");
    let p = stage.program;
    let house = stage.house.pubkey();
    let clients: Vec<Keypair> = (0..2).map(|_| Keypair::new()).collect();
    let api_key = operator(
        &stage,
        &format!(
            "add --dir DIR --id example-mga --kind mga --accounts {}",
            addresses(&clients)
        ),
    );
    let key_of = Some(api_key.as_str());
    let mut relayer = Relayer::new(p, &key, settings(&stage));
    for (at, client) in clients.iter().enumerate() {
        relayer
            .faucet(&mut svm, at as u64, &client.pubkey())
            .unwrap();
    }
    let week = registry(&stage.paths())
        .id(&Key::new("dallas_tavg", "1W"))
        .unwrap();
    let price = quoted(&mut svm, &p, &house, week, Side::Buy, LOT_ONE, 0);
    // two orders with a limit at the price as it stands
    let order = json!({"kind": "trade", "market": "dallas_tavg", "tenor": "1W", "side": "buy",
                       "lots": LOT_ONE, "limit": price});
    let (status, prepared) = ask(
        &mut relayer,
        &mut svm,
        100,
        key_of,
        "POST",
        "partner/bulk/prepare",
        json!({"order": order, "accounts": "all"}),
    );
    assert_eq!(status, 200, "{prepared}");
    let items = prepared["items"].as_array().unwrap().clone();
    assert!(items.iter().all(|item| item["ok"] == true), "{prepared}");
    let batch = prepared["batch"].as_str().unwrap().to_string();
    // before they are signed the house moves its price up, past the limit both carry
    let mut dearer = update(&prices("2026-11-21", 20.0));
    for entry in dearer.values_mut() {
        entry.fair = maker_log::decimal::Price(entry.fair.0 + 1_000_000);
    }
    leave(
        &stage.paths(),
        &Outgoing::Update {
            sequence: 2,
            entries: dearer,
        },
    );
    assert_eq!(stage.link().step(&mut svm, T0 + 1, true).unwrap().0, 1);

    let signatures: Vec<Value> = items
        .iter()
        .zip(&clients)
        .map(|(item, client)| json!({"id": item["id"], "signature": sign(client, item)}))
        .collect();
    let mut stream = Client::connect(&mut relayer, 100_000);
    stream.say(json!({"op": "auth", "key": api_key}));
    relayer.tick(&mut svm, 100_500);
    stream.heard();
    ask(
        &mut relayer,
        &mut svm,
        101,
        key_of,
        "POST",
        "partner/bulk/submit",
        json!({"batch": batch, "signatures": signatures}),
    );
    let mut chain = Counting::new(&mut svm);
    for step in 0..8u64 {
        relayer.tick(&mut chain, 102_000 + step * 1_000);
    }
    let asked = chain.take();
    // each was handed to the chain once, and never again after the chain refused it
    assert_eq!(
        asked.iter().filter(|name| **name == "post").count(),
        2,
        "{asked:?}"
    );
    let (_, done) = ask(
        &mut relayer,
        &mut svm,
        111,
        key_of,
        "GET",
        &format!("partner/bulk?batch={batch}"),
        Value::Null,
    );
    assert_eq!(done["done"], true);
    for item in done["items"].as_array().unwrap() {
        assert_eq!(item["status"], "failed", "{item}");
        assert!(item["reason"].as_str().unwrap().contains("limit"), "{item}");
        assert!(item["fill"].is_null());
    }
    for client in &clients {
        assert_eq!(position(&mut svm, &p, &client.pubkey(), &house, week), None);
    }
    let heard = stream.heard();
    let failed: Vec<&Value> = of_type(&heard, "order")
        .into_iter()
        .filter(|line| line["status"] == "failed")
        .collect();
    assert_eq!(failed.len(), 2, "{heard:?}");
    assert!(
        of_type(&heard, "fill").is_empty(),
        "nothing filled: {heard:?}"
    );

    // ── a transaction the chain never shows: said to be unconfirmed, and not sent again
    let (_, prepared) = ask(
        &mut relayer,
        &mut svm,
        200,
        key_of,
        "POST",
        "partner/bulk/prepare",
        json!({"order": {"kind": "trade", "market": "dallas_tavg", "tenor": "1W",
                         "side": "buy", "lots": LOT_ONE, "limit": null},
               "accounts": [clients[0].pubkey().to_string()]}),
    );
    let item = prepared["items"][0].clone();
    let batch = prepared["batch"].as_str().unwrap().to_string();
    ask(
        &mut relayer,
        &mut svm,
        201,
        key_of,
        "POST",
        "partner/bulk/submit",
        json!({"batch": batch,
               "signatures": [{"id": item["id"], "signature": sign(&clients[0], &item)}]}),
    );
    // a chain that takes the transaction and then never has it
    let mut lost = Losing {
        chain: &mut svm,
        posts: 0,
    };
    let mut now_ms = 202_000;
    while now_ms <= 202_000 + GIVE_UP_MS + 4_000 {
        // the partner's client keeps its connection alive, as the client library does
        stream.say(json!({"op": "ping"}));
        relayer.tick(&mut lost, now_ms);
        now_ms += 2_000;
    }
    assert_eq!(lost.posts, 1, "handed over once in two minutes of waiting");
    let (_, unknown) = ask(
        &mut relayer,
        &mut svm,
        400,
        key_of,
        "GET",
        &format!("partner/bulk?batch={batch}"),
        Value::Null,
    );
    assert_eq!(unknown["done"], true);
    assert_eq!(unknown["items"][0]["status"], "unconfirmed", "{unknown}");
    assert!(unknown["items"][0]["signature"].is_string());
    let heard = stream.heard();
    assert!(
        of_type(&heard, "order")
            .iter()
            .any(|line| line["status"] == "unconfirmed"),
        "{heard:?}"
    );
    clear(&stage.folder);
}

/// A chain that is handed transactions and never shows them: an RPC that answered and whose
/// node then dropped what it took.
struct Losing<'a> {
    chain: &'a mut dyn Chain,
    posts: usize,
}

impl Chain for Losing<'_> {
    fn slot(&mut self) -> whether_perps_services::Res<u64> {
        self.chain.slot()
    }
    fn account(
        &mut self,
        address: &solana_address::Address,
    ) -> whether_perps_services::Res<Option<whether_perps_services::chain::Account>> {
        self.chain.account(address)
    }
    fn program_accounts(
        &mut self,
        program: &solana_address::Address,
        head: &[u8],
        len: usize,
    ) -> whether_perps_services::Res<Vec<(solana_address::Address, Vec<u8>)>> {
        self.chain.program_accounts(program, head, len)
    }
    fn owned(
        &mut self,
        program: &solana_address::Address,
    ) -> whether_perps_services::Res<Vec<(solana_address::Address, Vec<u8>)>> {
        self.chain.owned(program)
    }
    fn newest(
        &mut self,
        address: &solana_address::Address,
    ) -> whether_perps_services::Res<Option<String>> {
        self.chain.newest(address)
    }
    fn token_accounts(
        &mut self,
        owner: &solana_address::Address,
        mint: &solana_address::Address,
    ) -> whether_perps_services::Res<Vec<solana_address::Address>> {
        self.chain.token_accounts(owner, mint)
    }
    fn blockhash(&mut self) -> whether_perps_services::Res<solana_hash::Hash> {
        self.chain.blockhash()
    }
    fn post(
        &mut self,
        transaction: &solana_transaction::Transaction,
    ) -> whether_perps_services::Res<String> {
        self.posts += 1;
        Ok(transaction.signatures[0].to_string())
    }
    fn submit(
        &mut self,
        _: &solana_transaction::Transaction,
    ) -> whether_perps_services::Res<whether_perps_services::chain::Landed> {
        Err("this chain loses what it is given".into())
    }
    fn mentions(
        &mut self,
        address: &solana_address::Address,
        from: u64,
    ) -> whether_perps_services::Res<Vec<(String, u64)>> {
        self.chain.mentions(address, from)
    }
    fn transaction(
        &mut self,
        signature: &str,
    ) -> whether_perps_services::Res<Option<whether_perps_services::chain::Landed>> {
        self.chain.transaction(signature)
    }
}

#[test]
fn the_stream_tells_a_keys_holder_of_margin_and_of_a_liquidation() {
    let (stage, mut svm, key) = ready("events");
    let p = stage.program;
    let house = stage.house.pubkey();
    let client = Keypair::new();
    let who = client.pubkey().to_string();
    let api_key = operator(
        &stage,
        &format!("add --dir DIR --id example-mga --kind mga --accounts {who}"),
    );
    let key_of = Some(api_key.as_str());
    let mut relayer = Relayer::new(p, &key, settings(&stage));
    relayer.faucet(&mut svm, 0, &client.pubkey()).unwrap();
    let week = registry(&stage.paths())
        .id(&Key::new("dallas_tavg", "1W"))
        .unwrap();

    // someone with no key listens to every market, and the partner to its own accounts
    let mut public = Client::connect(&mut relayer, 1_000);
    public.say(json!({"op": "subscribe", "markets": "all"}));
    let mut stream = Client::connect(&mut relayer, 1_000);
    stream.say(json!({"op": "auth", "key": api_key}));
    relayer.tick(&mut svm, 1_500);
    assert_eq!(of_type(&public.heard(), "mark").len(), 30);
    stream.heard();

    // ── one order with the key, through the screen's own two steps: the stream says what
    // became of it without being asked
    let send = |relayer: &mut Relayer, svm: &mut Svm, now: u64, request: Value| {
        let (status, prepared) = ask(relayer, svm, now, key_of, "POST", "prepare", request);
        assert_eq!(status, 200, "{prepared}");
        let (status, sent) = ask(
            relayer,
            svm,
            now,
            key_of,
            "POST",
            "submit",
            json!({"id": prepared["id"], "signature": sign(&client, &prepared)}),
        );
        assert_eq!(status, 200, "{sent}");
        sent["signature"].as_str().unwrap().to_string()
    };
    let bought = send(
        &mut relayer,
        &mut svm,
        2,
        json!({"trader": who, "kind": "trade", "market": "dallas_tavg", "tenor": "1W",
               "side": "buy", "lots": 2 * LOT_ONE, "limit": null}),
    );
    relayer.tick(&mut svm, 4_000);
    relayer.tick(&mut svm, 5_000);
    let heard = stream.heard();
    let order = of_type(&heard, "order")[0];
    assert_eq!(
        (
            order["status"].clone(),
            order["signature"].clone(),
            order["batch"].clone()
        ),
        (json!("landed"), json!(bought), Value::Null)
    );
    let fill = of_type(&heard, "fill")[0];
    assert_eq!(
        (fill["lots"].clone(), fill["signature"].clone()),
        (json!(2 * LOT_ONE), json!(bought))
    );
    let shown = of_type(&heard, "position")[0];
    assert_eq!(shown["position"]["margin"], 240 * USDC);
    assert_eq!(shown["account"], who);
    // the one with no key heard of the market and nothing of the account
    let others = public.heard();
    assert!(
        others.iter().all(|line| line["type"] == "mark"),
        "{others:?}"
    );

    // ── margin added: the program's own event, with its amount
    let added = send(
        &mut relayer,
        &mut svm,
        10,
        json!({"trader": who, "kind": "add_margin", "market": "dallas_tavg", "tenor": "1W",
               "amount": 10 * USDC}),
    );
    relayer.tick(&mut svm, 12_000);
    relayer.tick(&mut svm, 13_000);
    let heard = stream.heard();
    let margin = of_type(&heard, "margin")[0];
    assert_eq!(
        (
            margin["change"].clone(),
            margin["signature"].clone(),
            margin["tenor"].clone()
        ),
        (json!(10 * USDC), json!(added), json!("1W"))
    );
    assert_eq!(
        of_type(&heard, "position")[0]["position"]["margin"],
        250 * USDC
    );

    // ── a trade the client sends past the relayer is told too, from the chain
    let sell = p.trade(
        &client.pubkey(),
        &stage_tokens(&stage, &client),
        &house,
        week,
        &TOKEN_PROGRAM_ID,
        Side::Sell,
        LOT_ONE / 2,
        None,
        None,
    );
    // the client needs lamports to send one itself
    svm.svm.airdrop(&client.pubkey(), SOL).unwrap();
    svm.send(&[sell], &client, &[]).unwrap().ok().unwrap();
    relayer.tick(&mut svm, 20_000);
    let heard = stream.heard();
    let fill = of_type(&heard, "fill")[0];
    assert_eq!(
        (fill["side"].clone(), fill["lots"].clone()),
        (json!("sell"), json!(LOT_ONE / 2))
    );
    assert!(
        of_type(&heard, "order").is_empty(),
        "it was not this relayer's order"
    );
    assert_eq!(
        of_type(&heard, "position")[0]["position"]["lots"],
        3 * LOT_ONE / 2
    );

    // ── the price falls eight daily moves, and a keeper liquidates part of the position
    let second = prices("2026-11-22", 16.0);
    assert_eq!(publish(&stage, &mut svm, &second).published, 30);
    leave(
        &stage.paths(),
        &Outgoing::Update {
            sequence: 2,
            entries: update(&second),
        },
    );
    assert_eq!(stage.link().step(&mut svm, T0 + 4, true).unwrap().0, 1);
    let before = position(&mut svm, &p, &client.pubkey(), &house, week).unwrap();
    let did = keep(&mut svm, &p, &stage.keeper, &stage.tokens_of(&stage.keeper));
    assert_eq!(did.liquidations, 1, "{:?}", did.failed);
    let after = position(&mut svm, &p, &client.pubkey(), &house, week).expect("some is left");
    relayer.tick(&mut svm, 30_000);
    let heard = stream.heard();
    let liquidations = of_type(&heard, "liquidation");
    assert_eq!(liquidations.len(), 1, "{heard:?}");
    let liquidation = liquidations[0];
    assert_eq!(liquidation["account"], who);
    assert_eq!(
        liquidation["lots"],
        before.lots - after.lots,
        "the part closed, a long positive"
    );
    assert!(liquidation["price"].as_i64().unwrap() <= 16_000_000 - 125_000);
    assert!(liquidation["penalty"].as_i64().unwrap() > 0);
    let shown = of_type(&heard, "position");
    assert_eq!(shown.last().unwrap()["position"]["lots"], after.lots);
    assert_eq!(shown.last().unwrap()["position"]["margin"], after.margin);
    // and everyone subscribed heard the mark move
    let marks = public.heard();
    let dallas: Vec<&Value> = marks
        .iter()
        .filter(|line| line["market"] == "dallas_tavg" && line["tenor"] == "1W")
        .collect();
    assert_eq!(dallas.last().unwrap()["mark"], 16_000_000, "{dallas:?}");
    assert!(marks.iter().all(|line| line["type"] == "mark"));

    // ── the close: the position is told as gone
    send(
        &mut relayer,
        &mut svm,
        40,
        json!({"trader": who, "kind": "trade", "market": "dallas_tavg", "tenor": "1W",
               "side": "sell", "lots": after.lots, "limit": null}),
    );
    relayer.tick(&mut svm, 42_000);
    relayer.tick(&mut svm, 43_000);
    let heard = stream.heard();
    assert_eq!(of_type(&heard, "fill")[0]["side"], "sell");
    let gone = of_type(&heard, "position");
    assert_eq!(gone.last().unwrap()["position"], Value::Null);
    assert_eq!(gone.last().unwrap()["tenor"], "1W");
    clear(&stage.folder);
}

#[test]
fn what_the_stream_takes_and_refuses() {
    let (stage, mut svm, key) = ready("stream");
    let client = Keypair::new();
    let api_key = operator(
        &stage,
        &format!(
            "add --dir DIR --id example-mga --kind mga --accounts {}",
            client.pubkey()
        ),
    );
    let mut few = settings(&stage);
    few.stream_most = 2;
    let mut relayer = Relayer::new(stage.program, &key, few);
    let mut one = Client::connect(&mut relayer, 0);
    assert_eq!(relayer.streaming(), 1);

    // subscriptions add up and are taken away, and each market is told once as it stands
    one.say(json!({"op": "subscribe", "markets": [{"market": "dallas_tavg"}]}));
    relayer.tick(&mut svm, 100);
    let heard = one.heard();
    assert_eq!(
        of_type(&heard, "mark").len(),
        10,
        "every tenor of the market"
    );
    one.say(json!({"op": "subscribe", "markets": [
        {"market": "dallas_tavg", "tenor": "1W"}, {"market": "phoenix_tavg", "tenor": "1W"}]}));
    relayer.tick(&mut svm, 200);
    let heard = one.heard();
    let marks = of_type(&heard, "mark");
    assert_eq!(
        marks.len(),
        1,
        "only what the subscription added: {heard:?}"
    );
    assert_eq!(marks[0]["market"], "phoenix_tavg");
    one.say(json!({"op": "unsubscribe", "markets": "all"}));
    one.say(json!({"op": "ping"}));
    relayer.tick(&mut svm, 300);
    let heard = one.heard();
    assert_eq!(of_type(&heard, "unsubscribed")[0]["markets"], 0);
    assert_eq!(of_type(&heard, "pong").len(), 1);

    // what it does not take
    for (said, code) in [
        (json!({"op": "trade"}), "op"),
        (json!({"op": "subscribe", "markets": "some"}), "markets"),
        (
            json!({"op": "subscribe", "markets": [{"tenor": "1W"}]}),
            "markets",
        ),
        (json!({"op": "auth"}), "key"),
        (json!({"op": "auth", "key": "wk_guess"}), "key"),
        (json!([1, 2]), "op"),
    ] {
        one.say(said.clone());
        relayer.tick(&mut svm, 400);
        let heard = one.heard();
        assert_eq!(of_type(&heard, "error")[0]["code"], code, "{said}");
    }
    one.wire
        .to_relayer
        .borrow_mut()
        .extend(ws::frame(ws::TEXT, b"not json", Some([1, 1, 1, 1])));
    relayer.tick(&mut svm, 500);
    assert_eq!(of_type(&one.heard(), "error")[0]["code"], "message");
    // a ping is answered with its own payload
    one.wire
        .to_relayer
        .borrow_mut()
        .extend(ws::frame(ws::PING, b"abc", Some([1, 1, 1, 1])));
    relayer.tick(&mut svm, 600);
    let bytes: Vec<u8> = std::mem::take(&mut one.wire.to_client.borrow_mut());
    assert_eq!(bytes, ws::frame(ws::PONG, b"abc", None));

    // a key given on the stream is the same key: it counts toward what the key may ask
    one.say(json!({"op": "auth", "key": api_key}));
    relayer.tick(&mut svm, 1_700);
    assert_eq!(of_type(&one.heard(), "authenticated")[0]["kind"], "mga");

    // a key that is taken back stops working on the stream at the next reading
    let fresh = operator(&stage, "key --dir DIR --id example-mga --replace");
    relayer.tick(&mut svm, 2_700);
    let heard = one.heard();
    assert_eq!(of_type(&heard, "error")[0]["code"], "key", "{heard:?}");
    assert_eq!(relayer.streaming(), 0, "closed");
    let mut one = Client::connect(&mut relayer, 2_800);
    one.say(json!({"op": "auth", "key": api_key}));
    relayer.tick(&mut svm, 3_900);
    assert_eq!(
        of_type(&one.heard(), "error")[0]["code"],
        "key",
        "the old key"
    );
    one.say(json!({"op": "auth", "key": fresh}));
    relayer.tick(&mut svm, 4_000);
    assert_eq!(
        of_type(&one.heard(), "authenticated").len(),
        1,
        "the new one"
    );

    // no more connections than the relayer is set to hold: the third is told and closed
    let _two = Client::connect(&mut relayer, 4_100);
    let three = Client::connect(&mut relayer, 4_100);
    assert_eq!(relayer.streaming(), 2);
    let bytes = three.wire.to_client.borrow().clone();
    assert_eq!(bytes[0], 0x88, "a close frame");
    assert_eq!(&bytes[2..4], 1013u16.to_be_bytes());

    // a client that talks too fast is closed, one that sends what is not a frame is closed,
    // and one that goes away is forgotten
    for _ in 0..40 {
        one.say(json!({"op": "ping"}));
    }
    relayer.tick(&mut svm, 4_200);
    assert_eq!(relayer.streaming(), 1);
    let unmasked = Client::connect(&mut relayer, 4_300);
    unmasked
        .wire
        .to_relayer
        .borrow_mut()
        .extend(ws::text("{\"op\":\"ping\"}"));
    relayer.tick(&mut svm, 4_400);
    assert_eq!(relayer.streaming(), 1);
    let gone = Client::connect(&mut relayer, 4_500);
    assert_eq!(relayer.streaming(), 2);
    *gone.wire.hung_up.borrow_mut() = true;
    relayer.tick(&mut svm, 4_600);
    assert_eq!(relayer.streaming(), 1);
    // one that says nothing is pinged after half a minute and dropped after a minute and a half
    let mut quiet = Client::connect(&mut relayer, 5_000);
    quiet.heard();
    relayer.tick(&mut svm, 5_000 + 31_000);
    let bytes: Vec<u8> = std::mem::take(&mut quiet.wire.to_client.borrow_mut());
    assert_eq!(bytes, ws::frame(ws::PING, b"", None));
    relayer.tick(&mut svm, 5_000 + 91_000);
    assert_eq!(
        relayer.streaming(),
        0,
        "the quiet one, and the one that was there before it"
    );
    clear(&stage.folder);
}

#[test]
fn the_stream_asks_the_chain_no_more_than_one_open_page() {
    let (stage, mut svm, key) = ready("asks");
    let client = Keypair::new();
    let api_key = operator(
        &stage,
        &format!(
            "add --dir DIR --id example-mga --kind mga --accounts {}",
            client.pubkey()
        ),
    );
    let mut kept = settings(&stage);
    kept.fresh_secs = 10;
    let hour = 3_600u64;

    // ── a page left open for an hour: the markets and an account, every five seconds
    let mut relayer = Relayer::new(stage.program, &key, kept.clone());
    let mut chain = Counting::new(&mut svm);
    for second in (0..hour).step_by(5) {
        relayer.markets(&mut chain, 1_000 + second).unwrap();
    }
    let page = chain.take();
    // every ten seconds it asks whether anything has named the program, and the slot. Every
    // five minutes it reads the chain whole whatever the answer.
    assert_eq!(page.iter().filter(|name| **name == "newest").count(), 360);
    assert_eq!(page.iter().filter(|name| **name == "owned").count(), 12);
    // each whole reading asks for every maker's pool and the insurance fund in one request
    assert_eq!(page.iter().filter(|name| **name == "accounts").count(), 12);
    assert_eq!(page.len(), 744, "requests in an hour");

    // ── the stream for the same hour, with no page: one listener to every market and one
    // partner with its key, and the relayer looked at every second
    let mut relayer = Relayer::new(stage.program, &key, kept.clone());
    relayer.tick(&mut chain, 1_000_000);
    assert!(
        chain.take().is_empty(),
        "with no one connected it asks nothing"
    );
    let mut everyone = Client::connect(&mut relayer, 1_000_000);
    everyone.say(json!({"op": "subscribe", "markets": "all"}));
    let mut partner = Client::connect(&mut relayer, 1_000_000);
    partner.say(json!({"op": "auth", "key": api_key}));
    for second in 0..hour {
        // a client keeps its connection alive, as the client library does
        if second % 20 == 0 {
            everyone.say(json!({"op": "ping"}));
            partner.say(json!({"op": "ping"}));
        }
        relayer.tick(&mut chain, (1_000 + second) * 1_000);
    }
    let stream = chain.take();
    assert_eq!(stream, page, "the same requests, one for one");
    assert_eq!(
        of_type(&everyone.heard(), "mark").len(),
        30,
        "told once: nothing changed"
    );
    assert_eq!(of_type(&partner.heard(), "authenticated").len(), 1);

    // ── both at once ask what one of them does: they share one reading
    let mut relayer = Relayer::new(stage.program, &key, kept);
    let both = Client::connect(&mut relayer, 1_000_000);
    both.say(json!({"op": "subscribe", "markets": "all"}));
    for second in 0..hour {
        if second % 20 == 0 {
            both.say(json!({"op": "ping"}));
        }
        relayer.tick(&mut chain, (1_000 + second) * 1_000);
        if second % 5 == 0 {
            relayer.markets(&mut chain, 1_000 + second).unwrap();
        }
    }
    assert_eq!(chain.take().len(), 744);
    clear(&stage.folder);
}
