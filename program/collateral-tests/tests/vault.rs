//! A maker's pool opened to depositors (`docs/collateral_and_makers_spec.md`, section 20), on
//! the program's SBF build in the SVM.
//!
//! What is checked: the maker's account grows and the accounts already on a chain do not change;
//! the markets a maker already had are counted once and none can be left out; the running total
//! of what its traders are up is the sum over their positions after trades, marks, rolls with
//! funding and liquidations; a deposit and a withdrawal are a request and a later claim at the
//! value then; a gain is split by the tier and a loss is the depositor's; the lockup, the list,
//! the platform's bounds and the pool's `required` are held; and the rules' cases for a deposit
//! and a withdrawal give on the chain what they give in Python.
//!
//! Build the program first (`./build-sbf.sh`). Nothing here touches a cluster.

mod common;

use common::*;
use serde_json::Value;
use solana_address::Address;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::state::{Maker, Pending, MAKER_TIER};
use whether_perps_collateral::PerpsError;
use whether_perps_collateral_tests::collateral_cases;
use whether_program_core::collateral::{self as rules, Position};
use whether_program_core::{Side, LOT_ONE, PRICE_ONE};

const DAY: i64 = 86_400;
const HALF_YEAR: i64 = 182 * DAY;
const WAIT: i64 = 600;
/// The genesis tier, as the example settings have it: the first 25 million, 85% of a gain to
/// the depositor, six months locked.
const GENESIS: (i64, i64, i64) = (25_000_000 * USDC, 850, HALF_YEAR);

fn ok(sent: Sent) -> litesvm::types::TransactionMetadata {
    sent.unwrap_or_else(|(error, logs)| panic!("{error:?}\n{}", logs.join("\n")))
}

fn funded(w: &mut World) -> Keypair {
    let key = Keypair::new();
    w.svm.airdrop(&key.pubkey(), 10_000_000_000).unwrap();
    key
}

/// The house's fair value and the platform's reference both move to `fair`.
fn reprice(w: &mut World, sequence: u64, fair: i64) {
    let (platform, house) = (w.platform.insecure_clone(), w.house.insecure_clone());
    ok(w.publish(&house, sequence, &[(MARKET, entry(fair))]));
    let published = whether_perps_collateral::state::Published {
        reference_fair: fair,
        ..w.terms_state(MARKET).published
    };
    ok(w.publish_terms(&platform, MARKET, &published, &[house.pubkey()]));
}

/// The bounds the platform sets in these tests: a wait of at least ten minutes, a tier may leave
/// its depositor all of a gain and lock for a year at most, and no list is required.
fn bounds(w: &mut World) {
    let platform = w.platform.insecure_clone();
    ok(w.set_vault_bounds(&platform, WAIT, 1_000, 365 * DAY, false));
}

/// The house's running total, its tracking.
fn ahead_of(w: &World) -> i128 {
    w.maker_state(&w.house.pubkey())
        .tracking
        .expect("the house has a vault")
        .ahead
}

/// What the house's traders are up at the mark, worked out position by position.
fn ahead_by_position(w: &World, traders: &[Address]) -> i128 {
    let house = w.house.pubkey();
    let terms = w.terms_state(MARKET);
    traders
        .iter()
        .filter_map(|trader| {
            let account = w.svm.get_account(&w.position(trader, &house, MARKET))?;
            let held =
                whether_perps_collateral::state::PositionAccount::load(&account.data).held()?;
            Some(
                rules::ahead(
                    Some(&held),
                    terms.mark.unwrap(),
                    terms.funding_index,
                    terms.point_value,
                )
                .unwrap(),
            )
        })
        .sum()
}

/// What the house's pool is worth, rounded as for someone buying and someone selling.
fn value(w: &World, buying: bool) -> i64 {
    let house = w.house.pubkey();
    rules::pool_value(w.balance(&w.pool(&house)), ahead_of(w), buying).unwrap()
}

/// The house with a trader long two lots, its vault opened, its one market counted, and the
/// genesis tier open to deposits with a wait of ten minutes.
fn vaulted() -> World {
    let mut w = World::live();
    bounds(&mut w);
    let house = w.house.insecure_clone();
    ok(w.trade(Side::Buy, 2 * LOT_ONE));
    ok(w.open_vault(&house));
    let trader = w.trader.pubkey();
    ok(w.count_markets(&house, false, &[(MARKET, vec![trader])]));
    ok(w.set_tiers(&house, true, false, WAIT, &[GENESIS]));
    w
}

// ─── opening ─────────────────────────────────────────────────────────────────

