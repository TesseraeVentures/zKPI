//! The rules of an index and of its contracts (`whether_program_core::kpi`), against the
//! cases `python -m zkpi cases` writes from `zkpi/index.py` and those `python -m zkpi.slope`
//! writes from `zkpi/slope.py`, and then rule by rule.

use serde::Deserialize;
use whether_program_core::kpi::{
    enter, enter_as, hold, level, outcome, passed, slope, step, Contract, Entry, Error, Final,
    Index, Kept, Kind, Paid, Posted, Split, Stake, Vote, KEPT, MAX_EPOCHS, MAX_FEE_BPS, MAX_STEPS,
    MAX_UNITS, MAX_VALUE, PAYOUT, PRICE_ONE, SLOPE_FEE_PART,
};

#[derive(Deserialize)]
struct Expect {
    average: String,
    index: String,
}

#[derive(Deserialize)]
struct Average {
    alpha: [u16; 2],
    floor: String,
    cap: String,
    observations: Vec<Option<String>>,
    expect: Vec<Expect>,
}

#[derive(Deserialize)]
struct Binary {
    observations: Vec<String>,
    level: String,
    value: String,
    outcome: String,
}

#[derive(Deserialize)]
struct Level {
    observations: Vec<String>,
    epochs: usize,
    level: String,
}

#[derive(Deserialize)]
struct Cases {
    averages: Vec<Average>,
    binaries: Vec<Binary>,
    levels: Vec<Level>,
}

fn cases() -> Cases {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/zkpi/index_cases.json"
    ))
    .unwrap()
}

fn whole(text: &str) -> i64 {
    text.parse().unwrap()
}

fn vote(epoch: u64, value: i64) -> Vote {
    Vote {
        epoch,
        value,
        inputs: [epoch as u8; 32],
    }
}

/// An index with a collar from 100 to 900 over seven steps, and one attestor.
fn index() -> Index {
    Index::new(100, 900, 7, None, 0).unwrap()
}

#[test]
fn every_average_and_index_is_the_python_one() {
    let cases = cases();
    assert_eq!(cases.averages.len(), 44);
    let (mut stepped, mut missed, mut held) = (0, 0, 0);
    for (number, case) in cases.averages.iter().enumerate() {
        // alpha is 2 over one more than the steps
        assert_eq!(case.alpha[0], 2);
        let steps = case.alpha[1] - 1;
        let (floor, cap) = (whole(&case.floor), whole(&case.cap));
        // through the rule alone, and through an index one attestor posts to
        let mut average = None;
        let mut index = Index::new(floor, cap, steps, None, 0).unwrap();
        for (at, (seen, expect)) in case.observations.iter().zip(&case.expect).enumerate() {
            let epoch = 500 + at as u64;
            if let Some(seen) = seen {
                let seen = whole(seen);
                average = Some(step(average, seen, steps).unwrap());
                assert_eq!(index.post(0, vote(epoch, seen), 1, 9), Ok(Posted::Agreed));
                assert_eq!(index.finalize(9, 0).unwrap().value, seen);
                stepped += 1;
            } else {
                missed += 1; // an epoch with no observation takes no step
            }
            let label = format!("case {number}, observation {at}");
            assert_eq!(average, Some(whole(&expect.average)), "{label}");
            assert_eq!(index.average, average, "{label}");
            assert_eq!(index.index, whole(&expect.index), "{label}");
            assert_eq!(hold(floor, cap, average.unwrap()), index.index, "{label}");
            held += usize::from(index.index != average.unwrap());
        }
    }
    assert!(stepped > 400 && missed > 30 && held > 100);
}

#[test]
fn every_binary_and_level_is_the_python_one() {
    let cases = cases();
    assert_eq!((cases.binaries.len(), cases.levels.len()), (30, 20));
    let (mut yes, mut no) = (0, 0);
    for case in &cases.binaries {
        let at_level = whole(&case.level);
        let mut contract = Contract::new(40, 7, &[at_level], 1_000, 2_000).unwrap();
        for (at, seen) in case.observations.iter().enumerate() {
            assert!(!contract.settled);
            let made = Final {
                epoch: 40 + at as u64,
                value: whole(seen),
            };
            contract.count(made, 1_500).unwrap();
        }
        assert!(contract.settled);
        assert_eq!(contract.sum, whole(&case.value));
        assert_eq!(outcome(contract.sum, &[at_level]), contract.outcome);
        // 1 is YES: the value is at or above the level
        assert_eq!(contract.outcome == 1, case.outcome == "yes");
        yes += usize::from(contract.outcome == 1);
        no += usize::from(contract.outcome == 0);
    }
    assert!(yes > 5 && no > 5);
    for case in &cases.levels {
        let seen: Vec<i64> = case.observations.iter().map(|text| whole(text)).collect();
        assert_eq!(level(&seen, case.epochs), Ok(whole(&case.level)));
    }
}

