//! The weather perps program with collateral, its SBF build on the SVM (LiteSVM 0.18.1): who
//! may send each instruction, what each refuses, and the paths of
//! `docs/collateral_and_makers_spec.md`, section 4, end to end with a token moving.
//!
//! Where a test follows money, what it expects comes from the rules in `whether-program-core`
//! applied to what the chain held before, and is compared with every token account after.
//!
//! Build the program first (`./build-sbf.sh`). Nothing here touches a cluster.

mod common;

use common::*;
use solana_address::Address;
use solana_instruction::AccountMeta;
use solana_keypair::Keypair;
use solana_signer::Signer;
use std::collections::HashMap;
use whether_fill::{half_spread, inventory_slope};
use whether_perps_collateral::instruction::MakerSettings;
use whether_perps_collateral::state::{MakerMarket, Published, TermsAccount};
use whether_perps_collateral::token::{MINT_LEN, TOKEN_2022_PROGRAM_ID, TOKEN_PROGRAM_ID};
use whether_perps_collateral::PerpsError;
use whether_perps_collateral_tests::{cases, prices, scaled, Listed};
use whether_program_core::collateral::{self, Cover, Flows, Position};
use whether_program_core::{
    Entry, Order, Side, CURVE_ONE, LOT_ONE, MAX_PRICE, PRICE_ONE, RATIO_ONE,
};

fn ok(sent: Sent) -> litesvm::types::TransactionMetadata {
    sent.unwrap_or_else(|(error, logs)| panic!("{error:?}\n{}", logs.join("\n")))
}

/// `a / b` rounded up, for a loss or a charge, which round against the trader. Both are more
/// than zero.
fn up(a: i128, b: i64) -> i64 {
    ((a + b as i128 - 1) / b as i128) as i64
}

/// A new key with lamports to pay for accounts.
fn funded(w: &mut World) -> Keypair {
    let key = Keypair::new();
    w.svm.airdrop(&key.pubkey(), 10_000_000_000).unwrap();
    key
}

/// Every token account a position's money can reach, read at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Money {
    trader: i64,
    pool: i64,
    margin: i64,
    insurance: i64,
    keeper: i64,
    treasury: i64,
}

fn money(w: &mut World, trader: &Address, maker: &Address) -> Money {
    let keeper = w.keeper.pubkey();
    let (trader_wallet, keeper_wallet) = (w.wallet(trader), w.wallet(&keeper));
    Money {
        trader: w.balance(&trader_wallet),
        pool: w.balance(&w.pool(maker)),
        margin: w.balance(&w.margin(maker)),
        insurance: w.balance(&w.insurance()),
        keeper: w.balance(&keeper_wallet),
        treasury: w.balance(&w.treasury()),
    }
}

/// Where the rules say the money went, from where it was. No rule of a position reaches the
/// treasury: only a trade's fee does.
fn moved(before: &Money, flows: &[Flows], margin_before: i64, margin_after: i64) -> Money {
    let mut after = *before;
    for f in flows {
        after.trader += f.to_trader - f.from_trader;
        after.pool += f.to_pool;
        after.insurance += f.to_insurance - f.from_insurance;
        after.keeper += f.to_keeper;
    }
    after.margin += margin_after - margin_before;
    after
}

/// Sends a trade for `trader` against the house and holds the chain to the rules: the price is
/// the curve's, the part that closes and the part that opens are settled as `decrease` and
/// `increase` settle them, the taker fee is the published amount a lot on every lot filled, split
/// between the insurance fund and the treasury as `revenue_share` splits it, and every token
/// account ends where those put it. Returns the price of the fill.
fn trade_by_the_rules(w: &mut World, trader: &Keypair, id: Id, side: Side, lots: i64) -> i64 {
    let (who, house) = (trader.pubkey(), w.house.pubkey());
    let terms = w.terms_state(id);
    let mm = w.market_state(&house, id);
    let held = w
        .svm
        .get_account(&w.position(&who, &house, id))
        .and_then(|_| w.position_state(&who, &house, id).held());
    let before = money(w, &who, &house);
    let order = Order {
        side,
        lots,
        limit_price: None,
        expected_sequence: None,
        position: held.map_or(0, |p| p.lots),
    };
    // the curve as the program prices against it: with the cap of the market's terms
    let filled = mm
        .priced(&terms)
        .quote(w.slot(), &order)
        .expect("the curve fills");
    let signed = side.sign() * filled.lots;
    let rules = terms.terms();
    let mark = terms.mark.expect("a mark");

    let mut flows = Vec::new();
    let mut current = held;
    let mut opening = filled.lots;
    if let Some(open) = current.filter(|open| (open.lots > 0) != (signed > 0)) {
        let closed = opening.min(open.lots.abs());
        let (rest, f) = collateral::decrease(
            &open,
            closed,
            filled.price,
            terms.funding_index,
            &rules,
            before.insurance,
        )
        .expect("a close");
        flows.push(f);
        current = rest;
        opening -= closed;
    }
    if opening > 0 {
        let (after, f) = collateral::increase(
            current.as_ref(),
            side.sign() * opening,
            filled.price,
            mark,
            terms.funding_index,
            &rules,
        )
        .expect("an open");
        flows.push(f);
        current = Some(after);
    }

    ok(w.trade_with(trader, &house, id, side, lots, None, None));
    assert_eq!(w.position_state(&who, &house, id).held(), current);
    let mut expected = moved(
        &before,
        &flows,
        held.map_or(0, |p| p.margin),
        current.map_or(0, |p| p.margin),
    );
    let config = w.config_state();
    let fee = collateral::requirement(terms.published.fee_per_lot, filled.lots).unwrap();
    let to_fund = collateral::revenue_share(
        fee,
        expected.insurance,
        config.fund_target,
        config.fund_share,
        config.fund_share_above,
    )
    .unwrap();
    expected.trader -= fee;
    expected.insurance += to_fund;
    expected.treasury += fee - to_fund;
    assert_eq!(money(w, &who, &house), expected);
    let after = w.market_state(&house, id);
    assert_eq!(after.state.inventory, mm.state.inventory - signed);
    assert_eq!(after.net_lots, mm.net_lots + signed);
    assert_eq!(
        after.basis,
        mm.basis + collateral::basis_change(held.as_ref(), current.as_ref())
    );
    filled.price
}

/// What the house's pool must hold, computed afresh from each of its markets' accounts.
fn cover_of(w: &World, maker: &Address, ids: &[Id]) -> (Cover, i64) {
    let mut cover = Cover::default();
    let mut owed = 0;
    for id in ids {
        let (terms, mm) = (w.terms_state(*id), w.market_state(maker, *id));
        let Some(mark) = terms.mark else { continue };
        cover
            .add(
                mm.state.inventory,
                mm.net_lots,
                mm.basis,
                mark,
                &terms.terms(),
            )
            .unwrap();
        owed += collateral::owed(mm.net_lots, mm.basis, mark, terms.point_value).unwrap();
    }
    (cover, owed)
}

/// The platform publishes a new reference and the house a new fair value, both `fair`, and the
/// mark follows them as far as it may move at once.
fn reprice(w: &mut World, sequence: u64, fair: i64) {
    let (platform, house) = (w.platform.insecure_clone(), w.house.insecure_clone());
    ok(w.publish(&house, sequence, &[(MARKET, entry(fair))]));
    let published = Published {
        reference_fair: fair,
        ..w.terms_state(MARKET).published
    };
    ok(w.publish_terms(&platform, MARKET, &published, &[house.pubkey()]));
}

/// The platform publishes the test's market again with a taker fee of `fee_per_lot`.
fn charge(w: &mut World, fee_per_lot: i64) {
    let (platform, house) = (w.platform.insecure_clone(), w.house.pubkey());
    let published = Published {
        fee_per_lot,
        ..w.terms_state(MARKET).published
    };
    ok(w.publish_terms(&platform, MARKET, &published, &[house]));
}

// ─── the platform ────────────────────────────────────────────────────────────

#[test]
fn only_the_upgrade_authority_initializes_with_a_plain_mint_and_only_once() {
    let mut w = World::new();
    let (authority, other, platform, mint) = (
        w.authority.insecure_clone(),
        w.other.insecure_clone(),
        w.platform.pubkey(),
        w.mint,
    );
    assert_eq!(
        failed(w.initialize(&other)),
        custom(PerpsError::NotUpgradeAuthority)
    );
    assert_eq!(
        failed(w.initialize_with(&authority, &Address::default(), &mint, &TOKEN_PROGRAM_ID)),
        custom(PerpsError::ZeroPlatform)
    );
    // a mint with an extension is longer than a plain one
    let extended = Keypair::new().pubkey();
    w.make_mint(extended, TOKEN_2022_PROGRAM_ID, MINT_LEN + 84);
    assert_eq!(
        failed(w.initialize_with(&authority, &platform, &extended, &TOKEN_2022_PROGRAM_ID)),
        custom(PerpsError::BadMint)
    );
    // a mint is its token program's: not another's, and not something that is no token program
    assert_eq!(
        failed(w.initialize_with(&authority, &platform, &mint, &TOKEN_2022_PROGRAM_ID)),
        custom(PerpsError::BadMint)
    );
    let program_id = w.program_id;
    assert_eq!(
        failed(w.initialize_with(&authority, &platform, &mint, &program_id)),
        custom(PerpsError::BadMint)
    );

    ok(w.initialize(&authority));
    let config = w.config_state();
    assert_eq!(config.platform, platform.to_bytes());
    assert_eq!(config.mint, mint.to_bytes());
    assert_eq!(config.token_program, TOKEN_PROGRAM_ID.to_bytes());
    assert!(!config.admission_open && config.ring.is_none());
    assert_eq!(
        (config.fund_target, config.fund_share),
        (50_000 * USDC, 200)
    );
    // the insurance fund: a token account of the mint, holding for the config
    let fund = w.svm.get_account(&w.insurance()).expect("the fund");
    assert_eq!(fund.owner, TOKEN_PROGRAM_ID);
    assert_eq!(&fund.data[..32], mint.as_ref());
    assert_eq!(&fund.data[32..64], w.config().as_ref());
    assert_eq!(w.balance(&w.insurance()), 0);
    // the treasury, for what the protocol earns: another, at its own address
    assert_ne!(w.treasury(), w.insurance());
    let treasury = w.svm.get_account(&w.treasury()).expect("the treasury");
    assert_eq!(treasury.owner, TOKEN_PROGRAM_ID);
    assert_eq!(&treasury.data[..32], mint.as_ref());
    assert_eq!(&treasury.data[32..64], w.config().as_ref());
    assert_eq!(w.balance(&w.treasury()), 0);

    assert!(w.initialize(&authority).is_err());
}

#[test]
fn a_plain_mint_under_token_2022_works_as_well() {
    let mut w = World::new();
    let (authority, platform) = (w.authority.insecure_clone(), w.platform.pubkey());
    let mint = Keypair::new().pubkey();
    w.make_mint(mint, TOKEN_2022_PROGRAM_ID, MINT_LEN);
    ok(w.initialize_with(&authority, &platform, &mint, &TOKEN_2022_PROGRAM_ID));
    assert_eq!(
        w.config_state().token_program,
        TOKEN_2022_PROGRAM_ID.to_bytes()
    );
    let fund = w.svm.get_account(&w.insurance()).expect("the fund");
    assert_eq!(fund.owner, TOKEN_2022_PROGRAM_ID);
    assert_eq!(&fund.data[32..64], w.config().as_ref());
}

#[test]
fn only_the_platform_lists_markets_publishes_terms_and_sets_the_ring() {
    let mut w = World::live();
    let (platform, other, house) = (
        w.platform.insecure_clone(),
        w.other.insecure_clone(),
        w.house.pubkey(),
    );
    let not_platform = custom(PerpsError::NotPlatform);
    assert_eq!(failed(w.list(&other, (8, 7), USDC, None)), not_platform);
    assert_eq!(
        failed(w.publish_terms(&other, MARKET, &terms(100 * PRICE_ONE), &[house])),
        not_platform
    );
    assert_eq!(failed(w.set_admission_open(&other, true)), not_platform);
    assert_eq!(failed(w.set_ring(&other, Some(&house))), not_platform);
    assert_eq!(failed(w.admit(&other, &other.pubkey(), true)), not_platform);

    // a market needs a tenor, a point value and bounds the fill rule could hold
    let bad = custom(PerpsError::BadSettings);
    assert_eq!(failed(w.list(&platform, (8, 0), USDC, None)), bad);
    assert_eq!(failed(w.list(&platform, (8, 7), 0, None)), bad);
    assert_eq!(
        failed(w.list_with(&platform, (8, 7), USDC, None, (0, LOT_ONE))),
        bad
    );
    ok(w.list(&platform, (8, 7), 250_000, Some(0)));
    assert!(w.list(&platform, (8, 7), 250_000, Some(0)).is_err());
    let listed = w.terms_state((8, 7));
    assert_eq!((listed.point_value, listed.floor), (250_000, Some(0)));
    assert_eq!(
        (listed.mark, listed.makers, listed.terms_slot),
        (None, 0, 0)
    );

    // terms the rules refuse
    let good = terms(100 * PRICE_ONE);
    let bad = custom(PerpsError::BadTerms);
    for wrong in [
        Published {
            maintenance_per_lot: good.initial_per_lot + 1,
            ..good
        },
        Published {
            penalty_per_lot: good.initial_per_lot,
            ..good
        },
        Published {
            min_close_share: 0,
            ..good
        },
        Published {
            skew_scale: 0,
            ..good
        },
        Published {
            mark_max_move: -1,
            ..good
        },
        // a fee is never negative, and never more than the margin the lot posts
        Published {
            fee_per_lot: -1,
            ..good
        },
        Published {
            fee_per_lot: good.initial_per_lot + 1,
            ..good
        },
        // an issue day is a day since 1970
        Published {
            issue_day: -1,
            ..good
        },
        // a reference is a price the fill rule could hold, the most negative number included
        Published {
            reference_fair: MAX_PRICE + 1,
            ..good
        },
        Published {
            reference_fair: -MAX_PRICE - 1,
            ..good
        },
        Published {
            reference_fair: i64::MIN,
            ..good
        },
    ] {
        assert_eq!(failed(w.publish_terms(&platform, (8, 7), &wrong, &[])), bad);
    }
    // every maker in the market must be given: the mark and each pool's part follow the terms
    assert_eq!(
        failed(w.publish_terms(&platform, MARKET, &good, &[])),
        custom(PerpsError::BadMakers)
    );
    // nothing trades, and nothing is marked, before the first terms
    assert_eq!(
        failed(w.update_mark((8, 7), &[])),
        custom(PerpsError::NoMark)
    );

    ok(w.publish_terms(&platform, (8, 7), &terms(40 * PRICE_ONE), &[]));
    let published = w.terms_state((8, 7));
    assert_eq!(published.mark, Some(40 * PRICE_ONE));
    assert_eq!(published.published, terms(40 * PRICE_ONE));

    // a ring is a key someone can sign for
    assert_eq!(
        failed(w.set_ring(&platform, Some(&Address::default()))),
        custom(PerpsError::NotRing)
    );
    ok(w.set_ring(&platform, Some(&house)));
    assert_eq!(w.config_state().ring, Some(house.to_bytes()));
    ok(w.set_ring(&platform, None));
    assert_eq!(w.config_state().ring, None);
}