#[test]
fn opening_a_vault_grows_the_makers_account_and_changes_no_other() {
    let mut w = World::live();
    bounds(&mut w);
    let house = w.house.insecure_clone();
    let key = house.pubkey();
    ok(w.trade(Side::Buy, 2 * LOT_ONE));
    let trader = w.trader.pubkey();
    let others = [
        w.config(),
        w.terms(MARKET),
        w.market(&key, MARKET),
        w.position(&trader, &key, MARKET),
    ];
    let before: Vec<_> = others
        .iter()
        .map(|a| w.svm.get_account(a).unwrap())
        .collect();
    let maker_before = w.maker_state(&key);
    assert_eq!(w.maker_len(&key), Maker::LEN);

    // only the maker opens its vault, and the platform's bounds must be set
    let stranger = funded(&mut w);
    assert_eq!(
        failed(w.open_vault(&stranger)),
        custom(PerpsError::BadAccount)
    );
    ok(w.open_vault(&house));
    assert_eq!(w.maker_len(&key), Maker::GROWN);
    let grown = w.maker_state(&key);
    assert_eq!(
        Maker {
            tracking: None,
            ..grown
        },
        maker_before
    );
    let tracking = grown.tracking.unwrap();
    assert_eq!(
        (tracking.ahead, tracking.counted, tracking.shared),
        (0, 0, false)
    );
    for (address, was) in others.iter().zip(&before) {
        assert_eq!(&w.svm.get_account(address).unwrap(), was, "{address}");
    }
    // once is all
    assert_eq!(failed(w.open_vault(&house)), custom(PerpsError::NoVault));
    let vault = w.vault_state(&key);
    assert!(!vault.open && !vault.started && vault.total_shares == 0);
    assert_eq!(vault.wait, WAIT);

    // the grown account trades as before: a trade before the count leaves the total alone
    ok(w.trade(Side::Buy, LOT_ONE));
    assert_eq!(ahead_of(&w), 0);
}

#[test]
fn the_markets_a_maker_had_are_counted_once_and_none_is_left_out() {
    let mut w = World::live();
    bounds(&mut w);
    let house = w.house.insecure_clone();
    let key = house.pubkey();
    let (trader, other) = (w.trader.insecure_clone(), w.other.insecure_clone());
    ok(w.trade(Side::Buy, 2 * LOT_ONE));
    ok(w.trade_with(&other, &key, MARKET, Side::Sell, LOT_ONE, None, None));
    reprice(&mut w, 2, 103 * PRICE_ONE);
    ok(w.open_vault(&house));

    // deposits cannot open until the count is whole
    assert_eq!(
        failed(w.set_tiers(&house, true, false, WAIT, &[GENESIS])),
        custom(PerpsError::NotCounted)
    );
    // a market with positions open cannot be counted as flat, nor with one of them left out
    assert_eq!(
        failed(w.count_markets(&house, false, &[(MARKET, vec![])])),
        custom(PerpsError::NotFlat)
    );
    assert_eq!(
        failed(w.count_markets(&house, false, &[(MARKET, vec![trader.pubkey()])])),
        custom(PerpsError::NotFlat)
    );
    // only the maker counts its markets
    let stranger = funded(&mut w);
    assert_eq!(
        failed(w.count_markets(&stranger, false, &[(MARKET, vec![])])),
        custom(PerpsError::BadAccount)
    );
    let both = vec![trader.pubkey(), other.pubkey()];
    ok(w.count_markets(&house, false, &[(MARKET, both.clone())]));
    assert_eq!(ahead_of(&w), ahead_by_position(&w, &both));
    assert!(ahead_of(&w) != 0);
    // and not twice
    assert_eq!(
        failed(w.count_markets(&house, false, &[(MARKET, both.clone())])),
        custom(PerpsError::BadMakers)
    );
    // from here every trade and every mark moves the total
    ok(w.trade(Side::Buy, LOT_ONE));
    reprice(&mut w, 3, 98 * PRICE_ONE);
    assert_eq!(ahead_of(&w), ahead_by_position(&w, &both));
    // a count may start again while no share is in issue
    ok(w.count_markets(&house, true, &[(MARKET, both.clone())]));
    assert_eq!(ahead_of(&w), ahead_by_position(&w, &both));

    // the pool becomes the maker's shares: one for each unit it is worth
    let pool = w.balance(&w.pool(&key));
    let worth = rules::vault_open(pool, ahead_of(&w)).unwrap();
    ok(w.set_tiers(&house, true, false, WAIT, &[GENESIS]));
    let own = w.receipt_state(&key, &key, MAKER_TIER);
    assert_eq!((own.shares, own.cost), (worth, worth));
    assert_eq!(w.vault_state(&key).total_shares, worth);
    assert!(w.maker_state(&key).tracking.unwrap().shared);
    // and from then the maker takes money out by selling them, not as its own
    assert_eq!(
        failed(w.withdraw_pool(&house, &key, USDC)),
        custom(PerpsError::PoolShared)
    );
    assert_eq!(
        failed(w.count_markets(&house, true, &[(MARKET, both)])),
        custom(PerpsError::PoolShared)
    );
}

