//! A slope on a local SVM (`docs/zkpi_program.md`, part C): the kind of contract an option is
//! made of, from its listing with a number to its settlement and to its refund, and what a
//! listing refuses. Build the program first (`./build-sbf.sh`). Nothing here touches a cluster.

mod common;

use common::*;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_kpi::instruction::{encode, Quote};
use whether_kpi::state::ContractAccount;
use whether_kpi::KpiError;
use whether_program_core::kpi::Kind;

const CLOSE: u64 = 1_000;
const TIMEOUT: u64 = 5_000;

/// The slope from 800 to 1,200 on the sum of epochs 10 and 11: number 1 of its window's.
const SLOPE: Named = Named {
    first_epoch: 10,
    epochs: 2,
    levels: [800 * USDC, 1_200 * USDC],
    level_count: 2,
    kind: 1,
    number: 1,
};
/// A range of the same levels on the same epochs, as it was listed before there were slopes.
const RANGE: Named = Named {
    kind: 0,
    number: 0,
    ..SLOPE
};
/// Over and under at 1,000 on the same epochs.
const BINARY: Named = Named {
    levels: [1_000 * USDC, 0],
    level_count: 1,
    ..RANGE
};

/// A quote of 250 units on `side` at `price`, good until slot 900.
fn quote(side: u8, price: i64, id: u64) -> Quote {
    Quote {
        side,
        units: 250,
        price,
        last_slot: 900,
        id,
    }
}

/// The slope with other levels and another number.
fn strike(number: u8, low: i64, high: i64) -> Named {
    Named {
        levels: [low * USDC, high * USDC],
        number,
        ..SLOPE
    }
}

/// The world with the slope listed.
fn listed() -> (World, Keypair, Keypair) {
    let mut w = World::live();
    let platform = w.platform.insecure_clone();
    ok(w.list_contract(&platform, &SLOPE, CLOSE, TIMEOUT));
    let (taker, other) = (w.taker.insecure_clone(), w.other.insecure_clone());
    (w, taker, other)
}