#[test]
fn a_level_is_the_median_of_the_sums_of_epochs_in_a_row() {
    // five observations, sums of two: 3, 5, 7, 9, whose middle two average 6
    assert_eq!(level(&[1, 2, 3, 4, 5], 2), Ok(6));
    // sums of three: 6, 9, 12
    assert_eq!(level(&[1, 2, 3, 4, 5], 3), Ok(9));
    // not in order, and an even count whose middle two do not divide: rounded down
    assert_eq!(level(&[9, 0, 4, 1], 1), Ok(2));
    assert_eq!(level(&[7], 1), Ok(7));
    assert_eq!(level(&[MAX_VALUE; 64], 16), Err(Error::Overflow));
    for (seen, epochs) in [
        (&[][..], 1),
        (&[1, 2][..], 0),
        (&[1, 2][..], 3),
        (&[1, -1][..], 1),
        (&[1, MAX_VALUE + 1][..], 1),
        (&[0; 65][..], 7),
    ] {
        assert_eq!(level(seen, epochs), Err(Error::BadContract));
    }
}

#[test]
fn the_average_steps_once_an_observation_and_the_index_stays_in_its_collar() {
    assert_eq!(step(None, 640, 7), Ok(640));
    // (2 * 800 + 6 * 640) / 8
    assert_eq!(step(Some(640), 800, 7), Ok(680));
    // one step is the observation itself, and the average is rounded down
    assert_eq!(step(Some(640), 800, 1), Ok(800));
    assert_eq!(step(Some(0), 1, 7), Ok(0));
    assert_eq!(step(Some(MAX_VALUE), MAX_VALUE, MAX_STEPS), Ok(MAX_VALUE));
    assert_eq!(step(Some(1), -1, 7), Err(Error::BadObservation));
    assert_eq!(step(Some(1), MAX_VALUE + 1, 7), Err(Error::BadObservation));
    assert_eq!(step(Some(1), 1, 0), Err(Error::BadIndex));
    assert_eq!(step(Some(1), 1, MAX_STEPS + 1), Err(Error::BadIndex));
    assert_eq!(step(Some(-1), 1, 7), Err(Error::Overflow));

    for (floor, cap, steps) in [(-1, 5, 7), (6, 5, 7), (0, MAX_VALUE + 1, 7), (0, 5, 0)] {
        assert_eq!(Index::new(floor, cap, steps, None, 0), Err(Error::BadIndex));
    }
    assert_eq!(Index::new(0, 5, 7, Some(-1), 3), Err(Error::BadObservation));
    // listed with nothing yet, the index stands at its floor
    let mut index = index();
    assert_eq!((index.average, index.index), (None, 100));
    // below the floor, inside the collar, above the cap
    for (epoch, seen, average, held) in [
        (5, 40, 40, 100),
        (6, 2_000, 530, 530),
        (9, 4_000, 1_397, 900),
    ] {
        assert_eq!(index.post(0, vote(epoch, seen), 1, 50), Ok(Posted::Agreed));
        assert_eq!((index.average, index.index), (Some(average), held));
        assert_eq!(index.epoch, epoch);
        index.finalize(50, 0).unwrap();
    }
    // listed with a history: the average so far, held in the collar
    let listed = Index::new(100, 900, 7, Some(1_397), 9).unwrap();
    assert_eq!((listed.index, listed.epoch), (900, 9));
}

#[test]
fn an_observation_is_agreed_by_enough_attestors_on_one_value() {
    let mut index = index();
    let (a, b) = (vote(7, 500), vote(7, 501));
    // two of three: one alone is kept, and a second on another value agrees with no one
    assert_eq!(index.post(0, a, 2, 10), Ok(Posted::Kept));
    assert_eq!(index.post(1, b, 2, 11), Ok(Posted::Kept));
    assert_eq!(index.average, None);
    // the same value and another hash is not the same observation
    let other_inputs = Vote {
        inputs: [9; 32],
        ..a
    };
    assert_eq!(index.post(2, other_inputs, 2, 12), Ok(Posted::Kept));
    // an attestor may post again: its last word counts
    assert_eq!(index.post(1, a, 2, 13), Ok(Posted::Agreed));
    assert_eq!(
        (index.average, index.index, index.epoch),
        (Some(500), 500, 7)
    );
    let agreed = index.agreed.unwrap();
    assert_eq!((agreed.epoch, agreed.value, agreed.slot), (7, 500, 13));
    assert_eq!((agreed.before, agreed.inputs), (None, a.inputs));
    assert_eq!(index.votes, [None; 3]);

    // while it waits nothing is posted, for any epoch
    assert_eq!(index.post(0, vote(8, 1), 2, 14), Err(Error::Waiting));
    index.finalize(14, 1).unwrap();
    // then only an epoch after the last one stepped
    for epoch in [0, 6, 7] {
        assert_eq!(index.post(0, vote(epoch, 1), 2, 15), Err(Error::BadEpoch));
    }
    // an epoch no one agreed on is passed over: the next takes the step
    assert_eq!(index.post(0, vote(8, 600), 2, 15), Ok(Posted::Kept));
    assert_eq!(index.post(1, vote(9, 700), 2, 15), Ok(Posted::Kept));
    assert_eq!(index.post(0, vote(9, 700), 2, 16), Ok(Posted::Agreed));
    assert_eq!((index.average, index.epoch), (Some(550), 9));

    let mut bad = index;
    bad.agreed = None;
    assert_eq!(bad.post(3, vote(10, 1), 2, 17), Err(Error::BadIndex));
    assert_eq!(bad.post(0, vote(10, 1), 0, 17), Err(Error::BadIndex));
    assert_eq!(bad.post(0, vote(10, 1), 4, 17), Err(Error::BadIndex));
    assert_eq!(bad.post(0, vote(10, -1), 1, 17), Err(Error::BadObservation));
    assert_eq!(
        bad.post(0, vote(10, MAX_VALUE + 1), 1, 17),
        Err(Error::BadObservation)
    );
}

