//! The index and contract program's SBF build on a local SVM: every instruction, what each
//! refuses, and a contract from its listing to its settlement and to its refund. Build the
//! program first (`./build-sbf.sh`). Nothing here touches a cluster.

mod common;

use common::*;
use solana_instruction::AccountMeta;
use solana_keypair::Keypair;
use solana_signer::Signer;
use solana_transaction_error::TransactionError;
use whether_kpi::instruction::{Attestors, Instruction as Kpi, Quote};
use whether_kpi::KpiError;
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_collateral::PerpsError;
use whether_program_core::kpi::PAYOUT;

/// Over and under on the sum of epochs 10 and 11, at 1,000.
const BINARY: Named = Named {
    first_epoch: 10,
    epochs: 2,
    levels: [1_000 * USDC, 0],
    level_count: 1,
    kind: 0,
    number: 0,
};
/// A range on the same two epochs: below 800, from 800 to below 1,200, at or above 1,200.
const RANGE: Named = Named {
    first_epoch: 10,
    epochs: 2,
    levels: [800 * USDC, 1_200 * USDC],
    level_count: 2,
    kind: 0,
    number: 0,
};
const CLOSE: u64 = 1_000;
const TIMEOUT: u64 = 5_000;

/// A quote of 250 units of YES at 0.62, good until slot 900.
fn quote(id: u64) -> Quote {
    Quote {
        side: 1,
        units: 250,
        price: 620_000,
        last_slot: 900,
        id,
    }
}

/// The world with the binary listed.
fn listed() -> World {
    let mut w = World::live();
    let platform = w.platform.insecure_clone();
    ok(w.list_contract(&platform, &BINARY, CLOSE, TIMEOUT));
    w
}

#[test]
fn only_the_upgrade_authority_initializes_and_only_once() {
    let mut w = World::new();
    let (authority, other) = (w.authority.insecure_clone(), w.other.insecure_clone());
    assert_eq!(
        failed(w.initialize(&other, 1, 1)),
        custom(KpiError::NotUpgradeAuthority)
    );
    // the attestors are one to three keys, each once, and no more must agree than there are
    let platform = w.platform.pubkey().to_bytes();
    let good = w.attestors(3, 2);
    let twice = Attestors {
        keys: [good.keys[0], good.keys[0], good.keys[2]],
        ..good
    };
    for bad in [
        w.attestors(0, 0),
        w.attestors(2, 3),
        w.attestors(2, 0),
        Attestors { count: 4, ..good },
        twice,
    ] {
        assert_eq!(
            failed(w.initialize_with(&authority, platform, bad, FEE_BPS)),
            custom(KpiError::BadAttestors)
        );
    }
    assert_eq!(
        failed(w.initialize_with(&authority, [0; 32], good, FEE_BPS)),
        custom(KpiError::ZeroKey)
    );
    assert_eq!(
        failed(w.initialize_with(&authority, platform, good, 1_001)),
        custom(KpiError::BadFee)
    );
    ok(w.initialize(&authority, 3, 2));
    let config = w.config_state();
    assert_eq!(config.platform, platform);
    assert_eq!((config.attestor_count, config.needed), (3, 2));
    assert_eq!(
        (config.window, config.fee_bps, config.paused),
        (WINDOW, FEE_BPS, false)
    );
    assert_eq!(config.mint, w.mint.to_bytes());
    assert_eq!(w.balance(&w.treasury()), 0);
    assert!(w.initialize(&authority, 1, 1).is_err());
    assert_eq!(w.config_state(), config);
}