#[test]
fn a_slope_pays_each_side_its_part_and_empties_its_escrow() {
    let (mut w, taker, other) = listed();
    let house = w.house.pubkey();
    let contract = w.contract(&SLOPE);
    let (wallet, other_wallet, pool, escrow, treasury) = (
        w.wallet(&taker.pubkey()),
        w.wallet(&other.pubkey()),
        w.pool(&house),
        w.escrow(&contract),
        w.treasury(),
    );
    // listed as a slope with its number: the kind at byte 11 and the number at byte 12
    let held = w.contract_state(&SLOPE);
    assert_eq!(
        (held.state.kind, held.number, held.state.sides()),
        (Kind::Slope, 1, 2)
    );
    assert_eq!(held.state.levels, SLOPE.levels);
    let data = w.data(&contract);
    assert_eq!((data.len(), data[11], data[12]), (72, 1, 1));
    let at_start = (
        w.balance(&wallet),
        w.balance(&other_wallet),
        w.balance(&pool),
    );

    // The high side, 100 units at 0.30: the taker pays 30.00 and the pool locks 70.00. The
    // fee on the payout, 0.15, is the lower of the two.
    ok(w.enter(&taker, &SLOPE, 100, &quote(1, 300_000, 1)));
    assert_eq!(w.balance(&wallet), at_start.0 - 30 * USDC - 150_000);
    assert_eq!(w.balance(&pool), at_start.2 - 70 * USDC);
    assert_eq!(w.balance(&treasury), 150_000);
    // 50 more at 0.001, an option far from its strike: the taker pays 0.05, and the fee is a
    // tenth of that, 0.005, where the fee on the payout would be 0.075
    ok(w.enter(&taker, &SLOPE, 50, &quote(1, 1_000, 2)));
    assert_eq!(
        w.balance(&wallet),
        at_start.0 - 30 * USDC - 150_000 - 50_000 - 5_000
    );
    assert_eq!(w.balance(&treasury), 155_000);
    // the low side, 40 units at 0.60: the other pays 24.00, the pool locks 16.00, fee 0.06
    ok(w.enter(&other, &SLOPE, 40, &quote(0, 600_000, 3)));
    assert_eq!(w.balance(&other_wallet), at_start.1 - 24 * USDC - 60_000);
    assert_eq!(w.balance(&treasury), 215_000);
    // every unit holds exactly one payout in the escrow, whatever was paid for it
    assert_eq!(w.balance(&escrow), 190 * USDC);
    w.escrow_is_whole(&SLOPE);
    let stake = w.stake_state(&SLOPE, &taker.pubkey(), 1).state;
    assert_eq!(
        (stake.units, stake.taker_paid, stake.maker_locked),
        (150, 30 * USDC + 50_000, 120 * USDC - 50_000)
    );
    // a slope has two sides, where a range of the same levels has three
    assert_eq!(
        failed(w.enter(&taker, &SLOPE, 1, &quote(2, 500_000, 4))),
        second(KpiError::BadSide)
    );
    let entered = (
        w.balance(&wallet),
        w.balance(&other_wallet),
        w.balance(&pool),
    );

    // nothing is paid before it settles
    assert_eq!(
        failed(w.claim(&SLOPE, &taker.pubkey(), 1)),
        custom(KpiError::NotSettled)
    );
    // the window is counted as each epoch becomes final, and the last settles it
    w.observe(10, 500 * USDC);
    ok(w.settle(&SLOPE));
    assert!(!w.contract_state(&SLOPE).state.settled);
    w.observe(11, 400 * USDC);
    ok(w.settle(&SLOPE));
    let held = w.contract_state(&SLOPE).state;
    assert!(held.settled);
    assert_eq!((held.counted, held.sum, held.outcome), (2, 900 * USDC, 1));
    assert_eq!(failed(w.settle(&SLOPE)), custom(KpiError::Closed));

    // 900 is a quarter of the way from 800 to 1,200. The high side has a quarter of each of
    // its 150 units, 37.50, and the house's pool the rest of that stake's escrow, 112.50.
    let claimed = ok(w.claim(&SLOPE, &taker.pubkey(), 1));
    println!(
        "a claim on a slope used {} compute units",
        claimed.compute_units_consumed
    );
    assert!(claimed.compute_units_consumed < 60_000);
    assert_eq!(w.balance(&wallet), entered.0 + 37_500_000);
    assert_eq!(w.balance(&pool), entered.2 + 112_500_000);
    assert_eq!(w.balance(&escrow), 40 * USDC);
    w.escrow_is_whole(&SLOPE);
    // a stake is claimed once: it is closed, and a second claim finds none
    let stake = w.stake(&contract, &taker.pubkey(), &house, 1);
    assert!(!w.exists(&stake));
    assert_eq!(
        failed(w.claim(&SLOPE, &taker.pubkey(), 1)),
        custom(KpiError::BadAccount)
    );
    assert_eq!(w.balance(&wallet), entered.0 + 37_500_000);
    // the low side has three quarters of each of its 40 units, 30.00, and the pool 10.00
    ok(w.claim(&SLOPE, &other.pubkey(), 0));
    assert_eq!(w.balance(&other_wallet), entered.1 + 30 * USDC);
    assert_eq!(w.balance(&pool), entered.2 + 112_500_000 + 10 * USDC);
    // the escrow is emptied exactly, and every unit of money is somewhere
    assert_eq!(w.balance(&escrow), 0);
    assert_eq!(w.contract_state(&SLOPE).state.open_units, 0);
    let moved = [
        w.balance(&wallet) - at_start.0,
        w.balance(&other_wallet) - at_start.1,
        w.balance(&pool) - at_start.2,
        w.balance(&treasury),
    ];
    assert_eq!(moved.iter().sum::<i64>(), 0);
    // a settled slope pays nothing back
    assert!(w.refund(&SLOPE, &other.pubkey(), 0).is_err());
}