// ─── a maker ─────────────────────────────────────────────────────────────────

#[test]
fn a_maker_is_admitted_by_the_platform_or_by_itself_once_admission_is_open() {
    let mut w = World::live();
    let (platform, other) = (w.platform.insecure_clone(), w.other.insecure_clone());
    let key = other.pubkey();

    // admission starts closed
    assert_eq!(
        failed(w.admit(&other, &key, true)),
        custom(PerpsError::NotPlatform)
    );
    ok(w.set_admission_open(&platform, true));
    ok(w.admit(&other, &key, true));
    let maker = w.maker_state(&key);
    assert!(maker.admitted);
    assert_eq!(
        (maker.key, maker.sequence, maker.markets),
        (key.to_bytes(), 0, 0)
    );
    // its pool and its margin vault: token accounts of the mint, holding for the maker's account
    for vault in [w.pool(&key), w.margin(&key)] {
        let account = w.svm.get_account(&vault).expect("a vault");
        assert_eq!(account.owner, TOKEN_PROGRAM_ID);
        assert_eq!(&account.data[..32], w.mint.as_ref());
        assert_eq!(&account.data[32..64], w.maker(&key).as_ref());
        assert_eq!(w.balance(&vault), 0);
    }
    // a maker may not admit another, and may not take its own admission away
    let third = funded(&mut w);
    assert_eq!(
        failed(w.admit(&other, &third.pubkey(), true)),
        custom(PerpsError::NotPlatform)
    );
    assert_eq!(
        failed(w.admit(&other, &key, false)),
        custom(PerpsError::NotPlatform)
    );

    // admitting itself again changes nothing, and it is not barred
    ok(w.admit(&other, &key, true));
    assert!(!w.maker_state(&key).barred);

    // the platform takes admission away: no new market, and the maker's curve only reduces
    ok(w.admit(&platform, &key, false));
    let removed = w.maker_state(&key);
    assert!(!removed.admitted && removed.barred);
    assert_eq!(
        failed(w.open_market(&other, MARKET, &settings())),
        custom(PerpsError::NotAdmitted)
    );
    // admission is still open to anyone else, and not to the maker the platform removed
    assert_eq!(
        failed(w.admit(&other, &key, true)),
        custom(PerpsError::Barred)
    );
    assert!(!w.maker_state(&key).admitted);
    ok(w.admit(&third, &third.pubkey(), true));
    // only the platform gives it back, and then the maker is as any other
    ok(w.admit(&platform, &key, true));
    let back = w.maker_state(&key);
    assert!(back.admitted && !back.barred);
    ok(w.admit(&other, &key, true));
    // a maker the platform makes an account for without admitting it is barred from the start
    let fourth = funded(&mut w);
    ok(w.admit(&platform, &fourth.pubkey(), false));
    assert_eq!(
        failed(w.admit(&fourth, &fourth.pubkey(), true)),
        custom(PerpsError::Barred)
    );

    // a market is opened by its own maker, inside the platform's bounds
    assert_eq!(
        failed(w.open_market_as(&platform, &key, MARKET, &settings())),
        custom(PerpsError::NotMaker)
    );
    let bounds = w.terms_state(MARKET);
    for wide in [
        MakerSettings {
            max_inventory: bounds.bound_max_inventory + 1,
            ..settings()
        },
        MakerSettings {
            slot_cap: bounds.bound_slot_cap + 1,
            ..settings()
        },
    ] {
        assert_eq!(
            failed(w.open_market(&other, MARKET, &wide)),
            custom(PerpsError::OutOfBounds)
        );
    }
    assert_eq!(
        failed(w.open_market(
            &other,
            MARKET,
            &MakerSettings {
                convex_inventory: 0,
                ..settings()
            }
        )),
        custom(PerpsError::BadSettings)
    );
    ok(w.open_market(&other, MARKET, &settings()));
    assert!(w.open_market(&other, MARKET, &settings()).is_err());
    assert_eq!(w.terms_state(MARKET).makers, 2);
    assert_eq!(w.maker_state(&key).markets, 1);
    let opened = w.market_state(&key, MARKET);
    assert_eq!(opened.maker, key.to_bytes());
    assert_eq!((opened.state.sequence, opened.state.inventory), (0, 0));
}

#[test]
fn a_market_whose_floor_is_zero_gives_it_to_every_makers_curve() {
    let mut w = World::live();
    let (platform, house) = (w.platform.insecure_clone(), w.house.insecure_clone());
    ok(w.list(&platform, (9, 7), USDC, Some(0)));
    ok(w.open_market(&house, (9, 7), &settings()));
    assert_eq!(
        w.market_state(&house.pubkey(), (9, 7)).state.settings.floor,
        Some(0)
    );
    assert_eq!(
        w.market_state(&house.pubkey(), MARKET).state.settings.floor,
        None
    );
}

/// A market inside a collar, at a tenor of its own: the three zKPI perps are such markets
/// (`docs/zkpi_program.md`, part A).
const COLLARED: Id = (9, 7);

/// The house's market inside a collar from 90 to 100, with terms published at `reference` and
/// a first update at `fair`.
fn collared(reference: i64, fair: i64) -> World {
    let mut w = World::live();
    let (platform, house) = (w.platform.insecure_clone(), w.house.insecure_clone());
    ok(w.list_capped(&platform, COLLARED, Some(90 * PRICE_ONE), 100 * PRICE_ONE));
    ok(w.publish_terms(&platform, COLLARED, &terms(reference), &[]));
    ok(w.open_market(&house, COLLARED, &settings()));
    ok(w.publish(&house, 2, &[(COLLARED, entry(fair))]));
    w
}

#[test]
fn a_market_is_listed_with_a_cap_in_terms_eight_bytes_longer_and_every_other_is_as_it_was() {
    let mut w = collared(100 * PRICE_ONE, 100 * PRICE_ONE);
    let (platform, house) = (w.platform.insecure_clone(), w.house.pubkey());
    // the cap is in the terms, which are eight bytes longer for it
    let listed = w.terms_state(COLLARED);
    assert_eq!(
        (listed.floor, listed.cap),
        (Some(90 * PRICE_ONE), Some(100 * PRICE_ONE))
    );
    assert_eq!(w.data(&w.terms(COLLARED)).len(), TermsAccount::CAPPED);
    assert_eq!(TermsAccount::CAPPED, TermsAccount::LEN + 8);
    // a maker's market account is the size it always was and holds no cap: the program gives
    // the terms' cap to each fill
    let market = w.market_state(&house, COLLARED);
    assert_eq!(w.data(&w.market(&house, COLLARED)).len(), MakerMarket::LEN);
    assert_eq!(
        (market.state.settings.floor, market.state.settings.cap),
        (Some(90 * PRICE_ONE), None)
    );
    assert_eq!(market.priced(&listed).settings.cap, Some(100 * PRICE_ONE));
    // a market listed with the data of before has no cap, in terms of the size of before
    let weather = w.terms_state(MARKET);
    assert_eq!((weather.floor, weather.cap), (None, None));
    assert_eq!(w.data(&w.terms(MARKET)).len(), TermsAccount::LEN);

    // a cap with no floor under it
    ok(w.list_capped(&platform, (10, 7), None, -5 * PRICE_ONE));
    let open_below = w.terms_state((10, 7));
    assert_eq!(
        (open_below.floor, open_below.cap),
        (None, Some(-5 * PRICE_ONE))
    );
    // a collar has room in it, and a cap is a price the program can hold
    let bad = custom(PerpsError::BadSettings);
    for (floor, cap) in [
        (Some(100 * PRICE_ONE), 100 * PRICE_ONE),
        (Some(100 * PRICE_ONE + 1), 100 * PRICE_ONE),
        (None, i64::MIN),
        (None, whether_program_core::MAX_PRICE + 1),
    ] {
        assert_eq!(failed(w.list_capped(&platform, (11, 7), floor, cap)), bad);
    }
    // the nine bytes say a cap or are not sent
    let mut no_cap = World::list_data((11, 7), USDC, None, (LOT_ONE, LOT_ONE));
    no_cap.push(0);
    no_cap.extend(7i64.to_le_bytes());
    assert_eq!(
        failed(w.list_as(&platform, (11, 7), no_cap)),
        custom(PerpsError::BadInstruction)
    );
    // a market's terms at one size are not taken for another's
    assert!(w
        .list_capped(&platform, MARKET, None, 100 * PRICE_ONE)
        .is_err());
    assert_eq!(w.terms_state(MARKET).cap, None);
}

/// The floor's fault in a mirror (`docs/zkpi_program.md`, section A.1). With the index at its
/// cap and the house short, the curve's bid was above the cap, so a trader could buy at the
/// cap and sell back above it. On the chain the curve is held at the cap, and the round trip
/// costs the half spread.
#[test]
fn a_curve_is_held_at_its_markets_cap_and_a_round_trip_at_the_cap_never_pays() {
    let mut w = collared(100 * PRICE_ONE, 100 * PRICE_ONE);
    let (trader, house) = (w.trader.insecure_clone(), w.house.pubkey());
    let who = trader.pubkey();
    let cap = 100 * PRICE_ONE;
    let start = money(&mut w, &who, &house);

    // eight lots bought with the index at its cap: at the cap, not the cap and the half spread
    let bought = trade_by_the_rules(&mut w, &trader, COLLARED, Side::Buy, 8 * LOT_ONE);
    assert_eq!(bought, cap);
    assert_eq!(
        w.market_state(&house, COLLARED).state.inventory,
        -8 * LOT_ONE
    );
    // The house is short eight lots. With no cap in its curve it bid 100.0567 for them, above
    // the cap. Held at the cap it bids the cap less its half spread of 0.25.
    let loose = w
        .market_state(&house, COLLARED)
        .state
        .quote(
            w.slot(),
            &Order {
                side: Side::Sell,
                lots: 8 * LOT_ONE,
                limit_price: None,
                expected_sequence: None,
                position: 8 * LOT_ONE,
            },
        )
        .unwrap();
    assert!(loose.price > cap + 50_000);
    let sold = trade_by_the_rules(&mut w, &trader, COLLARED, Side::Sell, 8 * LOT_ONE);
    assert_eq!(sold, cap - 250_000);
    // the trader is flat and has paid the half spread on eight lots to the house's pool
    let end = money(&mut w, &who, &house);
    assert_eq!(w.position_state(&who, &house, COLLARED).held(), None);
    assert_eq!(end.trader, start.trader - 2 * USDC);
    assert_eq!(end.pool, start.pool + 2 * USDC);
    assert_eq!(end.margin, start.margin);

    // a limit above the cap is no better than the cap: no fill is priced above it. A slot
    // on, so that the slot's cap on new exposure is not what refuses it
    let now = w.slot();
    w.svm.warp_to_slot(now + 1);
    let over = w.trade_with(
        &trader,
        &house,
        COLLARED,
        Side::Sell,
        LOT_ONE,
        Some(cap + 1),
        None,
    );
    assert_eq!(failed(over), custom(PerpsError::LimitPrice));
}

#[test]
fn a_fair_value_outside_a_collar_fills_nothing_and_the_mark_stays_inside_it() {
    let mut w = collared(99 * PRICE_ONE, 99 * PRICE_ONE);
    let (platform, house, trader) = (
        w.platform.insecure_clone(),
        w.house.insecure_clone(),
        w.trader.insecure_clone(),
    );
    let key = house.pubkey();
    let (floor, cap) = (90 * PRICE_ONE, 100 * PRICE_ONE);
    ok(w.update_mark(COLLARED, &[key]));
    assert_eq!(w.terms_state(COLLARED).mark, Some(99 * PRICE_ONE));
    ok(w.trade_with(&trader, &key, COLLARED, Side::Buy, LOT_ONE, None, None));

    // the platform's reference is the index, which is inside the collar: no other is taken
    let bad = custom(PerpsError::BadTerms);
    for reference in [cap + 1, floor - 1] {
        assert_eq!(
            failed(w.publish_terms(&platform, COLLARED, &terms(reference), &[key])),
            bad
        );
    }
    ok(w.publish_terms(&platform, COLLARED, &terms(cap), &[key]));

    // A maker's update names no terms, so the chain takes a fair value outside the collar.
    // Nothing fills against it, either way, not even to close.
    for (sequence, outside) in [(3, cap + 4 * PRICE_ONE), (4, floor - PRICE_ONE)] {
        ok(w.publish(&house, sequence, &[(COLLARED, entry(outside))]));
        assert_eq!(w.market_state(&key, COLLARED).state.fair, outside);
        for side in [Side::Buy, Side::Sell] {
            let refused = w.trade_with(&trader, &key, COLLARED, side, LOT_ONE, None, None);
            assert_eq!(failed(refused), custom(PerpsError::BadEntry));
        }
    }
    // and the mark is held inside the collar whatever the makers say: the median of the
    // reference at 100 and the maker at 104 is 102, and the mark is the cap
    ok(w.publish(&house, 5, &[(COLLARED, entry(cap + 4 * PRICE_ONE))]));
    ok(w.update_mark(COLLARED, &[key]));
    assert_eq!(w.terms_state(COLLARED).mark, Some(cap));
    // far below: the mark moves six at a time and stops at the floor
    ok(w.publish(&house, 6, &[(COLLARED, entry(floor - 60 * PRICE_ONE))]));
    ok(w.publish_terms(&platform, COLLARED, &terms(floor), &[key]));
    assert_eq!(w.terms_state(COLLARED).mark, Some(cap - 6 * PRICE_ONE));
    ok(w.update_mark(COLLARED, &[key]));
    ok(w.update_mark(COLLARED, &[key]));
    assert_eq!(w.terms_state(COLLARED).mark, Some(floor));

    // back inside the collar, the market trades again
    ok(w.publish(&house, 7, &[(COLLARED, entry(floor))]));
    ok(w.trade_with(&trader, &key, COLLARED, Side::Sell, LOT_ONE, None, None));
    // a market with no cap takes any mark and any reference, as it always has
    ok(w.publish_terms(&platform, MARKET, &terms(-3 * PRICE_ONE), &[key]));
}