#[test]
fn only_the_platform_lists_admits_pauses_and_names_the_attestors() {
    let mut w = World::live();
    let (platform, other) = (w.platform.insecure_clone(), w.other.insecure_clone());
    let not_platform = custom(KpiError::NotPlatform);
    let two = w.attestors(2, 2);
    assert_eq!(failed(w.set_attestors(&other, two)), not_platform);
    assert_eq!(failed(w.set_paused(&other, true)), not_platform);
    assert_eq!(failed(w.list_index(&other, 4, None, 0)), not_platform);
    assert_eq!(
        failed(w.list_contract(&other, &BINARY, CLOSE, TIMEOUT)),
        not_platform
    );
    assert_eq!(failed(w.admit(&other, &other.pubkey(), true)), not_platform);
    assert_eq!(failed(w.withdraw_treasury(&other, 1)), not_platform);

    ok(w.set_attestors(&platform, two));
    assert_eq!(w.config_state().attesting().len(), 2);
    assert_eq!(
        failed(w.set_attestors(&platform, w.attestors(1, 2))),
        custom(KpiError::BadAttestors)
    );
    ok(w.set_paused(&platform, true));
    assert!(w.config_state().paused);

    // an index: a collar with room for a value, a count of steps, an average so far or none
    let bad = custom(KpiError::BadIndex);
    for terms in [(-1, CAP, STEPS), (CAP + 1, CAP, STEPS), (FLOOR, CAP, 0)] {
        assert_eq!(failed(w.list_index_with(&platform, 4, terms, None, 0)), bad);
    }
    ok(w.list_index(&platform, 4, Some(1_397 * USDC), 9));
    assert!(w.list_index(&platform, 4, None, 0).is_err());
    let listed = whether_kpi::state::IndexAccount::load(&w.data(&w.index(4)));
    // listed with a history: the average so far, and the index held at the cap
    assert_eq!(listed.state.average, Some(1_397 * USDC));
    assert_eq!((listed.state.index, listed.state.epoch), (CAP, 9));
    assert_eq!((listed.id, listed.card, listed.kept.count), (4, [8; 32], 0));

    // a contract: epochs, rising levels, and a close before its time-out
    let bad = custom(KpiError::BadContract);
    assert_eq!(failed(w.list_contract(&platform, &BINARY, 9, 9)), bad);
    for named in [
        Named {
            epochs: 0,
            ..BINARY
        },
        Named {
            epochs: 33,
            ..BINARY
        },
        Named {
            level_count: 0,
            ..BINARY
        },
        Named {
            level_count: 3,
            ..BINARY
        },
        Named {
            levels: [5, 5],
            ..RANGE
        },
        Named {
            levels: [-1, 0],
            ..BINARY
        },
    ] {
        assert_eq!(
            failed(w.list_contract(&platform, &named, CLOSE, TIMEOUT)),
            bad
        );
    }
    ok(w.list_contract(&platform, &BINARY, CLOSE, TIMEOUT));
    ok(w.list_contract(&platform, &RANGE, CLOSE, TIMEOUT));
    assert!(w.list_contract(&platform, &RANGE, CLOSE, TIMEOUT).is_err());
    let held = w.contract_state(&RANGE);
    assert_eq!(
        (held.index, held.state.sides(), held.state.last_epoch()),
        (INDEX, 3, 11)
    );
    assert_eq!(held.state.levels, RANGE.levels);
    assert_eq!(
        (held.state.close_slot, held.state.timeout_slot),
        (CLOSE, TIMEOUT)
    );
    assert_eq!(w.balance(&w.escrow(&w.contract(&RANGE))), 0);

    // a maker is admitted and put out again, and keeps its pool and its quoting key
    assert_eq!(
        failed(w.admit(
            &platform,
            &solana_address::Address::new_from_array([0; 32]),
            true
        )),
        custom(KpiError::ZeroKey)
    );
    ok(w.admit(&platform, &other.pubkey(), false));
    let made = w.maker_state(&other.pubkey());
    assert!(!made.admitted && made.quoter == other.pubkey().to_bytes());
    ok(w.admit(&platform, &other.pubkey(), true));
    assert!(w.maker_state(&other.pubkey()).admitted);
    let house = w.house.pubkey();
    ok(w.admit(&platform, &house, false));
    let put_out = w.maker_state(&house);
    assert!(!put_out.admitted && put_out.quoter == w.quoter.pubkey().to_bytes());
    assert_eq!(w.balance(&w.pool(&house)), 10_000 * USDC);
}

#[test]
fn an_observation_is_agreed_by_enough_attestors_replaced_in_its_window_and_then_final() {
    let mut w = World::new();
    let (authority, platform, other) = (
        w.authority.insecure_clone(),
        w.platform.insecure_clone(),
        w.other.insecure_clone(),
    );
    let [a, b, c] = [0, 1, 2].map(|at| w.attestors[at].insecure_clone());
    ok(w.initialize(&authority, 3, 2));
    ok(w.list_index(&platform, INDEX, None, 0));
    assert_eq!(w.index_state().state.index, FLOOR);

    // only an attestor posts
    assert_eq!(
        failed(w.post(&other, vote(5, 400 * USDC))),
        custom(KpiError::NotAttestor)
    );
    // one of three is kept, and the average has not moved
    ok(w.post(&a, vote(5, 400 * USDC)));
    let held = w.index_state().state;
    assert_eq!((held.average, held.agreed), (None, None));
    assert_eq!(held.votes[0], Some(vote(5, 400 * USDC)));
    // a second on another value agrees with no one, and posts again
    ok(w.post(&b, vote(5, 401 * USDC)));
    assert_eq!(w.index_state().state.average, None);
    ok(w.post(&b, vote(5, 400 * USDC)));
    let agreed_at = w.slot();
    let held = w.index_state().state;
    assert_eq!(
        (held.average, held.index, held.epoch),
        (Some(400 * USDC), 400 * USDC, 5)
    );
    assert_eq!(held.agreed.unwrap().slot, agreed_at);
    assert_eq!(held.votes, [None; 3]);

    // while it waits nothing is posted, and it is not final before its window has passed
    assert_eq!(failed(w.post(&c, vote(6, 1))), custom(KpiError::Waiting));
    w.wait(WINDOW - 1);
    assert_eq!(failed(w.finalize()), custom(KpiError::WindowOpen));
    // A replacement takes as many attestors as an agreement, each a signer and each once. It
    // steps the average again from where it stood, and the window runs again from it.
    assert_eq!(
        failed(w.replace(&[&a], vote(5, 90 * USDC))),
        custom(KpiError::NotAttestor)
    );
    assert_eq!(
        failed(w.replace(&[&a, &a], vote(5, 90 * USDC))),
        custom(KpiError::NotAttestor)
    );
    assert_eq!(
        failed(w.replace(&[&a, &other], vote(5, 90 * USDC))),
        custom(KpiError::NotAttestor)
    );
    assert_eq!(
        failed(w.replace(&[&a, &c], vote(6, 90 * USDC))),
        custom(KpiError::BadEpoch)
    );
    ok(w.replace(&[&a, &c], vote(5, 90 * USDC)));
    let held = w.index_state().state;
    // below the floor: the average is the value and the index is held at the floor
    assert_eq!(
        (held.average, held.index, held.epoch),
        (Some(90 * USDC), FLOOR, 5)
    );
    w.wait(1);
    assert_eq!(failed(w.finalize()), custom(KpiError::WindowOpen));
    w.wait(WINDOW - 1);
    assert_eq!(
        failed(w.replace(&[&a, &b], vote(5, 400 * USDC))),
        custom(KpiError::WindowClosed)
    );
    ok(w.finalize());
    let index = w.index_state();
    assert_eq!((index.state.agreed, index.kept.count), (None, 1));
    assert_eq!(index.kept.of(5), Some(90 * USDC));
    assert_eq!(failed(w.finalize()), custom(KpiError::NothingWaiting));
    assert_eq!(
        failed(w.replace(&[&a, &b], vote(5, 1))),
        custom(KpiError::NothingWaiting)
    );

    // only an epoch after the last one stepped, and a value the program can hold
    for epoch in [4, 5] {
        assert_eq!(
            failed(w.post(&a, vote(epoch, 1))),
            custom(KpiError::BadEpoch)
        );
    }
    assert_eq!(
        failed(w.post(&a, vote(6, -1))),
        custom(KpiError::BadObservation)
    );
    // epoch 6 is never agreed and is passed over: epoch 7 takes the step, above the cap
    ok(w.post(&a, vote(6, 500 * USDC)));
    ok(w.post(&b, vote(7, 4_000 * USDC)));
    ok(w.post(&c, vote(7, 4_000 * USDC)));
    let held = w.index_state().state;
    // (2 * 4000 + 6 * 90) / 8
    assert_eq!(
        (held.average, held.index, held.epoch),
        (Some(1_067_500_000), CAP, 7)
    );
}