#[test]
fn a_maker_with_no_market_has_nothing_to_count_and_a_new_market_is_in_at_once() {
    let mut w = World::new();
    let (authority, platform, house) = (
        w.authority.insecure_clone(),
        w.platform.insecure_clone(),
        w.house.insecure_clone(),
    );
    let key = house.pubkey();
    ok(w.initialize(&authority));
    ok(w.list(&platform, MARKET, USDC, None));
    ok(w.publish_terms(&platform, MARKET, &terms(100 * PRICE_ONE), &[]));
    ok(w.admit(&platform, &key, true));
    ok(w.fund_pool(&house, &key, 10_000 * USDC));
    bounds(&mut w);
    ok(w.open_vault(&house));
    assert!(w.maker_state(&key).counted());
    ok(w.open_market(&house, MARKET, &settings()));
    assert!(w.maker_state(&key).counted());
    ok(w.publish(&house, 1, &[(MARKET, entry(100 * PRICE_ONE))]));
    ok(w.trade(Side::Sell, 3 * LOT_ONE));
    reprice(&mut w, 2, 104 * PRICE_ONE);
    let trader = w.trader.pubkey();
    assert_eq!(ahead_of(&w), ahead_by_position(&w, &[trader]));
    ok(w.set_tiers(&house, true, false, WAIT, &[GENESIS]));
}

// ─── the running total ───────────────────────────────────────────────────────

#[test]
fn the_running_total_is_the_sum_over_positions_through_trades_marks_rolls_and_liquidations() {
    let mut w = vaulted();
    let house = w.house.pubkey();
    let platform = w.platform.insecure_clone();
    let mut traders = vec![w.trader.insecure_clone(), w.other.insecure_clone()];
    for _ in 0..3 {
        let key = funded(&mut w);
        traders.push(key);
    }
    let addresses: Vec<Address> = traders.iter().map(Keypair::pubkey).collect();
    // skew funding on, as on the host since 25 November 2026
    let published = whether_perps_collateral::state::Published {
        skew_scale: 4 * LOT_ONE,
        skew_cap: PRICE_ONE / 5,
        roll_per_day: PRICE_ONE / 2,
        ..w.terms_state(MARKET).published
    };
    ok(w.publish_terms(&platform, MARKET, &published, &[house]));

    let sizes = [LOT_ONE, 2 * LOT_ONE, 500, 3 * LOT_ONE];
    let (mut sequence, mut fair, mut issue) = (2u64, 100 * PRICE_ONE, ISSUE);
    for step in 0..40usize {
        match step % 5 {
            0..=2 => {
                let who = &traders[step % traders.len()];
                let side = if step % 3 == 0 { Side::Sell } else { Side::Buy };
                let _ = w.trade_with(
                    who,
                    &house,
                    MARKET,
                    side,
                    sizes[step % sizes.len()],
                    None,
                    None,
                );
            }
            3 => {
                fair += [3, -5, 2, 4, -6][step % 5 + (step / 5) % 2] * PRICE_ONE / 2;
                reprice(&mut w, sequence, fair);
                sequence += 1;
            }
            _ => {
                // the window rolls: a day's funding at the roll and the skew, and the mark by the
                // roll first
                issue += 1;
                let published = whether_perps_collateral::state::Published {
                    issue_day: issue,
                    ..w.terms_state(MARKET).published
                };
                ok(w.publish_terms(&platform, MARKET, &published, &[house]));
            }
        }
        assert_eq!(
            ahead_of(&w),
            ahead_by_position(&w, &addresses),
            "step {step}"
        );
    }
    assert_ne!(w.terms_state(MARKET).funding_index, 0, "funding was added");

    // a fall far enough to liquidate the longs
    fair -= 9 * PRICE_ONE;
    reprice(&mut w, sequence, fair);
    let keeper = w.keeper.insecure_clone();
    let mut liquidated = 0;
    for trader in &addresses {
        if w.liquidate(&keeper, trader, &house, MARKET).is_ok() {
            liquidated += 1;
            assert_eq!(ahead_of(&w), ahead_by_position(&w, &addresses));
        }
    }
    assert!(liquidated > 0, "a position was liquidated");
}