#[test]
fn a_pool_is_funded_by_anyone_and_taken_from_only_by_its_maker_down_to_what_it_must_hold() {
    let mut w = World::live();
    let (house, other) = (w.house.insecure_clone(), w.other.insecure_clone());
    let key = house.pubkey();
    let pool = w.pool(&key);
    ok(w.fund_pool(&other, &key, 5 * USDC));
    assert_eq!(w.balance(&pool), 10_005 * USDC);
    assert_eq!(
        failed(w.fund_pool(&other, &key, 0)),
        custom(PerpsError::BadAmount)
    );
    assert_eq!(
        failed(w.withdraw_pool(&other, &key, USDC)),
        custom(PerpsError::NotMaker)
    );

    // a trader's two lots: the pool must hold their initial margin
    ok(w.trade(Side::Buy, 2 * LOT_ONE));
    let required = w.maker_state(&key).required_total;
    assert_eq!(required, 16 * USDC);
    let spare = w.balance(&pool) - required;
    let short = custom(PerpsError::PoolShort);
    assert_eq!(failed(w.withdraw_pool(&house, &key, spare + 1)), short);
    assert_eq!(
        failed(w.withdraw_pool(&house, &key, 0)),
        custom(PerpsError::BadAmount)
    );
    let wallet = w.wallet(&key);
    let held = w.balance(&wallet);
    ok(w.withdraw_pool(&house, &key, spare));
    assert_eq!(w.balance(&pool), required);
    assert_eq!(w.balance(&wallet), held + spare);
    assert_eq!(failed(w.withdraw_pool(&house, &key, 1)), short);
}

#[test]
fn an_update_is_in_its_makers_own_sequence_and_only_for_its_own_markets() {
    let mut w = World::live();
    let (platform, house, other) = (
        w.platform.insecure_clone(),
        w.house.insecure_clone(),
        w.other.insecure_clone(),
    );
    ok(w.admit(&platform, &other.pubkey(), true));
    ok(w.open_market(&other, MARKET, &settings()));

    // the house is at its second update, the new maker at its first
    for wrong in [1, 3] {
        assert_eq!(
            failed(w.publish(&house, wrong, &[(MARKET, entry(101 * PRICE_ONE))])),
            custom(PerpsError::BadSequence)
        );
    }
    assert_eq!(
        failed(w.publish(&other, 2, &[(MARKET, entry(104 * PRICE_ONE))])),
        custom(PerpsError::BadSequence)
    );
    ok(w.publish(&other, 1, &[(MARKET, entry(104 * PRICE_ONE))]));
    ok(w.publish(&house, 2, &[(MARKET, entry(101 * PRICE_ONE))]));
    assert_eq!(w.maker_state(&house.pubkey()).sequence, 2);
    assert_eq!(w.maker_state(&other.pubkey()).sequence, 1);
    assert_eq!(
        w.market_state(&other.pubkey(), MARKET).state.fair,
        104 * PRICE_ONE
    );

    // no one publishes for another maker, or into another maker's market
    let theirs = w.market(&other.pubkey(), MARKET);
    let (house_key, other_key) = (house.pubkey(), other.pubkey());
    assert_eq!(
        failed(w.publish_to(&house, &other_key, 2, &[(theirs, entry(0))])),
        custom(PerpsError::NotMaker)
    );
    assert_eq!(
        failed(w.publish_to(&house, &house_key, 3, &[(theirs, entry(0))])),
        custom(PerpsError::NotMaker)
    );
    // an update names as many markets as it brings, and each once
    let own = w.market(&house_key, MARKET);
    assert_eq!(
        failed(w.publish_to(&house, &house_key, 3, &[])),
        custom(PerpsError::BadEntries)
    );
    assert_eq!(
        failed(w.publish_to(
            &house,
            &house_key,
            3,
            &[(own, entry(PRICE_ONE)), (own, entry(PRICE_ONE))]
        )),
        custom(PerpsError::BadSequence)
    );

    // a maker pauses its own market, and then only a trade that reduces it fills
    assert_eq!(
        failed(w.pause(&other, &house_key, MARKET, true)),
        custom(PerpsError::NotMaker)
    );
    assert_eq!(
        failed(
            w.pause(&other, &other_key, MARKET, true)
                .and(w.pause(&house, &other_key, MARKET, true))
        ),
        custom(PerpsError::NotMaker)
    );
    ok(w.trade(Side::Buy, LOT_ONE));
    ok(w.pause(&house, &house_key, MARKET, true));
    assert_eq!(
        failed(w.trade(Side::Buy, LOT_ONE)),
        custom(PerpsError::Refused)
    );
    ok(w.trade(Side::Sell, LOT_ONE));
    ok(w.pause(&house, &house_key, MARKET, false));
    ok(w.trade(Side::Buy, LOT_ONE));
}

// ─── a trader ────────────────────────────────────────────────────────────────

#[test]
fn a_trade_posts_margin_and_a_close_is_paid_from_the_pool_or_into_it() {
    let mut w = World::live();
    let (trader, house) = (w.trader.insecure_clone(), w.house.pubkey());
    let who = trader.pubkey();
    let start = money(&mut w, &who, &house);

    // two lots: sixteen of margin leave the trader for the house's margin vault
    let entry_price = trade_by_the_rules(&mut w, &trader, MARKET, Side::Buy, 2 * LOT_ONE);
    let opened = money(&mut w, &who, &house);
    assert_eq!(opened.trader, start.trader - 16 * USDC);
    assert_eq!(opened.margin, 16 * USDC);
    assert_eq!(opened.pool, start.pool);

    // the price rises three: one lot closes at a profit, paid from the pool
    reprice(&mut w, 2, 103 * PRICE_ONE);
    let exit = trade_by_the_rules(&mut w, &trader, MARKET, Side::Sell, LOT_ONE);
    assert!(exit > entry_price);
    let won = money(&mut w, &who, &house);
    let profit = (exit - entry_price) * USDC / PRICE_ONE;
    assert_eq!(won.pool, start.pool - profit);
    assert_eq!(won.trader, opened.trader + 8 * USDC + profit);
    assert_eq!(won.margin, 8 * USDC);

    // it falls back by more: the rest closes at a loss, paid into the pool
    reprice(&mut w, 3, 98 * PRICE_ONE);
    let exit = trade_by_the_rules(&mut w, &trader, MARKET, Side::Sell, LOT_ONE);
    assert!(exit < entry_price);
    let lost = money(&mut w, &who, &house);
    // a loss is rounded against the trader
    let loss = up((entry_price - exit) as i128 * USDC as i128, PRICE_ONE);
    assert_eq!(lost.pool, won.pool + loss);
    assert_eq!(lost.trader, won.trader + 8 * USDC - loss);
    assert_eq!(lost.margin, 0);
    assert_eq!(lost.insurance, 0);
    // flat, and nothing is owed or needed
    assert_eq!(w.position_state(&who, &house, MARKET).held(), None);
    let maker = w.maker_state(&house);
    assert_eq!(
        (maker.required_total, maker.floor_total, maker.owed_total),
        (0, 0, 0)
    );
    // every unit is somewhere: nothing was made or lost in moving it
    assert_eq!(
        lost.trader + lost.pool + lost.margin + lost.insurance,
        start.trader + start.pool + start.margin + start.insurance
    );
}

#[test]
fn one_fill_closes_a_position_and_opens_the_other_way() {
    let mut w = World::live();
    let (trader, house) = (w.trader.insecure_clone(), w.house.pubkey());
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Buy, 2 * LOT_ONE);
    let price = trade_by_the_rules(&mut w, &trader, MARKET, Side::Sell, 5 * LOT_ONE);
    let held = w
        .position_state(&trader.pubkey(), &house, MARKET)
        .held()
        .expect("a short");
    assert_eq!((held.lots, held.entry), (-3 * LOT_ONE, price));
    assert_eq!(held.margin, 24 * USDC);
    let mm = w.market_state(&house, MARKET);
    assert_eq!(
        (mm.state.inventory, mm.net_lots),
        (3 * LOT_ONE, -3 * LOT_ONE)
    );
    assert_eq!((mm.state.open_long, mm.state.open_short), (0, 3 * LOT_ONE));
    assert_eq!(w.terms_state(MARKET).net_open, -3 * LOT_ONE);
}

#[test]
fn a_trade_keeps_to_its_limit_its_sequence_and_its_own_accounts() {
    let mut w = World::live();
    let (trader, other, house) = (
        w.trader.insecure_clone(),
        w.other.insecure_clone(),
        w.house.pubkey(),
    );
    let limit = Some(100 * PRICE_ONE);
    assert_eq!(
        failed(w.trade_with(&trader, &house, MARKET, Side::Buy, LOT_ONE, limit, None)),
        custom(PerpsError::LimitPrice)
    );
    assert_eq!(
        failed(w.trade_with(&trader, &house, MARKET, Side::Buy, LOT_ONE, None, Some(2))),
        custom(PerpsError::WrongSequence)
    );
    assert_eq!(
        failed(w.trade_with(&trader, &house, MARKET, Side::Buy, 0, None, None)),
        custom(PerpsError::BadSize)
    );
    ok(w.trade_with(&trader, &house, MARKET, Side::Buy, LOT_ONE, None, Some(1)));

    // a trader pays from their own tokens: not from another's, and not into a pool that is not
    // this maker's
    let theirs = w.wallet(&other.pubkey());
    let accounts = w.trade_accounts(&trader.pubkey(), &house, MARKET, theirs);
    let data = World::trade_data(11, Side::Buy, LOT_ONE, None, None);
    assert_eq!(
        failed(w.send(&trader, accounts, data.clone())),
        custom(PerpsError::BadTokenAccount)
    );
    let platform = w.platform.insecure_clone();
    ok(w.admit(&platform, &other.pubkey(), true));
    let own = w.wallet(&trader.pubkey());
    let mut accounts = w.trade_accounts(&trader.pubkey(), &house, MARKET, own);
    accounts[7] = AccountMeta::new(w.pool(&other.pubkey()), false);
    assert_eq!(
        failed(w.send(&trader, accounts, data.clone())),
        custom(PerpsError::BadAccount)
    );
    // nor against a position that is another trader's
    let mut accounts = w.trade_accounts(&other.pubkey(), &house, MARKET, theirs);
    accounts[5] = AccountMeta::new(w.position(&trader.pubkey(), &house, MARKET), false);
    assert_eq!(
        failed(w.send(&other, accounts, data)),
        custom(PerpsError::BadAccount)
    );
    // a market with no terms has no mark, and nothing trades in it
    ok(w.list(&platform, (8, 7), USDC, None));
    let maker = w.house.insecure_clone();
    ok(w.open_market(&maker, (8, 7), &settings()));
    ok(w.publish(&maker, 2, &[((8, 7), entry(50 * PRICE_ONE))]));
    assert_eq!(
        failed(w.trade_with(&trader, &house, (8, 7), Side::Buy, LOT_ONE, None, None)),
        custom(PerpsError::NoMark)
    );
}

#[test]
fn a_trade_pays_the_taker_fee_to_the_insurance_fund_and_the_treasury() {
    let mut w = World::live();
    let (trader, house) = (w.trader.insecure_clone(), w.house.pubkey());
    let who = trader.pubkey();
    // a tenth of a unit of money a lot. The fund takes a fifth of it below its target.
    charge(&mut w, USDC / 10);
    assert_eq!(w.terms_state(MARKET).published.fee_per_lot, USDC / 10);
    let start = money(&mut w, &who, &house);
    assert_eq!((start.insurance, start.treasury), (0, 0));

    // five lots open: half a unit, on top of the forty of margin
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Buy, 5 * LOT_ONE);
    let opened = money(&mut w, &who, &house);
    assert_eq!(opened.trader, start.trader - 40 * USDC - USDC / 2);
    assert_eq!(
        (opened.insurance, opened.treasury),
        (USDC / 10, 2 * USDC / 5)
    );
    // the fee is the protocol's: none of it reaches the maker's pool or its margin vault
    assert_eq!((opened.pool, opened.margin), (start.pool, 40 * USDC));

    // a close pays it as an open does
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Sell, 2 * LOT_ONE);
    let closed = money(&mut w, &who, &house);
    assert_eq!(
        (closed.insurance, closed.treasury),
        (USDC / 10 + USDC / 25, 2 * USDC / 5 + 4 * USDC / 25)
    );
    // so does a fill that closes a position and opens the other way, on all of it
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Sell, 4 * LOT_ONE);
    let flipped = money(&mut w, &who, &house);
    assert_eq!(
        flipped.insurance + flipped.treasury,
        closed.insurance + closed.treasury + 2 * USDC / 5
    );

    // a fee rounds up to a whole unit of the mint, and a share of it down: the smallest size
    // pays 101 where 100.001 is due, and the fund takes 20 of it
    charge(&mut w, USDC / 10 + 1);
    let before = money(&mut w, &who, &house);
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Sell, 1);
    let least = money(&mut w, &who, &house);
    assert_eq!(
        (
            least.insurance - before.insurance,
            least.treasury - before.treasury
        ),
        (20, 81)
    );

    // close to its target the fund takes only what brings it there, and at it nothing. A slot
    // on, so the curve's cap on new exposure in one slot does not cut a fill short.
    let now = w.slot();
    w.svm.warp_to_slot(now + 1);
    charge(&mut w, USDC / 10);
    let target = w.config_state().fund_target;
    let fund = w.insurance();
    w.set_balance(&fund, target - 30_000);
    for to_fund in [20_000, 10_000, 0] {
        let before = money(&mut w, &who, &house);
        trade_by_the_rules(&mut w, &trader, MARKET, Side::Sell, LOT_ONE);
        let after = money(&mut w, &who, &house);
        assert_eq!(after.insurance - before.insurance, to_fund);
        assert_eq!(after.treasury - before.treasury, USDC / 10 - to_fund);
    }
    assert_eq!(w.balance(&fund), target);

    // a trader who holds the margin and not the fee does not trade
    let poor = funded(&mut w);
    let wallet = w.wallet(&poor.pubkey());
    w.set_balance(&wallet, 8 * USDC + USDC / 10 - 1);
    assert!(w
        .trade_with(&poor, &house, MARKET, Side::Sell, LOT_ONE, None, None)
        .is_err());
    assert_eq!(w.balance(&wallet), 8 * USDC + USDC / 10 - 1);
    w.set_balance(&wallet, 8 * USDC + USDC / 10);
    ok(w.trade_with(&poor, &house, MARKET, Side::Sell, LOT_ONE, None, None));
    assert_eq!(w.balance(&wallet), 0);

    // a market with no fee charges none
    charge(&mut w, 0);
    let before = money(&mut w, &who, &house);
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Buy, LOT_ONE);
    let free = money(&mut w, &who, &house);
    assert_eq!(
        (free.insurance, free.treasury),
        (before.insurance, before.treasury)
    );
}