#[test]
fn a_quote_is_taken_once_by_its_own_taker_and_locks_one_payout_a_unit() {
    let mut w = listed();
    let (taker, other, house) = (
        w.taker.insecure_clone(),
        w.other.insecure_clone(),
        w.house.pubkey(),
    );
    let contract = w.contract(&BINARY);
    let (wallet, pool, escrow, treasury) = (
        w.wallet(&taker.pubkey()),
        w.pool(&house),
        w.escrow(&contract),
        w.treasury(),
    );
    let before = (w.balance(&wallet), w.balance(&pool));

    // 100 of the quote's 250 units of YES at 0.62: the taker pays 62.00 and the house's pool
    // locks 38.00, into the escrow, and the taker pays a fee of 0.15
    let entered = ok(w.enter(&taker, &BINARY, 100, &quote(1)));
    // an entry is small: two accounts made, three transfers and the check of its quote
    println!(
        "an entry used {} compute units",
        entered.compute_units_consumed
    );
    assert!(entered.compute_units_consumed < 60_000);
    assert_eq!(w.balance(&wallet), before.0 - 62 * USDC - 150_000);
    assert_eq!(w.balance(&pool), before.1 - 38 * USDC);
    assert_eq!(w.balance(&escrow), 100 * USDC);
    assert_eq!(w.balance(&treasury), 150_000);
    let stake = w.stake_state(&BINARY, &taker.pubkey(), 1);
    assert_eq!(stake.taker, taker.pubkey().to_bytes());
    assert_eq!(
        (stake.maker, stake.contract),
        (house.to_bytes(), contract.to_bytes())
    );
    assert_eq!(
        (
            stake.state.side,
            stake.state.units,
            stake.state.taker_paid,
            stake.state.maker_locked
        ),
        (1, 100, 62 * USDC, 38 * USDC)
    );
    let used = w.used_state(1);
    assert_eq!((used.quote_id, used.last_slot), (1, 900));
    assert_eq!(used.payer, taker.pubkey().to_bytes());
    w.escrow_is_whole(&BINARY);

    // a quote is taken once, even for what was left of it
    assert_eq!(
        failed(w.enter(&taker, &BINARY, 100, &quote(1))),
        second(KpiError::QuoteUsed)
    );
    // another quote on the same side adds to the same stake, and NO has a stake of its own
    ok(w.enter(
        &taker,
        &BINARY,
        50,
        &Quote {
            price: 700_000,
            ..quote(2)
        },
    ));
    ok(w.enter(
        &taker,
        &BINARY,
        40,
        &Quote {
            side: 0,
            price: 300_000,
            ..quote(3)
        },
    ));
    let stake = w.stake_state(&BINARY, &taker.pubkey(), 1);
    assert_eq!(
        (
            stake.state.units,
            stake.state.taker_paid,
            stake.state.maker_locked
        ),
        (150, 97 * USDC, 53 * USDC)
    );
    assert_eq!(w.stake_state(&BINARY, &taker.pubkey(), 0).state.units, 40);
    assert_eq!(w.contract_state(&BINARY).state.open_units, 190);
    w.escrow_is_whole(&BINARY);
    let settled = (w.balance(&wallet), w.balance(&pool), w.balance(&escrow));

    // no more than the quote names, a size and a price an entry may have, a side there is
    assert_eq!(
        failed(w.enter(&taker, &BINARY, 251, &quote(4))),
        second(KpiError::BeyondQuote)
    );
    assert_eq!(
        failed(w.enter(&taker, &BINARY, 0, &quote(4))),
        second(KpiError::BadSize)
    );
    for price in [0, 1_000_000] {
        assert_eq!(
            failed(w.enter(&taker, &BINARY, 1, &Quote { price, ..quote(4) })),
            second(KpiError::BadPrice)
        );
    }
    assert_eq!(
        failed(w.enter(
            &taker,
            &BINARY,
            1,
            &Quote {
                side: 2,
                ..quote(4)
            }
        )),
        second(KpiError::BadSide)
    );
    // a pool that does not hold what the quote would lock
    let far = Quote {
        units: 100_000,
        price: 1,
        ..quote(4)
    };
    assert_eq!(
        failed(w.enter(&taker, &BINARY, 100_000, &far)),
        second(KpiError::PoolShort)
    );
    // a refused entry leaves no record that its quote was taken, and moves nothing
    assert!(!w.exists(&w.used(&house, 4)));
    assert_eq!(
        (w.balance(&wallet), w.balance(&pool), w.balance(&escrow)),
        settled
    );

    // the house cannot take its own quote, and another maker's account is not the house's
    let own = w.house.insecure_clone();
    assert_eq!(
        failed(w.enter(&own, &BINARY, 1, &quote(5))),
        second(KpiError::OwnQuote)
    );
    // a quote is good until its last slot, and entries stop at the contract's close
    w.wait(900 - w.slot());
    ok(w.enter(&other, &BINARY, 1, &quote(6)));
    w.wait(1);
    assert_eq!(
        failed(w.enter(&other, &BINARY, 1, &quote(7))),
        second(KpiError::QuoteExpired)
    );
    w.wait(CLOSE - w.slot());
    assert_eq!(
        failed(w.enter(
            &other,
            &BINARY,
            1,
            &Quote {
                last_slot: 2_000,
                ..quote(8)
            }
        )),
        second(KpiError::Closed)
    );
    w.escrow_is_whole(&BINARY);
}