#[test]
fn a_roll_that_funding_charges_does_not_move_a_shares_value() {
    let mut w = vaulted();
    let house = w.house.pubkey();
    let platform = w.platform.insecure_clone();
    let roll = 2 * PRICE_ONE;
    let published = whether_perps_collateral::state::Published {
        roll_per_day: roll,
        ..w.terms_state(MARKET).published
    };
    ok(w.publish_terms(&platform, MARKET, &published, &[house]));
    let (mark, before) = (w.terms_state(MARKET).mark.unwrap(), value(&w, false));
    // the next day's terms: the reference moves by the roll, as the forecast's roll says
    let published = whether_perps_collateral::state::Published {
        issue_day: ISSUE + 1,
        reference_fair: published.reference_fair + roll,
        ..published
    };
    ok(w.publish(
        &w.house.insecure_clone(),
        2,
        &[(MARKET, entry(published.reference_fair))],
    ));
    ok(w.publish_terms(&platform, MARKET, &published, &[house]));
    assert_eq!(w.terms_state(MARKET).mark, Some(mark + roll));
    assert_eq!(value(&w, false), before);
}

// ─── depositing and withdrawing ──────────────────────────────────────────────

#[test]
fn a_depositor_pays_in_takes_shares_and_sells_them_back_with_the_gain_split_by_the_tier() {
    let mut w = vaulted();
    let key = w.house.pubkey();
    let depositor = funded(&mut w);
    let who = depositor.pubkey();
    let wallet = w.wallet(&who);
    let start = w.balance(&wallet);
    let amount = 1_000 * USDC;

    ok(w.deposit(&depositor, &key, 0, amount));
    assert_eq!(w.balance(&wallet), start - amount);
    assert_eq!(w.balance(&w.waiting(&key)), amount);
    assert_eq!(w.vault_state(&key).tiers[0].waiting, amount);
    // a second request waits for the first
    assert_eq!(
        failed(w.deposit(&depositor, &key, 0, amount)),
        custom(PerpsError::Waiting)
    );
    // the claim waits the vault's wait
    assert_eq!(failed(w.claim(&key, &who, 0)), custom(PerpsError::NotReady));
    w.wait(WAIT);
    let (pool, ahead, total) = (
        w.balance(&w.pool(&key)),
        ahead_of(&w),
        w.vault_state(&key).total_shares,
    );
    let shares = rules::vault_deposit(amount, pool, ahead, total, 0, GENESIS.0).unwrap();
    ok(w.claim(&key, &who, 0));
    let receipt = w.receipt_state(&key, &who, 0);
    assert_eq!((receipt.shares, receipt.cost), (shares, amount));
    assert_eq!(receipt.pending, Pending::Nothing);
    assert_eq!(receipt.unlock, w.now() + HALF_YEAR);
    assert_eq!(w.balance(&w.pool(&key)), pool + amount);
    assert_eq!(w.balance(&w.waiting(&key)), 0);
    let vault = w.vault_state(&key);
    assert_eq!((vault.tiers[0].held, vault.tiers[0].waiting), (amount, 0));
    assert_eq!(vault.total_shares, total + shares);
    // nothing waits now
    assert_eq!(
        failed(w.claim(&key, &who, 0)),
        custom(PerpsError::NothingWaiting)
    );

    // other people's trades move the share: the trader's long loses as the price falls
    let share_before = value(&w, false) as i128 * 1_000_000 / vault.total_shares as i128;
    reprice(&mut w, 2, 96 * PRICE_ONE);
    ok(w.trade(Side::Sell, 2 * LOT_ONE));
    let other = w.other.insecure_clone();
    ok(w.trade_with(&other, &key, MARKET, Side::Buy, LOT_ONE, None, None));
    reprice(&mut w, 3, 99 * PRICE_ONE);
    ok(w.trade_with(&other, &key, MARKET, Side::Sell, LOT_ONE, None, None));
    let total = w.vault_state(&key).total_shares;
    let share_after = value(&w, false) as i128 * 1_000_000 / total as i128;
    assert!(
        share_after > share_before,
        "{share_before} to {share_after}"
    );

    // before the lockup: refused
    assert_eq!(
        failed(w.withdraw(&depositor, &key, 0, shares)),
        custom(PerpsError::Locked)
    );
    w.wait(HALF_YEAR);
    // more shares than the receipt holds: refused
    assert_eq!(
        failed(w.withdraw(&depositor, &key, 0, shares + 1)),
        custom(PerpsError::BadAmount)
    );
    ok(w.withdraw(&depositor, &key, 0, shares));
    assert_eq!(failed(w.claim(&key, &who, 0)), custom(PerpsError::NotReady));
    w.wait(WAIT);
    let (pool, ahead, total) = (
        w.balance(&w.pool(&key)),
        ahead_of(&w),
        w.vault_state(&key).total_shares,
    );
    let expected = rules::vault_withdraw(
        shares,
        shares,
        amount,
        pool,
        ahead,
        total,
        GENESIS.1,
        w.maker_state(&key).required_total,
    )
    .unwrap();
    assert!(expected.to_treasury > 0 && expected.paid > amount);
    let (wallet_before, treasury_before) = (w.balance(&wallet), w.balance(&w.treasury()));
    ok(w.claim(&key, &who, 0));
    assert_eq!(w.balance(&wallet), wallet_before + expected.to_depositor);
    assert_eq!(
        w.balance(&w.treasury()),
        treasury_before + expected.to_treasury
    );
    assert_eq!(w.balance(&w.pool(&key)), pool - expected.paid);
    // the depositor keeps 85% of the gain and the protocol the rest, rounded up
    let gain = expected.paid - amount;
    assert_eq!(expected.to_treasury, (gain * 150 + 999) / 1_000);
    let receipt = w.receipt_state(&key, &who, 0);
    assert_eq!((receipt.shares, receipt.cost), (0, 0));
    assert_eq!(w.vault_state(&key).tiers[0].held, 0);
}

