//! The house lays its residual risk off to simulated reinsurer desks: two desks quote Dallas
//! at a week from curves of their own, the relayer never shows them to a visitor, and the
//! house asks both the price of the block its book needs, takes the better answer within its
//! premium and trades it as a taker. Against the program's SBF build on an SVM in this process
//! (`./build-sbf.sh` first). Nothing here touches a cluster.

mod common;

use common::*;
use maker_state::Key;
use serde_json::{json, Value};
use solana_address::Address;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_services::chain::Chain;
use whether_perps_services::client::Snapshot;
use whether_perps_services::desk::{self, Curves};
use whether_perps_services::layoff::{lay_off, net_positions, LayoffSettings};
use whether_perps_services::link::Outcome;
use whether_perps_services::numbers::USDC;
use whether_perps_services::relayer::{token_account, Relayer, Settings};
use whether_program_core::{Side, LOT_ONE};

/// A desk's file: Dallas at a week, with its own fair value and a narrow spread.
fn file(fair: &str) -> Value {
    json!({
        "settings": {"convex_inventory": 50, "slot_cap": 20, "surge": 0.5, "max_inventory": 200},
        "curves": [{"market": "dallas_tavg", "tenor": "1W", "fair": fair,
                    "half_spread": "0.05", "slope": "0", "stale_after_slots": 0}]
    })
}

/// A desk admitted, its pool funded and its curve published.
fn desk_quoting(stage: &Stage, svm: &mut Svm, key: &Keypair, fair: &str) {
    let p = stage.program;
    let desk = key.pubkey();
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
        key,
        &[],
    )
    .unwrap()
    .ok()
    .unwrap();
    let registry = registry(&stage.paths());
    match desk::publish(
        svm,
        &p,
        key,
        None,
        &registry,
        &Curves::from_json(&file(fair)).unwrap(),
    )
    .unwrap()
    {
        Outcome::Landed { .. } => {}
        failed => panic!("{failed:?}"),
    }
}

fn net_in(svm: &mut Svm, stage: &Stage, id: whether_perps_services::client::Id) -> i64 {
    let all = Snapshot::whole(svm, &stage.program).unwrap();
    net_positions(&all, &stage.house.pubkey())
        .into_iter()
        .find(|(at, _)| *at == id)
        .map_or(0, |(_, net)| net)
}

