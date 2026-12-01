//! The vault program on a local SVM, beside the program with collateral it trades on
//! (`docs/zkpi_vaults.md`): a vault from its making to a gated withdrawal, each rule's
//! trades, the cap, and every refusal. Build both programs first (`./build-sbf.sh`). Nothing
//! here touches a cluster.
//!
//! Every test runs `Demo::check` after every step, with the value the step should leave the
//! vault's shares, worked out by hand: the tokens the vault holds, with its positions in the
//! perps program at their indices, are what its shares and its waiting requests are owed.

mod common;

use common::*;
use solana_address::Address;
use solana_instruction::error::InstructionError;
use solana_keypair::Keypair;
use solana_signer::Signer;
use solana_transaction_error::TransactionError;
use whether_perps_collateral::state::{PositionAccount, Published};
use whether_perps_collateral::PerpsError;
use whether_program_core::vault::SHARE_ONE;
use whether_program_core::{Entry, Side, CURVE_ONE, LOT_ONE, PRICE_ONE};
use whether_vaults::instruction::Made;
use whether_vaults::state::Record;
use whether_vaults::VaultError;

/// A million shares: what a deposit of one test USDC mints in a vault's first settlement.
const SHARES: i64 = 1_000_000;

/// A vault of the first rule with 800 in it from two depositors, settled and paid: Alice
/// holds 600 million shares and Bob 200 million, and the 800 is in the vault's cash.
fn funded() -> Demo {
    let mut demo = Demo::new();
    let (platform, alice, bob) = (demo.w.platform.insecure_clone(), demo.alice(), demo.bob());
    ok(demo.create(&platform, yield_lock(&demo.house(), 2_000 * USDC)));
    ok(demo.ask_deposit(&alice, 600 * USDC));
    ok(demo.ask_deposit(&bob, 200 * USDC));
    ok(demo.settle());
    ok(demo.pay(&alice.pubkey()));
    ok(demo.pay(&bob.pubkey()));
    demo.check(800 * USDC);
    demo
}

fn program_error(sent: Sent, error: InstructionError) {
    assert_eq!(
        sent.expect_err("the instruction should have been refused")
            .0,
        TransactionError::InstructionError(0, error)
    );
}

/// The instruction was sent fewer accounts than it reads.
fn too_few_accounts(sent: Sent) {
    // the name the runtime still gives it
    #[allow(deprecated)]
    program_error(sent, InstructionError::NotEnoughAccountKeys);
}

/// Step 1 of the build: an address derived by another program is a trader in the perps
/// program as that program is. It deposits collateral, opens a position by `Trade` against a
/// maker's curve and closes it, signing through a cross-program call each time, and pays the
/// rent of its position's account itself.
#[test]
fn a_derived_address_trades_on_the_perps_program() {
    let mut demo = funded();
    let authority = demo.authority();
    let rent = |demo: &Demo, len: usize| demo.w.svm.minimum_balance_for_rent_exemption(len);
    let lamports = |demo: &Demo| demo.w.svm.get_account(&authority).unwrap().lamports;
    // the platform gave the authority the rent of its one position, and its own
    let given = rent(&demo, PositionAccount::LEN) + rent(&demo, 0);
    assert_eq!(lamports(&demo), given);
    let account = demo.w.svm.get_account(&authority).unwrap();
    assert!(account.data.is_empty() && account.owner == Address::default());
    assert!(demo.held(MARKET).is_none());

    // it opens: short 8 lots at 100, its whole value at 1x
    let opened = ok(demo.rebalance(0, Side::Sell, 8 * LOT_ONE));
    println!(
        "a rebalance that opens a position and margins it: {} compute units",
        opened.compute_units_consumed
    );
    assert!(opened.compute_units_consumed < 200_000);
    let held = demo.held(MARKET).expect("the position's account");
    assert_eq!(held.trader, authority.to_bytes());
    assert_eq!(held.maker, demo.house().to_bytes());
    assert_eq!((held.lots, held.entry), (-8 * LOT_ONE, 100 * PRICE_ONE));
    // the account is the perps program's, and the authority paid its rent and nothing more
    let position = demo.w.svm.get_account(&demo.position(MARKET)).unwrap();
    assert_eq!(position.owner, demo.w.program_id);
    assert_eq!(position.lamports, rent(&demo, PositionAccount::LEN));
    assert_eq!(lamports(&demo), rent(&demo, 0));
    // its collateral: the initial margin by the trade, and the rest of its value after it
    assert_eq!(held.margin, 800 * USDC);
    assert_eq!(demo.w.balance(&demo.cash()), 0);
    demo.check(800 * USDC);

    // the index doubles: a short at 1x has lost all it had, and the vault closes it whole
    demo.set_index(MARKET, 200 * PRICE_ONE);
    demo.check(0);
    ok(demo.rebalance(0, Side::Buy, 8 * LOT_ONE));
    let held = demo.held(MARKET).expect("the account stays");
    assert_eq!((held.lots, held.margin), (0, 0));
    assert_eq!(demo.w.balance(&demo.cash()), 0);
    assert_eq!(lamports(&demo), rent(&demo, 0));
    demo.check(0);
}