#[test]
fn an_index_and_a_last_epoch_hold_a_chain_of_strikes_one_number_each() {
    let mut w = World::live();
    let (platform, taker, other, house) = (
        w.platform.insecure_clone(),
        w.taker.insecure_clone(),
        w.other.insecure_clone(),
        w.house.pubkey(),
    );
    // the value will be 1,000. Each strike with how much of ten units its high side is paid:
    // between its levels, at and below its low level, at and above its high level, and a
    // third that does not divide
    let chain = [
        (strike(1, 800, 1_200), 5 * USDC),
        (strike(2, 1_000, 1_400), 0),
        (strike(3, 1_100, 1_500), 0),
        (strike(4, 600, 1_000), 10 * USDC),
        (strike(5, 500, 900), 10 * USDC),
        (strike(6, 900, 1_200), 3_333_333),
        // number 0 is a number like any other for a slope
        (strike(0, 950, 1_150), 2_500_000),
    ];
    let mut addresses = Vec::new();
    for (named, _) in &chain {
        ok(w.list_contract(&platform, named, CLOSE, TIMEOUT));
        // a number is taken once for a window, a count of levels and a kind
        assert!(w.list_contract(&platform, named, CLOSE, TIMEOUT).is_err());
        let address = w.contract(named);
        assert!(!addresses.contains(&address));
        addresses.push(address);
        let held = w.contract_state(named);
        assert_eq!((held.number, held.state.kind), (named.number, Kind::Slope));
        assert_eq!((held.index, held.state.last_epoch()), (INDEX, 11));
    }
    // the range and the binary of the same window are listed as they always were, beside them
    ok(w.list_contract(&platform, &RANGE, CLOSE, TIMEOUT));
    ok(w.list_contract(&platform, &BINARY, CLOSE, TIMEOUT));
    assert!(!addresses.contains(&w.contract(&RANGE)));
    assert!(!addresses.contains(&w.contract(&BINARY)));

    // the taker takes the high side of every strike and the other the low side, ten units each
    let mut id = 0;
    for (named, _) in &chain {
        id += 2;
        ok(w.enter(&taker, named, 10, &quote(1, 500_000, id)));
        ok(w.enter(&other, named, 10, &quote(0, 500_000, id + 1)));
        w.escrow_is_whole(named);
    }
    let (wallet, other_wallet, pool) = (
        w.wallet(&taker.pubkey()),
        w.wallet(&other.pubkey()),
        w.pool(&house),
    );
    w.observe(10, 600 * USDC);
    w.observe(11, 400 * USDC);
    for (named, to_high) in &chain {
        ok(w.settle(named));
        let held = w.contract_state(named).state;
        assert!(held.settled && held.sum == 1_000 * USDC);
        let escrow = w.escrow(&w.contract(named));
        let before = (
            w.balance(&wallet),
            w.balance(&other_wallet),
            w.balance(&pool),
        );
        // the high side's ten units are paid their part, and the pool the rest of that stake
        ok(w.claim(named, &taker.pubkey(), 1));
        assert_eq!(w.balance(&wallet), before.0 + to_high, "{named:?}");
        assert_eq!(w.balance(&pool), before.2 + 10 * USDC - to_high);
        assert_eq!(w.balance(&escrow), 10 * USDC);
        // the low side's ten units are paid the other part, and the pool the rest of this one
        ok(w.claim(named, &other.pubkey(), 0));
        assert_eq!(w.balance(&other_wallet), before.1 + 10 * USDC - to_high);
        assert_eq!(w.balance(&pool), before.2 + 10 * USDC);
        // each strike's escrow is emptied exactly
        assert_eq!(w.balance(&escrow), 0);
        assert_eq!(w.contract_state(named).state.open_units, 0);
    }
    // the range beside them settles as a range does: 1,000 is between its two levels
    ok(w.settle(&RANGE));
    let held = w.contract_state(&RANGE);
    assert_eq!(
        (held.state.kind, held.number, held.state.sides()),
        (Kind::Levels, 0, 3)
    );
    assert_eq!(held.state.outcome, 1);
}