#[test]
fn only_the_platform_sets_the_fund_and_its_target_and_shares_take_hold_at_the_next_fee() {
    let mut w = World::live();
    let (platform, other, trader, house) = (
        w.platform.insecure_clone(),
        w.other.insecure_clone(),
        w.trader.insecure_clone(),
        w.house.insecure_clone(),
    );
    let (who, maker) = (trader.pubkey(), house.pubkey());
    // as it is initialized: a fifth below a target of 50,000, and nothing above it
    let start = w.config_state();
    assert_eq!(
        (start.fund_target, start.fund_share, start.fund_share_above),
        (50_000 * USDC, 200, 0)
    );
    // no one but the platform sets it: not a stranger, not a maker, not the upgrade authority
    let authority = w.authority.insecure_clone();
    for by in [&other, &house, &authority] {
        assert_eq!(
            failed(w.set_fund(by, USDC, 100, 0)),
            custom(PerpsError::NotPlatform)
        );
    }
    // a share is between nothing and all of it, and a target is not below nothing
    for (target, share, above) in [
        (USDC, 1_001, 0),
        (USDC, 100, 1_001),
        (USDC, -1, 0),
        (-1, 100, 0),
    ] {
        assert_eq!(
            failed(w.set_fund(&platform, target, share, above)),
            custom(PerpsError::BadTerms)
        );
    }
    assert_eq!(w.config_state(), start);

    // a tenth of a unit of money a lot. One lot, so each fee is 100,000.
    charge(&mut w, USDC / 10);
    let fund = w.insurance();
    let mut slot = w.slot();
    let mut pays = |w: &mut World, side: Side| -> (i64, i64) {
        // a slot on each time, so the curve's cap on new exposure in one slot cuts no fill
        slot += 1;
        w.svm.warp_to_slot(slot);
        let before = money(w, &who, &maker);
        trade_by_the_rules(w, &trader, MARKET, side, LOT_ONE);
        let after = money(w, &who, &maker);
        (
            after.insurance - before.insurance,
            after.treasury - before.treasury,
        )
    };
    // the platform sets a tenth below a target of 2 units, and a fiftieth from it up. It moves
    // no money, and nothing else of the config changes.
    let balances = money(&mut w, &who, &maker);
    ok(w.set_fund(&platform, 2 * USDC, 100, 20));
    assert_eq!(
        w.config_state(),
        whether_perps_collateral::state::Config {
            fund_target: 2 * USDC,
            fund_share: 100,
            fund_share_above: 20,
            ..start
        }
    );
    assert_eq!(money(&mut w, &who, &maker), balances);
    // below the target: a tenth of the fee
    assert_eq!(pays(&mut w, Side::Buy), (10_000, 90_000));
    // just below it: the room that is left, and never less than the fiftieth
    w.set_balance(&fund, 2 * USDC - 5_000);
    assert_eq!(pays(&mut w, Side::Sell), (5_000, 95_000));
    w.set_balance(&fund, 2 * USDC - 1_000);
    assert_eq!(pays(&mut w, Side::Buy), (2_000, 98_000));
    // at the target and above it: the fiftieth
    assert!(w.balance(&fund) > 2 * USDC);
    assert_eq!(pays(&mut w, Side::Sell), (2_000, 98_000));
    // the target follows open interest up: the same fund is below it again
    ok(w.set_fund(&platform, 500 * USDC, 100, 20));
    assert_eq!(pays(&mut w, Side::Buy), (10_000, 90_000));
    // and down to nothing, with no share above: the fund takes nothing, as the rule was
    ok(w.set_fund(&platform, 0, 100, 0));
    assert_eq!(pays(&mut w, Side::Sell), (0, 100_000));
    // all of the fee above the target, if the platform says so
    ok(w.set_fund(&platform, 0, 0, 1_000));
    assert_eq!(pays(&mut w, Side::Buy), (100_000, 0));
    // the platform can set it and cannot take from it: the fund's balance is what was paid in
    let held = w.balance(&fund);
    ok(w.set_fund(&platform, 0, 0, 0));
    assert_eq!(w.balance(&fund), held);
}

#[test]
fn only_a_trade_pays_the_fee_and_only_the_platform_takes_the_treasury() {
    let mut w = World::live();
    let (platform, trader, other, house) = (
        w.platform.insecure_clone(),
        w.trader.insecure_clone(),
        w.other.insecure_clone(),
        w.house.pubkey(),
    );
    let who = trader.pubkey();
    charge(&mut w, USDC / 10);
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Buy, 5 * LOT_ONE);
    let (fund, treasury) = (w.insurance(), w.treasury());
    assert_eq!(
        (w.balance(&fund), w.balance(&treasury)),
        (USDC / 10, 2 * USDC / 5)
    );

    // a liquidation pays its penalty and no fee: `liquidate_by_the_rules` holds the treasury
    // to what it held
    reprice(&mut w, 2, 95 * PRICE_ONE);
    let (_, flows) = liquidate_by_the_rules(&mut w, &who);
    assert!(flows.to_insurance > 0);
    assert_eq!(w.balance(&treasury), 2 * USDC / 5);
    // a member of the ring pays it like anyone, out of the ring's till
    let ring = funded(&mut w);
    ok(w.set_ring(&platform, Some(&ring.pubkey())));
    let till = w.till(&ring.pubkey());
    let (held, in_till) = (w.balance(&fund), w.balance(&till));
    let config = w.config_state();
    ok(w.trade_ring(
        &ring,
        &house,
        MARKET,
        Side::Buy,
        LOT_ONE,
        Some(110 * PRICE_ONE),
    ));
    let to_fund = collateral::revenue_share(
        USDC / 10,
        held,
        config.fund_target,
        config.fund_share,
        config.fund_share_above,
    )
    .unwrap();
    assert_eq!(
        (w.balance(&fund), w.balance(&treasury), w.balance(&till)),
        (
            held + to_fund,
            2 * USDC / 5 + USDC / 10 - to_fund,
            in_till - USDC / 10
        )
    );
    let (held, earned) = (w.balance(&fund), w.balance(&treasury));

    // what the protocol has earned is the platform's to take, and no one else's
    let to = w.wallet(&platform.pubkey());
    let mine = w.wallet(&other.pubkey());
    assert_eq!(
        failed(w.withdraw_treasury_from(&other, treasury, mine, USDC / 5)),
        custom(PerpsError::NotPlatform)
    );
    for nothing in [0, -1] {
        assert_eq!(
            failed(w.withdraw_treasury(&platform, nothing)),
            custom(PerpsError::BadAmount)
        );
    }
    // not more than it holds
    assert!(w.withdraw_treasury(&platform, earned + 1).is_err());
    // and never from the insurance fund, or from a maker's pool
    for vault in [fund, w.pool(&house), w.margin(&house)] {
        assert_eq!(
            failed(w.withdraw_treasury_from(&platform, vault, to, 1)),
            custom(PerpsError::BadAccount)
        );
    }
    let before = w.balance(&to);
    ok(w.withdraw_treasury(&platform, USDC / 5));
    assert_eq!(w.balance(&treasury), earned - USDC / 5);
    assert_eq!(w.balance(&to), before + USDC / 5);
    // to any token account of the mint the platform names
    ok(w.withdraw_treasury_from(&platform, treasury, mine, earned - USDC / 5));
    assert_eq!(w.balance(&treasury), 0);
    assert_eq!(w.balance(&fund), held);

    // a trade's treasury is the program's own: no other account takes its place
    let tokens = w.wallet(&who);
    let mut accounts = w.trade_accounts(&who, &house, MARKET, tokens);
    accounts[10] = AccountMeta::new(mine, false);
    assert_eq!(
        failed(w.send(
            &trader,
            accounts,
            World::trade_data(11, Side::Buy, LOT_ONE, None, None)
        )),
        custom(PerpsError::BadAccount)
    );
}

#[test]
fn margin_is_added_at_any_time_and_taken_out_down_to_the_initial_margin() {
    let mut w = World::live();
    let (trader, other, house) = (
        w.trader.insecure_clone(),
        w.other.insecure_clone(),
        w.house.pubkey(),
    );
    let who = trader.pubkey();
    // the mark starts at the price paid, so the position has lost nothing yet
    let price = trade_by_the_rules(&mut w, &trader, MARKET, Side::Buy, 2 * LOT_ONE);
    reprice(&mut w, 2, price);
    let before = money(&mut w, &who, &house);

    ok(w.add_margin(&trader, &house, MARKET, 4 * USDC));
    let added = money(&mut w, &who, &house);
    assert_eq!(added.trader, before.trader - 4 * USDC);
    assert_eq!(added.margin, before.margin + 4 * USDC);
    assert_eq!(w.position_state(&who, &house, MARKET).margin, 20 * USDC);
    assert_eq!(
        failed(w.add_margin(&trader, &house, MARKET, 0)),
        custom(PerpsError::BadAmount)
    );

    // what stays must be the initial margin of sixteen
    assert_eq!(
        failed(w.remove_margin(&trader, &house, MARKET, 4 * USDC + 1)),
        custom(PerpsError::Undercollateralised)
    );
    ok(w.remove_margin(&trader, &house, MARKET, 4 * USDC));
    assert_eq!(money(&mut w, &who, &house), before);
    assert_eq!(w.position_state(&who, &house, MARKET).margin, 16 * USDC);
    // no one touches another's margin
    assert_eq!(
        failed(w.remove_margin_from(&other, &who, &house, MARKET, 1)),
        custom(PerpsError::BadAccount)
    );
    // and a flat position has none to move
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Sell, 2 * LOT_ONE);
    assert_eq!(
        failed(w.add_margin(&trader, &house, MARKET, USDC)),
        custom(PerpsError::NoPosition)
    );
    assert_eq!(
        failed(w.remove_margin(&trader, &house, MARKET, USDC)),
        custom(PerpsError::NoPosition)
    );
}

// ─── a keeper ────────────────────────────────────────────────────────────────

#[test]
fn the_mark_is_the_median_of_the_reference_and_every_maker_that_is_not_stale() {
    let mut w = World::live();
    let (platform, house, other) = (
        w.platform.insecure_clone(),
        w.house.insecure_clone(),
        w.other.insecure_clone(),
    );
    let (a, b) = (house.pubkey(), other.pubkey());
    ok(w.admit(&platform, &b, true));
    ok(w.open_market(&other, MARKET, &settings()));
    // a maker that has published nothing does not count: the reference and the house, at 100
    ok(w.update_mark(MARKET, &[a, b]));
    assert_eq!(w.terms_state(MARKET).mark, Some(100 * PRICE_ONE));

    // every maker in the market, each once, in the order of their markets' addresses
    let wrong = custom(PerpsError::BadMakers);
    assert_eq!(failed(w.update_mark(MARKET, &[a])), wrong);
    assert_eq!(failed(w.update_mark(MARKET, &[a, a])), wrong);
    let mut reversed = w.makers_of(MARKET, &[a, b]);
    reversed.swap(0, 2);
    reversed.swap(1, 3);
    assert_eq!(failed(w.update_mark_with(MARKET, reversed)), wrong);
    // a maker market with a maker that is not its own
    let mut crossed = w.makers_of(MARKET, &[a, b]);
    crossed.swap(1, 3);
    assert_eq!(failed(w.update_mark_with(MARKET, crossed)), wrong);

    // the second maker at 104 and good for one slot: the median of 100, 100 and 104
    let fresh_for_a_slot = Entry {
        stale_after_slots: 1,
        ..entry(104 * PRICE_ONE)
    };
    ok(w.publish(&other, 1, &[(MARKET, fresh_for_a_slot)]));
    ok(w.update_mark(MARKET, &[a, b]));
    assert_eq!(w.terms_state(MARKET).mark, Some(100 * PRICE_ONE));
    // the reference moves to 106: the median of 100, 104 and 106
    let moved = Published {
        reference_fair: 106 * PRICE_ONE,
        ..terms(0)
    };
    ok(w.publish_terms(&platform, MARKET, &moved, &[a, b]));
    assert_eq!(w.terms_state(MARKET).mark, Some(104 * PRICE_ONE));
    // two slots on, the second maker's price is stale and is left out: 100 and 106, at 103
    let now = w.slot();
    w.svm.warp_to_slot(now + 2);
    ok(w.update_mark(MARKET, &[a, b]));
    let marked = w.terms_state(MARKET);
    assert_eq!(marked.mark, Some(103 * PRICE_ONE));
    assert_eq!(marked.mark_slot, now + 2);
}

#[test]
fn the_mark_moves_no_further_than_its_limit_in_one_update() {
    let mut w = World::live();
    let house = w.house.pubkey();
    // both the reference and the house jump to 120, and the mark may move six at once
    reprice(&mut w, 2, 120 * PRICE_ONE);
    assert_eq!(w.terms_state(MARKET).mark, Some(106 * PRICE_ONE));
    ok(w.update_mark(MARKET, &[house]));
    assert_eq!(w.terms_state(MARKET).mark, Some(112 * PRICE_ONE));
    for _ in 0..2 {
        ok(w.update_mark(MARKET, &[house]));
    }
    assert_eq!(w.terms_state(MARKET).mark, Some(120 * PRICE_ONE));
}