#[test]
fn an_agreed_observation_is_replaced_inside_its_window_and_final_after_it() {
    let window = 34_000;
    let mut index = index();
    index.post(0, vote(3, 400), 1, 100).unwrap();
    index.finalize(100 + window, window).unwrap();
    assert_eq!(index.post(0, vote(4, 800), 1, 200_000), Ok(Posted::Agreed));
    assert_eq!(index.average, Some(500)); // (1600 + 6 * 400) / 8

    // not final until the window has passed
    assert_eq!(
        index.finalize(200_000 + window - 1, window),
        Err(Error::WindowOpen)
    );
    // A correction steps again from where the average stood before, so it applies from then
    // on: (2 * 0 + 6 * 400) / 8. The window runs again from the correction.
    assert_eq!(
        index.replace(vote(5, 0), 200_010, window),
        Err(Error::BadEpoch)
    );
    assert_eq!(
        index.replace(vote(4, -1), 200_010, window),
        Err(Error::BadObservation)
    );
    assert_eq!(index.replace(vote(4, 0), 200_010, window), Ok(()));
    assert_eq!(
        (index.average, index.index, index.epoch),
        (Some(300), 300, 4)
    );
    assert_eq!(
        index.finalize(200_000 + window, window),
        Err(Error::WindowOpen)
    );
    assert_eq!(
        index.replace(vote(4, 9), 200_010 + window, window),
        Err(Error::WindowClosed)
    );
    assert_eq!(
        index.finalize(200_010 + window, window),
        Ok(Final { epoch: 4, value: 0 })
    );
    // final: nothing waits, so nothing is replaced or made final again
    assert_eq!(
        index.replace(vote(4, 9), 1, window),
        Err(Error::NothingWaiting)
    );
    assert_eq!(index.finalize(u64::MAX, window), Err(Error::NothingWaiting));
    assert_eq!(index.average, Some(300));

    assert!(passed(10, 5, 15) && !passed(10, 5, 14) && passed(10, 0, 10));
    // A window too long to end never passes, and never wraps. It once counted as passed at
    // the last slot of all, which Kani found (`an_observation_is_final_only_after_its_window`).
    assert!(!passed(10, u64::MAX, u64::MAX - 1) && !passed(10, u64::MAX, u64::MAX));
    assert!(passed(0, u64::MAX, u64::MAX) && !passed(10, 0, 9));
}

#[test]
fn an_index_keeps_its_last_sixteen_final_observations() {
    let mut kept = Kept::EMPTY;
    assert_eq!((kept.of(0), kept.latest()), (None, None));
    for epoch in 0..20u64 {
        kept.push(Final {
            epoch: epoch * 2,
            value: 100 + epoch as i64,
        });
    }
    assert_eq!(kept.count as usize, KEPT);
    // the oldest four are written over, and an epoch that was passed over is not there
    for epoch in 0..4u64 {
        assert_eq!(kept.of(epoch * 2), None);
    }
    for epoch in 4..20u64 {
        assert_eq!(kept.of(epoch * 2), Some(100 + epoch as i64));
        assert_eq!(kept.of(epoch * 2 + 1), None);
    }
    assert_eq!(kept.latest(), Some(38));
}