#[test]
fn an_entry_needs_the_quoting_keys_signature_on_exactly_its_quote() {
    let mut w = listed();
    let (taker, other, platform) = (
        w.taker.insecure_clone(),
        w.other.insecure_clone(),
        w.platform.insecure_clone(),
    );
    ok(w.list_contract(&platform, &RANGE, CLOSE, TIMEOUT));
    let (contract, range) = (w.contract(&BINARY), w.contract(&RANGE));
    let bad = second(KpiError::BadQuote);
    let asked = quote(1);
    let message = w.quote_bytes(&asked, &taker.pubkey(), &contract);
    let entry = w.enter_ix(&taker.pubkey(), &contract, 100, &asked);

    // no check of a signature before the entry: alone, and after an instruction of another kind
    assert_eq!(
        failed(w.send_all(&[&taker], std::slice::from_ref(&entry))),
        custom(KpiError::BadQuote)
    );
    let pause = w.ix(
        vec![World::signs(&platform), World::rw(w.config())],
        &Kpi::SetPaused { paused: false },
    );
    assert_eq!(
        failed(w.send_all(&[&taker, &platform], &[pause, entry.clone()])),
        bad
    );
    // the check is the instruction before the entry, not one further back
    let check = World::signed(&w.quoter, &message);
    let pause = w.ix(
        vec![World::signs(&platform), World::rw(w.config())],
        &Kpi::SetPaused { paused: false },
    );
    assert_eq!(
        failed(w.send_all(&[&taker, &platform], &[check.clone(), pause, entry.clone()])),
        TransactionError::InstructionError(
            2,
            solana_instruction::error::InstructionError::Custom(KpiError::BadQuote as u32)
        )
    );

    // signed by a key that is not the maker's quoting key: the house's own key, or anyone's
    for signer in [w.house.insecure_clone(), Keypair::new()] {
        let check = World::signed(&signer, &message);
        assert_eq!(failed(w.send_all(&[&taker], &[check, entry.clone()])), bad);
    }
    // a signature that is not the key's fails the whole transaction, at the check itself
    let mut forged = check.clone();
    forged.data[50] ^= 1;
    assert!(matches!(
        failed(w.send_all(&[&taker], &[forged, entry.clone()])),
        TransactionError::InstructionError(0, _)
    ));

    // the quote is for one taker, one contract and its own numbers: any other is not this quote
    let for_other = w.enter_ix(&other.pubkey(), &contract, 100, &asked);
    assert_eq!(
        failed(w.send_all(&[&other], &[check.clone(), for_other])),
        bad
    );
    let on_range = w.enter_ix(&taker.pubkey(), &range, 100, &asked);
    assert_eq!(
        failed(w.send_all(&[&taker], &[check.clone(), on_range])),
        bad
    );
    for changed in [
        Quote { side: 0, ..asked },
        Quote {
            units: 251,
            ..asked
        },
        Quote {
            price: 610_000,
            ..asked
        },
        Quote {
            last_slot: 901,
            ..asked
        },
        Quote { id: 2, ..asked },
    ] {
        let entry = w.enter_ix(&taker.pubkey(), &contract, 100, &changed);
        assert_eq!(failed(w.send_all(&[&taker], &[check.clone(), entry])), bad);
    }

    // A check that is not of one signature with its parts at their usual places is not taken,
    // though the Ed25519 program accepts it: here the same signature checked twice in one
    // instruction, so the key, the signature and the message each sit fourteen bytes further on.
    let mut twice = vec![2u8, 0];
    let offsets: Vec<u8> = [
        62u16,
        u16::MAX,
        30,
        u16::MAX,
        126,
        message.len() as u16,
        u16::MAX,
    ]
    .iter()
    .flat_map(|word| word.to_le_bytes())
    .collect();
    twice.extend(&offsets);
    twice.extend(&offsets);
    twice.extend(&check.data[16..]);
    let twice = solana_instruction::Instruction {
        data: twice,
        ..check.clone()
    };
    assert_eq!(failed(w.send_all(&[&taker], &[twice, entry.clone()])), bad);
    // and a message with one byte more than the quote
    let mut longer = message.clone();
    longer.push(0);
    let check_longer = World::signed(&w.quoter, &longer);
    assert_eq!(
        failed(w.send_all(&[&taker], &[check_longer, entry.clone()])),
        bad
    );

    // nothing was taken by any of it
    assert_eq!(w.contract_state(&BINARY).state.open_units, 0);
    assert!(!w.exists(&w.used(&w.house.pubkey(), 1)));
    // the same entry with its own check is taken
    ok(w.send_all(&[&taker], &[check, entry]));
    assert_eq!(w.contract_state(&BINARY).state.open_units, 100);

    // a pause stops entries, and a maker put out is not quoted against
    ok(w.set_paused(&platform, true));
    assert_eq!(
        failed(w.enter(&taker, &BINARY, 1, &quote(3))),
        second(KpiError::Paused)
    );
    ok(w.set_paused(&platform, false));
    let house = w.house.pubkey();
    ok(w.admit(&platform, &house, false));
    assert_eq!(
        failed(w.enter(&taker, &BINARY, 1, &quote(3))),
        second(KpiError::NotAdmitted)
    );
    // a new quoting key: the old key's quotes are no quotes any more
    ok(w.admit(&platform, &house, true));
    let (own, next) = (w.house.insecure_clone(), Keypair::new());
    // only the maker names its quoting key
    let accounts = vec![World::signs(&other), World::rw(w.maker(&house))];
    let named = Kpi::SetQuoter {
        quoter: next.pubkey().to_bytes(),
    };
    assert_eq!(
        failed(w.send(&other, accounts, &named)),
        custom(KpiError::NotMaker)
    );
    assert_eq!(
        failed(w.set_quoter(&own, &solana_address::Address::new_from_array([0; 32]))),
        custom(KpiError::ZeroKey)
    );
    ok(w.set_quoter(&own, &next.pubkey()));
    assert_eq!(failed(w.enter(&taker, &BINARY, 1, &quote(3))), bad);
    let message = w.quote_bytes(&quote(3), &taker.pubkey(), &contract);
    let entry = w.enter_ix(&taker.pubkey(), &contract, 1, &quote(3));
    ok(w.send_all(&[&taker], &[World::signed(&next, &message), entry]));
}