#[test]
fn funding_goes_with_the_roll_and_is_settled_when_a_position_is_next_touched() {
    let mut w = World::live();
    let (platform, trader, house) = (
        w.platform.insecure_clone(),
        w.trader.insecure_clone(),
        w.house.pubkey(),
    );
    let who = trader.pubkey();
    // longs pay a roll of half a unit a day, and a skew of up to a fifth of one
    let charged = Published {
        roll_per_day: PRICE_ONE / 2,
        skew_scale: 100 * LOT_ONE,
        skew_cap: PRICE_ONE / 5,
        ..terms(100 * PRICE_ONE)
    };
    ok(w.publish_terms(&platform, MARKET, &charged, &[house]));
    let entry_price = trade_by_the_rules(&mut w, &trader, MARKET, Side::Buy, 2 * LOT_ONE);
    // terms published again within the issue day add no funding, however often
    reprice(&mut w, 2, entry_price);
    let same_day = w.terms_state(MARKET);
    assert_eq!(
        (same_day.funding_index, same_day.funding_day),
        (0, ISSUE as u64)
    );

    // the window rolls: the platform's next terms carry the next issue day, and with them
    // goes a day's funding at the roll and the skew published for the day that is ending,
    // not at the roll the new terms bring
    let rolled = Published {
        issue_day: ISSUE + 1,
        roll_per_day: PRICE_ONE,
        ..w.terms_state(MARKET).published
    };
    ok(w.publish_terms(&platform, MARKET, &rolled, &[house]));
    let skew = collateral::skew(2 * LOT_ONE, charged.skew_scale, charged.skew_cap).unwrap();
    assert_eq!(skew, 80);
    let first = PRICE_ONE / 2 + skew;
    let applied = w.terms_state(MARKET);
    assert_eq!(
        (applied.funding_index, applied.funding_day),
        (first, ISSUE as u64 + 1)
    );
    assert_eq!(applied.published.roll_per_day, PRICE_ONE);
    // the same issue day again adds none, and an earlier one is refused
    ok(w.publish_terms(&platform, MARKET, &rolled, &[house]));
    assert_eq!(w.terms_state(MARKET).funding_index, first);
    assert_eq!(
        failed(w.publish_terms(&platform, MARKET, &charged, &[house])),
        custom(PerpsError::NotDue)
    );
    // a day that was missed is not made up: three days on, one more day's rate, at the roll
    // of the terms then in force
    let later = Published {
        issue_day: ISSUE + 4,
        ..rolled
    };
    ok(w.publish_terms(&platform, MARKET, &later, &[house]));
    let index = first + PRICE_ONE + skew;
    let funded = w.terms_state(MARKET);
    assert_eq!(
        (funded.funding_index, funded.funding_day),
        (index, ISSUE as u64 + 4)
    );
    // no one else adds funding, and no clock does: the instruction that did is gone
    let keeper = w.keeper.insecure_clone();
    let terms_account = w.terms(MARKET);
    assert_eq!(
        failed(w.send(
            &keeper,
            vec![AccountMeta::new(terms_account, false)],
            vec![15u8]
        )),
        custom(PerpsError::BadInstruction)
    );

    // the position has not been touched, so it has paid nothing yet
    let before = money(&mut w, &who, &house);
    assert_eq!(w.position_state(&who, &house, MARKET).funding_entry, 0);
    // closing at the price paid, it pays both days on its two lots, into the pool
    w.set_market(&house, MARKET, |mm| {
        mm.state.half_spread = 0;
        mm.state.slope = 0;
        mm.state.fair = entry_price;
    });
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Sell, 2 * LOT_ONE);
    let after = money(&mut w, &who, &house);
    let paid = up(2 * index as i128 * USDC as i128, PRICE_ONE);
    assert_eq!(after.pool, before.pool + paid);
    assert_eq!(after.trader, before.trader + 16 * USDC - paid);
}

#[test]
fn at_a_roll_the_mark_moves_by_the_published_roll_and_its_limit_is_on_what_is_left() {
    let mut w = World::live();
    let (platform, house) = (w.platform.insecure_clone(), w.house.insecure_clone());
    let maker = house.pubkey();
    // the mark may move 6 at once. The platform says tomorrow's window is 20 lower.
    let today = Published {
        roll_per_day: -20 * PRICE_ONE,
        ..terms(100 * PRICE_ONE)
    };
    ok(w.publish_terms(&platform, MARKET, &today, &[maker]));
    assert_eq!(w.terms_state(MARKET).mark, Some(100 * PRICE_ONE));

    // the same day: a step of 20 is held to the limit, as any step is
    reprice(&mut w, 2, 80 * PRICE_ONE);
    assert_eq!(w.terms_state(MARKET).mark, Some(94 * PRICE_ONE));
    // a keeper moves it again, 6 at a time
    ok(w.update_mark(MARKET, &[maker]));
    assert_eq!(w.terms_state(MARKET).mark, Some(88 * PRICE_ONE));
    reprice(&mut w, 3, 100 * PRICE_ONE);
    ok(w.update_mark(MARKET, &[maker]));
    ok(w.update_mark(MARKET, &[maker]));
    assert_eq!(w.terms_state(MARKET).mark, Some(100 * PRICE_ONE));

    // the window rolls, and fair value is 19 lower: one off what the roll said. Funding
    // charges the 20 in the same instruction, and the mark is where the new terms put it,
    // though that is three times its limit away.
    ok(w.publish(&house, 4, &[(MARKET, entry(81 * PRICE_ONE))]));
    let tomorrow = Published {
        issue_day: ISSUE + 1,
        reference_fair: 81 * PRICE_ONE,
        roll_per_day: 0,
        ..today
    };
    ok(w.publish_terms(&platform, MARKET, &tomorrow, &[maker]));
    let rolled = w.terms_state(MARKET);
    assert_eq!(rolled.funding_index, -20 * PRICE_ONE);
    assert_eq!(rolled.mark, Some(81 * PRICE_ONE));

    // what the roll did not say is still held to the limit. The next day's terms carry a
    // roll of nothing, and a step of 10 with them is cut to 6.
    ok(w.publish(&house, 5, &[(MARKET, entry(91 * PRICE_ONE))]));
    let after = Published {
        issue_day: ISSUE + 2,
        reference_fair: 91 * PRICE_ONE,
        ..tomorrow
    };
    ok(w.publish_terms(&platform, MARKET, &after, &[maker]));
    assert_eq!(w.terms_state(MARKET).mark, Some(87 * PRICE_ONE));

    // a roll the fair value did not follow: the mark is carried by the roll and comes back
    // only as far as its limit lets it, either way
    let wrong = Published {
        issue_day: ISSUE + 3,
        roll_per_day: 30 * PRICE_ONE,
        ..after
    };
    ok(w.publish_terms(&platform, MARKET, &wrong, &[maker]));
    ok(w.update_mark(MARKET, &[maker]));
    assert_eq!(w.terms_state(MARKET).mark, Some(91 * PRICE_ONE));
    let next = Published {
        issue_day: ISSUE + 4,
        roll_per_day: 0,
        ..wrong
    };
    ok(w.publish_terms(&platform, MARKET, &next, &[maker]));
    // carried 30 up to 121, and held to 6 on the way back to 91
    assert_eq!(w.terms_state(MARKET).mark, Some(115 * PRICE_ONE));
    assert_eq!(w.terms_state(MARKET).funding_index, 10 * PRICE_ONE);
}

/// Liquidates the trader's position against the house and holds the chain to the rules: the size
/// is `size_to_close` at the mark, the exit is the curve's price for it, and every token account
/// ends where `liquidate` puts it. Returns the size closed and the flows.
fn liquidate_by_the_rules(w: &mut World, trader: &Address) -> (i64, Flows) {
    let (keeper, house) = (w.keeper.insecure_clone(), w.house.pubkey());
    let terms = w.terms_state(MARKET);
    let mm = w.market_state(&house, MARKET);
    let open = w
        .position_state(trader, &house, MARKET)
        .held()
        .expect("a position");
    let before = money(w, trader, &house);
    let (rules, mark) = (terms.terms(), terms.mark.expect("a mark"));
    let closed = collateral::size_to_close(&open, mark, terms.funding_index, &rules).unwrap();
    let mut curve = mm.state;
    let exit = collateral::exit_on_market(&mut curve, w.slot(), open.lots, closed, mark).unwrap();
    let (rest, flows, _) = collateral::liquidate(
        &open,
        mark,
        exit,
        terms.funding_index,
        &rules,
        before.insurance,
    )
    .unwrap();
    ok(w.liquidate(&keeper, trader, &house, MARKET));
    assert_eq!(w.position_state(trader, &house, MARKET).held(), rest);
    let expected = moved(
        &before,
        &[flows],
        open.margin,
        rest.map_or(0, |p: Position| p.margin),
    );
    assert_eq!(money(w, trader, &house), expected);
    let after = w.market_state(&house, MARKET);
    assert_eq!(after.state.inventory, curve.inventory);
    assert_eq!(after.net_lots, mm.net_lots - open.lots.signum() * closed);
    (closed, flows)
}

#[test]
fn a_keeper_liquidates_part_of_a_position_below_maintenance_and_then_the_rest() {
    let mut w = World::live();
    let (keeper, trader, house) = (
        w.keeper.insecure_clone(),
        w.trader.insecure_clone(),
        w.house.pubkey(),
    );
    let who = trader.pubkey();
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Buy, 5 * LOT_ONE);
    // forty of margin against a maintenance of twenty: healthy
    assert_eq!(
        failed(w.liquidate(&keeper, &who, &house, MARKET)),
        custom(PerpsError::Healthy)
    );
    // the price falls five: the position has lost more than twenty
    reprice(&mut w, 2, 95 * PRICE_ONE);
    let (closed, flows) = liquidate_by_the_rules(&mut w, &who);
    // part of it, and at least a fifth
    assert!((LOT_ONE..5 * LOT_ONE).contains(&closed));
    // the penalty on the part closed: half to the keeper, half to the insurance fund
    let penalty = collateral::requirement(USDC, closed).unwrap();
    assert_eq!(flows.to_keeper + flows.to_insurance, penalty);
    assert_eq!(flows.to_keeper, penalty / 2);
    // a partial liquidation returns nothing to the trader
    assert_eq!(flows.to_trader, 0);
    let rest = w
        .position_state(&who, &house, MARKET)
        .held()
        .expect("the rest");
    assert_eq!(rest.lots, 5 * LOT_ONE - closed);
    // only the position's own trader is paid what a liquidation leaves
    let other = w.other.pubkey();
    let wrong = w.wallet(&other);
    let mut accounts = vec![
        AccountMeta::new_readonly(keeper.pubkey(), true),
        AccountMeta::new_readonly(w.config(), false),
        AccountMeta::new(w.terms(MARKET), false),
        AccountMeta::new(w.maker(&house), false),
        AccountMeta::new(w.market(&house, MARKET), false),
        AccountMeta::new(w.position(&who, &house, MARKET), false),
        AccountMeta::new(wrong, false),
    ];
    let keeper_wallet = w.wallet(&keeper.pubkey());
    for address in [
        keeper_wallet,
        w.pool(&house),
        w.margin(&house),
        w.insurance(),
    ] {
        accounts.push(AccountMeta::new(address, false));
    }
    accounts.push(AccountMeta::new_readonly(TOKEN_PROGRAM_ID, false));
    // (whether or not it can be liquidated again, the wrong account is refused first)
    assert_eq!(
        failed(w.send(&keeper, accounts, vec![16u8])),
        custom(PerpsError::BadTokenAccount)
    );

    // the rest was left with its initial margin at the mark: it is healthy again
    assert_eq!(
        failed(w.liquidate(&keeper, &who, &house, MARKET)),
        custom(PerpsError::Healthy)
    );

    // the price keeps falling five at a time. Each fall takes the rest below maintenance again,
    // and a keeper closes most of it, until what would be left is too small to leave open.
    let (mut sequence, mut fair, mut steps) = (3, 90, 0);
    while w.position_state(&who, &house, MARKET).held().is_some() {
        reprice(&mut w, sequence, fair * PRICE_ONE);
        liquidate_by_the_rules(&mut w, &who);
        sequence += 1;
        fair -= 5;
        steps += 1;
        assert!(steps <= 8, "a position is not closed in crumbs");
    }
    assert!(steps >= 2, "the first fall closes part and not all");
    let maker = w.maker_state(&house);
    assert_eq!((maker.required_total, maker.owed_total), (0, 0));
    assert_eq!(w.balance(&w.margin(&house)), 0);
    assert_eq!(
        failed(w.liquidate(&keeper, &who, &house, MARKET)),
        custom(PerpsError::NoPosition)
    );
}

#[test]
fn what_a_liquidated_position_still_owes_comes_from_the_insurance_fund_and_then_the_maker() {
    let mut w = World::live();
    let (trader, other, house) = (
        w.trader.insecure_clone(),
        w.other.insecure_clone(),
        w.house.pubkey(),
    );
    let who = trader.pubkey();
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Buy, 5 * LOT_ONE);
    // the mark gaps down twelve in two updates before any keeper comes: the forty of margin
    // cannot cover a loss of about sixty
    reprice(&mut w, 2, 94 * PRICE_ONE);
    reprice(&mut w, 3, 88 * PRICE_ONE);
    ok(w.fund_insurance(&other, 5 * USDC));
    assert_eq!(
        failed(w.fund_insurance(&other, 0)),
        custom(PerpsError::BadAmount)
    );
    let before = money(&mut w, &who, &house);
    assert_eq!(before.insurance, 5 * USDC);
    let (closed, flows) = liquidate_by_the_rules(&mut w, &who);
    // all of it, with nothing left for the trader, the keeper or a penalty
    assert_eq!(closed, 5 * LOT_ONE);
    assert_eq!(
        (flows.to_trader, flows.to_keeper, flows.to_insurance),
        (0, 0, 0)
    );
    // the fund pays the maker all it has, and the maker bears the rest
    assert_eq!(flows.from_insurance, 5 * USDC);
    assert!(flows.maker_bears > 0);
    assert_eq!(flows.to_pool, 40 * USDC + 5 * USDC);
    let after = money(&mut w, &who, &house);
    assert_eq!(after.insurance, 0);
    assert_eq!(after.pool, before.pool + 45 * USDC);
    assert_eq!(after.margin, 0);
}