#[test]
fn a_contract_counts_its_epochs_in_order_and_settles_on_their_sum() {
    for (first, epochs, levels, close, timeout) in [
        (5, 0, &[1][..], 10, 20),
        (5, 33, &[1][..], 10, 20),
        (u64::MAX, 2, &[1][..], 10, 20),
        (5, 7, &[][..], 10, 20),
        (5, 7, &[1, 2, 3][..], 10, 20),
        (5, 7, &[-1][..], 10, 20),
        (5, 7, &[2, 2][..], 10, 20),
        (5, 7, &[3, 2][..], 10, 20),
        (5, 7, &[1][..], 20, 20),
    ] {
        assert_eq!(
            Contract::new(first, epochs, levels, close, timeout),
            Err(Error::BadContract)
        );
    }
    // a range over three epochs: below 100, from 100 to below 200, at or above 200
    let mut range = Contract::new(10, 3, &[100, 200], 50, 90).unwrap();
    assert_eq!((range.sides(), range.last_epoch()), (3, 12));
    assert_eq!(range.next_epoch(), Some(10));
    let made = |epoch, value| Final { epoch, value };
    // only the next epoch of the window, each once
    assert_eq!(range.count(made(11, 5), 60), Err(Error::BadEpoch));
    assert_eq!(range.count(made(10, -5), 60), Err(Error::BadObservation));
    range.count(made(10, 70), 60).unwrap();
    assert_eq!(range.count(made(10, 70), 60), Err(Error::BadEpoch));
    range.count(made(11, 60), 61).unwrap();
    assert!(!range.settled && range.next_epoch() == Some(12));
    range.count(made(12, 70), 62).unwrap();
    assert!(range.settled);
    assert_eq!(
        (range.sum, range.outcome, range.next_epoch()),
        (200, 2, None)
    );
    assert_eq!(range.count(made(13, 1), 63), Err(Error::Closed));

    assert_eq!(outcome(99, &[100, 200]), 0);
    assert_eq!(outcome(100, &[100, 200]), 1);
    assert_eq!(outcome(199, &[100, 200]), 1);
    assert_eq!(outcome(200, &[100, 200]), 2);
    // over and under: YES at the level exactly
    assert_eq!((outcome(99, &[100]), outcome(100, &[100])), (0, 1));

    // once its time has run out a contract counts nothing more: it pays back instead
    let mut late = Contract::new(10, 2, &[100], 50, 90).unwrap();
    late.count(made(10, 70), 89).unwrap();
    assert_eq!(late.count(made(11, 70), 90), Err(Error::Closed));
    assert!(late.refundable(90) && !late.refundable(89) && !range.refundable(1_000));
    // a sum the program cannot hold is no value
    let mut vast = Contract::new(10, 16, &[100], 50, 90).unwrap();
    for epoch in 10..19 {
        vast.count(made(epoch, MAX_VALUE), 60).unwrap();
    }
    assert_eq!(vast.count(made(19, MAX_VALUE), 60), Err(Error::Overflow));

    // A window is up to 32 epochs, twice what an index keeps: each is counted in its turn,
    // and the contract settles with the last.
    assert_eq!((MAX_EPOCHS, KEPT), (32, 16));
    let mut month = Contract::new(100, 32, &[1_000], 50, 90).unwrap();
    assert_eq!(month.last_epoch(), 131);
    for epoch in 100..131 {
        month.count(made(epoch, 40), 60).unwrap();
        assert!(!month.settled);
    }
    assert_eq!(month.count(made(132, 40), 60), Err(Error::BadEpoch));
    month.count(made(131, 40), 60).unwrap();
    assert!(month.settled);
    assert_eq!((month.counted, month.sum, month.outcome), (32, 1_280, 1));
}

#[test]
fn an_entry_locks_exactly_one_payout_a_unit_from_the_two_sides() {
    // 250 units of YES at 0.62: the taker pays 155.00 and the maker locks 95.00
    assert_eq!(
        enter(250, 620_000, 15),
        Ok(Entry {
            taker: 155 * PAYOUT,
            maker: 95 * PAYOUT,
            fee: 375_000, // 15 hundredths of a percent of 250.00
        })
    );
    // the smallest and the largest price, and the fee rounded up
    assert_eq!(
        enter(1, 1, 1),
        Ok(Entry {
            taker: 1,
            maker: PAYOUT - 1,
            fee: 100
        })
    );
    let dear = enter(3, PRICE_ONE - 1, 0).unwrap();
    assert_eq!((dear.taker, dear.maker, dear.fee), (3 * PAYOUT - 3, 3, 0));
    let most = enter(MAX_UNITS, 333_333, MAX_FEE_BPS).unwrap();
    assert_eq!(most.taker + most.maker, MAX_UNITS * PAYOUT);
    assert_eq!(most.fee, MAX_UNITS * PAYOUT / 10);
    for units in [0, -1, MAX_UNITS + 1] {
        assert_eq!(enter(units, 500_000, 15), Err(Error::BadSize));
    }
    for price in [0, -1, PRICE_ONE, PRICE_ONE + 1] {
        assert_eq!(enter(1, price, 15), Err(Error::BadPrice));
    }
    assert_eq!(enter(1, 500_000, MAX_FEE_BPS + 1), Err(Error::BadFee));
}