/// The whole life of a yield lock: made by the platform, two deposits taken in at its first
/// settlement, its short opened at 1x, the index moving against it, a settlement at a new
/// value of a share, a withdrawal through the gate with the rest carried over two more
/// settlements, and the index moving back. With every refusal on the way.
#[test]
fn a_yield_lock_from_its_first_deposits_to_a_gated_withdrawal() {
    let mut demo = Demo::new();
    let (platform, alice, bob) = (demo.w.platform.insecure_clone(), demo.alice(), demo.bob());
    let (a, b) = (alice.pubkey(), bob.pubkey());
    let million = 1_000_000 * USDC;
    ok(demo.create(&platform, yield_lock(&demo.house(), 2_000 * USDC)));
    let made = demo.state();
    assert_eq!(
        (made.shares, made.value_per_share, made.settlements),
        (0, SHARE_ONE, 0)
    );
    // it may settle once in the epoch it is made in
    assert_eq!(made.settled_epoch, demo.w.now().div_euclid(WEEK) - 1);
    assert_eq!(made.slots[0].position, demo.position(MARKET).to_bytes());
    assert_eq!(made.slots[0].terms, demo.w.terms(MARKET).to_bytes());
    demo.check(0);

    // two depositors ask to come in
    ok(demo.ask_deposit(&alice, 600 * USDC));
    refused(demo.ask_deposit(&bob, USDC / 2), VaultError::TooSmall);
    refused(demo.ask_deposit(&bob, 0), VaultError::BadAmount);
    refused(demo.ask_deposit(&bob, -5), VaultError::BadAmount);
    ok(demo.ask_deposit(&bob, 150 * USDC));
    ok(demo.ask_deposit(&bob, 50 * USDC));
    let asked = demo.state();
    assert_eq!((asked.waiting_in, asked.requests), (800 * USDC, 2));
    let holding = demo.holding_state(&b).unwrap();
    assert_eq!((holding.waiting, holding.round), (200 * USDC, 1));
    assert_eq!(demo.wallet_balance(&b), million - 200 * USDC);
    demo.check(0);

    // one changes their mind before the settlement, and then asks again
    refused(demo.cancel_deposit_of(&alice, &b), VaultError::BadAccount);
    ok(demo.cancel_deposit(&bob));
    assert_eq!(demo.wallet_balance(&b), million);
    let holding = demo.holding_state(&b).unwrap();
    assert_eq!((holding.waiting, holding.round), (0, 0));
    assert_eq!(demo.state().requests, 1);
    demo.check(0);
    refused(demo.cancel_deposit(&bob), VaultError::NothingWaiting);
    ok(demo.ask_deposit(&bob, 200 * USDC));
    demo.check(0);

    // before a settlement the rule gives nothing to trade and no one anything to be paid
    refused(
        demo.rebalance(0, Side::Sell, LOT_ONE),
        VaultError::NotTheRule,
    );
    refused(demo.rebalance(0, Side::Sell, 0), VaultError::NothingToDo);
    refused(demo.pay(&a), VaultError::NothingDue);

    // the first settlement takes both deposits in, at one raw unit a share
    let landed = ok(demo.settle());
    assert!(landed.compute_units_consumed < 30_000);
    let settled = demo.state();
    assert_eq!(
        settled.record,
        Record {
            value: 0,
            shares: 0,
            waiting: 800 * USDC,
            take: 800 * USDC,
            asked: 0,
            burn: 0,
        }
    );
    assert_eq!(
        (settled.settlements, settled.unsettled, settled.owed_out),
        (1, 2, 0)
    );
    assert_eq!(settled.value_after, 800 * USDC);
    assert_eq!(settled.slots[0].target, -8 * LOT_ONE);
    demo.check(0);

    // once in an epoch, whoever asks and however late in it
    refused(demo.settle(), VaultError::AlreadySettled);
    demo.w.wait(3 * 86_400);
    refused(demo.settle(), VaultError::AlreadySettled);

    // a holding the settlement dealt is paid before it asks for anything else
    refused(demo.ask_deposit(&alice, 10 * USDC), VaultError::Unsettled);
    refused(demo.cancel_deposit(&alice), VaultError::Unsettled);
    refused(demo.ask_withdraw(&alice, 0), VaultError::Unsettled);
    // and only into its owner's own tokens
    let bobs = demo.w.wallet(&b);
    refused_by_perps(demo.pay_to(&a, bobs), PerpsError::BadTokenAccount);
    ok(demo.pay(&a));
    assert_eq!(demo.shares_of(&a), 600 * SHARES);
    demo.check(600 * USDC);
    ok(demo.pay(&b));
    assert_eq!(demo.shares_of(&b), 200 * SHARES);
    refused(demo.pay(&b), VaultError::NothingDue);
    let paid = demo.state();
    assert_eq!(
        (paid.shares, paid.requests, paid.unsettled),
        (800 * SHARES, 0, 0)
    );
    demo.check(800 * USDC);

    // the rule: short 8 lots at an index of 100. Only that side, and no more than that
    refused(
        demo.rebalance(0, Side::Buy, LOT_ONE),
        VaultError::NotTheRule,
    );
    refused(
        demo.rebalance(0, Side::Sell, 8 * LOT_ONE + 1),
        VaultError::NotTheRule,
    );
    refused(
        demo.rebalance(1, Side::Sell, LOT_ONE),
        VaultError::BadMarket,
    );
    // in two steps: each trades toward the target, and brings the margin to 1x
    ok(demo.rebalance(0, Side::Sell, 5 * LOT_ONE));
    assert_eq!(
        (demo.lots(MARKET), demo.margin(MARKET)),
        (-5 * LOT_ONE, 500 * USDC)
    );
    assert_eq!(demo.w.balance(&demo.cash()), 300 * USDC);
    demo.check(800 * USDC);
    ok(demo.rebalance(0, Side::Sell, 3 * LOT_ONE));
    assert_eq!(
        (demo.lots(MARKET), demo.margin(MARKET)),
        (-8 * LOT_ONE, 800 * USDC)
    );
    assert_eq!(demo.w.balance(&demo.cash()), 0);
    demo.check(800 * USDC);
    // at its target there is nothing to trade and no margin to move
    refused(demo.rebalance(0, Side::Sell, 1), VaultError::NotTheRule);
    refused(demo.rebalance(0, Side::Buy, 1), VaultError::NotTheRule);
    refused(demo.rebalance(0, Side::Sell, 0), VaultError::NothingToDo);

    // a week on the index is 125: the short has lost 25 a lot, 200 in all
    demo.w.wait(WEEK);
    demo.set_index(MARKET, 125 * PRICE_ONE);
    demo.check(600 * USDC);
    // Alice marks all her shares to be paid out. They are worth 450, more than a quarter
    refused(
        demo.ask_withdraw(&alice, 600 * SHARES + 1),
        VaultError::BadAmount,
    );
    refused(demo.ask_withdraw(&alice, -1), VaultError::BadAmount);
    refused(demo.ask_withdraw_of(&bob, &a, 1), VaultError::BadAccount);
    ok(demo.ask_withdraw(&alice, 600 * SHARES));
    assert_eq!(demo.shares_of(&a), 600 * SHARES);
    demo.check(600 * USDC);

    // the second settlement: 0.75 a share, and the gate pays a quarter of the 600
    ok(demo.settle());
    let settled = demo.state();
    assert_eq!(
        settled.record,
        Record {
            value: 600 * USDC,
            shares: 800 * SHARES,
            waiting: 0,
            take: 0,
            asked: 600 * SHARES,
            burn: 200 * SHARES,
        }
    );
    assert_eq!(settled.value_per_share, 750_000);
    assert_eq!(settled.owed_out, 150 * USDC);
    assert_eq!(settled.value_after, 450 * USDC);
    assert_eq!(settled.slots[0].target, -3_600);
    demo.check(450 * USDC);

    // the vault's money is its margin: a rebalance frees what is owed before it is paid
    refused(demo.pay(&a), VaultError::CashShort);
    ok(demo.rebalance(0, Side::Buy, 4_400));
    assert_eq!(
        (demo.lots(MARKET), demo.margin(MARKET)),
        (-3_600, 540 * USDC)
    );
    assert_eq!(demo.w.balance(&demo.cash()), 150 * USDC);
    demo.check(450 * USDC);

    // the next settlement waits for every request of this one to be paid
    demo.w.wait(WEEK);
    refused(demo.settle(), VaultError::Unsettled);
    ok(demo.pay(&a));
    assert_eq!(demo.wallet_balance(&a), million - 600 * USDC + 150 * USDC);
    let holding = demo.holding_state(&a).unwrap();
    // the rest of what she marked is carried to the next settlement
    assert_eq!(
        (holding.shares, holding.asked, holding.round),
        (400 * SHARES, 400 * SHARES, 3)
    );
    let paid = demo.state();
    assert_eq!(
        (paid.shares, paid.owed_out, paid.unsettled, paid.requests),
        (600 * SHARES, 0, 0, 1)
    );
    // a share is worth what it was for the one who stayed: 450 over 600 million is 0.75
    demo.check(450 * USDC);

    // the third settlement: her 400 million are worth 300, and a quarter of 450 is 112.5
    ok(demo.settle());
    let settled = demo.state();
    assert_eq!(
        settled.record,
        Record {
            value: 450 * USDC,
            shares: 600 * SHARES,
            waiting: 0,
            take: 0,
            asked: 400 * SHARES,
            burn: 150 * SHARES,
        }
    );
    assert_eq!(settled.value_per_share, 750_000);
    assert_eq!(settled.owed_out, 112_500_000);
    assert_eq!(settled.slots[0].target, -2_700);
    demo.check(337_500_000);
    ok(demo.rebalance(0, Side::Buy, 900));
    assert_eq!(
        (demo.lots(MARKET), demo.margin(MARKET)),
        (-2_700, 405 * USDC)
    );
    assert_eq!(demo.w.balance(&demo.cash()), 112_500_000);
    ok(demo.pay(&a));
    assert_eq!(
        demo.wallet_balance(&a),
        million - 600 * USDC + 150 * USDC + 112_500_000
    );
    assert_eq!(demo.shares_of(&a), 250 * SHARES);
    demo.check(337_500_000);

    // she takes the mark off the rest, and stays
    ok(demo.ask_withdraw(&alice, 0));
    let holding = demo.holding_state(&a).unwrap();
    assert_eq!((holding.asked, holding.round), (0, 0));
    assert_eq!(demo.state().requests, 0);
    demo.check(337_500_000);

    // the index comes back to 100: the 2.7 lots make 67.5, and the rule adds to the short
    demo.set_index(MARKET, 100 * PRICE_ONE);
    demo.check(405 * USDC);
    ok(demo.rebalance(0, Side::Sell, 1_350));
    assert_eq!(
        (demo.lots(MARKET), demo.margin(MARKET)),
        (-4_050, 405 * USDC)
    );
    assert_eq!(demo.w.balance(&demo.cash()), 0);
    demo.check(405 * USDC);
    assert_eq!(demo.wallet_balance(&b), million - 200 * USDC);
}

