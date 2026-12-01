//! The relayer's inputs, fuzzed: random request heads and bodies into the HTTP parser, and
//! random requests to every address the relayer answers, with numbers, text and objects
//! where it expects each of the others, sizes past every limit, and addresses that are not.
//! Nothing may panic, and anything a visitor sends that is not a good request is refused with
//! a 4xx and a code, never a 5xx. Against the program's SBF build on an SVM in this process
//! (`./build-sbf.sh` first). `FUZZ_CASES` sets how many requests (2,000 by default).

mod common;

use common::*;
use maker_run::http::{parse, Request};
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_signer::Signer;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use whether_perps_services::numbers::USDC;
use whether_perps_services::relayer::{Relayer, Settings};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[(self.next() % items.len() as u64) as usize]
    }
    fn chance(&mut self, in_hundred: u64) -> bool {
        self.next() % 100 < in_hundred
    }
}

fn cases() -> u64 {
    std::env::var("FUZZ_CASES")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(2_000)
}

/// A value of some kind, often the wrong one for where it goes.
fn any(rng: &mut Rng, good: &[Value]) -> Value {
    match rng.next() % 9 {
        0..=3 => rng.pick(good).clone(),
        4 => json!(rng.next() as i64),
        5 => json!(-(rng.next() as i64 % 1_000_000)),
        6 => json!("x".repeat((rng.next() % 300) as usize)),
        7 => json!([1, {"a": null}]),
        _ => Value::Null,
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

#[test]
fn nothing_a_visitor_sends_makes_the_relayer_panic_or_fail_as_a_server() {
    let mut stage = Stage::new("fuzz-relayer");
    let mut svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
    stage.set(&mut svm, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut svm);
    let key = Keypair::new();
    stock(&stage, &mut svm, &key.pubkey(), 10_000 * USDC);
    let settings = Settings {
        faucet_tokens: 100 * USDC,
        fresh_secs: 0,
        send_gap_ms: 0,
        ..Settings::new("localnet", stage.house.pubkey(), stage.paths().registry)
    };
    let mut relayer = Relayer::new(stage.program, &key, settings);
    let visitor = Keypair::new().pubkey().to_string();
    let traders = [
        json!(visitor),
        json!(stage.house.pubkey().to_string()),
        json!("11111111111111111111111111111111"),
        json!("not-an-address"),
    ];
    let markets = [json!("dallas_tavg"), json!("atlantis_tavg"), json!("")];
    let tenors = [json!("1W"), json!("1D"), json!("9Z")];
    let sides = [json!("buy"), json!("sell"), json!("hold")];
    let lots = [
        json!(1_000),
        json!(0),
        json!(25_000),
        json!(i64::MAX),
        json!(1.5),
    ];
    let kinds = [
        json!("trade"),
        json!("add_margin"),
        json!("remove_margin"),
        json!("burn"),
    ];
    let names = [
        "health",
        "info",
        "markets",
        "registry",
        "makers",
        "account",
        "quote",
        "landed",
        "faucet",
        "prepare",
        "submit",
        "stream",
        "partner/me",
        "partner/bulk/prepare",
        "nothing",
        "../etc/passwd",
    ];
    let mut rng = Rng(0xF022_2026);
    let mut statuses: BTreeMap<u16, u64> = BTreeMap::new();
    for case in 0..cases() {
        let name = *rng.pick(&names);
        let method = *rng.pick(&["GET", "POST", "GET", "POST", "DELETE"]);
        let mut query = BTreeMap::new();
        for field in [
            "trader",
            "market",
            "tenor",
            "side",
            "lots",
            "maker",
            "signature",
        ] {
            if rng.chance(60) {
                let good = match field {
                    "trader" | "maker" => &traders[..],
                    "market" => &markets[..],
                    "tenor" => &tenors[..],
                    "side" => &sides[..],
                    "lots" => &lots[..],
                    _ => &[json!("5h3xx")][..],
                };
                query.insert(field.to_string(), text(&any(&mut rng, good)));
            }
        }
        let body = if rng.chance(15) {
            (0..(rng.next() % 200)).map(|_| rng.next() as u8).collect()
        } else {
            json!({
                "trader": any(&mut rng, &traders), "kind": any(&mut rng, &kinds),
                "market": any(&mut rng, &markets), "tenor": any(&mut rng, &tenors),
                "side": any(&mut rng, &sides), "lots": any(&mut rng, &lots),
                "limit": any(&mut rng, &[Value::Null, json!(20_000_000)]),
                "amount": any(&mut rng, &[json!(1_000_000)]),
                "id": any(&mut rng, &[json!("0")]), "signature": any(&mut rng, &[json!("AAAA")]),
                "maker": any(&mut rng, &[Value::Null]),
            })
            .to_string()
            .into_bytes()
        };
        let request = Request {
            method: method.into(),
            path: format!("/perps/api/{name}"),
            query,
            body,
        };
        let shown = format!("case {case}: {request:?}");
        let response = catch_unwind(AssertUnwindSafe(|| {
            relayer.handle(&mut svm, 100 + case, &request)
        }))
        .unwrap_or_else(|_| panic!("the relayer panicked on {shown}"));
        *statuses.entry(response.status).or_default() += 1;
        assert!(
            response.status < 500,
            "{shown} was answered {}",
            response.status
        );
        if response.status != 200 {
            let said: Value = serde_json::from_slice(&response.body)
                .unwrap_or_else(|_| panic!("{shown}: a refusal is JSON"));
            assert!(
                said["error"].is_string() && said["message"].is_string(),
                "{shown}: {said}"
            );
        }
    }
    // the requests reach both answers and refusals
    assert!(
        statuses.contains_key(&200) && statuses.keys().any(|s| (400..500).contains(s)),
        "{statuses:?}"
    );
}

#[test]
fn the_http_parser_takes_any_bytes_without_panicking() {
    let mut rng = Rng(0xBAD_BEEF);
    let heads = [
        "GET /perps/api/markets HTTP/1.1\r\nHost: x",
        "POST /perps/api/prepare HTTP/1.1",
        "GET",
        "",
        "GET  HTTP/1.1",
        "GET /?%zz=%%&a HTTP/1.1",
    ];
    for _ in 0..cases() * 10 {
        let mut head = rng.pick(&heads).to_string();
        for _ in 0..(rng.next() % 8) {
            let at = (rng.next() as usize) % (head.len() + 1);
            let c = char::from_u32((rng.next() % 0x2FF) as u32).unwrap_or('?');
            if head.is_char_boundary(at) {
                head.insert(at, c);
            }
        }
        let body: Vec<u8> = (0..(rng.next() % 64)).map(|_| rng.next() as u8).collect();
        let _ = parse(&head, body);
    }
}