#[test]
fn a_settled_contract_pays_the_side_that_was_right_and_an_unsettled_one_pays_back() {
    let made = |epoch, value| Final { epoch, value };
    let mut contract = Contract::new(10, 2, &[100], 50, 90).unwrap();
    let (mut yes, mut no) = (Stake::empty(1), Stake::empty(0));
    // entries stop at the close, and a side is one the contract has
    assert_eq!(
        contract.enter(&mut Stake::empty(2), 5, 500_000, 15, 10),
        Err(Error::BadSide)
    );
    assert_eq!(
        contract.enter(&mut yes, 5, 500_000, 15, 50),
        Err(Error::Closed)
    );
    // two entries on one stake, at two prices, and one on the other side
    contract.enter(&mut yes, 100, 620_000, 15, 10).unwrap();
    contract.enter(&mut yes, 50, 700_000, 15, 11).unwrap();
    contract.enter(&mut no, 40, 300_000, 15, 12).unwrap();
    assert_eq!(
        (yes.units, yes.taker_paid, yes.maker_locked),
        (150, 97 * PAYOUT, 53 * PAYOUT)
    );
    assert_eq!(contract.open_units, 190);
    assert_eq!(
        contract.enter(&mut yes, MAX_UNITS, 500_000, 15, 13),
        Err(Error::BadSize)
    );
    assert_eq!((yes.units, contract.open_units), (150, 190));

    // nothing is paid before the contract settles, and nothing back before its time is up
    assert_eq!(contract.claim(&yes), Err(Error::NotSettled));
    assert_eq!(contract.refund(&yes, 89), Err(Error::NotRefundable));

    // it settles at 100, which is YES: the whole of each stake's escrow to whoever was right
    let mut settled = contract;
    settled.count(made(10, 60), 60).unwrap();
    settled.count(made(11, 40), 61).unwrap();
    assert_eq!(settled.outcome, 1);
    assert_eq!(
        settled.claim(&yes),
        Ok(Paid {
            to_taker: 150 * PAYOUT,
            to_maker: 0
        })
    );
    assert_eq!(
        settled.claim(&no),
        Ok(Paid {
            to_taker: 0,
            to_maker: 40 * PAYOUT
        })
    );
    assert_eq!(settled.open_units, 0);
    // a stake is claimed once: nothing is open for it any more
    assert_eq!(settled.claim(&yes), Err(Error::BadSize));
    assert_eq!(settled.refund(&yes, 1_000), Err(Error::NotRefundable));
    assert_eq!(
        settled.enter(&mut yes, 1, 500_000, 15, 10),
        Err(Error::Closed)
    );

    // or it does not settle: each side takes back exactly what it put in
    let mut void = contract;
    assert_eq!(
        void.refund(&yes, 90),
        Ok(Paid {
            to_taker: 97 * PAYOUT,
            to_maker: 53 * PAYOUT
        })
    );
    assert_eq!(
        void.refund(&no, 91),
        Ok(Paid {
            to_taker: 12 * PAYOUT,
            to_maker: 28 * PAYOUT
        })
    );
    assert_eq!(void.open_units, 0);
    assert_eq!(void.claim(&no), Err(Error::NotSettled));
    // a stake that does not hold one payout a unit is no stake
    let forged = Stake {
        taker_paid: 97 * PAYOUT + 1,
        ..yes
    };
    assert_eq!(contract.refund(&forged, 90), Err(Error::Overflow));
    assert_eq!(contract.refund(&Stake::empty(1), 90), Err(Error::BadSize));
}

// ─── a slope (docs/zkpi_program.md, part C) ──────────────────────────────────

#[derive(Deserialize)]
struct SplitCase {
    units: String,
    value: String,
    low: String,
    high: String,
    to_high: String,
    to_low: String,
}

#[derive(Deserialize)]
struct EntryCase {
    units: String,
    price: String,
    fee_bps: String,
    taker: String,
    maker: String,
    fee: String,
}

#[derive(Deserialize)]
struct Taken {
    units: String,
    price: String,
}

#[derive(Deserialize)]
struct StakeCase {
    side: u8,
    entries: Vec<Taken>,
    units: String,
    taker_paid: String,
    maker_locked: String,
    fees: String,
    to_taker: String,
    to_maker: String,
}

#[derive(Deserialize)]
struct ContractCase {
    observations: Vec<String>,
    low: String,
    high: String,
    value: String,
    fee_bps: u16,
    stakes: Vec<StakeCase>,
}

#[derive(Deserialize)]
struct SlopeCases {
    splits: Vec<SplitCase>,
    entries: Vec<EntryCase>,
    contracts: Vec<ContractCase>,
}

fn slope_cases() -> SlopeCases {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/zkpi/slope_cases.json"
    ))
    .unwrap()
}

