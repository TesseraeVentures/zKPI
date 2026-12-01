//! A maker's guards on its book, on the SVM (`whether_perps_collateral::limits`): its tag on a
//! trader, the most one trader may hold against it in a market, and the most it may lose in a
//! market in a UTC day. Each lets a trade that reduces through, and refuses one that adds.

mod common;

use common::*;
use solana_signer::Signer;
use whether_perps_collateral::limits::{Limits, Tag};
use whether_perps_collateral::state::{is_kind, KIND_LIMITS, KIND_TAG};
use whether_perps_collateral::PerpsError;
use whether_program_core::{Side, LOT_ONE, PRICE_ONE};

fn ok(sent: Sent) -> litesvm::types::TransactionMetadata {
    sent.unwrap_or_else(|(error, logs)| panic!("{error:?}\n{}", logs.join("\n")))
}

fn lots(w: &World) -> i64 {
    w.position_state(&w.trader.pubkey(), &w.house.pubkey(), MARKET)
        .lots
}

#[test]
fn a_tagged_trader_may_only_reduce_until_the_tag_is_cleared() {
    let mut w = World::live();
    let (house, trader) = (w.house.insecure_clone(), w.trader.pubkey());
    ok(w.trade(Side::Buy, 2 * LOT_ONE));
    // only the maker tags its traders
    let other = w.other.insecure_clone();
    assert!(w.set_tagged(&other, &trader, true).is_err());
    ok(w.set_tagged(&house, &trader, true));
    let kept = w.data(&w.tag(&house.pubkey(), &trader));
    assert!(is_kind(&kept, KIND_TAG, Tag::LEN));
    let tag = Tag::load(&kept);
    assert!(
        tag.tagged && tag.trader == trader.to_bytes() && tag.maker == house.pubkey().to_bytes()
    );
    // nothing that adds, and no turn through zero to the other side
    assert_eq!(
        failed(w.trade(Side::Buy, LOT_ONE)),
        custom(PerpsError::TraderTagged)
    );
    assert_eq!(
        failed(w.trade(Side::Sell, 3 * LOT_ONE)),
        custom(PerpsError::TraderTagged)
    );
    // what reduces fills
    ok(w.trade(Side::Sell, LOT_ONE));
    assert_eq!(lots(&w), LOT_ONE);
    // cleared: the trader trades as before, and the account stays for the next tag
    ok(w.set_tagged(&house, &trader, false));
    ok(w.trade(Side::Buy, LOT_ONE));
    assert_eq!(lots(&w), 2 * LOT_ONE);
    assert!(!Tag::load(&w.data(&w.tag(&house.pubkey(), &trader))).tagged);
}

#[test]
fn a_trade_names_the_tag_and_the_limits_at_their_own_addresses() {
    let mut w = World::live();
    let (trader, house) = (w.trader.insecure_clone(), w.house.pubkey());
    let tokens = w.wallet(&trader.pubkey());
    // a trader cannot pass someone else's (empty) tag to slip their own
    let mut accounts = w.trade_accounts(&trader.pubkey(), &house, MARKET, tokens);
    accounts[13] = solana_instruction::AccountMeta::new_readonly(w.tag(&house, &house), false);
    let data = World::trade_data(11, Side::Buy, LOT_ONE, None, None);
    assert_eq!(
        failed(w.send(&trader, accounts, data.clone())),
        custom(PerpsError::BadAccount)
    );
    let mut accounts = w.trade_accounts(&trader.pubkey(), &house, MARKET, tokens);
    accounts[14] = solana_instruction::AccountMeta::new(w.limits(&house, (MARKET.0, 1)), false);
    assert_eq!(
        failed(w.send(&trader, accounts, data)),
        custom(PerpsError::BadAccount)
    );
}

#[test]
fn no_trader_goes_past_the_cap_and_one_past_it_may_come_back() {
    let mut w = World::live();
    let house = w.house.insecure_clone();
    ok(w.set_limits(&house, MARKET, 3 * LOT_ONE, 0));
    let set = Limits::load(&w.data(&w.limits(&house.pubkey(), MARKET)));
    assert!(is_kind(
        &w.data(&w.limits(&house.pubkey(), MARKET)),
        KIND_LIMITS,
        Limits::LEN
    ));
    assert_eq!((set.max_position, set.daily_loss_limit), (3 * LOT_ONE, 0));
    ok(w.trade(Side::Buy, 2 * LOT_ONE));
    assert_eq!(
        failed(w.trade(Side::Buy, 2 * LOT_ONE)),
        custom(PerpsError::PositionCap)
    );
    ok(w.trade(Side::Buy, LOT_ONE));
    assert_eq!(lots(&w), 3 * LOT_ONE);
    // the cap is lowered under what the trader holds: they may reduce, and not add
    ok(w.set_limits(&house, MARKET, LOT_ONE, 0));
    assert_eq!(
        failed(w.trade(Side::Buy, LOT_ONE)),
        custom(PerpsError::PositionCap)
    );
    ok(w.trade(Side::Sell, LOT_ONE));
    // a negative limit is not one
    assert!(w.set_limits(&house, MARKET, -1, 0).is_err());
}

#[test]
fn past_the_days_loss_only_what_reduces_the_makers_exposure_fills_until_the_day_turns() {
    let mut w = World::live();
    let house = w.house.insecure_clone();
    // the mark is 100; the house quotes flat at 95, so each lot it sells loses it 5 at the mark
    w.set_terms(MARKET, |terms| terms.mark = Some(100 * PRICE_ONE));
    ok(w.publish(&house, 2, &[(MARKET, flat(95 * PRICE_ONE))]));
    // a point value of one USDC a unit: a limit of 5 USDC is one lot's loss
    ok(w.set_limits(&house, MARKET, 0, 5 * USDC));
    ok(w.trade(Side::Buy, LOT_ONE));
    let counted = Limits::load(&w.data(&w.limits(&house.pubkey(), MARKET)));
    assert_eq!(counted.day, w.now().div_euclid(86_400));
    assert_eq!(
        (counted.start_inventory, counted.start_mark),
        (0, 100 * PRICE_ONE)
    );
    assert_eq!(counted.day_cash, 95 * USDC);
    // a second lot would lose 10: refused, and nothing of it is kept
    assert_eq!(
        failed(w.trade(Side::Buy, LOT_ONE)),
        custom(PerpsError::DailyLossLimit)
    );
    assert_eq!(lots(&w), LOT_ONE);
    assert_eq!(
        Limits::load(&w.data(&w.limits(&house.pubkey(), MARKET))).day_cash,
        95 * USDC
    );
    // the trader sells it back: that reduces the house's exposure, and fills
    ok(w.trade(Side::Sell, LOT_ONE));
    assert_eq!(lots(&w), 0);
    // the next UTC day counts from nothing again
    w.wait(86_400);
    ok(w.publish(&house, 3, &[(MARKET, flat(95 * PRICE_ONE))]));
    ok(w.trade(Side::Buy, LOT_ONE));
    let next = Limits::load(&w.data(&w.limits(&house.pubkey(), MARKET)));
    assert_eq!(next.day, counted.day + 1);
    assert_eq!(next.day_cash, 95 * USDC);
}