#[test]
fn a_maker_whose_pool_is_short_only_reduces_and_its_winners_are_closed_at_the_mark() {
    let mut w = World::live();
    let (keeper, house, trader, other) = (
        w.keeper.insecure_clone(),
        w.house.insecure_clone(),
        w.trader.insecure_clone(),
        w.other.insecure_clone(),
    );
    let (key, who) = (house.pubkey(), trader.pubkey());
    let pool = w.pool(&key);
    // a trader long five lots and another short one, and the house keeps only what it must
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Buy, 5 * LOT_ONE);
    trade_by_the_rules(&mut w, &other, MARKET, Side::Sell, LOT_ONE);
    let required = w.maker_state(&key).required_total;
    let spare = w.balance(&pool) - required;
    ok(w.withdraw_pool(&house, &key, spare));
    // its pool covers it: no one is closed against it
    assert_eq!(
        failed(w.reduce(&keeper, &who, &key, MARKET)),
        custom(PerpsError::PoolCovered)
    );

    // the price rises six: the long is owed about thirty more than the pool was holding for it
    reprice(&mut w, 2, 106 * PRICE_ONE);
    let maker = w.maker_state(&key);
    assert!(maker.owed_total > 0);
    assert!(w.balance(&pool) < maker.floor_total);
    // the curve now fills only what reduces the house: the house is short four, so a sale to it
    // fills and a purchase from it does not
    let third = funded(&mut w);
    assert_eq!(
        failed(w.trade_with(&third, &key, MARKET, Side::Buy, LOT_ONE, None, None)),
        custom(PerpsError::Refused)
    );
    // a losing position is not closed this way
    assert_eq!(
        failed(w.reduce(&keeper, &other.pubkey(), &key, MARKET)),
        custom(PerpsError::NotWinner)
    );

    // the winner is closed whole at the mark and paid in full: the pool still holds what is owed
    let terms = w.terms_state(MARKET);
    let open = w
        .position_state(&who, &key, MARKET)
        .held()
        .expect("the long");
    let before = money(&mut w, &who, &key);
    let flows = collateral::reduce(
        &open,
        terms.mark.unwrap(),
        terms.funding_index,
        &terms.terms(),
        before.pool,
        before.insurance,
        maker.owed_total,
    )
    .unwrap();
    assert_eq!(flows.unpaid, 0);
    ok(w.reduce(&keeper, &who, &key, MARKET));
    assert_eq!(
        money(&mut w, &who, &key),
        moved(&before, &[flows], open.margin, 0)
    );
    assert_eq!(w.position_state(&who, &key, MARKET).held(), None);
    // the house took the long's five lots at the mark: it is now long one, against the short
    let mm = w.market_state(&key, MARKET);
    assert_eq!((mm.state.inventory, mm.net_lots), (LOT_ONE, -LOT_ONE));
    assert_eq!(w.terms_state(MARKET).net_open, -LOT_ONE);
    let (cover, owed) = cover_of(&w, &key, &[MARKET]);
    let maker = w.maker_state(&key);
    assert_eq!(
        (maker.required_total, maker.floor_total, maker.owed_total),
        (cover.required, cover.floor, owed)
    );
}

#[test]
fn a_pool_that_cannot_pay_its_winners_in_full_pays_each_the_same_share() {
    let mut w = World::live();
    let (keeper, house, trader, other) = (
        w.keeper.insecure_clone(),
        w.house.insecure_clone(),
        w.trader.insecure_clone(),
        w.other.insecure_clone(),
    );
    let (key, who) = (house.pubkey(), trader.pubkey());
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Buy, 5 * LOT_ONE);
    reprice(&mut w, 2, 106 * PRICE_ONE);
    // the pool has lost all but ten, and the insurance fund holds five: fifteen against about
    // thirty owed
    let pool = w.pool(&key);
    w.set_balance(&pool, 10 * USDC);
    ok(w.fund_insurance(&other, 5 * USDC));
    let (terms, maker) = (w.terms_state(MARKET), w.maker_state(&key));
    let open = w
        .position_state(&who, &key, MARKET)
        .held()
        .expect("the long");
    // a close on the curve cannot be paid: it waits for the pool, or for a keeper
    assert_eq!(
        failed(w.trade_with(&trader, &key, MARKET, Side::Sell, 5 * LOT_ONE, None, None)),
        custom(PerpsError::PoolShort)
    );
    let before = money(&mut w, &who, &key);
    let flows = collateral::reduce(
        &open,
        terms.mark.unwrap(),
        terms.funding_index,
        &terms.terms(),
        before.pool,
        before.insurance,
        maker.owed_total,
    )
    .unwrap();
    // its margin comes back whole, with the fifteen there is
    assert_eq!(flows.to_trader, open.margin + 15 * USDC);
    assert_eq!(
        (flows.to_pool, flows.from_insurance),
        (-10 * USDC, 5 * USDC)
    );
    assert_eq!(flows.unpaid, maker.owed_total - 15 * USDC);
    ok(w.reduce(&keeper, &who, &key, MARKET));
    assert_eq!(
        money(&mut w, &who, &key),
        moved(&before, &[flows], open.margin, 0)
    );
}

// ─── the ring ────────────────────────────────────────────────────────────────

fn returned(meta: &litesvm::types::TransactionMetadata) -> Vec<i64> {
    let (numbers, rest) = meta.return_data.data.as_chunks::<8>();
    assert!(rest.is_empty());
    numbers
        .iter()
        .map(|chunk| i64::from_le_bytes(*chunk))
        .collect()
}

/// A quote on the house's curve as it stands, for a member who holds `position`.
fn ring_quote(w: &World, side: Side, lots: i64, position: i64) -> i64 {
    let house = w.house.pubkey();
    w.market_state(&house, MARKET)
        .state
        .quote(
            w.slot(),
            &Order {
                side,
                lots,
                limit_price: None,
                expected_sequence: None,
                position,
            },
        )
        .expect("the curve fills")
        .price
}

/// How far past the quote a member's limit sits in these tests: a hundredth of the market's unit.
const ALLOWANCE: i64 = PRICE_ONE / 100;
/// The taker fee these tests charge: a tenth of a unit of money a lot.
const RING_FEE: i64 = USDC / 10;

/// The ring registered, with a taker fee published, and its till.
fn ring_world() -> (World, Keypair, Address) {
    let mut w = World::live();
    let platform = w.platform.insecure_clone();
    let ring = funded(&mut w);
    ok(w.set_ring(&platform, Some(&ring.pubkey())));
    charge(&mut w, RING_FEE);
    let till = w.till(&ring.pubkey());
    (w, ring, till)
}

/// A member of the ring opens `lots` (signed) at a limit a hundredth past the quote, with the
/// fee in the till. Returns the position as the ring would name it.
fn ring_open(w: &mut World, ring: &Keypair, till: &Address, lots: i64) -> Position {
    let house = w.house.pubkey();
    let side = if lots > 0 { Side::Buy } else { Side::Sell };
    let limit = ring_quote(w, side, lots.abs(), 0) + side.sign() * ALLOWANCE;
    let fee = collateral::requirement(RING_FEE, lots).unwrap();
    w.set_balance(till, fee);
    let numbers = returned(&ok(w.trade_ring(
        ring,
        &house,
        MARKET,
        side,
        lots.abs(),
        Some(limit),
    )));
    assert_eq!(w.balance(till), 0);
    Position {
        lots,
        entry: limit,
        margin: numbers[6],
        funding_entry: numbers[7],
    }
}

#[test]
fn a_member_of_the_ring_opens_at_their_limit_and_pays_the_fee_from_the_till() {
    let mut w = World::live();
    let (platform, house) = (w.platform.insecure_clone(), w.house.pubkey());
    let ring = funded(&mut w);
    let limit = ring_quote(&w, Side::Buy, 3 * LOT_ONE, 0) + ALLOWANCE;
    assert_eq!(
        failed(w.trade_ring(&ring, &house, MARKET, Side::Buy, LOT_ONE, Some(limit))),
        custom(PerpsError::NotRing)
    );
    ok(w.set_ring(&platform, Some(&ring.pubkey())));
    let stranger = funded(&mut w);
    assert_eq!(
        failed(w.trade_ring(&stranger, &house, MARKET, Side::Buy, LOT_ONE, Some(limit))),
        custom(PerpsError::NotRing)
    );
    charge(&mut w, RING_FEE);
    let till = w.till(&ring.pubkey());
    let fee = 3 * RING_FEE;

    // a member trades at their limit, so a trade for one names it
    assert_eq!(
        failed(w.trade_ring(&ring, &house, MARKET, Side::Buy, 3 * LOT_ONE, None)),
        custom(PerpsError::BadInstruction)
    );
    // the till is the ring's own token account, and no one else's
    let trader = w.trader.pubkey();
    let mut accounts = w.ring_accounts(&ring.pubkey(), &house, MARKET);
    accounts[6] = AccountMeta::new(w.wallet(&trader), false);
    assert_eq!(
        failed(w.send(
            &ring,
            accounts,
            World::trade_data(19, Side::Buy, 3 * LOT_ONE, Some(limit), None)
        )),
        custom(PerpsError::BadTokenAccount)
    );
    // a till that does not hold the fee: the trade does not stand
    w.set_balance(&till, fee - 1);
    assert!(w
        .trade_ring(&ring, &house, MARKET, Side::Buy, 3 * LOT_ONE, Some(limit))
        .is_err());
    // a limit the curve does not fill within
    w.set_balance(&till, fee);
    assert_eq!(
        failed(w.trade_ring(
            &ring,
            &house,
            MARKET,
            Side::Buy,
            3 * LOT_ONE,
            Some(limit - 2 * ALLOWANCE)
        )),
        custom(PerpsError::LimitPrice)
    );

    let quote = limit - ALLOWANCE;
    let (fund, treasury, pool) = (w.insurance(), w.treasury(), w.pool(&house));
    let before = (w.balance(&fund), w.balance(&treasury), w.balance(&pool));
    let config = w.config_state();
    let now = w.slot();
    let meta = ok(w.trade_ring(&ring, &house, MARKET, Side::Buy, 3 * LOT_ONE, Some(limit)));
    // what goes back to the ring: lots, refused, the fill's price, the update, the slot, the fee,
    // the margin the position posts and the funding index it enters at
    let margin = collateral::requirement(8 * USDC, 3 * LOT_ONE).unwrap();
    assert_eq!(
        returned(&meta),
        vec![3 * LOT_ONE, 0, quote, 1, now as i64, fee, margin, 0]
    );
    // the fee left the till for the insurance fund and the treasury, and nothing else moved:
    // the member's margin is the ring's to hold
    let to_fund = collateral::revenue_share(
        fee,
        before.0,
        config.fund_target,
        config.fund_share,
        config.fund_share_above,
    )
    .unwrap();
    assert_eq!(
        (
            w.balance(&fund),
            w.balance(&treasury),
            w.balance(&pool),
            w.balance(&till)
        ),
        (before.0 + to_fund, before.1 + fee - to_fund, before.2, 0)
    );
    // the member is in the house's inventory and the open interest, and among its traders at
    // the limit they entered at
    let mm = w.market_state(&house, MARKET);
    assert_eq!(
        (mm.state.inventory, mm.state.open_long),
        (-3 * LOT_ONE, 3 * LOT_ONE)
    );
    assert_eq!(
        (mm.net_lots, mm.basis),
        (3 * LOT_ONE, 3 * LOT_ONE as i128 * limit as i128)
    );
    assert_eq!(w.terms_state(MARKET).net_open, 3 * LOT_ONE);
    // the house's pool must hold the initial margin of that inventory, and owes the member
    // nothing while the mark is below their entry
    let maker = w.maker_state(&house);
    assert_eq!((maker.required_total, maker.owed_total), (24 * USDC, 0));
    holds_cover(&w);

    // a pool that would not cover the inventory after a trade does not take it
    w.set_balance(&till, RING_FEE);
    let next = ring_quote(&w, Side::Buy, LOT_ONE, 0) + ALLOWANCE;
    w.set_balance(&pool, 30 * USDC);
    assert_eq!(
        failed(w.trade_ring(&ring, &house, MARKET, Side::Buy, LOT_ONE, Some(next))),
        custom(PerpsError::PoolShort)
    );
    // one that does not cover it now fills only what reduces the house
    w.set_balance(&pool, 20 * USDC);
    assert_eq!(
        failed(w.trade_ring(&ring, &house, MARKET, Side::Buy, LOT_ONE, Some(next))),
        custom(PerpsError::Refused)
    );
    // and a size the curve fills only part of is refused whole: the ring's note is for all of it
    w.set_balance(&pool, 10_000 * USDC);
    let cap = settings().slot_cap;
    w.set_balance(&till, 1_000 * USDC);
    assert_eq!(
        failed(w.trade_ring(
            &ring,
            &house,
            MARKET,
            Side::Buy,
            2 * cap,
            Some(200 * PRICE_ONE)
        )),
        custom(PerpsError::Refused)
    );
}

/// The house's totals are what its one market's accounts give afresh.
fn holds_cover(w: &World) {
    let house = w.house.pubkey();
    let (cover, owed) = cover_of(w, &house, &[MARKET]);
    let maker = w.maker_state(&house);
    assert_eq!(
        (maker.required_total, maker.floor_total, maker.owed_total),
        (cover.required, cover.floor, owed)
    );
}