#[test]
fn every_split_and_fee_of_a_slope_is_the_python_one() {
    let cases = slope_cases();
    assert_eq!((cases.splits.len(), cases.entries.len()), (82, 51));
    let (mut nothing, mut all, mut parts) = (0, 0, 0);
    for (number, case) in cases.splits.iter().enumerate() {
        let (units, value) = (whole(&case.units), whole(&case.value));
        let (low, high) = (whole(&case.low), whole(&case.high));
        let expect = Split {
            high: whole(&case.to_high),
            low: whole(&case.to_low),
        };
        assert_eq!(slope(units, value, low, high), Ok(expect), "split {number}");
        assert_eq!(expect.high + expect.low, units * PAYOUT);
        nothing += usize::from(expect.high == 0);
        all += usize::from(expect.low == 0);
        parts += usize::from(expect.high > 0 && expect.low > 0);
    }
    assert!(nothing > 10 && all > 10 && parts > 20);

    let (mut a_tenth, mut of_payout) = (0, 0);
    for (number, case) in cases.entries.iter().enumerate() {
        let (units, price) = (whole(&case.units), whole(&case.price));
        let fee_bps: u16 = case.fee_bps.parse().unwrap();
        let expect = Entry {
            taker: whole(&case.taker),
            maker: whole(&case.maker),
            fee: whole(&case.fee),
        };
        assert_eq!(
            enter_as(Kind::Slope, units, price, fee_bps),
            Ok(expect),
            "entry {number}"
        );
        // by levels the two sides put in the same, and the fee is the one on the payout
        let by_levels = enter(units, price, fee_bps).unwrap();
        assert_eq!(
            (by_levels.taker, by_levels.maker),
            (expect.taker, expect.maker)
        );
        assert!(expect.fee <= by_levels.fee);
        a_tenth += usize::from(expect.fee < by_levels.fee);
        of_payout += usize::from(expect.fee == by_levels.fee && fee_bps > 0);
    }
    assert!(a_tenth > 10 && of_payout > 10);
}

#[test]
fn every_claim_on_a_slope_is_the_python_one() {
    let cases = slope_cases();
    assert_eq!(cases.contracts.len(), 24);
    let (mut longest, mut in_two) = (0, 0);
    for (number, case) in cases.contracts.iter().enumerate() {
        let epochs = case.observations.len() as u8;
        let levels = [whole(&case.low), whole(&case.high)];
        let mut contract = Contract::of(Kind::Slope, 40, epochs, &levels, 1_000, 2_000).unwrap();
        // every stake is entered before the close, as its entries were priced
        let mut stakes = Vec::new();
        for held in &case.stakes {
            let (mut stake, mut fees) = (Stake::empty(held.side), 0);
            for taken in &held.entries {
                let (units, price) = (whole(&taken.units), whole(&taken.price));
                let entry = contract
                    .enter(&mut stake, units, price, case.fee_bps, 999)
                    .unwrap();
                fees += entry.fee;
            }
            assert_eq!(stake.units, whole(&held.units), "contract {number}");
            assert_eq!(stake.taker_paid, whole(&held.taker_paid));
            assert_eq!(stake.maker_locked, whole(&held.maker_locked));
            assert_eq!(fees, whole(&held.fees));
            stakes.push(stake);
        }
        let open: i64 = stakes.iter().map(|stake| stake.units).sum();
        assert_eq!(contract.open_units, open);
        // the window is counted, the last epoch settles it, and its value is the sum
        for (at, seen) in case.observations.iter().enumerate() {
            assert!(!contract.settled);
            let made = Final {
                epoch: 40 + at as u64,
                value: whole(seen),
            };
            contract.count(made, 1_500).unwrap();
        }
        assert!(contract.settled);
        assert_eq!(contract.sum, whole(&case.value));
        // each claim pays the taker their side's part and the maker the other, and the
        // claims together pay out exactly the escrow: one payout for every unit there was
        let mut out = 0;
        for (stake, held) in stakes.iter().zip(&case.stakes) {
            let paid = contract.claim(stake).unwrap();
            let expect = Paid {
                to_taker: whole(&held.to_taker),
                to_maker: whole(&held.to_maker),
            };
            assert_eq!(paid, expect, "contract {number}");
            assert_eq!(
                paid.to_taker + paid.to_maker,
                stake.taker_paid + stake.maker_locked
            );
            out += paid.to_taker + paid.to_maker;
            in_two += usize::from(paid.to_taker > 0 && paid.to_maker > 0);
        }
        assert_eq!((out, contract.open_units), (open * PAYOUT, 0));
        longest = longest.max(case.observations.len());
    }
    assert!(longest == MAX_EPOCHS && in_two > 20);
}