#[test]
fn a_slope_that_has_not_settled_when_its_time_runs_out_pays_each_side_back() {
    let (mut w, taker, other) = listed();
    let house = w.house.pubkey();
    let (wallet, other_wallet, pool, escrow) = (
        w.wallet(&taker.pubkey()),
        w.wallet(&other.pubkey()),
        w.pool(&house),
        w.escrow(&w.contract(&SLOPE)),
    );
    let at_start = (
        w.balance(&wallet),
        w.balance(&other_wallet),
        w.balance(&pool),
    );
    ok(w.enter(&taker, &SLOPE, 100, &quote(1, 300_000, 1)));
    ok(w.enter(&taker, &SLOPE, 50, &quote(1, 1_000, 2)));
    ok(w.enter(&other, &SLOPE, 40, &quote(0, 600_000, 3)));
    // one of its two epochs is observed: epoch 11 never is
    w.observe(10, 600 * USDC);
    ok(w.settle(&SLOPE));
    assert_eq!(failed(w.settle(&SLOPE)), custom(KpiError::NothingToCount));

    // nothing back before the time-out, and no claim after it
    w.wait(TIMEOUT - 1 - w.slot());
    assert_eq!(
        failed(w.refund(&SLOPE, &taker.pubkey(), 1)),
        custom(KpiError::NotRefundable)
    );
    w.wait(1);
    assert_eq!(
        failed(w.claim(&SLOPE, &taker.pubkey(), 1)),
        custom(KpiError::NotSettled)
    );
    // each side takes back exactly what it put in, whatever the value would have been
    ok(w.refund(&SLOPE, &taker.pubkey(), 1));
    assert_eq!(w.balance(&escrow), 40 * USDC);
    w.escrow_is_whole(&SLOPE);
    assert!(w.refund(&SLOPE, &taker.pubkey(), 1).is_err());
    ok(w.refund(&SLOPE, &other.pubkey(), 0));
    assert_eq!(w.balance(&escrow), 0);
    assert_eq!(w.contract_state(&SLOPE).state.open_units, 0);
    // the fees, of 0.15, 0.005 and 0.06, are all the two takers are out, and the house nothing
    assert_eq!(w.balance(&wallet), at_start.0 - 155_000);
    assert_eq!(w.balance(&other_wallet), at_start.1 - 60_000);
    assert_eq!(w.balance(&pool), at_start.2);
    assert_eq!(w.balance(&w.treasury()), 215_000);
}