#[test]
fn a_member_of_the_ring_closes_at_their_limit_and_the_till_carries_what_crosses() {
    let (mut w, ring, till) = ring_world();
    let house = w.house.pubkey();
    let (fund, treasury, pool) = (w.insurance(), w.treasury(), w.pool(&house));
    let money = |w: &World| {
        (
            w.balance(&pool),
            w.balance(&till),
            w.balance(&fund),
            w.balance(&treasury),
        )
    };

    // A profit. The house's price rises, and the member sells the whole position at a limit a
    // hundredth below the quote. The pool pays the profit into the till, and the fee comes out.
    let held = ring_open(&mut w, &ring, &till, 3 * LOT_ONE);
    reprice(&mut w, 2, 104 * PRICE_ONE);
    let limit = ring_quote(&w, Side::Sell, 3 * LOT_ONE, held.lots) - ALLOWANCE;
    let terms = w.terms_state(MARKET);
    let config = w.config_state();
    let before = money(&w);
    let (rest, flows) = collateral::decrease(
        &held,
        3 * LOT_ONE,
        limit,
        terms.funding_index,
        &terms.terms(),
        before.2,
    )
    .unwrap();
    assert!(rest.is_none() && flows.to_pool < 0 && flows.to_trader > held.margin);
    let fee = 3 * RING_FEE;
    let to_fund = collateral::revenue_share(
        fee,
        before.2,
        config.fund_target,
        config.fund_share,
        config.fund_share_above,
    )
    .unwrap();
    // a stranger cannot close for the ring, and a position of no size is no position
    let stranger = funded(&mut w);
    assert_eq!(
        failed(w.close_ring(&stranger, &house, MARKET, &held, limit)),
        custom(PerpsError::NotRing)
    );
    assert_eq!(
        failed(w.close_ring(&ring, &house, MARKET, &Position { lots: 0, ..held }, limit)),
        custom(PerpsError::BadSize)
    );
    // a limit above what the curve pays for the sale
    assert_eq!(
        failed(w.close_ring(&ring, &house, MARKET, &held, limit + 2 * ALLOWANCE)),
        custom(PerpsError::LimitPrice)
    );
    let now = w.slot();
    let meta = ok(w.close_ring(&ring, &house, MARKET, &held, limit));
    // what goes back: the fill, the fee, then what the member is paid, what goes to the pool,
    // what the insurance fund paid and what the maker bears
    assert_eq!(
        returned(&meta),
        vec![
            3 * LOT_ONE,
            0,
            limit + ALLOWANCE,
            2,
            now as i64,
            fee,
            flows.to_trader,
            flows.to_pool,
            0,
            0
        ]
    );
    // the margin was in the ring's notes all along, so the member's notes gain the profit, and
    // that is what the till holds for them, less the fee
    assert_eq!(flows.to_trader - held.margin, -flows.to_pool);
    assert_eq!(
        money(&w),
        (
            before.0 + flows.to_pool,
            before.1 - flows.to_pool - fee,
            before.2 + to_fund,
            before.3 + fee - to_fund
        )
    );
    let mm = w.market_state(&house, MARKET);
    assert_eq!((mm.state.inventory, mm.net_lots, mm.basis), (0, 0, 0));
    assert_eq!(w.terms_state(MARKET).net_open, 0);
    assert_eq!(w.maker_state(&house).required_total, 0);
    holds_cover(&w);

    // A loss. A short, and the price rises further. The loss and the fee come out of the till,
    // which the ring's transaction has paid them into.
    let held = ring_open(&mut w, &ring, &till, -2 * LOT_ONE);
    reprice(&mut w, 3, 106 * PRICE_ONE);
    let limit = ring_quote(&w, Side::Buy, 2 * LOT_ONE, held.lots) + ALLOWANCE;
    let terms = w.terms_state(MARKET);
    let fund_before = w.balance(&fund);
    let (_, flows) = collateral::decrease(
        &held,
        2 * LOT_ONE,
        limit,
        terms.funding_index,
        &terms.terms(),
        fund_before,
    )
    .unwrap();
    assert!(flows.to_pool > 0 && flows.to_trader < held.margin && flows.from_insurance == 0);
    assert_eq!(held.margin, flows.to_trader + flows.to_pool);
    let fee = 2 * RING_FEE;
    // a till that holds one unit less than the loss and the fee: the close does not stand
    w.set_balance(&till, flows.to_pool + fee - 1);
    assert!(w.close_ring(&ring, &house, MARKET, &held, limit).is_err());
    w.set_balance(&till, flows.to_pool + fee);
    let before = money(&w);
    let numbers = returned(&ok(w.close_ring(&ring, &house, MARKET, &held, limit)));
    assert_eq!(
        numbers[5..].to_vec(),
        vec![fee, flows.to_trader, flows.to_pool, 0, 0]
    );
    let to_fund = collateral::revenue_share(
        fee,
        before.2,
        config.fund_target,
        config.fund_share,
        config.fund_share_above,
    )
    .unwrap();
    assert_eq!(
        money(&w),
        (
            before.0 + flows.to_pool,
            0,
            before.2 + to_fund,
            before.3 + fee - to_fund
        )
    );
    holds_cover(&w);

    // A loss beyond the margin. The insurance fund pays the pool what the margin does not cover,
    // as far as it can, and the maker bears the rest.
    let held = ring_open(&mut w, &ring, &till, LOT_ONE);
    reprice(&mut w, 4, 88 * PRICE_ONE);
    let limit = ring_quote(&w, Side::Sell, LOT_ONE, held.lots) - ALLOWANCE;
    let terms = w.terms_state(MARKET);
    let fund_before = w.balance(&fund);
    assert!(fund_before > 0);
    let (_, flows) = collateral::decrease(
        &held,
        LOT_ONE,
        limit,
        terms.funding_index,
        &terms.terms(),
        fund_before,
    )
    .unwrap();
    assert_eq!(
        (flows.to_trader, flows.from_insurance, flows.to_pool),
        (0, fund_before, held.margin + fund_before)
    );
    assert!(flows.maker_bears > 0);
    // all that leaves the ring's notes is the margin, and the fee
    w.set_balance(&till, held.margin + RING_FEE);
    let before = money(&w);
    let numbers = returned(&ok(w.close_ring(&ring, &house, MARKET, &held, limit)));
    assert_eq!(
        numbers[5..].to_vec(),
        vec![
            RING_FEE,
            0,
            flows.to_pool,
            flows.from_insurance,
            flows.maker_bears
        ]
    );
    // the fund paid all it held, so it is below its target again and takes its share of the fee
    let to_fund = collateral::revenue_share(
        RING_FEE,
        0,
        config.fund_target,
        config.fund_share,
        config.fund_share_above,
    )
    .unwrap();
    assert_eq!(
        money(&w),
        (
            before.0 + flows.to_pool,
            0,
            to_fund,
            before.3 + RING_FEE - to_fund
        )
    );
    holds_cover(&w);

    // A profit the pool cannot pay waits for the pool.
    let held = ring_open(&mut w, &ring, &till, LOT_ONE);
    reprice(&mut w, 5, 93 * PRICE_ONE);
    let limit = ring_quote(&w, Side::Sell, LOT_ONE, held.lots) - ALLOWANCE;
    w.set_balance(&pool, USDC);
    assert_eq!(
        failed(w.close_ring(&ring, &house, MARKET, &held, limit)),
        custom(PerpsError::PoolShort)
    );
}

#[test]
fn a_keeper_liquidates_a_member_of_the_ring_at_the_mark_and_the_till_pays_the_penalty() {
    let (mut w, ring, till) = ring_world();
    let (house, keeper) = (w.house.pubkey(), w.keeper.pubkey());
    let (fund, pool) = (w.insurance(), w.pool(&house));
    let keeper_tokens = w.wallet(&keeper);
    let money = |w: &World| {
        (
            w.balance(&pool),
            w.balance(&till),
            w.balance(&fund),
            w.balance(&keeper_tokens),
        )
    };
    let held = ring_open(&mut w, &ring, &till, 3 * LOT_ONE);

    // a position at or above its maintenance margin is no one's to liquidate
    assert_eq!(
        failed(w.liquidate_ring(&ring, &house, MARKET, &held, keeper_tokens)),
        custom(PerpsError::Healthy)
    );

    // The mark falls by five: the position's equity is below its maintenance margin.
    reprice(&mut w, 2, 95 * PRICE_ONE);
    let terms = w.terms_state(MARKET);
    let (rules, mark) = (terms.terms(), terms.mark.unwrap());
    assert_eq!(mark, 95 * PRICE_ONE);
    let before = money(&w);
    let market_before = w.market_state(&house, MARKET);
    let (rest, flows, closed) =
        collateral::liquidate(&held, mark, mark, terms.funding_index, &rules, before.2).unwrap();
    let rest = rest.expect("part of the position stays open");
    assert!(closed < 3 * LOT_ONE && flows.to_trader == 0 && flows.to_keeper > 0);
    // what leaves the ring's notes: the loss on the part closed, and the penalty
    let out = flows.to_pool - flows.from_insurance + flows.to_keeper + flows.to_insurance;
    assert_eq!(held.margin, rest.margin + out);

    // a stranger cannot liquidate for the ring, and the keeper is paid in the program's mint
    let stranger = funded(&mut w);
    w.set_balance(&till, out);
    assert_eq!(
        failed(w.liquidate_ring(&stranger, &house, MARKET, &held, keeper_tokens)),
        custom(PerpsError::NotRing)
    );
    let other_mint = Keypair::new().pubkey();
    w.make_mint(other_mint, TOKEN_PROGRAM_ID, MINT_LEN);
    let elsewhere = w.make_tokens(&other_mint, &keeper, 0);
    assert_eq!(
        failed(w.liquidate_ring(&ring, &house, MARKET, &held, elsewhere)),
        custom(PerpsError::BadTokenAccount)
    );
    // a till one unit short of the loss and the penalty: the liquidation does not stand
    w.set_balance(&till, out - 1);
    assert!(w
        .liquidate_ring(&ring, &house, MARKET, &held, keeper_tokens)
        .is_err());
    w.set_balance(&till, out);

    let numbers = returned(&ok(w.liquidate_ring(
        &ring,
        &house,
        MARKET,
        &held,
        keeper_tokens,
    )));
    // what goes back: the size closed, the mark, the size and the margin left open, what the
    // member is left, what goes to the pool, the two halves of the penalty, what the insurance
    // fund paid and what the maker bears
    assert_eq!(
        numbers,
        vec![
            closed,
            mark,
            rest.lots,
            rest.margin,
            0,
            flows.to_pool,
            flows.to_keeper,
            flows.to_insurance,
            0,
            0
        ]
    );
    assert_eq!(
        money(&w),
        (
            before.0 + flows.to_pool,
            0,
            before.2 + flows.to_insurance,
            before.3 + flows.to_keeper
        )
    );
    // the maker took the part closed at the mark, and counts what is left of the member
    let mm = w.market_state(&house, MARKET);
    assert_eq!(mm.state.inventory, market_before.state.inventory + closed);
    assert_eq!(
        (mm.net_lots, mm.basis),
        (
            rest.lots,
            market_before.basis + collateral::basis_change(Some(&held), Some(&rest))
        )
    );
    assert_eq!(w.terms_state(MARKET).net_open, rest.lots);
    holds_cover(&w);

    // The mark falls by six more, and what is left is liquidated again, by the same rule.
    reprice(&mut w, 3, 89 * PRICE_ONE);
    let (left, flows) = ring_liquidation_by_the_rules(&mut w, &ring, &till, &rest);
    assert!(flows.to_keeper > 0 && flows.from_insurance == 0);
    assert_eq!(
        w.market_state(&house, MARKET).net_lots,
        left.map_or(0, |p| p.lots)
    );
    holds_cover(&w);

    // A loss beyond the margin. A new position of one lot, and the mark falls by twelve in two
    // steps, which is more than its margin of eight. It is liquidated whole: nothing is left
    // for the member or for a penalty, the insurance fund pays the pool what it holds, and the
    // maker bears the rest.
    let fresh = ring_open(&mut w, &ring, &till, LOT_ONE);
    reprice(&mut w, 4, 83 * PRICE_ONE);
    reprice(&mut w, 5, 77 * PRICE_ONE);
    let fund_before = w.balance(&fund);
    assert!(fund_before > 0);
    let (gone, flows) = ring_liquidation_by_the_rules(&mut w, &ring, &till, &fresh);
    assert!(gone.is_none());
    assert_eq!(
        (
            flows.to_trader,
            flows.to_keeper,
            flows.to_insurance,
            flows.from_insurance
        ),
        (0, 0, 0, fund_before)
    );
    assert!(flows.maker_bears > 0);
    // all that left the ring's notes is the position's margin
    assert_eq!(flows.to_pool - flows.from_insurance, fresh.margin);
    assert_eq!(w.balance(&fund), 0);
    holds_cover(&w);
}

/// Liquidates the member's position `held` through the ring and holds the chain to the rules:
/// the size is `size_to_close` at the mark, the part closed leaves at the mark, the till is
/// given exactly what leaves the ring's notes, and every token account ends where `liquidate`
/// puts it. Returns what is left of the position and the flows.
fn ring_liquidation_by_the_rules(
    w: &mut World,
    ring: &Keypair,
    till: &Address,
    held: &Position,
) -> (Option<Position>, Flows) {
    let (house, keeper) = (w.house.pubkey(), w.keeper.pubkey());
    let (fund, pool) = (w.insurance(), w.pool(&house));
    let keeper_tokens = w.wallet(&keeper);
    let terms = w.terms_state(MARKET);
    let mark = terms.mark.expect("a mark");
    let before = (
        w.balance(&pool),
        w.balance(&fund),
        w.balance(&keeper_tokens),
    );
    let market_before = w.market_state(&house, MARKET);
    let (rest, flows, closed) = collateral::liquidate(
        held,
        mark,
        mark,
        terms.funding_index,
        &terms.terms(),
        before.1,
    )
    .expect("the position is below its maintenance margin");
    let out = flows.to_pool - flows.from_insurance + flows.to_keeper + flows.to_insurance;
    assert!(out >= 0, "a liquidated position's notes are owed nothing");
    assert_eq!(
        held.margin,
        rest.map_or(flows.to_trader, |left| left.margin) + out,
        "the margin is what stays in the ring's notes and what leaves them"
    );
    w.set_balance(till, out);
    let numbers = returned(&ok(w.liquidate_ring(
        ring,
        &house,
        MARKET,
        held,
        keeper_tokens,
    )));
    assert_eq!(
        numbers,
        vec![
            closed,
            mark,
            rest.map_or(0, |left| left.lots),
            rest.map_or(0, |left| left.margin),
            flows.to_trader,
            flows.to_pool,
            flows.to_keeper,
            flows.to_insurance,
            flows.from_insurance,
            flows.maker_bears
        ]
    );
    assert_eq!(
        (
            w.balance(&pool),
            w.balance(till),
            w.balance(&fund),
            w.balance(&keeper_tokens)
        ),
        (
            before.0 + flows.to_pool,
            0,
            before.1 + flows.to_insurance - flows.from_insurance,
            before.2 + flows.to_keeper
        )
    );
    let mm = w.market_state(&house, MARKET);
    assert_eq!(
        mm.state.inventory,
        market_before.state.inventory + held.lots.signum() * closed
    );
    assert_eq!(
        mm.basis,
        market_before.basis + collateral::basis_change(Some(held), rest.as_ref())
    );
    (rest, flows)
}