#[test]
fn a_contract_settles_on_its_final_observations_and_pays_the_side_that_was_right() {
    let mut w = listed();
    let (taker, other, house) = (
        w.taker.insecure_clone(),
        w.other.insecure_clone(),
        w.house.pubkey(),
    );
    let contract = w.contract(&BINARY);
    let (wallet, other_wallet, pool, escrow) = (
        w.wallet(&taker.pubkey()),
        w.wallet(&other.pubkey()),
        w.pool(&house),
        w.escrow(&contract),
    );
    // the taker is long YES for 150 units, and the other is long NO for 40
    ok(w.enter(&taker, &BINARY, 100, &quote(1)));
    ok(w.enter(
        &taker,
        &BINARY,
        50,
        &Quote {
            price: 700_000,
            ..quote(2)
        },
    ));
    ok(w.enter(
        &other,
        &BINARY,
        40,
        &Quote {
            side: 0,
            price: 300_000,
            ..quote(3)
        },
    ));
    assert_eq!(w.balance(&escrow), 190 * USDC);
    let before = (
        w.balance(&wallet),
        w.balance(&other_wallet),
        w.balance(&pool),
    );

    // nothing is paid before the contract settles, and nothing is counted before it is final
    assert_eq!(
        failed(w.claim(&BINARY, &taker.pubkey(), 1)),
        custom(KpiError::NotSettled)
    );
    assert_eq!(failed(w.settle(&BINARY)), custom(KpiError::NothingToCount));
    // an epoch before the window is not the contract's, and an agreed value is not final yet
    w.observe(9, 500 * USDC);
    assert_eq!(failed(w.settle(&BINARY)), custom(KpiError::NothingToCount));
    let attestor = w.attestors[0].insecure_clone();
    ok(w.post(&attestor, vote(10, 600 * USDC)));
    assert_eq!(failed(w.settle(&BINARY)), custom(KpiError::NothingToCount));
    w.wait(WINDOW);
    ok(w.finalize());
    // the first epoch is counted, and the contract waits for its second
    ok(w.settle(&BINARY));
    let held = w.contract_state(&BINARY).state;
    assert_eq!(
        (held.counted, held.sum, held.settled),
        (1, 600 * USDC, false)
    );
    assert_eq!(failed(w.settle(&BINARY)), custom(KpiError::NothingToCount));
    assert_eq!(
        failed(w.claim(&BINARY, &taker.pubkey(), 1)),
        custom(KpiError::NotSettled)
    );
    // the second brings the sum to the level exactly, which is YES
    w.observe(11, 400 * USDC);
    ok(w.settle(&BINARY));
    let held = w.contract_state(&BINARY).state;
    assert_eq!((held.counted, held.sum), (2, 1_000 * USDC));
    assert!(held.settled && held.outcome == 1);
    assert_eq!(failed(w.settle(&BINARY)), custom(KpiError::Closed));
    // a settled contract pays nothing back
    assert_eq!(
        failed(w.refund(&BINARY, &taker.pubkey(), 1)),
        custom(KpiError::NotRefundable)
    );

    // Anyone claims a stake. YES was right: the taker is paid one payout a unit, to their own
    // tokens, and their stake is closed with its rent back to them.
    let (stake, lamports) = (
        w.stake(&contract, &taker.pubkey(), &house, 1),
        w.lamports(&taker.pubkey()),
    );
    let rent = w.lamports(&stake);
    // the money goes to the taker's own tokens and to no one else's
    let mut accounts = vec![
        World::ro(w.config()),
        World::rw(contract),
        World::rw(escrow),
        World::rw(stake),
        World::rw(taker.pubkey()),
        World::rw(other_wallet),
        World::ro(w.maker(&house)),
        World::rw(pool),
        World::ro(TOKEN_PROGRAM_ID),
    ];
    assert_eq!(
        failed(w.send(&other, accounts.clone(), &Kpi::Claim)),
        TransactionError::InstructionError(
            0,
            solana_instruction::error::InstructionError::Custom(PerpsError::BadTokenAccount as u32)
        )
    );
    // and the stake's rent to whoever paid it and to no one else
    accounts[5] = World::rw(wallet);
    accounts[4] = World::rw(other.pubkey());
    assert_eq!(
        failed(w.send(&other, accounts, &Kpi::Claim)),
        custom(KpiError::BadAccount)
    );
    ok(w.claim(&BINARY, &taker.pubkey(), 1));
    assert_eq!(w.balance(&wallet), before.0 + 150 * USDC);
    assert_eq!(w.balance(&pool), before.2);
    assert!(!w.exists(&stake));
    assert_eq!(w.lamports(&taker.pubkey()), lamports + rent);
    w.escrow_is_whole(&BINARY);
    // a stake is claimed once
    assert!(w.claim(&BINARY, &taker.pubkey(), 1).is_err());
    // NO was wrong: the whole of that stake's escrow goes to the house's pool
    ok(w.claim(&BINARY, &other.pubkey(), 0));
    assert_eq!(w.balance(&other_wallet), before.1);
    assert_eq!(w.balance(&pool), before.2 + 40 * USDC);
    assert_eq!(w.balance(&escrow), 0);
    assert_eq!(w.contract_state(&BINARY).state.open_units, 0);
    // every unit of money is somewhere: the house paid 53 to the taker's 150 and took the
    // other's 12
    let at_start = 10_000 * USDC;
    assert_eq!(w.balance(&pool), at_start - 53 * USDC + 12 * USDC);
}