#[test]
fn a_loss_is_the_depositors_whole() {
    let mut w = vaulted();
    let key = w.house.pubkey();
    let depositor = funded(&mut w);
    let who = depositor.pubkey();
    let amount = 2_000 * USDC;
    ok(w.deposit(&depositor, &key, 0, amount));
    w.wait(WAIT);
    ok(w.claim(&key, &who, 0));
    let shares = w.receipt_state(&key, &who, 0).shares;
    // the trader's long gains as the price rises: the pool is worth less
    reprice(&mut w, 2, 106 * PRICE_ONE);
    w.wait(HALF_YEAR);
    ok(w.withdraw(&depositor, &key, 0, shares));
    w.wait(WAIT);
    let treasury = w.balance(&w.treasury());
    let wallet = w.wallet(&who);
    let before = w.balance(&wallet);
    ok(w.claim(&key, &who, 0));
    let paid = w.balance(&wallet) - before;
    assert!(paid < amount, "paid {paid}");
    assert_eq!(w.balance(&w.treasury()), treasury);
}

#[test]
fn a_withdrawal_that_would_take_the_pool_under_required_waits() {
    let mut w = vaulted();
    let house = w.house.insecure_clone();
    let key = house.pubkey();
    let depositor = funded(&mut w);
    let who = depositor.pubkey();
    ok(w.deposit(&depositor, &key, 0, 1_000 * USDC));
    w.wait(WAIT);
    ok(w.claim(&key, &who, 0));
    // the house sells back nearly all of its own shares: no lockup, and the whole of a gain
    let own = w.receipt_state(&key, &key, MAKER_TIER).shares;
    ok(w.withdraw(&house, &key, MAKER_TIER, own - 1));
    w.wait(WAIT);
    ok(w.claim(&key, &key, MAKER_TIER));
    // the trader's long is up: the pool must hold the margin of the house's inventory and that
    reprice(&mut w, 2, 104 * PRICE_ONE);
    let required = w.maker_state(&key).required_total;
    assert!(required > 0);

    w.wait(HALF_YEAR);
    let shares = w.receipt_state(&key, &who, 0).shares;
    ok(w.withdraw(&depositor, &key, 0, shares));
    w.wait(WAIT);
    assert_eq!(
        failed(w.claim(&key, &who, 0)),
        custom(PerpsError::PoolShort)
    );
    // it still waits, and the money stays where it was
    let receipt = w.receipt_state(&key, &who, 0);
    assert_eq!(
        (receipt.pending, receipt.pending_amount),
        (Pending::Withdrawal, shares)
    );
    // money paid into the pool does not free it: it raises every share's value, and this
    // depositor holds nearly all of them
    ok(w.fund_pool(&house, &key, 2_000 * USDC));
    assert_eq!(
        failed(w.claim(&key, &who, 0)),
        custom(PerpsError::PoolShort)
    );
    // what frees it is the pool needing less: the trader closes, and it goes through
    ok(w.trade(Side::Sell, 2 * LOT_ONE));
    assert_eq!(w.maker_state(&key).required_total, 0);
    ok(w.claim(&key, &who, 0));
    assert_eq!(w.receipt_state(&key, &who, 0).shares, 0);
}