// ─── the totals a pool is held to ────────────────────────────────────────────

#[test]
fn a_member_of_the_ring_is_closed_against_a_short_pool_and_the_till_is_paid_the_profit() {
    let (mut w, ring, till) = ring_world();
    let house_key = w.house.insecure_clone();
    let house = house_key.pubkey();
    let (fund, pool) = (w.insurance(), w.pool(&house));
    let money = |w: &World| (w.balance(&pool), w.balance(&till), w.balance(&fund));
    // a member long five lots, and the house keeps only what it must
    let held = ring_open(&mut w, &ring, &till, 5 * LOT_ONE);
    let spare = w.balance(&pool) - w.maker_state(&house).required_total;
    ok(w.withdraw_pool(&house_key, &house, spare));
    // its pool covers it: no one is closed against it
    assert_eq!(
        failed(w.reduce_ring(&ring, &house, MARKET, &held)),
        custom(PerpsError::PoolCovered)
    );

    // the price rises six: the member is owed about thirty more than the pool was holding
    reprice(&mut w, 2, 106 * PRICE_ONE);
    let maker = w.maker_state(&house);
    assert!(maker.owed_total > 0 && w.balance(&pool) < maker.floor_total);
    // only the ring names a member's position, and a losing one is not closed this way
    let stranger = funded(&mut w);
    assert_eq!(
        failed(w.reduce_ring(&stranger, &house, MARKET, &held)),
        custom(PerpsError::NotRing)
    );
    let loser = Position {
        lots: -held.lots,
        ..held
    };
    assert_eq!(
        failed(w.reduce_ring(&ring, &house, MARKET, &loser)),
        custom(PerpsError::NotWinner)
    );
    assert_eq!(
        failed(w.reduce_ring(&ring, &house, MARKET, &Position { lots: 0, ..held })),
        custom(PerpsError::BadSize)
    );

    // the winner is closed whole at the mark and paid in full: the pool still holds what is owed
    let terms = w.terms_state(MARKET);
    let mark = terms.mark.unwrap();
    w.set_balance(&till, 0);
    let before = money(&w);
    let flows = collateral::reduce(
        &held,
        mark,
        terms.funding_index,
        &terms.terms(),
        before.0,
        before.2,
        maker.owed_total,
    )
    .unwrap();
    let profit = flows.to_trader - held.margin;
    assert!(profit > 0);
    assert_eq!(
        (flows.unpaid, flows.from_insurance, flows.to_pool),
        (0, 0, -profit)
    );
    let numbers = returned(&ok(w.reduce_ring(&ring, &house, MARKET, &held)));
    assert_eq!(
        numbers,
        [
            5 * LOT_ONE,
            mark,
            flows.to_trader,
            flows.to_pool,
            flows.from_insurance,
            flows.unpaid
        ]
    );
    // the margin was in the ring's notes all along: only the profit crossed, into the till, and
    // no fee and no penalty was taken
    assert_eq!(money(&w), (before.0 - profit, profit, before.2));
    // the house took the member's five lots at the mark and is flat, and so are its traders
    let mm = w.market_state(&house, MARKET);
    assert_eq!((mm.state.inventory, mm.net_lots, mm.basis), (0, 0, 0));
    assert_eq!(w.terms_state(MARKET).net_open, 0);
    holds_cover(&w);
    assert_eq!(w.maker_state(&house).owed_total, 0);
}

#[test]
fn a_short_pool_pays_a_member_of_the_ring_its_share_with_the_insurance_fund() {
    let (mut w, ring, till) = ring_world();
    let (house, other) = (w.house.pubkey(), w.other.insecure_clone());
    let (fund, pool) = (w.insurance(), w.pool(&house));
    let held = ring_open(&mut w, &ring, &till, 5 * LOT_ONE);
    reprice(&mut w, 2, 106 * PRICE_ONE);
    // the pool has lost all but ten, and the insurance fund holds five: fifteen against about
    // thirty owed
    w.set_balance(&pool, 10 * USDC);
    let already = w.balance(&fund);
    ok(w.fund_insurance(&other, 5 * USDC - already));
    w.set_balance(&till, 0);
    let (terms, maker) = (w.terms_state(MARKET), w.maker_state(&house));
    let flows = collateral::reduce(
        &held,
        terms.mark.unwrap(),
        terms.funding_index,
        &terms.terms(),
        10 * USDC,
        5 * USDC,
        maker.owed_total,
    )
    .unwrap();
    // the member's margin stays whole in their notes, and they are paid the fifteen there is
    assert_eq!(flows.to_trader, held.margin + 15 * USDC);
    assert_eq!(
        (flows.to_pool, flows.from_insurance, flows.unpaid),
        (-10 * USDC, 5 * USDC, maker.owed_total - 15 * USDC)
    );
    let numbers = returned(&ok(w.reduce_ring(&ring, &house, MARKET, &held)));
    assert_eq!(
        numbers[2..],
        [
            flows.to_trader,
            flows.to_pool,
            flows.from_insurance,
            flows.unpaid
        ]
    );
    assert_eq!(
        (w.balance(&pool), w.balance(&till), w.balance(&fund)),
        (0, 15 * USDC, 0)
    );
    holds_cover(&w);
}

#[test]
fn a_makers_totals_are_always_the_sum_of_its_markets_parts() {
    let mut w = World::live();
    let (platform, house, trader, other) = (
        w.platform.insecure_clone(),
        w.house.insecure_clone(),
        w.trader.insecure_clone(),
        w.other.insecure_clone(),
    );
    let key = house.pubkey();
    let second: Id = (8, 7);
    ok(w.list(&platform, second, 250_000, Some(0)));
    let wide = Published {
        initial_per_lot: 3 * USDC,
        maintenance_per_lot: 2 * USDC,
        penalty_per_lot: USDC / 4,
        ..terms(40 * PRICE_ONE)
    };
    ok(w.publish_terms(&platform, second, &wide, &[]));
    ok(w.open_market(&house, second, &settings()));
    ok(w.publish(
        &house,
        2,
        &[
            (MARKET, entry(100 * PRICE_ONE)),
            (second, entry(40 * PRICE_ONE)),
        ],
    ));
    let both = [MARKET, second];
    let holds = |w: &World| {
        let (cover, owed) = cover_of(w, &key, &both);
        let maker = w.maker_state(&key);
        assert_eq!(
            (maker.required_total, maker.floor_total, maker.owed_total),
            (cover.required, cover.floor, owed)
        );
        // and each market's own part is what its account says
        let parts: i64 = both
            .iter()
            .map(|id| w.market_state(&key, *id).required_part)
            .sum();
        assert_eq!(parts, maker.required_total);
    };

    // trades in both markets, by two traders, either way
    trade_by_the_rules(&mut w, &trader, MARKET, Side::Buy, 3 * LOT_ONE);
    holds(&w);
    trade_by_the_rules(&mut w, &other, second, Side::Sell, 4 * LOT_ONE);
    holds(&w);
    trade_by_the_rules(&mut w, &other, MARKET, Side::Sell, LOT_ONE);
    holds(&w);
    assert!(w.maker_state(&key).required_total > 0);

    // a mark that moves: what the winners are owed moves with it, in the same instruction
    ok(w.publish(
        &house,
        3,
        &[
            (MARKET, entry(104 * PRICE_ONE)),
            (second, entry(37 * PRICE_ONE)),
        ],
    ));
    ok(w.update_mark(MARKET, &[key]));
    ok(w.update_mark(second, &[key]));
    holds(&w);
    assert!(w.maker_state(&key).owed_total > 0);

    // terms that rise: every open position's maker must hold more, at once
    let before = w.maker_state(&key).required_total;
    let dearer = Published {
        initial_per_lot: 6 * USDC,
        maintenance_per_lot: 4 * USDC,
        ..w.terms_state(second).published
    };
    ok(w.publish_terms(&platform, second, &dearer, &[key]));
    holds(&w);
    assert_eq!(
        w.maker_state(&key).required_total,
        before + collateral::requirement(3 * USDC, 4 * LOT_ONE).unwrap()
    );

    // and a close brings them back down
    trade_by_the_rules(&mut w, &other, second, Side::Buy, 4 * LOT_ONE);
    holds(&w);
}

// ─── the fill rule, unchanged ────────────────────────────────────────────────

#[test]
fn every_fill_case_is_within_two_millionths_through_a_trade_with_margin() {
    let prices = prices();
    let cases = cases();
    let by_name: HashMap<&str, &Listed> = prices
        .markets
        .iter()
        .map(|m| (m.market.as_str(), m))
        .collect();
    let mut w = World::new();
    let (authority, platform, house, trader) = (
        w.authority.insecure_clone(),
        w.platform.insecure_clone(),
        w.house.insecure_clone(),
        w.trader.insecure_clone(),
    );
    let (key, who) = (house.pubkey(), trader.pubkey());
    ok(w.initialize(&authority));
    ok(w.admit(&platform, &key, true));
    let chosen = MakerSettings {
        convex_inventory: scaled(prices.quoting.convex_inventory, LOT_ONE),
        slot_cap: scaled(prices.quoting.slot_cap, LOT_ONE),
        surge: scaled(prices.quoting.surge, RATIO_ONE),
        max_inventory: scaled(prices.quoting.max_inventory, LOT_ONE),
    };

    // one market and tenor for each the cases name, each with its own curve and a margin of a
    // few of the mint's smallest units a lot, so that money is never what refuses
    let mut ids: HashMap<(String, String), Id> = HashMap::new();
    let mut sequence = 0;
    for case in &cases {
        let name = (case.market.clone(), case.tenor.clone());
        if ids.contains_key(&name) {
            continue;
        }
        let listed = by_name[case.market.as_str()];
        let tenor = listed
            .tenors
            .iter()
            .find(|t| t.tenor == case.tenor)
            .unwrap();
        let id: Id = (ids.len() as u16, 1 + ids.len() as u16);
        let fair = scaled(tenor.fair, PRICE_ONE);
        ok(w.list(&platform, id, 1, listed.floor.map(|f| scaled(f, PRICE_ONE))));
        let cheap = Published {
            initial_per_lot: 2,
            maintenance_per_lot: 1,
            penalty_per_lot: 0,
            ..terms(fair)
        };
        ok(w.publish_terms(&platform, id, &cheap, &[]));
        ok(w.open_market(&house, id, &chosen));
        sequence += 1;
        let curve = Entry {
            fair,
            half_spread: scaled(half_spread(tenor.daily_move, &prices.quoting), CURVE_ONE),
            slope: scaled(
                inventory_slope(tenor.daily_move, &prices.quoting),
                CURVE_ONE,
            ),
            ..entry(0)
        };
        ok(w.publish(&house, sequence, &[(id, curve)]));
        ids.insert(name, id);
    }
    let pool = w.pool(&key);
    w.set_balance(&pool, 1_000_000_000 * USDC);

    let (mut worst, mut priced, mut refused) = (0i64, 0, 0);
    for (index, case) in cases.iter().enumerate() {
        let id = ids[&(case.market.clone(), case.tenor.clone())];
        let label = format!(
            "{} {} at {} size {}",
            case.market, case.tenor, case.inventory, case.size
        );
        // each case starts from its own inventory, in a slot of its own, with the trader flat
        w.svm.warp_to_slot(1_000 + index as u64);
        w.set_market(&key, id, |mm| {
            mm.state.inventory = scaled(case.inventory, LOT_ONE);
            mm.state.open_long = 0;
            mm.state.open_short = 0;
            mm.net_lots = 0;
            mm.basis = 0;
        });
        w.set_position(&who, &key, id, None);
        let size = scaled(case.size, LOT_ONE);
        let side = if size > 0 { Side::Buy } else { Side::Sell };
        let sent = w.trade_with(&trader, &key, id, side, size.abs(), None, None);
        match case.price {
            None => {
                assert_eq!(failed(sent), custom(PerpsError::Refused), "{label}");
                refused += 1;
            }
            Some(price) => {
                ok(sent);
                let held = w.position_state(&who, &key, id).held().expect("a position");
                assert_eq!(
                    held.lots.abs(),
                    scaled(case.filled.abs(), LOT_ONE),
                    "filled: {label}"
                );
                assert_eq!(
                    size.abs() - held.lots.abs(),
                    scaled(case.refused, LOT_ONE),
                    "refused: {label}"
                );
                // the Python price, moved by the rounding of fair the program holds
                let listed = by_name[case.market.as_str()];
                let tenor = listed
                    .tenors
                    .iter()
                    .find(|t| t.tenor == case.tenor)
                    .unwrap();
                let fair = scaled(tenor.fair, PRICE_ONE);
                let floored = listed.floor.is_some_and(|f| price <= f) && case.size < 0.0;
                let expected = if floored {
                    price
                } else {
                    price + (fair as f64 / PRICE_ONE as f64 - tenor.fair)
                };
                let off = (held.entry - scaled(expected, PRICE_ONE)).abs();
                assert!(off <= 2, "{label}: {off} millionths off");
                // the margin posted is the rules' for the size filled
                assert_eq!(
                    held.margin,
                    collateral::requirement(2, held.lots).unwrap(),
                    "{label}"
                );
                worst = worst.max(off);
                priced += 1;
            }
        }
    }
    assert!(
        priced > 100 && refused > 0,
        "{priced} priced, {refused} refused"
    );
    println!("{priced} fills priced, {refused} refused, the worst {worst} millionths off");
}

#[test]
fn data_that_is_not_an_instruction_is_refused() {
    let mut w = World::live();
    let trader = w.trader.insecure_clone();
    let accounts = || vec![AccountMeta::new(trader.pubkey(), true)];
    let bad = custom(PerpsError::BadInstruction);
    for data in [
        vec![],
        vec![20u8],
        vec![255u8],
        vec![14u8, 0],
        vec![11u8; 5],
        vec![23u8; 5],
        vec![4u8, 2],
        World::trade_data(11, Side::Buy, LOT_ONE, None, None)
            .into_iter()
            .chain([0u8])
            .collect(),
    ] {
        assert_eq!(
            failed(w.send(&trader, accounts(), data.clone())),
            bad,
            "{data:?}"
        );
    }
}