/// When more than a quarter is asked back, each request is paid in the same proportion, and
/// the rest of each waits for the next settlement.
#[test]
fn a_gated_settlement_pays_each_withdrawal_in_proportion() {
    let mut demo = funded();
    let (alice, bob) = (demo.alice(), demo.bob());
    let (a, b) = (alice.pubkey(), bob.pubkey());
    let million = 1_000_000 * USDC;
    ok(demo.ask_withdraw(&alice, 600 * SHARES));
    ok(demo.ask_withdraw(&bob, 200 * SHARES));
    demo.w.wait(WEEK);
    ok(demo.settle());
    // everything asked back: a quarter of the 800 is paid, for a quarter of the shares
    let settled = demo.state();
    assert_eq!(
        (settled.record.burn, settled.owed_out, settled.value_after),
        (200 * SHARES, 200 * USDC, 600 * USDC)
    );
    demo.check(600 * USDC);
    ok(demo.pay(&b));
    ok(demo.pay(&a));
    assert_eq!(demo.wallet_balance(&a), million - 600 * USDC + 150 * USDC);
    assert_eq!(demo.wallet_balance(&b), million - 200 * USDC + 50 * USDC);
    let (alices, bobs) = (
        demo.holding_state(&a).unwrap(),
        demo.holding_state(&b).unwrap(),
    );
    assert_eq!((alices.shares, alices.asked), (450 * SHARES, 450 * SHARES));
    assert_eq!((bobs.shares, bobs.asked), (150 * SHARES, 150 * SHARES));
    assert_eq!((alices.round, bobs.round), (3, 3));
    demo.check(600 * USDC);

    // the rest of each is dealt a week later, through the gate again
    demo.w.wait(WEEK);
    ok(demo.settle());
    assert_eq!(demo.state().owed_out, 150 * USDC);
    ok(demo.pay(&a));
    ok(demo.pay(&b));
    assert_eq!(
        demo.wallet_balance(&a),
        million - 600 * USDC + 150 * USDC + 112_500_000
    );
    assert_eq!(
        demo.wallet_balance(&b),
        million - 200 * USDC + 50 * USDC + 37_500_000
    );
    assert_eq!(demo.state().shares, 450 * SHARES);
    demo.check(450 * USDC);
}