#[test]
fn a_range_pays_the_one_side_its_value_falls_in() {
    let mut w = World::live();
    let (platform, taker, house) = (
        w.platform.insecure_clone(),
        w.taker.insecure_clone(),
        w.house.pubkey(),
    );
    ok(w.list_contract(&platform, &RANGE, CLOSE, TIMEOUT));
    let (wallet, pool) = (w.wallet(&taker.pubkey()), w.pool(&house));
    for side in 0..3u8 {
        let asked = Quote {
            side,
            price: 400_000,
            ..quote(u64::from(side))
        };
        ok(w.enter(&taker, &RANGE, 10, &asked));
    }
    assert_eq!(
        failed(w.enter(
            &taker,
            &RANGE,
            10,
            &Quote {
                side: 3,
                ..quote(9)
            }
        )),
        second(KpiError::BadSide)
    );
    let before = (w.balance(&wallet), w.balance(&pool));
    // 500 and 300 make 800: at the first level exactly, so the middle side
    w.observe(10, 500 * USDC);
    w.observe(11, 300 * USDC);
    ok(w.settle(&RANGE));
    assert_eq!(w.contract_state(&RANGE).state.outcome, 1);
    for side in 0..3u8 {
        ok(w.claim(&RANGE, &taker.pubkey(), side));
    }
    assert_eq!(w.balance(&wallet), before.0 + 10 * USDC);
    assert_eq!(w.balance(&pool), before.1 + 20 * USDC);
    assert_eq!(w.balance(&w.escrow(&w.contract(&RANGE))), 0);
}

#[test]
fn a_contract_that_has_not_settled_when_its_time_runs_out_pays_each_side_back() {
    let mut w = listed();
    let (taker, house) = (w.taker.insecure_clone(), w.house.pubkey());
    let contract = w.contract(&BINARY);
    let (wallet, pool, escrow) = (
        w.wallet(&taker.pubkey()),
        w.pool(&house),
        w.escrow(&contract),
    );
    let at_start = (w.balance(&wallet), w.balance(&pool));
    ok(w.enter(&taker, &BINARY, 100, &quote(1)));
    ok(w.enter(
        &taker,
        &BINARY,
        40,
        &Quote {
            side: 0,
            price: 300_000,
            ..quote(2)
        },
    ));
    // one of its two epochs is observed: epoch 11 never is
    w.observe(10, 600 * USDC);
    ok(w.settle(&BINARY));
    w.observe(12, 700 * USDC);
    assert_eq!(failed(w.settle(&BINARY)), custom(KpiError::NothingToCount));

    // nothing back before the time-out, and nothing counted after it
    w.wait(TIMEOUT - 1 - w.slot());
    assert_eq!(
        failed(w.refund(&BINARY, &taker.pubkey(), 1)),
        custom(KpiError::NotRefundable)
    );
    w.wait(1);
    assert_eq!(
        failed(w.claim(&BINARY, &taker.pubkey(), 1)),
        custom(KpiError::NotSettled)
    );
    // anyone sends a refund: each side takes back exactly what it put in
    ok(w.refund(&BINARY, &taker.pubkey(), 1));
    assert_eq!(w.balance(&escrow), 40 * USDC);
    w.escrow_is_whole(&BINARY);
    assert!(w.refund(&BINARY, &taker.pubkey(), 1).is_err());
    ok(w.refund(&BINARY, &taker.pubkey(), 0));
    assert_eq!(w.balance(&escrow), 0);
    // the fee on the two entries, of 0.15 and 0.06, is all the taker is out, and the house
    // nothing
    assert_eq!(w.balance(&wallet), at_start.0 - 210_000);
    assert_eq!(w.balance(&pool), at_start.1);
    assert_eq!(w.balance(&w.treasury()), 210_000);
    assert_eq!(w.contract_state(&BINARY).state.open_units, 0);
    // the missing epoch can be observed no more, and nothing settles
    let attestor = w.attestors[0].insecure_clone();
    assert_eq!(
        failed(w.post(&attestor, vote(11, 400 * USDC))),
        custom(KpiError::BadEpoch)
    );
    assert_eq!(failed(w.settle(&BINARY)), custom(KpiError::NothingToCount));
}