#[test]
fn a_listing_names_a_kind_there_is_and_levels_a_slope_can_have() {
    let mut w = World::live();
    let (platform, other, taker) = (
        w.platform.insecure_clone(),
        w.other.insecure_clone(),
        w.taker.insecure_clone(),
    );
    // only the platform lists a slope
    assert_eq!(
        failed(w.list_contract(&other, &SLOPE, CLOSE, TIMEOUT)),
        custom(KpiError::NotPlatform)
    );
    // a kind is by levels, 0, or a slope, 1
    for kind in [2, 3, 255] {
        let named = Named { kind, ..RANGE };
        let accounts = w.listing_accounts(&platform, w.contract(&RANGE));
        let what = World::listing_as(&named, CLOSE, TIMEOUT);
        assert_eq!(
            failed(w.send(&platform, accounts, &what)),
            custom(KpiError::BadKind)
        );
    }
    // a slope has two levels, rising, in a window of no more than 32 epochs
    let bad = custom(KpiError::BadContract);
    for named in [
        Named {
            level_count: 1,
            ..SLOPE
        },
        Named {
            level_count: 0,
            ..SLOPE
        },
        Named {
            level_count: 3,
            ..SLOPE
        },
        Named {
            levels: [1_200 * USDC, 800 * USDC],
            ..SLOPE
        },
        Named {
            levels: [800 * USDC, 800 * USDC],
            ..SLOPE
        },
        Named {
            levels: [-1, 800 * USDC],
            ..SLOPE
        },
        Named { epochs: 0, ..SLOPE },
        Named {
            epochs: 33,
            ..SLOPE
        },
    ] {
        assert_eq!(
            failed(w.list_contract(&platform, &named, CLOSE, TIMEOUT)),
            bad,
            "{named:?}"
        );
    }
    assert_eq!(failed(w.list_contract(&platform, &SLOPE, 9, 9)), bad);
    // a slope is not at the address of a range of its window, nor at another number's
    for wrong in [RANGE, strike(2, 800, 1_200)] {
        let accounts = w.listing_accounts(&platform, w.contract(&wrong));
        let what = World::listing_as(&SLOPE, CLOSE, TIMEOUT);
        assert_eq!(
            failed(w.send(&platform, accounts, &what)),
            custom(KpiError::BadAccount)
        );
    }
    // a listing is 42 bytes or 44 after its first: 43 are no instruction
    let mut data = encode::data(&World::listing_as(&SLOPE, CLOSE, TIMEOUT));
    assert_eq!(data.len(), 45);
    data.pop();
    let accounts = w.listing_accounts(&platform, w.contract(&SLOPE));
    assert_eq!(
        failed(w.send_raw(&platform, accounts, data)),
        custom(KpiError::BadInstruction)
    );

    // The listing with two bytes more, of kind 0 and number 0, lists what the listing of 42
    // bytes lists, at the address it always had, and the account's five bytes that were
    // unused are still zero.
    let accounts = w.listing_accounts(&platform, w.contract(&BINARY));
    ok(w.send(
        &platform,
        accounts,
        &World::listing_as(&BINARY, CLOSE, TIMEOUT),
    ));
    assert!(w.list_contract(&platform, &BINARY, CLOSE, TIMEOUT).is_err());
    let data = w.data(&w.contract(&BINARY));
    assert_eq!(data[11..16], [0; 5]);
    let held = ContractAccount::load(&data);
    assert_eq!((held.state.kind, held.number), (Kind::Levels, 0));

    // A contract by levels may have a number too: a second binary on the same window, at
    // another level. It is a binary in every way, the fee on its payout included.
    let second_binary = Named {
        levels: [900 * USDC, 0],
        number: 7,
        ..BINARY
    };
    ok(w.list_contract(&platform, &second_binary, CLOSE, TIMEOUT));
    assert_ne!(w.contract(&second_binary), w.contract(&BINARY));
    let held = w.contract_state(&second_binary);
    assert_eq!(
        (held.state.kind, held.number, held.state.sides()),
        (Kind::Levels, 7, 2)
    );
    let (wallet, treasury) = (w.wallet(&taker.pubkey()), w.treasury());
    let before = w.balance(&wallet);
    // 50 units of YES at 0.001: the taker pays 0.05 and the fee on the payout, 0.075
    ok(w.enter(&taker, &second_binary, 50, &quote(1, 1_000, 1)));
    assert_eq!(w.balance(&wallet), before - 50_000 - 75_000);
    assert_eq!(w.balance(&treasury), 75_000);
    w.observe(10, 500 * USDC);
    w.observe(11, 400 * USDC);
    ok(w.settle(&second_binary));
    ok(w.settle(&BINARY));
    // 900 is YES at 900 and NO at 1,000
    assert_eq!(w.contract_state(&second_binary).state.outcome, 1);
    assert_eq!(w.contract_state(&BINARY).state.outcome, 0);
    ok(w.claim(&second_binary, &taker.pubkey(), 1));
    assert_eq!(w.balance(&wallet), before - 50_000 - 75_000 + 50 * USDC);
    assert_eq!(w.balance(&w.escrow(&w.contract(&second_binary))), 0);

    // an account whose kind is not one there is, is no contract: nothing reads it as one
    ok(w.list_contract(&platform, &SLOPE, CLOSE, TIMEOUT));
    let address = w.contract(&SLOPE);
    let mut account = w.svm.get_account(&address).expect("the slope");
    account.data[11] = 2;
    w.svm.set_account(address, account).unwrap();
    assert_eq!(failed(w.settle(&SLOPE)), custom(KpiError::BadAccount));
    // and a slope whose number is not the one its address was made from is not at its address
    let mut account = w.svm.get_account(&address).expect("the slope");
    (account.data[11], account.data[12]) = (1, 2);
    w.svm.set_account(address, account).unwrap();
    assert_eq!(failed(w.settle(&SLOPE)), custom(KpiError::BadAccount));
}