/// A vault takes deposits only up to its cap: those waiting are taken in proportion and the
/// rest of each goes back, a vault at its cap takes none, and a withdrawal makes room.
#[test]
fn the_cap_takes_deposits_in_proportion_and_sends_the_rest_back() {
    let mut demo = Demo::new();
    let (platform, alice, bob) = (demo.w.platform.insecure_clone(), demo.alice(), demo.bob());
    let (carol, dave) = (demo.carol.insecure_clone(), demo.dave.insecure_clone());
    let (a, b, c, d) = (alice.pubkey(), bob.pubkey(), carol.pubkey(), dave.pubkey());
    let million = 1_000_000 * USDC;
    ok(demo.create(&platform, yield_lock(&demo.house(), 1_000 * USDC)));
    ok(demo.ask_deposit(&alice, 900 * USDC));
    ok(demo.ask_deposit(&bob, 300 * USDC));
    ok(demo.settle());
    let settled = demo.state();
    assert_eq!(
        (settled.record.waiting, settled.record.take),
        (1_200 * USDC, 1_000 * USDC)
    );
    // five sixths of each comes in, and a sixth goes back
    ok(demo.pay(&a));
    ok(demo.pay(&b));
    assert_eq!(demo.shares_of(&a), 750 * SHARES);
    assert_eq!(demo.shares_of(&b), 250 * SHARES);
    assert_eq!(demo.wallet_balance(&a), million - 750 * USDC);
    assert_eq!(demo.wallet_balance(&b), million - 250 * USDC);
    assert_eq!(demo.w.balance(&demo.waiting()), 0);
    demo.check(1_000 * USDC);

    // at its cap it takes nothing: a deposit goes back whole, for no shares
    demo.w.wait(WEEK);
    ok(demo.ask_deposit(&carol, 100 * USDC));
    ok(demo.settle());
    assert_eq!(demo.state().record.take, 0);
    ok(demo.pay(&c));
    assert_eq!(demo.wallet_balance(&c), million);
    assert_eq!(demo.shares_of(&c), 0);
    assert_eq!(demo.state().requests, 0);
    demo.check(1_000 * USDC);

    // a withdrawal of a quarter makes room for as much, of the 400 that wait
    demo.w.wait(WEEK);
    ok(demo.ask_withdraw(&alice, 250 * SHARES));
    ok(demo.ask_deposit(&dave, 400 * USDC));
    ok(demo.settle());
    let settled = demo.state();
    assert_eq!(
        (settled.record.burn, settled.owed_out, settled.record.take),
        (250 * SHARES, 250 * USDC, 250 * USDC)
    );
    assert_eq!(settled.value_after, 1_000 * USDC);
    demo.check(750 * USDC);
    ok(demo.pay(&d));
    assert_eq!(demo.shares_of(&d), 250 * SHARES);
    assert_eq!(demo.wallet_balance(&d), million - 250 * USDC);
    ok(demo.pay(&a));
    assert_eq!(demo.shares_of(&a), 500 * SHARES);
    assert_eq!(demo.wallet_balance(&a), million - 500 * USDC);
    assert_eq!(demo.state().shares, 1_000 * SHARES);
    demo.check(1_000 * USDC);
}