#[test]
fn a_slope_splits_a_unit_by_where_its_value_falls_between_its_two_levels() {
    // one unit from 100 to 200: nothing to the high side at or below 100, all of it at or
    // above 200, and between them its share of the way up, rounded down
    let split = |high, low| Ok(Split { high, low });
    assert_eq!(slope(1, 0, 100, 200), split(0, PAYOUT));
    assert_eq!(slope(1, 100, 100, 200), split(0, PAYOUT));
    assert_eq!(slope(1, 125, 100, 200), split(250_000, 750_000));
    assert_eq!(slope(1, 200, 100, 200), split(PAYOUT, 0));
    assert_eq!(slope(1, i64::MAX, 100, 200), split(PAYOUT, 0));
    assert_eq!(slope(1, 1, 0, 3), split(333_333, 666_667));
    assert_eq!(slope(7, 2, 0, 3), split(4_666_666, 2_333_334));
    // the largest numbers the program holds: nothing overflows, and nothing is lost
    let most = slope(MAX_UNITS, i64::MAX - 1, 0, i64::MAX).unwrap();
    assert_eq!(most.high + most.low, MAX_UNITS * PAYOUT);
    assert_eq!(most.high, MAX_UNITS * PAYOUT - 1);
    assert_eq!(
        slope(MAX_UNITS, i64::MAX - 1, i64::MAX - 2, i64::MAX),
        split(MAX_UNITS * PAYOUT / 2, MAX_UNITS * PAYOUT / 2)
    );
    // the high side does not fall as the value rises
    let mut before = 0;
    for value in 0..=400 {
        let at = slope(3, value, 150, 290).unwrap();
        assert!(at.high >= before && at.high + at.low == 3 * PAYOUT);
        before = at.high;
    }
    assert_eq!(before, 3 * PAYOUT);
    for units in [0, -1, MAX_UNITS + 1] {
        assert_eq!(slope(units, 5, 0, 10), Err(Error::BadSize));
    }
    for (low, high) in [(5, 5), (6, 5), (-1, 5)] {
        assert_eq!(slope(1, 5, low, high), Err(Error::BadContract));
    }
    assert_eq!(slope(1, -1, 0, 10), Err(Error::BadObservation));
}

#[test]
fn the_fee_on_a_slope_is_the_lower_of_the_fee_on_the_payout_and_a_tenth_of_the_price() {
    assert_eq!(SLOPE_FEE_PART, 10);
    let fee = |units, price, fee_bps| enter_as(Kind::Slope, units, price, fee_bps).unwrap().fee;
    // 250 units at 0.62: the fee on the payout, 0.375, is far below a tenth of 155.00
    assert_eq!(
        enter_as(Kind::Slope, 250, 620_000, 15),
        enter(250, 620_000, 15)
    );
    assert_eq!(fee(250, 620_000, 15), 375_000);
    // 250 units at 0.001: the taker pays 0.25, and the fee is a tenth of that
    assert_eq!(fee(250, 1_000, 15), 25_000);
    assert_eq!(enter(250, 1_000, 15).unwrap().fee, 375_000);
    // the two meet at a price of 0.015, and each is rounded up
    assert_eq!(fee(1, 15_000, 15), 1_500);
    assert_eq!(fee(1, 14_999, 15), 1_500);
    assert_eq!(fee(1, 14_990, 15), 1_499);
    assert_eq!(fee(1, 15_001, 15), 1_500);
    assert_eq!((fee(1, 1, 15), fee(1, 1, 0)), (1, 0));
    // at the largest size, price and fee: a tenth of what the taker pays, below a tenth of
    // the payout
    assert_eq!(
        fee(MAX_UNITS, PRICE_ONE - 1, MAX_FEE_BPS),
        MAX_UNITS * (PRICE_ONE - 1) / 10
    );
    // by levels the fee is what it was, and `enter` is an entry by levels
    assert_eq!(
        enter_as(Kind::Levels, 250, 1_000, 15),
        enter(250, 1_000, 15)
    );
    // what an entry cannot be is refused for a slope as for any contract
    assert_eq!(enter_as(Kind::Slope, 0, 500_000, 15), Err(Error::BadSize));
    assert_eq!(enter_as(Kind::Slope, 1, 0, 15), Err(Error::BadPrice));
    assert_eq!(
        enter_as(Kind::Slope, 1, 500_000, MAX_FEE_BPS + 1),
        Err(Error::BadFee)
    );
}