#[test]
fn a_tier_takes_no_more_than_its_cap_and_its_terms_stay_while_it_holds_deposits() {
    let mut w = vaulted();
    let house = w.house.insecure_clone();
    let key = house.pubkey();
    let depositor = funded(&mut w);
    ok(w.set_tiers(&house, true, false, WAIT, &[(1_500 * USDC, 850, HALF_YEAR)]));
    ok(w.deposit(&depositor, &key, 0, 1_000 * USDC));
    // what waits counts against the cap
    let second = funded(&mut w);
    assert_eq!(
        failed(w.deposit(&second, &key, 0, 501 * USDC)),
        custom(PerpsError::TierFull)
    );
    ok(w.deposit(&second, &key, 0, 500 * USDC));
    // no such tier
    let third = funded(&mut w);
    assert_eq!(
        failed(w.deposit(&third, &key, 1, USDC)),
        custom(PerpsError::OutOfBounds)
    );
    // its cap may change, its share and lockup may not, and it cannot be dropped
    assert_eq!(
        failed(w.set_tiers(&house, true, false, WAIT, &[(1_500 * USDC, 900, HALF_YEAR)])),
        custom(PerpsError::TierHeld)
    );
    assert_eq!(
        failed(w.set_tiers(&house, true, false, WAIT, &[])),
        custom(PerpsError::TierHeld)
    );
    ok(w.set_tiers(
        &house,
        true,
        false,
        WAIT,
        &[
            (3_000 * USDC, 850, HALF_YEAR),
            (1_000 * USDC, 700, 30 * DAY),
        ],
    ));
    // the maker's own tier is the maker's alone
    assert_eq!(
        failed(w.deposit(&third, &key, MAKER_TIER, USDC)),
        custom(PerpsError::NotMaker)
    );
}

#[test]
fn the_platform_bounds_every_vault() {
    let mut w = vaulted();
    let (platform, house) = (w.platform.insecure_clone(), w.house.insecure_clone());
    // only the platform sets them
    assert_eq!(
        failed(w.set_vault_bounds(&house, 0, 1_000, DAY, false)),
        custom(PerpsError::NotPlatform)
    );
    assert_eq!(
        failed(w.set_vault_bounds(&platform, 0, 1_001, DAY, false)),
        custom(PerpsError::BadTerms)
    );
    ok(w.set_vault_bounds(&platform, 2 * WAIT, 900, 200 * DAY, true));
    let tier = (USDC, 850, HALF_YEAR);
    for (wait, listed, tiers, refused) in [
        (WAIT, true, [tier], PerpsError::OutOfBounds),
        (2 * WAIT, false, [tier], PerpsError::OutOfBounds),
        (
            2 * WAIT,
            true,
            [(USDC, 901, HALF_YEAR)],
            PerpsError::OutOfBounds,
        ),
        (
            2 * WAIT,
            true,
            [(USDC, 850, 201 * DAY)],
            PerpsError::OutOfBounds,
        ),
    ] {
        assert_eq!(
            failed(w.set_tiers(&house, true, listed, wait, &tiers)),
            custom(refused)
        );
    }
    // the genesis tier holds nothing yet, so it takes the new bounds like any new terms
    ok(w.set_tiers(&house, true, true, 2 * WAIT, &[tier]));
    assert_eq!(w.bounds_state().max_share, 900);
}

#[test]
fn where_the_vault_keeps_a_list_only_those_on_it_deposit() {
    let mut w = vaulted();
    let (platform, house) = (w.platform.insecure_clone(), w.house.insecure_clone());
    let key = house.pubkey();
    ok(w.set_tiers(&house, true, true, WAIT, &[GENESIS]));
    let depositor = funded(&mut w);
    let who = depositor.pubkey();
    assert_eq!(
        failed(w.deposit(&depositor, &key, 0, 100 * USDC)),
        custom(PerpsError::NotListed)
    );
    // only the platform puts a depositor on the list
    assert_eq!(
        failed(w.admit_depositor(&house, &key, &who, true)),
        custom(PerpsError::NotPlatform)
    );
    ok(w.admit_depositor(&platform, &key, &who, true));
    assert!(w.depositor_state(&key, &who).admitted);
    ok(w.deposit(&depositor, &key, 0, 100 * USDC));
    // taken off the list before the claim: the deposit comes back whole
    ok(w.admit_depositor(&platform, &key, &who, false));
    w.wait(WAIT);
    let wallet = w.wallet(&who);
    let before = w.balance(&wallet);
    ok(w.claim(&key, &who, 0));
    assert_eq!(w.balance(&wallet), before + 100 * USDC);
    assert_eq!(w.receipt_state(&key, &who, 0).shares, 0);
    assert_eq!(w.vault_state(&key).tiers[0].waiting, 0);
}