#[test]
fn a_pool_is_funded_by_anyone_and_taken_from_only_by_its_maker() {
    let mut w = listed();
    let (house, other, taker, platform) = (
        w.house.insecure_clone(),
        w.other.insecure_clone(),
        w.taker.insecure_clone(),
        w.platform.insecure_clone(),
    );
    let key = house.pubkey();
    let pool = w.pool(&key);
    ok(w.fund_pool(&other, &key, 5 * USDC));
    assert_eq!(w.balance(&pool), 10_005 * USDC);
    assert_eq!(
        failed(w.fund_pool(&other, &key, 0)),
        custom(KpiError::BadAmount)
    );
    assert_eq!(
        failed(w.withdraw_pool(&other, &key, USDC)),
        custom(KpiError::NotMaker)
    );
    for amount in [0, -1, 10_005 * USDC + 1] {
        assert_eq!(
            failed(w.withdraw_pool(&house, &key, amount)),
            custom(KpiError::BadAmount)
        );
    }
    // what a quote locked has left the pool: the maker takes out all that is in it, and no
    // more than that
    ok(w.enter(&taker, &BINARY, 100, &quote(1)));
    assert_eq!(w.balance(&pool), 10_005 * USDC - 38 * USDC);
    let wallet = w.wallet(&key);
    let held = w.balance(&wallet);
    ok(w.withdraw_pool(&house, &key, 9_967 * USDC));
    assert_eq!(
        (w.balance(&pool), w.balance(&wallet)),
        (0, held + 9_967 * USDC)
    );
    assert_eq!(w.balance(&w.escrow(&w.contract(&BINARY))), 100 * USDC);

    // the fees are the platform's to take, and no more than there are
    assert_eq!(w.balance(&w.treasury()), 150_000);
    assert_eq!(
        failed(w.withdraw_treasury(&platform, 150_001)),
        custom(KpiError::BadAmount)
    );
    let wallet = w.wallet(&platform.pubkey());
    let held = w.balance(&wallet);
    ok(w.withdraw_treasury(&platform, 150_000));
    assert_eq!(
        (w.balance(&w.treasury()), w.balance(&wallet)),
        (0, held + 150_000)
    );
}

#[test]
fn the_record_of_a_quote_is_closed_once_its_last_slot_has_passed() {
    let mut w = listed();
    let (taker, other) = (w.taker.insecure_clone(), w.other.insecure_clone());
    ok(w.enter(&taker, &BINARY, 100, &quote(1)));
    let used = w.used(&w.house.pubkey(), 1);
    let rent = w.lamports(&used);
    // while the quote could still be taken, the record that it was stays
    w.wait(900 - w.slot());
    assert_eq!(
        failed(w.close_used(1, &taker.pubkey())),
        custom(KpiError::NotDue)
    );
    w.wait(1);
    // its rent goes back to whoever paid it, and to no one else
    assert_eq!(
        failed(w.close_used(1, &other.pubkey())),
        custom(KpiError::BadAccount)
    );
    let held = w.lamports(&taker.pubkey());
    ok(w.close_used(1, &taker.pubkey()));
    assert!(!w.exists(&used));
    assert_eq!(w.lamports(&taker.pubkey()), held + rent);
    // and the quote is past its last slot, so it is not taken again
    assert_eq!(
        failed(w.enter(&taker, &BINARY, 100, &quote(1))),
        second(KpiError::QuoteExpired)
    );
}

#[test]
fn an_account_that_is_not_the_one_named_is_refused() {
    let mut w = listed();
    let (platform, other, taker) = (
        w.platform.insecure_clone(),
        w.other.insecure_clone(),
        w.taker.insecure_clone(),
    );
    ok(w.list_contract(&platform, &RANGE, CLOSE, TIMEOUT));
    let bad = custom(KpiError::BadAccount);
    let (binary, range) = (w.contract(&BINARY), w.contract(&RANGE));
    // a contract where an index should be, an index where a contract should be
    let accounts = vec![World::ro(binary), World::rw(range)];
    assert_eq!(failed(w.send(&other, accounts, &Kpi::Settle)), bad);
    let accounts = vec![World::ro(w.index(INDEX)), World::rw(w.index(INDEX))];
    assert_eq!(failed(w.send(&other, accounts, &Kpi::Settle)), bad);
    // an entry into another contract's escrow
    let asked = quote(1);
    let message = w.quote_bytes(&asked, &taker.pubkey(), &binary);
    let mut entry = w.enter_ix(&taker.pubkey(), &binary, 100, &asked);
    entry.accounts[4] = AccountMeta::new(w.escrow(&range), false);
    let check = World::signed(&w.quoter, &message);
    assert_eq!(
        failed(w.send_all(&[&taker], &[check.clone(), entry])),
        second(KpiError::BadAccount)
    );
    // a stake at an address that is not this taker's, and a record of another quote
    let mut entry = w.enter_ix(&taker.pubkey(), &binary, 100, &asked);
    entry.accounts[7] = AccountMeta::new(
        w.stake(&binary, &other.pubkey(), &w.house.pubkey(), 1),
        false,
    );
    assert_eq!(
        failed(w.send_all(&[&taker], &[check.clone(), entry])),
        second(KpiError::BadAccount)
    );
    let mut entry = w.enter_ix(&taker.pubkey(), &binary, 100, &asked);
    entry.accounts[8] = AccountMeta::new(w.used(&w.house.pubkey(), 2), false);
    assert_eq!(
        failed(w.send_all(&[&taker], &[check.clone(), entry])),
        second(KpiError::BadAccount)
    );
    // something that is not the instructions sysvar
    let mut entry = w.enter_ix(&taker.pubkey(), &binary, 100, &asked);
    entry.accounts[11] = AccountMeta::new_readonly(w.config(), false);
    assert_eq!(
        failed(w.send_all(&[&taker], &[check, entry])),
        second(KpiError::BadQuote)
    );
}