#[test]
fn a_window_of_32_epochs_is_counted_while_the_index_still_holds_each() {
    let mut w = World::live();
    let (platform, taker, other, house) = (
        w.platform.insecure_clone(),
        w.taker.insecure_clone(),
        w.other.insecure_clone(),
        w.house.pubkey(),
    );
    // two slopes on epochs 10 to 41, a month of them: one is counted as it goes, and the
    // other is left until the index has written over its first epochs
    let month = Named {
        epochs: 32,
        ..SLOPE
    };
    let left = Named { number: 2, ..month };
    let timeout = 9_000;
    ok(w.list_contract(&platform, &month, CLOSE, timeout));
    ok(w.list_contract(&platform, &left, CLOSE, timeout));
    assert_eq!(w.contract_state(&month).state.last_epoch(), 41);
    ok(w.enter(&taker, &month, 10, &quote(1, 400_000, 1)));
    ok(w.enter(&other, &month, 10, &quote(0, 600_000, 2)));
    ok(w.enter(&taker, &left, 10, &quote(1, 400_000, 3)));
    let (wallet, other_wallet, pool) = (
        w.wallet(&taker.pubkey()),
        w.wallet(&other.pubkey()),
        w.pool(&house),
    );
    let before = (
        w.balance(&wallet),
        w.balance(&other_wallet),
        w.balance(&pool),
    );

    // An index keeps its last sixteen final observations. The first sixteen epochs are
    // counted in one go while it holds them all.
    for epoch in 10..26 {
        w.observe(epoch, 30 * USDC);
    }
    ok(w.settle(&month));
    let held = w.contract_state(&month).state;
    assert_eq!(
        (held.counted, held.sum, held.settled),
        (16, 480 * USDC, false)
    );
    assert_eq!(failed(w.settle(&month)), custom(KpiError::NothingToCount));
    // the next ten, then the last six, which settle it on the sum of all 32
    for epoch in 26..36 {
        w.observe(epoch, 30 * USDC);
    }
    ok(w.settle(&month));
    assert_eq!(w.contract_state(&month).state.counted, 26);
    for epoch in 36..42 {
        w.observe(epoch, 30 * USDC);
    }
    ok(w.settle(&month));
    let held = w.contract_state(&month).state;
    assert!(held.settled);
    assert_eq!((held.counted, held.sum), (32, 960 * USDC));
    // 960 is four tenths of the way from 800 to 1,200
    ok(w.claim(&month, &taker.pubkey(), 1));
    ok(w.claim(&month, &other.pubkey(), 0));
    assert_eq!(w.balance(&wallet), before.0 + 4 * USDC);
    assert_eq!(w.balance(&other_wallet), before.1 + 6 * USDC);
    assert_eq!(w.balance(&pool), before.2 + 10 * USDC);
    assert_eq!(w.balance(&w.escrow(&w.contract(&month))), 0);

    // The one nobody counted in time has lost its first epochs: the index holds epochs 26 to
    // 41 only. It does not settle, and pays back at its time-out.
    assert_eq!(w.index_state().kept.of(10), None);
    assert_eq!(failed(w.settle(&left)), custom(KpiError::NothingToCount));
    assert!(w.slot() < timeout);
    w.wait(timeout - w.slot());
    let held = w.balance(&wallet);
    ok(w.refund(&left, &taker.pubkey(), 1));
    assert_eq!(w.balance(&wallet), held + 4 * USDC);
    assert_eq!(w.balance(&w.escrow(&w.contract(&left))), 0);
}