/// The second rule: long three markets in equal parts, 1x in all, set at a settlement and
/// set back to equal parts at the next one, whatever the indices did between.
#[test]
fn a_basket_is_set_back_to_equal_weight_at_each_settlement() {
    let mut demo = Demo::new();
    let (platform, alice) = (demo.w.platform.insecure_clone(), demo.alice());
    demo.list(SECOND, 50 * PRICE_ONE);
    demo.list(THIRD, 150 * PRICE_ONE);
    let basket = Made {
        number: 2,
        rule: 2,
        cap: 10_000 * USDC,
        period: WEEK,
        max_age_slots: 0,
        min_deposit: USDC,
        maker: demo.house().to_bytes(),
        count: 3,
        markets: [MARKET, SECOND, THIRD],
    };
    ok(demo.create(&platform, basket));
    // the authority was given the rent of three positions, and its own
    let rent = |demo: &Demo, len: usize| demo.w.svm.minimum_balance_for_rent_exemption(len);
    let lamports = |demo: &Demo| demo.w.svm.get_account(&demo.authority()).unwrap().lamports;
    assert_eq!(
        lamports(&demo),
        3 * rent(&demo, PositionAccount::LEN) + rent(&demo, 0)
    );
    ok(demo.ask_deposit(&alice, 900 * USDC));
    ok(demo.settle());
    ok(demo.pay(&alice.pubkey()));
    // 300 in each: 3 lots at 100, 6 at 50, 2 at 150
    let targets = |demo: &Demo| demo.state().slots.map(|slot| slot.target);
    assert_eq!(targets(&demo), [3_000, 6_000, 2_000]);
    demo.check(900 * USDC);

    refused(
        demo.rebalance(0, Side::Sell, LOT_ONE),
        VaultError::NotTheRule,
    );
    refused(demo.rebalance(0, Side::Buy, 3_001), VaultError::NotTheRule);
    refused(demo.rebalance(3, Side::Buy, 1), VaultError::BadMarket);
    ok(demo.rebalance(0, Side::Buy, 3_000));
    ok(demo.rebalance(1, Side::Buy, 6_000));
    ok(demo.rebalance(2, Side::Buy, 1_000));
    ok(demo.rebalance(2, Side::Buy, 1_000));
    for id in [MARKET, SECOND, THIRD] {
        assert_eq!(demo.margin(id), 300 * USDC);
    }
    assert_eq!(
        [demo.lots(MARKET), demo.lots(SECOND), demo.lots(THIRD)],
        [3_000, 6_000, 2_000]
    );
    assert_eq!(demo.w.balance(&demo.cash()), 0);
    assert_eq!(lamports(&demo), rent(&demo, 0));
    demo.check(900 * USDC);

    // the first gains 60 and the second loses 60: the weights have drifted, the value has not
    demo.set_index(MARKET, 120 * PRICE_ONE);
    demo.set_index(SECOND, 40 * PRICE_ONE);
    assert_eq!(demo.equity(MARKET), 360 * USDC);
    assert_eq!(demo.equity(SECOND), 240 * USDC);
    demo.check(900 * USDC);
    // between settlements the targets stand: the rule gives no trade
    refused(demo.rebalance(0, Side::Sell, 500), VaultError::NotTheRule);
    refused(demo.rebalance(1, Side::Buy, 1_500), VaultError::NotTheRule);
    refused(demo.rebalance(0, Side::Buy, 0), VaultError::NothingToDo);

    // the next settlement sets each back to 300: 2.5 lots at 120, 7.5 at 40, 2 at 150
    demo.w.wait(WEEK);
    ok(demo.settle());
    assert_eq!(targets(&demo), [2_500, 7_500, 2_000]);
    demo.check(900 * USDC);
    ok(demo.rebalance(0, Side::Sell, 500));
    assert_eq!(
        (demo.lots(MARKET), demo.margin(MARKET)),
        (2_500, 250 * USDC)
    );
    assert_eq!(demo.w.balance(&demo.cash()), 60 * USDC);
    demo.check(900 * USDC);
    ok(demo.rebalance(1, Side::Buy, 1_500));
    assert_eq!(
        (demo.lots(SECOND), demo.margin(SECOND)),
        (7_500, 360 * USDC)
    );
    assert_eq!(demo.w.balance(&demo.cash()), 0);
    for id in [MARKET, SECOND, THIRD] {
        assert_eq!(demo.equity(id), 300 * USDC);
    }
    demo.check(900 * USDC);
    refused(demo.rebalance(2, Side::Buy, 0), VaultError::NothingToDo);
}

/// A basket's targets stand from one settlement to the next, and the indices do not. A
/// market is bought only as far as its own equity and the vault's free cash go at 1x, so the
/// vault never buys more in all than it is worth.
#[test]
fn a_basket_buys_no_more_in_all_than_the_vault_is_worth() {
    let mut demo = Demo::new();
    let (platform, alice) = (demo.w.platform.insecure_clone(), demo.alice());
    demo.list(SECOND, 50 * PRICE_ONE);
    demo.list(THIRD, 150 * PRICE_ONE);
    let basket = Made {
        number: 2,
        rule: 2,
        count: 3,
        markets: [MARKET, SECOND, THIRD],
        ..yield_lock(&demo.house(), 10_000 * USDC)
    };
    ok(demo.create(&platform, basket));
    ok(demo.ask_deposit(&alice, 900 * USDC));
    ok(demo.settle());
    ok(demo.pay(&alice.pubkey()));
    // 3 lots, 6 and 2 at the settlement's indices. Then the first index goes from 100 to
    // 150 before anything is bought: its 3 lots now cost 450, not 300
    demo.set_index(MARKET, 150 * PRICE_ONE);
    ok(demo.rebalance(0, Side::Buy, 3_000));
    ok(demo.rebalance(1, Side::Buy, 6_000));
    assert_eq!(demo.w.balance(&demo.cash()), 150 * USDC);
    demo.check(900 * USDC);
    // 150 is left for the third, which is one lot at 150 and not the two of its target
    refused(demo.rebalance(2, Side::Buy, 2_000), VaultError::NotTheRule);
    ok(demo.rebalance(2, Side::Buy, 1_000));
    refused(demo.rebalance(2, Side::Buy, 1), VaultError::NotTheRule);
    assert_eq!(
        [demo.lots(MARKET), demo.lots(SECOND), demo.lots(THIRD)],
        [3_000, 6_000, 1_000]
    );
    assert_eq!(
        demo.equity(MARKET) + demo.equity(SECOND) + demo.equity(THIRD),
        900 * USDC
    );
    assert_eq!(demo.w.balance(&demo.cash()), 0);
    // the settlement's target stands as it was set
    assert_eq!(demo.state().slots[2].target, 2_000);
    demo.check(900 * USDC);
}