#[test]
fn a_slope_is_entered_counted_claimed_and_paid_back_as_a_contract_is() {
    let made = |epoch, value| Final { epoch, value };
    // a slope has exactly two levels, rising
    for levels in [
        &[100][..],
        &[][..],
        &[200, 100][..],
        &[100, 100][..],
        &[-1, 5][..],
    ] {
        assert_eq!(
            Contract::of(Kind::Slope, 10, 2, levels, 50, 90),
            Err(Error::BadContract)
        );
    }
    assert_eq!(
        Contract::of(Kind::Slope, 10, 33, &[100, 200], 50, 90),
        Err(Error::BadContract)
    );
    assert_eq!(
        Contract::of(Kind::Levels, 10, 2, &[100, 200], 50, 90),
        Contract::new(10, 2, &[100, 200], 50, 90)
    );
    assert_eq!((Kind::Levels.byte(), Kind::Slope.byte()), (0, 1));
    assert_eq!(
        (Kind::of(0), Kind::of(1), Kind::of(2)),
        (Some(Kind::Levels), Some(Kind::Slope), None)
    );

    // from 100 to 200 over two epochs: two sides, where a range of the same levels has three
    let mut contract = Contract::of(Kind::Slope, 10, 2, &[100, 200], 50, 90).unwrap();
    assert_eq!((contract.sides(), contract.kind), (2, Kind::Slope));
    assert_eq!(
        contract.enter(&mut Stake::empty(2), 5, 500_000, 15, 10),
        Err(Error::BadSide)
    );
    let (mut high, mut low) = (Stake::empty(1), Stake::empty(0));
    // each entry locks one payout a unit, and pays the slope's fee
    let entry = contract.enter(&mut high, 100, 300_000, 15, 10).unwrap();
    assert_eq!(
        (entry.taker, entry.maker, entry.fee),
        (30 * PAYOUT, 70 * PAYOUT, 150_000)
    );
    let entry = contract.enter(&mut high, 50, 1_000, 15, 11).unwrap();
    assert_eq!(
        (entry.taker, entry.maker, entry.fee),
        (50_000, 50 * PAYOUT - 50_000, 5_000)
    );
    contract.enter(&mut low, 40, 600_000, 15, 12).unwrap();
    assert_eq!((contract.open_units, high.units, low.units), (190, 150, 40));
    assert_eq!(
        contract.enter(&mut low, 1, 500_000, 15, 50),
        Err(Error::Closed)
    );
    assert_eq!(contract.claim(&high), Err(Error::NotSettled));

    // it settles at 60 + 65 = 125, a quarter of the way up: the high side has a quarter of
    // each unit and the low side three quarters
    let mut settled = contract;
    settled.count(made(10, 60), 60).unwrap();
    settled.count(made(11, 65), 61).unwrap();
    assert!(settled.settled && settled.sum == 125 && settled.outcome == 1);
    let paid = |to_taker, to_maker| Ok(Paid { to_taker, to_maker });
    assert_eq!(settled.claim(&high), paid(37_500_000, 112_500_000));
    assert_eq!(settled.claim(&low), paid(30 * PAYOUT, 10 * PAYOUT));
    assert_eq!(settled.open_units, 0);
    // a stake is claimed once: nothing is open for it any more
    assert_eq!(settled.claim(&high), Err(Error::BadSize));
    assert_eq!(settled.refund(&high, 1_000), Err(Error::NotRefundable));

    // at or below the low level the low side has the whole of each unit
    let mut below = contract;
    below.count(made(10, 60), 60).unwrap();
    below.count(made(11, 40), 61).unwrap();
    assert_eq!((below.sum, below.outcome), (100, 1));
    assert_eq!(below.claim(&high), paid(0, 150 * PAYOUT));
    assert_eq!(below.claim(&low), paid(40 * PAYOUT, 0));
    // and at or above the high level the high side has
    let mut above = contract;
    above.count(made(10, 160), 60).unwrap();
    above.count(made(11, 65), 61).unwrap();
    assert_eq!((above.sum, above.outcome), (225, 2));
    assert_eq!(above.claim(&high), paid(150 * PAYOUT, 0));
    assert_eq!(above.claim(&low), paid(0, 40 * PAYOUT));
    assert_eq!(above.open_units, 0);
    // a share that does not divide is rounded down for the high side, whoever holds it
    let mut thirds = Contract::of(Kind::Slope, 10, 1, &[0, 3], 50, 90).unwrap();
    let (mut on_high, mut on_low) = (Stake::empty(1), Stake::empty(0));
    thirds.enter(&mut on_high, 1, 500_000, 0, 10).unwrap();
    thirds.enter(&mut on_low, 1, 500_000, 0, 10).unwrap();
    thirds.count(made(10, 1), 60).unwrap();
    assert_eq!(thirds.claim(&on_high), paid(333_333, 666_667));
    assert_eq!(thirds.claim(&on_low), paid(666_667, 333_333));

    // a slope that does not settle pays each side back exactly what it put in
    let mut void = contract;
    void.count(made(10, 60), 60).unwrap();
    assert_eq!(void.refund(&high, 89), Err(Error::NotRefundable));
    assert_eq!(
        void.refund(&high, 90),
        paid(30 * PAYOUT + 50_000, 120 * PAYOUT - 50_000)
    );
    assert_eq!(void.refund(&low, 91), paid(24 * PAYOUT, 16 * PAYOUT));
    assert_eq!(void.open_units, 0);
    assert_eq!(void.claim(&low), Err(Error::NotSettled));
    // a stake on a side a slope does not have, or one that does not hold one payout a unit,
    // is no stake, and a refusal moves nothing
    let mut held = settled;
    held.open_units = 500;
    let forged = Stake { side: 2, ..high };
    assert_eq!(held.claim(&forged), Err(Error::BadSide));
    let short = Stake {
        maker_locked: high.maker_locked - 1,
        ..high
    };
    assert_eq!(held.claim(&short), Err(Error::Overflow));
    assert_eq!(held.open_units, 500);
}
