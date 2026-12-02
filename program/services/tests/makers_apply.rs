//! A desk outside the house asks to quote, and sees its own desk (`docs/makers_guide.md`):
//! `perps-desk apply`'s signed request taken by the relayer and kept for the platform, the
//! requests a relayer refuses, and `GET maker` for a desk before and after the platform
//! admits it. Against the program's SBF build on an SVM in this process (`./build-sbf.sh`
//! first). Nothing here touches a cluster.

mod common;

use common::*;
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_services::chain::Chain;
use whether_perps_services::desk::{self, Curves};
use whether_perps_services::link::Outcome;
use whether_perps_services::numbers::USDC;
use whether_perps_services::relayer::{token_account, Applications, Relayer, Settings};

fn curves() -> Value {
    json!({
        "settings": {"convex_inventory": 50, "slot_cap": 20, "surge": 0.5, "max_inventory": 200},
        "curves": [{"market": "dallas_tavg", "tenor": "1W", "fair": "19.9",
                    "half_spread": "0.05", "slope": "0", "stale_after_slots": 0}]
    })
}

#[test]
fn a_desk_asks_to_quote_and_sees_its_own_desk_once_admitted() {
    let mut stage = Stage::new("apply");
    let mut svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
    stage.set(&mut svm, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut svm);
    let p = stage.program;
    let (desk_key, quoter) = (Keypair::new(), Keypair::new());
    let desk = desk_key.pubkey();
    let relayer_key = Keypair::new();
    stock(&stage, &mut svm, &relayer_key.pubkey(), 1_000 * USDC);
    let file = stage.folder.join("applications.jsonl");
    let mut relayer = Relayer::new(
        p,
        &relayer_key,
        Settings {
            fresh_secs: 0,
            ..Settings::new("localnet", stage.house.pubkey(), stage.paths().registry)
        },
    );

    // ── a relayer with nowhere to keep requests takes none
    let signed = desk::application(
        &desk_key,
        "Northwind Weather",
        Some(&quoter.pubkey()),
        1_000,
    );
    assert_eq!(relayer.apply(1_010, &signed).unwrap_err().code, "closed");
    relayer.keep_applications(Applications::kept_in(file.clone()));

    // ── before anything, the desk is unknown to the chain
    let shown = relayer.maker(&mut svm, 1_000, &desk).unwrap();
    assert_eq!(shown["admitted"], false);
    assert_eq!(shown["application"], Value::Null);

    // ── the signed request is taken, once fresh, and only as signed
    let taken = relayer.apply(1_010, &signed).unwrap();
    assert_eq!(taken["name"], "Northwind Weather");
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert!(text.contains(&desk.to_string()) && text.contains(&quoter.pubkey().to_string()));
    assert_eq!(
        relayer.apply(1_000 + 601, &signed).unwrap_err().code,
        "stale"
    );
    let mut renamed = signed.clone();
    renamed["name"] = json!("Someone Else");
    assert_eq!(relayer.apply(1_010, &renamed).unwrap_err().status, 403);
    let personal = desk::application(&desk_key, "ops@northwind.example", None, 1_000);
    assert_eq!(relayer.apply(1_010, &personal).unwrap_err().code, "name");
    let itself = desk::application(&desk_key, "Northwind Weather", Some(&desk), 1_000);
    assert_eq!(relayer.apply(1_010, &itself).unwrap_err().code, "quoter");
    let shown = relayer.maker(&mut svm, 1_020, &desk).unwrap();
    assert_eq!(shown["application"]["name"], "Northwind Weather");
    assert_eq!(shown["application"]["quoter"], quoter.pubkey().to_string());

    // ── the platform admits it, it funds its pool and opens a market
    stock(&stage, &mut svm, &desk, 30_000 * USDC);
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
    // the desk funds its own pool from its own tokens, as perps-desk fund-pool does
    let before = balance(
        &mut svm,
        &token_account(&desk, &stage.mint, &TOKEN_PROGRAM_ID),
    );
    desk::fund_pool(&mut svm, &p, &desk_key, 20_000 * USDC).unwrap();
    let after = balance(
        &mut svm,
        &token_account(&desk, &stage.mint, &TOKEN_PROGRAM_ID),
    );
    assert_eq!(before - after, 20_000 * USDC);
    let registry = registry(&stage.paths());
    match desk::publish(
        &mut svm,
        &p,
        &desk_key,
        None,
        &registry,
        &Curves::from_json(&curves()).unwrap(),
    )
    .unwrap()
    {
        Outcome::Landed { .. } => {}
        failed => panic!("{failed:?}"),
    }

    // ── its own view: admitted, its pool, its curve, its request, and not a reinsurer
    let shown = relayer.maker(&mut svm, 2_000, &desk).unwrap();
    assert_eq!(shown["admitted"], true);
    assert_eq!(shown["pool"], 20_000 * USDC);
    assert_eq!(shown["house"], false);
    assert_eq!(shown["reinsurer"], false);
    let markets = shown["markets"].as_array().unwrap();
    assert_eq!(markets.len(), 1);
    assert_eq!(
        (markets[0]["market"].clone(), markets[0]["fair"].clone()),
        (json!("dallas_tavg"), json!("19.900000"))
    );
    assert_eq!(shown["application"]["name"], "Northwind Weather");
    let house = relayer
        .maker(&mut svm, 2_000, &stage.house.pubkey())
        .unwrap();
    assert_eq!(
        (house["house"].clone(), house["admitted"].clone()),
        (json!(true), json!(true))
    );

    // ── a relayer that starts again reads the requests back
    let mut again = Relayer::new(
        p,
        &relayer_key,
        Settings::new("localnet", stage.house.pubkey(), stage.paths().registry),
    );
    again.keep_applications(Applications::kept_in(file));
    assert_eq!(
        again.maker(&mut svm, 2_000, &desk).unwrap()["application"]["name"],
        "Northwind Weather"
    );

    // ── indicative maker quotes & public solvency telemetry (Phase 2)
    let third = Keypair::new();
    svm.send(
        &[p.admit_maker(
            &stage.platform.pubkey(),
            &third.pubkey(),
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
    let sign_ind = |kp: &Keypair, bid: i64, ask: i64, expiry: u64| {
        let maker = kp.pubkey().to_string();
        let text = whether_perps_services::relayer::indicative_quote_message(
            &maker,
            "dallas_tavg",
            "1W",
            bid,
            ask,
            10_000,
            expiry,
        );
        json!({
            "maker": maker,
            "market": "dallas_tavg",
            "tenor": "1W",
            "bid": bid,
            "ask": ask,
            "max_lots": 10_000,
            "expiry": expiry,
            "signature": kp.sign_message(text.as_bytes()).to_string(),
        })
    };
    let now = 2_000u64;
    let find_dallas = |t: &Value| {
        t["markets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["market"] == "dallas_tavg" && m["tenor"] == "1W")
            .unwrap()
            .clone()
    };
    // Before 3 makers quote, telemetry falls back to index and funding_active is false
    let t0 = relayer.telemetry(&mut svm, now).unwrap();
    assert_eq!(t0["admitted_makers"], 3);
    let m0 = find_dallas(&t0);
    assert_eq!(m0["mark_source"], "index_fallback");
    assert_eq!(m0["funding_active"], false);
    assert!(m0.get("traders").is_none());

    // Submit 3 signed indicative quotes from 3 admitted makers -> median_quotes activates
    let index = m0["index"].as_i64().unwrap();
    let q1 = sign_ind(&stage.house, index + 10_000, index + 30_000, now + 30);
    let q2 = sign_ind(&desk_key, index + 20_000, index + 40_000, now + 30);
    let q3 = sign_ind(&third, index + 30_000, index + 50_000, now + 30);
    let r1 = relayer.submit_indicative_quote(&mut svm, now, &q1).unwrap();
    assert_eq!(r1["median_mark"]["source"], "index_fallback");
    let r2 = relayer.submit_indicative_quote(&mut svm, now, &q2).unwrap();
    assert_eq!(r2["median_mark"]["fresh_makers"], 2);
    let r3 = relayer.submit_indicative_quote(&mut svm, now, &q3).unwrap();
    assert_eq!(r3["median_mark"]["source"], "median_quotes");
    assert_eq!(r3["median_mark"]["funding_active"], true);
    assert_eq!(r3["median_mark"]["mark"], index + 30_000);

    let quotes_view = relayer
        .indicative_quotes(&mut svm, now + 5, Some("dallas_tavg"), Some("1W"))
        .unwrap();
    assert_eq!(quotes_view["quotes"].as_array().unwrap().len(), 3);
    assert_eq!(quotes_view["marks"][0]["mark"], index + 30_000);
    let t1 = relayer.telemetry(&mut svm, now + 5).unwrap();
    let m1 = find_dallas(&t1);
    assert_eq!(m1["mark_source"], "median_quotes");
    assert_eq!(m1["funding_active"], true);

    // ── Phase 3 & 4: dynamic risk report & scenario cross-margin offset
    let risk = relayer.risk_report(&mut svm, now + 5).unwrap();
    assert_eq!(risk["depletion_paused"], false);
    assert_eq!(risk["launch_max_leverage"], 5);
    assert!(risk["stress_tests"]["index_to_floor"]["close_only_triggered"] == false);
    assert!(risk["stress_tests"]["outage_24h"]["solvent"] == true);
    let offset = relayer
        .margin_offset(&json!({
            "floor": 0,
            "cap": 1_000_000_000i64,
            "index": 500_000_000i64,
            "legs": [
                {"kind": "perp", "lots": 1_000, "entry": 500_000_000i64, "point_value": 1_000_000, "initial_per_lot": 500_000_000i64},
                {"kind": "binary", "side": "no", "strike": 500_000_000i64, "units": 400, "paid_per_unit": 500_000}
            ]
        }))
        .unwrap();
    assert_eq!(offset["discount_bps"], 5_714);
}