/// A rebalance fills within a hundredth of the index or not at all: the perps program
/// refuses the fill at the limit the vault gives it, on either side.
#[test]
fn a_rebalance_is_refused_more_than_a_hundredth_from_the_index() {
    let mut demo = funded();
    let wide = |fair: i64, half_spread: i64| Entry {
        half_spread,
        ..flat(fair)
    };
    // the house's curve is 2 from the index of 100: a sale would fill at 98, below 99
    demo.quote(MARKET, wide(100 * PRICE_ONE, 2 * CURVE_ONE));
    refused_by_perps(
        demo.rebalance(0, Side::Sell, 8 * LOT_ONE),
        PerpsError::LimitPrice,
    );
    assert!(demo.held(MARKET).is_none());
    demo.check(800 * USDC);

    // half a unit from the index is inside the hundredth: it fills, and costs the spread
    demo.quote(MARKET, wide(100 * PRICE_ONE, CURVE_ONE / 2));
    ok(demo.rebalance(0, Side::Sell, 8 * LOT_ONE));
    let held = demo.held(MARKET).unwrap();
    assert_eq!((held.lots, held.entry), (-8 * LOT_ONE, 99_500_000));
    // 4 lost to the spread on 8 lots. All the cash there is went into the margin
    assert_eq!(held.margin, 800 * USDC);
    demo.check(796 * USDC);

    // the index at 125, the curve 2 from it: a buy would fill at 127, above 126.25
    demo.set_index(MARKET, 125 * PRICE_ONE);
    demo.quote(MARKET, wide(125 * PRICE_ONE, 2 * CURVE_ONE));
    // short 8 lots from 99.5: 204 lost of the 800
    demo.check(596 * USDC);
    refused_by_perps(demo.rebalance(0, Side::Buy, 3_000), PerpsError::LimitPrice);
    assert_eq!(demo.lots(MARKET), -8 * LOT_ONE);
    demo.check(596 * USDC);
}

/// A market with a taker fee: the rebalance counts the fee in the cash it needs, and when a
/// vault at 1x has none, its margin gives it up before the trade.
#[test]
fn a_rebalance_pays_the_taker_fee_out_of_the_margin_when_the_cash_is_gone() {
    let mut demo = funded();
    let with_fee = |index: i64| Published {
        fee_per_lot: USDC / 2,
        ..terms(index)
    };
    demo.publish(MARKET, &with_fee(100 * PRICE_ONE));
    // 8 lots opened: 64 of margin and 4 of fee from the cash, and the rest of it after
    ok(demo.rebalance(0, Side::Sell, 8 * LOT_ONE));
    assert_eq!(demo.margin(MARKET), 796 * USDC);
    assert_eq!(demo.w.balance(&demo.cash()), 0);
    demo.check(796 * USDC);

    // the index at 125: worth 596, which is 4.768 lots. The 3.232 bought back pay a fee of
    // 1.616, and the cash holds nothing
    demo.publish(MARKET, &with_fee(125 * PRICE_ONE));
    demo.check(596 * USDC);
    let landed = ok(demo.rebalance(0, Side::Buy, 3_232));
    // margin out, the trade, and margin in again: three calls into the perps program
    println!(
        "a rebalance of three calls: {} compute units",
        landed.compute_units_consumed
    );
    assert!(landed.compute_units_consumed < 200_000);
    assert_eq!(demo.lots(MARKET), -4_768);
    assert_eq!(demo.w.balance(&demo.cash()), 0);
    demo.check(596 * USDC - 1_616_000);
    // what was charged is in the perps program's fund and treasury
    assert_eq!(
        demo.w.balance(&demo.w.insurance()) + demo.w.balance(&demo.w.treasury()),
        4 * USDC + 1_616_000
    );
}