#[test]
fn a_claim_pays_only_the_receipts_own_depositor() {
    let mut w = vaulted();
    let key = w.house.pubkey();
    let depositor = funded(&mut w);
    let who = depositor.pubkey();
    ok(w.deposit(&depositor, &key, 0, 100 * USDC));
    ok(w.set_tiers(&w.house.insecure_clone(), false, false, WAIT, &[GENESIS]));
    w.wait(WAIT);
    let thief = funded(&mut w);
    let theirs = w.wallet(&thief.pubkey());
    assert_eq!(
        failed(w.claim_to(&key, &who, 0, theirs)),
        custom(PerpsError::BadTokenAccount)
    );
    // deposits were closed while it waited: it comes back
    let wallet = w.wallet(&who);
    let before = w.balance(&wallet);
    ok(w.claim(&key, &who, 0));
    assert_eq!(w.balance(&wallet), before + 100 * USDC);
}

#[test]
fn when_the_platform_takes_the_makers_admission_away_lockups_end_and_deposits_come_back() {
    let mut w = vaulted();
    let platform = w.platform.insecure_clone();
    let key = w.house.pubkey();
    let (early, late) = (funded(&mut w), funded(&mut w));
    ok(w.deposit(&early, &key, 0, 500 * USDC));
    w.wait(WAIT);
    ok(w.claim(&key, &early.pubkey(), 0));
    ok(w.deposit(&late, &key, 0, 500 * USDC));
    assert_eq!(
        failed(w.withdraw(&early, &key, 0, 1)),
        custom(PerpsError::Locked)
    );
    ok(w.admit(&platform, &key, false));
    // a request in flight comes back whole, a new one is refused
    w.wait(WAIT);
    let wallet = w.wallet(&late.pubkey());
    let before = w.balance(&wallet);
    ok(w.claim(&key, &late.pubkey(), 0));
    assert_eq!(w.balance(&wallet), before + 500 * USDC);
    assert_eq!(
        failed(w.deposit(&late, &key, 0, 500 * USDC)),
        custom(PerpsError::NotAdmitted)
    );
    // and the shares held may be sold back at once
    let shares = w.receipt_state(&key, &early.pubkey(), 0).shares;
    ok(w.withdraw(&early, &key, 0, shares));
    w.wait(WAIT);
    ok(w.claim(&key, &early.pubkey(), 0));
    assert_eq!(w.receipt_state(&key, &early.pubkey(), 0).shares, 0);
}

// ─── the rules' cases, through the instructions ──────────────────────────────

fn int(v: &Value, key: &str) -> i64 {
    v[key]
        .as_i64()
        .unwrap_or_else(|| panic!("{key} is not a whole number in {v}"))
}

fn wide(v: &Value, key: &str) -> i128 {
    v[key].as_str().expect("a wide number").parse().unwrap()
}

fn cases(kind: &str) -> Vec<Value> {
    let found: Vec<Value> = collateral_cases()
        .into_iter()
        .filter(|case| case["kind"] == kind)
        .collect();
    assert!(!found.is_empty(), "no {kind} cases");
    found
}

/// The house's pool, its running total and its vault, staged as a case names them: the vault
/// open, no wait and no lockup.
fn stage(w: &mut World, pool: i64, ahead: i128, total: i64, tier: (i64, i64, i64)) {
    let key = w.house.pubkey();
    let pool_account = w.pool(&key);
    w.set_balance(&pool_account, pool);
    w.set_maker(&key, |maker| {
        maker.tracking.as_mut().unwrap().ahead = ahead;
        maker.required_total = 0;
    });
    w.set_vault(&key, |vault| {
        vault.total_shares = total;
        vault.wait = 0;
        vault.tiers[0].cap = tier.0;
        vault.tiers[0].share = tier.1;
        vault.tiers[0].held = tier.2;
        vault.tiers[0].waiting = 0;
        vault.tiers[0].lockup = 0;
    });
}