#[test]
fn data_that_is_not_an_instruction_is_refused() {
    let mut w = World::live();
    let other = w.other.insecure_clone();
    let bad = custom(KpiError::BadInstruction);
    for data in [
        vec![],
        vec![18u8],
        vec![255u8],
        vec![2u8, 2],
        vec![6u8, 0],
        vec![12u8; 5],
    ] {
        let accounts = vec![World::signs(&other)];
        assert_eq!(
            failed(w.send_raw(&other, accounts, data.clone())),
            bad,
            "{data:?}"
        );
    }
    let _ = PAYOUT;
}

#[test]
fn a_relayer_pays_the_rent_of_a_takers_accounts_and_is_given_it_back() {
    let mut w = listed();
    let (taker, relayer, house) = (
        w.taker.insecure_clone(),
        w.other.insecure_clone(),
        w.house.pubkey(),
    );
    let contract = w.contract(&BINARY);
    let asked = quote(1);
    let message = w.quote_bytes(&asked, &taker.pubkey(), &contract);
    let check = World::signed(&w.quoter, &message);
    let entry = w.enter_paid_by(&taker.pubkey(), &relayer.pubkey(), &contract, 100, &asked);
    // the payer signs too: no one's lamports are spent for them
    let mut unsigned = entry.clone();
    unsigned.accounts[1] = AccountMeta::new(relayer.pubkey(), false);
    assert!(w.send_all(&[&taker], &[check.clone(), unsigned]).is_err());
    assert_eq!(w.contract_state(&BINARY).state.open_units, 0);

    // The relayer pays the transaction and the rent, and the taker pays only the money. (The
    // attempt above cost the taker its fee: it is counted from here.)
    let (wallet, lamports) = (w.wallet(&taker.pubkey()), w.lamports(&taker.pubkey()));
    let held = w.balance(&wallet);
    ok(w.send_all(&[&relayer, &taker], &[check, entry]));
    assert_eq!(w.lamports(&taker.pubkey()), lamports);
    assert_eq!(w.balance(&wallet), held - 62 * USDC - 150_000);
    let stake = w.stake_state(&BINARY, &taker.pubkey(), 1);
    assert_eq!(stake.taker, taker.pubkey().to_bytes());
    assert_eq!(stake.payer, relayer.pubkey().to_bytes());
    assert_eq!(w.used_state(1).payer, relayer.pubkey().to_bytes());

    // settled YES: the taker is paid, and the stake's rent goes back to the relayer
    w.observe(10, 600 * USDC);
    w.observe(11, 400 * USDC);
    ok(w.settle(&BINARY));
    let stake_address = w.stake(&contract, &taker.pubkey(), &house, 1);
    let rent = w.lamports(&stake_address);
    // not to the taker, who did not pay it
    let mut accounts = vec![
        World::ro(w.config()),
        World::rw(contract),
        World::rw(w.escrow(&contract)),
        World::rw(stake_address),
        World::rw(taker.pubkey()),
        World::rw(wallet),
        World::ro(w.maker(&house)),
        World::rw(w.pool(&house)),
        World::ro(TOKEN_PROGRAM_ID),
    ];
    assert_eq!(
        failed(w.send(&taker, accounts.clone(), &Kpi::Claim)),
        custom(KpiError::BadAccount)
    );
    accounts[4] = World::rw(relayer.pubkey());
    let before = w.lamports(&relayer.pubkey());
    ok(w.send(&taker, accounts, &Kpi::Claim));
    assert_eq!(w.lamports(&relayer.pubkey()), before + rent);
    assert_eq!(w.balance(&wallet), held - 62 * USDC - 150_000 + 100 * USDC);
    // and the record of the quote, once its last slot has passed: anyone sends it, here the
    // taker, and the rent goes to the relayer and to no one else
    w.wait(900);
    let record = w.used(&house, 1);
    let (before, used) = (w.lamports(&relayer.pubkey()), w.lamports(&record));
    let to_taker = vec![World::rw(record), World::rw(taker.pubkey())];
    assert_eq!(
        failed(w.send(&taker, to_taker, &Kpi::CloseUsed)),
        custom(KpiError::BadAccount)
    );
    let to_relayer = vec![World::rw(record), World::rw(relayer.pubkey())];
    ok(w.send(&taker, to_relayer, &Kpi::CloseUsed));
    assert_eq!(w.lamports(&relayer.pubkey()), before + used);
    assert!(!w.exists(&record));
}