/// Section 6.2 of the design: at 1x a yield lock is not liquidated anywhere inside its
/// market's collar. On a market held between 4.1 and 7.2, as the staking return is, with
/// margins of 20% and 5% of a lot's worth, as the zKPI numbers file has them, a short opened
/// at the floor still holds more than its maintenance margin with the index at the cap, the
/// furthest it can go: the keeper's rule finds nothing to liquidate.
#[test]
fn a_yield_lock_at_one_times_is_not_liquidated_inside_its_collar() {
    let mut demo = Demo::new();
    let (platform, alice) = (demo.w.platform.insecure_clone(), demo.alice());
    let (floor, cap) = (4_100_000, 7_200_000);
    // at a point value of one unit of money a lot is worth the index, in raw money
    let at = |index: i64| Published {
        initial_per_lot: index / 5,
        maintenance_per_lot: index / 20,
        penalty_per_lot: index / 40,
        ..terms(index)
    };
    ok(demo.w.list_capped(&platform, SECOND, Some(floor), cap));
    ok(demo.w.publish_terms(&platform, SECOND, &at(floor), &[]));
    demo.open(SECOND, floor);
    let lock = Made {
        number: 5,
        markets: [SECOND, (0, 0), (0, 0)],
        ..yield_lock(&demo.house(), 2_000 * USDC)
    };
    ok(demo.create(&platform, lock));
    ok(demo.ask_deposit(&alice, 41 * USDC));
    ok(demo.settle());
    ok(demo.pay(&alice.pubkey()));
    // 41 buys 10 lots at 4.1, and the whole of it is the position's margin
    ok(demo.rebalance(0, Side::Sell, 10 * LOT_ONE));
    assert_eq!(
        (demo.lots(SECOND), demo.margin(SECOND)),
        (-10 * LOT_ONE, 41 * USDC)
    );
    demo.check(41 * USDC);

    // from the floor to the cap: 3.1 a lot lost, and 10 of the 41 left
    demo.publish(SECOND, &at(cap));
    demo.check(10 * USDC);
    // the 10 lots must hold 3.6 to stay open, and hold 10
    refused_by_perps(demo.liquidate(SECOND), PerpsError::Healthy);
    demo.check(10 * USDC);

    // the next rebalance sets it to 1x again: 10 buys 1.388 lots at 7.2
    ok(demo.rebalance(0, Side::Buy, 8_612));
    assert_eq!(demo.lots(SECOND), -1_388);
    assert_eq!(demo.equity(SECOND), 9_993_600);
    assert_eq!(demo.w.balance(&demo.cash()), 6_400);
    demo.check(10 * USDC);
}

/// The perps program pays a trader into any token account the trader holds, and whoever
/// liquidates a position names it. What reaches an account of the authority's other than
/// the cash is moved into the cash by anyone, and only that: never a deposit that waits, and
/// never another owner's tokens.
#[test]
fn what_is_paid_into_another_account_of_the_authority_is_collected() {
    let mut demo = funded();
    let (alice, authority) = (demo.alice(), demo.authority());
    ok(demo.ask_deposit(&alice, 30 * USDC));
    let (cash, waiting) = (demo.cash(), demo.waiting());
    // nothing strays yet: the waiting account holds the deposit that waits, and no more
    refused(demo.collect(waiting), VaultError::NothingToDo);
    refused(demo.collect(cash), VaultError::BadAccount);

    // 5 paid into an account someone made for the authority, as a liquidation could pay it
    let stray = demo.stray(&authority, 5 * USDC);
    demo.check(800 * USDC);
    ok(demo.collect(stray));
    assert_eq!(demo.w.balance(&stray), 0);
    demo.check(805 * USDC);
    refused(demo.collect(stray), VaultError::NothingToDo);

    // 3 paid into the waiting account: collected, and the deposit that waits stays
    demo.paid_in(&waiting, 3 * USDC);
    ok(demo.collect(waiting));
    assert_eq!(demo.w.balance(&waiting), 30 * USDC);
    assert_eq!(demo.w.balance(&cash), 808 * USDC);
    demo.check(808 * USDC);

    // another owner's tokens are no one's to collect
    let alices = demo.w.wallet(&alice.pubkey());
    refused(demo.collect(alices), VaultError::BadAccount);
    demo.check(808 * USDC);
}

/// Only the program's upgrade authority initializes it, once, and only the platform it names
/// makes a vault, with a rule, markets and numbers a vault could have.
#[test]
fn only_the_platform_makes_a_vault_and_only_one_a_rule_could_have() {
    let mut demo = Demo::uninitialized();
    let (authority, platform) = (
        demo.w.authority.insecure_clone(),
        demo.w.platform.insecure_clone(),
    );
    let stranger = Keypair::new();
    demo.w
        .svm
        .airdrop(&stranger.pubkey(), 100_000_000_000)
        .unwrap();
    let (house, perps) = (demo.house(), demo.w.program_id);
    let good = yield_lock(&house, 2_000 * USDC);

    refused(demo.initialize(&stranger), VaultError::NotUpgradeAuthority);
    refused(
        demo.initialize_with(&authority, &Address::default(), &perps),
        VaultError::BadTerms,
    );
    refused(
        demo.initialize_with(&authority, &platform.pubkey(), &Address::default()),
        VaultError::BadTerms,
    );
    // no vault before the program is initialized
    refused(demo.create(&platform, good), VaultError::BadAccount);
    ok(demo.initialize(&authority));
    let config = demo.config_state();
    assert_eq!(config.platform, platform.pubkey().to_bytes());
    assert_eq!(config.perps, perps.to_bytes());
    program_error(
        demo.initialize(&authority),
        InstructionError::AccountAlreadyInitialized,
    );

    // a stranger, and the upgrade authority, are not the platform
    refused(demo.create(&stranger, good), VaultError::NotPlatform);
    refused(demo.create(&authority, good), VaultError::NotPlatform);

    demo.list(SECOND, 50 * PRICE_ONE);
    let bad_terms = [
        Made { rule: 0, ..good },
        // the two rules on contracts have their codes and are not built
        Made { rule: 3, ..good },
        Made { rule: 4, ..good },
        // a yield lock is one market, and a basket at least one, each once
        Made {
            count: 2,
            markets: [MARKET, SECOND, (0, 0)],
            ..good
        },
        Made {
            rule: 2,
            count: 0,
            ..good
        },
        Made {
            rule: 2,
            count: 2,
            markets: [MARKET, MARKET, (0, 0)],
            ..good
        },
        Made { cap: 0, ..good },
        Made { period: 0, ..good },
        Made {
            min_deposit: 0,
            ..good
        },
    ];
    for made in bad_terms {
        refused(demo.create(&platform, made), VaultError::BadTerms);
    }

    // the market's own terms, as the perps program made them, and a maker it has admitted
    let maker = demo.w.maker(&house);
    let (first, second) = (demo.w.terms(MARKET), demo.w.terms(SECOND));
    refused(
        demo.create_with(&platform, good, maker, &[second]),
        VaultError::BadAccount,
    );
    refused(
        demo.create_with(&platform, good, first, &[first]),
        VaultError::BadAccount,
    );
    let never_listed = Made {
        markets: [THIRD, (0, 0), (0, 0)],
        ..good
    };
    refused(demo.create(&platform, never_listed), VaultError::BadAccount);
    let no_such_maker = Made {
        maker: stranger.pubkey().to_bytes(),
        ..good
    };
    refused(
        demo.create(&platform, no_such_maker),
        VaultError::BadAccount,
    );
    too_few_accounts(demo.create_with(&platform, good, maker, &[]));

    ok(demo.create(&platform, good));
    let made = demo.state();
    assert_eq!((made.rule, made.count, made.number), (1, 1, 1));
    assert_eq!(made.perps, perps.to_bytes());
    assert_eq!(made.mint, demo.w.mint.to_bytes());
    assert_eq!(made.maker, house.to_bytes());
    assert_eq!((made.cap, made.period), (2_000 * USDC, WEEK));
    demo.check(0);
    program_error(
        demo.create(&platform, good),
        InstructionError::AccountAlreadyInitialized,
    );
}