#[test]
fn every_deposit_case_through_a_request_and_its_claim() {
    let mut w = vaulted();
    let key = w.house.pubkey();
    let (mut run, mut skipped) = (0, 0);
    for case in cases("vault_deposit") {
        let given = &case["in"];
        let amount = int(given, "amount");
        let total = int(given, "total_shares");
        if amount <= 0 {
            // a request is for more than nothing
            skipped += 1;
            continue;
        }
        let depositor = funded(&mut w);
        let who = depositor.pubkey();
        let wallet = w.wallet(&who);
        w.set_balance(&wallet, amount);
        stage(
            &mut w,
            int(given, "pool"),
            wide(given, "ahead"),
            total,
            (int(given, "tier_cap"), 850, int(given, "tier_held")),
        );
        let out = &case["out"];
        if out["error"] == "TierFull" {
            assert_eq!(
                failed(w.deposit(&depositor, &key, 0, amount)),
                custom(PerpsError::TierFull),
                "{given}"
            );
            run += 1;
            continue;
        }
        ok(w.deposit(&depositor, &key, 0, amount));
        ok(w.claim(&key, &who, 0));
        let receipt = w.receipt_state(&key, &who, 0);
        match out["shares"].as_i64() {
            Some(shares) => {
                assert_eq!(receipt.shares, shares, "{given}");
                assert_eq!(w.vault_state(&key).total_shares, total + shares);
                assert_eq!(w.balance(&wallet), 0);
            }
            // a deposit the rules refuse buys nothing and comes back
            None => {
                assert_eq!(receipt.shares, 0, "{given}");
                assert_eq!(w.balance(&wallet), amount, "{given}");
            }
        }
        run += 1;
    }
    assert_eq!((run, skipped), (53, 1));
}

#[test]
fn every_withdrawal_case_through_a_request_and_its_claim() {
    let mut w = vaulted();
    let key = w.house.pubkey();
    let (mut run, mut skipped) = (0, 0);
    for case in cases("vault_withdraw") {
        let given = &case["in"];
        let (shares, held, total) = (
            int(given, "shares"),
            int(given, "held_shares"),
            int(given, "total_shares"),
        );
        let (cost, pool) = (int(given, "cost"), int(given, "pool"));
        if held > total || cost < 0 || pool < 0 {
            // no receipt holds more shares than are in issue
            skipped += 1;
            continue;
        }
        let depositor = funded(&mut w);
        let who = depositor.pubkey();
        // a receipt staged with its shares
        stage(&mut w, 1 << 40, 0, 1 << 40, (i64::MAX, 850, 0));
        ok(w.deposit(&depositor, &key, 0, 1));
        ok(w.claim(&key, &who, 0));
        w.set_receipt(&key, &who, 0, |receipt| {
            receipt.shares = held;
            receipt.cost = cost;
            receipt.unlock = 0;
        });
        stage(
            &mut w,
            pool,
            wide(given, "ahead"),
            total,
            (i64::MAX, int(given, "depositor_share"), cost),
        );
        w.set_maker(&key, |maker| maker.required_total = int(given, "required"));
        let out = &case["out"];
        if shares <= 0 || shares > held {
            assert_eq!(
                failed(w.withdraw(&depositor, &key, 0, shares)),
                custom(PerpsError::BadAmount),
                "{given}"
            );
            run += 1;
            continue;
        }
        ok(w.withdraw(&depositor, &key, 0, shares));
        let wallet = w.wallet(&who);
        let (before, treasury) = (w.balance(&wallet), w.balance(&w.treasury()));
        let sent = w.claim(&key, &who, 0);
        match out["error"].as_str() {
            None => {
                ok(sent);
                assert_eq!(
                    w.balance(&wallet) - before,
                    int(out, "to_depositor"),
                    "{given}"
                );
                assert_eq!(w.balance(&w.treasury()) - treasury, int(out, "to_treasury"));
                let receipt = w.receipt_state(&key, &who, 0);
                assert_eq!(receipt.shares, held - shares);
                assert_eq!(receipt.cost, cost - int(out, "cost"));
            }
            // shares that pay nothing: the request is dropped and nothing moves
            Some("TooSmall") => {
                ok(sent);
                assert_eq!(w.balance(&wallet), before);
                assert_eq!(w.receipt_state(&key, &who, 0).shares, held);
            }
            Some(code) => {
                let expected = match code {
                    "VaultEmpty" => PerpsError::VaultEmpty,
                    "PoolShort" => PerpsError::PoolShort,
                    "BadTerms" => PerpsError::BadTerms,
                    other => panic!("no claim carries the refusal {other}"),
                };
                assert_eq!(failed(sent), custom(expected), "{given}");
            }
        }
        run += 1;
    }
    assert_eq!((run, skipped), (36, 18));
}

#[test]
fn a_position_is_what_the_rules_say_it_is_up() {
    // the program and the rules read a position the same way
    let held = Position {
        lots: 3 * LOT_ONE,
        entry: 18_500_000,
        margin: 15 * USDC,
        funding_entry: 0,
    };
    assert_eq!(
        rules::ahead(Some(&held), 19_700_000, 0, USDC),
        Ok(3_600_000 * rules::VALUE_ONE)
    );
}