#[test]
fn the_house_lays_its_residual_risk_off_to_the_best_reinsurer_desk_within_its_premium() {
    let mut stage = Stage::new("layoff");
    let mut svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
    stage.set(&mut svm, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut svm);
    let p = stage.program;
    let house = stage.house.pubkey();
    let week = registry(&stage.paths())
        .id(&Key::new("dallas_tavg", "1W"))
        .unwrap();
    // the house's fair value at a week is 20; one desk bids near it, the other lower
    let (near, far) = (Keypair::new(), Keypair::new());
    desk_quoting(&stage, &mut svm, &near, "19.95");
    desk_quoting(&stage, &mut svm, &far, "19.6");
    let desks = [near.pubkey(), far.pubkey()];

    // ── the relayer never offers a reinsurer desk to a visitor
    let relayer_key = Keypair::new();
    stock(&stage, &mut svm, &relayer_key.pubkey(), 1_000 * USDC);
    let settings = Settings {
        fresh_secs: 0,
        rfq_only: desks.iter().map(Address::to_bytes).collect(),
        ..Settings::new("localnet", house, stage.paths().registry)
    };
    let mut relayer = Relayer::new(p, &relayer_key, settings);
    let markets = relayer.markets(&mut svm, 100).unwrap();
    let row = markets["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["market"] == "dallas_tavg" && row["tenor"] == "1W")
        .unwrap()
        .clone();
    let makers = row["makers"].as_array().unwrap();
    assert_eq!(makers.len(), 1, "{row}");
    assert_eq!(makers[0]["maker"], house.to_string());

    // ── a visitor sells the house 8 lots: the house is long 8
    let trader = stage.trader.pubkey();
    svm.send(
        &[p.trade(
            &trader,
            &stage.tokens_of(&stage.trader),
            &house,
            week,
            &TOKEN_PROGRAM_ID,
            Side::Sell,
            8 * LOT_ONE,
            None,
            None,
        )],
        &stage.trader,
        &[],
    )
    .unwrap()
    .ok()
    .unwrap();
    assert_eq!(net_in(&mut svm, &stage, week), 8 * LOT_ONE);

    let own = market(&mut svm, &p, &house, week);
    let half_spread = own.state.half_spread;
    let tokens = stage.tokens_of(&stage.house);

    // ── no premium: both desks bid under the house's fair value, so nothing is traded
    let strict = LayoffSettings {
        keep_lots: 5 * LOT_ONE,
        back_to_lots: LOT_ONE,
        most_lots: 10 * LOT_ONE,
        most_premium: 0,
    };
    let done = lay_off(&mut svm, &p, &stage.house, &tokens, &desks, &strict).unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(
        (done[0].block.id, done[0].block.side, done[0].block.lots),
        (week, Side::Sell, 7 * LOT_ONE)
    );
    assert_eq!(done[0].answers.len(), 2, "{:?}", done[0].answers);
    assert_eq!(done[0].taken, None);
    assert!(!done[0].landed);
    assert_eq!(net_in(&mut svm, &stage, week), 8 * LOT_ONE);

    // ── a premium wide enough for the near desk alone: the house sells it the block
    let near_answer = done[0]
        .answers
        .iter()
        .find(|a| a.desk == near.pubkey())
        .unwrap()
        .price;
    let far_answer = done[0]
        .answers
        .iter()
        .find(|a| a.desk == far.pubkey())
        .unwrap()
        .price;
    assert!(near_answer > far_answer, "{near_answer} {far_answer}");
    // the premium in thousandths of the half spread that reaches the near desk's answer
    let gap = own.state.fair - near_answer;
    assert!(gap > 0);
    let reach = (gap as i128 * 1_000 * 1_000 / half_spread as i128) as i64 + 1;
    assert!(own.state.fair - far_answer > (half_spread as i128 * reach as i128 / 1_000_000) as i64);
    let wide = LayoffSettings {
        most_premium: reach,
        ..strict
    };
    let before = balance(&mut svm, &tokens);
    let done = lay_off(&mut svm, &p, &stage.house, &tokens, &desks, &wide).unwrap();
    assert_eq!(done.len(), 1);
    let taken = done[0].taken.unwrap();
    assert_eq!(taken.desk, near.pubkey());
    assert!(done[0].landed);
    // the house now holds a short of 7 against the near desk, and its net is back to 1
    let held = position(&mut svm, &p, &house, &near.pubkey(), week)
        .expect("a position against the near desk");
    assert_eq!(held.lots, -7 * LOT_ONE);
    assert_eq!(net_in(&mut svm, &stage, week), LOT_ONE);
    // it paid the block's margin and fee from its own tokens
    assert!(balance(&mut svm, &tokens) < before);
    // the far desk was not traded with
    let all = Snapshot::whole(&mut svm, &p).unwrap();
    assert!(!all
        .positions
        .iter()
        .any(|x| x.trader == house.to_bytes() && x.maker == far.pubkey().to_bytes()));

    // ── the relayer's row carries the house's own net, not minus every trader's
    let markets = relayer.markets(&mut svm, 200).unwrap();
    let row = markets["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["market"] == "dallas_tavg" && row["tenor"] == "1W")
        .unwrap()
        .clone();
    assert_eq!(row["house_net"], LOT_ONE, "{row}");
    assert_eq!(row["net_open"], -15 * LOT_ONE, "{row}");

    // ── nothing is left past what the house keeps: a second round asks nothing
    assert!(lay_off(&mut svm, &p, &stage.house, &tokens, &desks, &wide)
        .unwrap()
        .is_empty());
}