/// A vault is valued and traded from an index the platform has published, and not from one
/// older than the vault takes.
#[test]
fn a_vault_is_not_valued_from_terms_that_are_missing_or_old() {
    // a market that is listed and whose terms were never published has no index
    let mut demo = Demo::new();
    let (platform, alice) = (demo.w.platform.insecure_clone(), demo.alice());
    ok(demo.w.list(&platform, SECOND, USDC, None));
    let unpublished = Made {
        markets: [SECOND, (0, 0), (0, 0)],
        ..yield_lock(&demo.house(), 2_000 * USDC)
    };
    ok(demo.create(&platform, unpublished));
    ok(demo.ask_deposit(&alice, 100 * USDC));
    refused(demo.settle(), VaultError::NoIndex);
    refused(demo.rebalance(0, Side::Sell, LOT_ONE), VaultError::NoIndex);
    demo.check(0);

    // terms published more than five slots ago are too old for a vault that takes five
    let mut demo = Demo::new();
    let (platform, alice) = (demo.w.platform.insecure_clone(), demo.alice());
    let fresh_only = Made {
        max_age_slots: 5,
        ..yield_lock(&demo.house(), 2_000 * USDC)
    };
    ok(demo.create(&platform, fresh_only));
    ok(demo.ask_deposit(&alice, 100 * USDC));
    for _ in 0..6 {
        demo.w.wait(1);
    }
    refused(demo.settle(), VaultError::StaleIndex);
    refused(
        demo.rebalance(0, Side::Sell, LOT_ONE),
        VaultError::StaleIndex,
    );
    demo.set_index(MARKET, 100 * PRICE_ONE);
    ok(demo.settle());
    ok(demo.pay(&alice.pubkey()));
    ok(demo.rebalance(0, Side::Sell, LOT_ONE));
    demo.check(100 * USDC);
}

/// Settle and Rebalance read only the vault's own accounts and its own markets' in the
/// perps program: another address in their place is refused, so no position can be hidden
/// from a valuation and no other trader's stands in for the vault's.
#[test]
fn a_settlement_and_a_rebalance_take_only_the_vaults_own_accounts() {
    let mut demo = funded();
    ok(demo.rebalance(0, Side::Sell, 8 * LOT_ONE));
    demo.list(SECOND, 50 * PRICE_ONE);
    demo.w.wait(WEEK);
    let (terms, position) = (demo.w.terms(MARKET), demo.position(MARKET));
    // an address with nothing at it in place of the position: the vault would seem to hold
    // only its cash
    let nothing = Keypair::new().pubkey();
    refused(demo.settle_with(&[terms, nothing]), VaultError::BadAccount);
    // another market's terms, and the two the wrong way round
    let other = demo.w.terms(SECOND);
    refused(demo.settle_with(&[other, position]), VaultError::BadAccount);
    refused(demo.settle_with(&[position, terms]), VaultError::BadAccount);
    too_few_accounts(demo.settle_with(&[terms]));

    // a rebalance: each of the vault's own accounts, and the maker it names
    let keeper = demo.w.keeper.insecure_clone();
    let good = demo.rebalance_accounts(MARKET);
    let what = whether_vaults::instruction::Instruction::Rebalance {
        place: 0,
        side: Side::Buy,
        lots: 0,
    };
    for place in [1usize, 2, 3, 5, 6, 8] {
        let mut accounts = good.clone();
        accounts[place].pubkey = if place == 5 { other } else { nothing };
        refused(demo.send(&keeper, accounts, what), VaultError::BadAccount);
    }
    demo.check(800 * USDC);
    ok(demo.settle());
    demo.check(800 * USDC);
}
