//! Proofs of the core's rules with Kani (`cargo kani`, `docs/formal_verification_plan.md`,
//! stage 1). Each harness states one property of a rule and Kani checks it for every input
//! the harness allows, not a sample of them: within the bounds a harness states, a property
//! that holds here holds for every case the program can meet. Kani also checks, in every
//! harness, that no arithmetic overflows and nothing panics.
//!
//! Compiled only by Kani (`#[cfg(kani)]`): an ordinary build never sees this module.

// what stands in for a step of a rule is named only in a harness's attribute
#![allow(dead_code)]

use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};

use crate::tranches::{counted, grown, split, units_bought, units_paid, BPS, MAX_HAIRCUT_BPS};

// ─── the tranche fund (program/tranches, docs/tranches.md) ──────────────────────────────────

/// The two tranches share the whole fund, never less than nothing: the senior first up to its
/// claim, and nothing waits in a tranche no one holds. For every fund, claim and count of
/// junior units.
#[kani::proof]
fn the_split_shares_the_whole_fund() {
    let (fund, claim, junior_units): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    if let Ok(parts) = split(fund, claim, junior_units) {
        // reached with both tranches worth something, so the proof is not an empty one
        kani::cover!(parts.senior > 0 && parts.junior > 0);
        assert!(parts.senior >= 0 && parts.junior >= 0);
        assert_eq!(
            parts.senior as i128 + parts.junior as i128,
            fund.max(0) as i128
        );
        if junior_units == 0 {
            assert_eq!(parts.junior, 0);
        } else {
            assert!(parts.senior <= claim);
        }
    } else {
        // refused only where a claim or a count of units is below nothing
        assert!(claim < 0 || junior_units < 0);
    }
}

// The rules that divide: units bought and sold, the haircut and the interest. Each is a floor
// division, and each property below is that division's own defining fact, `q * d <= n`, in
// the terms of the rule. From it the property the fund needs follows by algebra that has no
// division in it:
//
// - a buyer pays `paid` for `bought` units of a tranche worth `worth` over `units`. No holder
//   is diluted when (worth + paid) * units >= worth * (units + bought), which is
//   bought * worth <= paid * units.
// - a seller is paid `out` for `sold` units. No holder who stays loses when
//   (worth - out) * units >= worth * (units - sold), which is out * units <= sold * worth.
//
// The first form is proved here for every 64-bit input. The algebra from it to the statement
// as the fund means it has no division in it, and is proved for every whole number by Z3
// (`proofs/rounding.smt2`), with the round trip: a buyer who sells straight back gets no more
// than they paid.

/// A buyer is given no more units than the payment buys, rounded down: for every input.
#[kani::proof]
#[kani::solver(cadical)]
fn units_bought_round_against_the_buyer() {
    let (paid, worth, units): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    let Ok(bought) = units_bought(paid, worth, units) else {
        return;
    };
    kani::cover!(units > 0 && bought < paid);
    assert!(bought > 0);
    if units > 0 {
        assert!(bought as i128 * worth as i128 <= paid as i128 * units as i128);
    } else {
        // the first buyer of an empty tranche: one unit for each raw unit paid
        assert!(worth == 0 && bought == paid);
    }
}

/// A seller is paid no more than the units sold are worth, rounded down: for every input.
#[kani::proof]
#[kani::solver(kissat)]
fn units_paid_round_against_the_seller() {
    let (sold, worth, units): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    let Ok(out) = units_paid(sold, worth, units) else {
        return;
    };
    kani::cover!(out > 0 && sold < units);
    assert!(out as i128 * units as i128 <= sold as i128 * worth as i128);
}

/// A seller is never paid less than nothing: for every input.
#[kani::proof]
fn units_paid_are_never_negative() {
    let (sold, worth, units): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    if let Ok(out) = units_paid(sold, worth, units) {
        assert!(out >= 0);
    }
}

/// What `floor` returns for a number of nothing or more and a divisor of one or more, said
/// without dividing: the whole number `q` with `q * b <= a < q * b + b`. There is exactly one,
/// so this stands for the division itself and for nothing more than it. It is what the
/// standard library says `div_euclid` returns, which the proofs take as given.
fn rounded_down(a: i128, b: i128) -> i128 {
    assert!(a >= 0 && b >= 1);
    let q: i128 = kani::any();
    // of nothing or more, as the quotient of two such numbers is, so nothing below wraps
    kani::assume(q >= 0);
    kani::assume(
        q.checked_mul(b)
            .is_some_and(|below| below <= a && a - below < b),
    );
    q
}

/// A collateral never counts for more than its value less its haircut, rounded down, and never
/// for less than nothing: for every holding, price and haircut, at six decimals. The product
/// of the three is worked out with no step that wraps, and the division is the one division
/// the rule means, of that product by a whole token and the haircut's scale.
#[kani::proof]
#[kani::stub(crate::tranches::floor, rounded_down)]
fn a_haircut_rounds_against_the_fund() {
    let (held, price, haircut): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    let Ok(value) = counted(held, 6, price, haircut) else {
        return;
    };
    kani::cover!(value > 0 && haircut > 0);
    assert!((0..=MAX_HAIRCUT_BPS).contains(&haircut));
    assert!(value >= 0);
    // value * (10^6 * BPS) <= held * price * (BPS - haircut), the division's own fact
    // worked out as the rule works it out, step for step, so the two are one number
    let kept = (held as i128)
        .checked_mul(price as i128)
        .and_then(|value| value.checked_mul((BPS - haircut) as i128))
        .unwrap();
    assert!(value as i128 * (1_000_000i128 * BPS as i128) <= kept);
}

/// The time between two moments never overflows, whatever the two are: a clock far in the
/// past and one far ahead must be refused or counted, not wrapped.
#[kani::proof]
fn the_time_between_two_moments_never_overflows() {
    let (since, now): (i64, i64) = (kani::any(), kani::any());
    // nothing to grow and no rate: only the time between is worked out
    let grew = grown(0, 0, since, now);
    assert_eq!(grew, Ok(0));
}

/// Simple interest never shrinks a value: for every value, rate and pair of moments.
#[kani::proof]
fn interest_only_grows() {
    let (value, rate, since, now): (i64, i64, i64, i64) =
        (kani::any(), kani::any(), kani::any(), kani::any());
    let Ok(grew) = grown(value, rate, since, now) else {
        return;
    };
    kani::cover!(grew > value);
    assert!(grew >= value);
}

// ─── a strategy vault (program/vaults, docs/zkpi_vaults.md) ─────────────────────────────────
//
// A vault's shares are dealt as a tranche's units are: a deposit mints `taken * shares /
// value`, rounded down, and a withdrawal pays `burned * value / shares`, rounded down. The
// first two harnesses prove each rounding's own fact for every 64-bit input, and from it the
// statement about the holders who remain follows by the algebra Z3 proves for the tranche
// fund (`proofs/rounding.smt2`, lemmas 1 and 3, with a share for a unit): neither deal
// lowers the value of a share.
//
// The gate, a settlement and each depositor's part of one are proved with the division put
// in as its defining fact (`rounded_down`), which also shows that no rule divides by nothing
// or by less. What a settlement sets aside is held to a quarter of the vault's value by the
// rule itself, and what a depositor is paid to what is left of it, so those bounds do not
// rest on what a division gives.

use crate::vault;

/// A deposit mints no more shares than it pays for, rounded down, so it never lowers the
/// value of a share for the holders already there: for every input. A vault no one holds
/// mints one share a raw unit.
#[kani::proof]
#[kani::solver(cadical)]
fn a_deposit_never_lowers_the_value_of_a_share() {
    let (taken, value, shares): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    let Ok(minted) = vault::shares_minted(taken, value, shares) else {
        return;
    };
    kani::cover!(shares > 0 && minted > 0 && minted < taken);
    assert!(minted >= 0);
    if shares > 0 {
        // (value + taken) * shares >= value * (shares + minted), by lemma 1
        assert!(minted as i128 * value as i128 <= taken as i128 * shares as i128);
    } else {
        assert!(minted == taken);
    }
}

/// A withdrawal pays no more than the shares it burns are worth, rounded down, so it never
/// lowers the value of a share for the holders who remain: for every input.
#[kani::proof]
#[kani::solver(kissat)]
fn a_withdrawal_never_lowers_the_value_of_a_share() {
    let (burned, value, shares): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    let Ok(paid) = vault::shares_paid(burned, value, shares) else {
        return;
    };
    kani::cover!(paid > 0 && burned < shares);
    // (value - paid) * shares >= value * (shares - burned), by lemma 3
    assert!(paid as i128 * shares as i128 <= burned as i128 * value as i128);
}

/// A withdrawal never pays less than nothing: for every input.
#[kani::proof]
fn a_withdrawal_never_pays_less_than_nothing() {
    let (burned, value, shares): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    let Ok(paid) = vault::shares_paid(burned, value, shares) else {
        return;
    };
    kani::cover!(paid > 0);
    assert!(paid >= 0);
}

/// The gate pays at most a quarter of the vault's value at one settlement, and burns no
/// more shares than were asked back: for every value, shares and shares asked back, whatever
/// the divisions give.
#[kani::proof]
#[kani::stub(crate::vault::floor, rounded_down)]
fn the_gate_pays_at_most_a_quarter() {
    let (value, shares, asked): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    let Ok((burn, out)) = vault::gate(value, shares, asked) else {
        return;
    };
    // reached with every share asked back burned, and with the gate holding some back
    kani::cover!(burn == asked && out > 0);
    kani::cover!(burn > 0 && burn < asked);
    assert!(burn >= 0 && burn <= asked);
    assert!(out >= 0);
    assert!(out as i128 * 4 <= value as i128);
}

/// What is paid out is never more than the vault holds. A settlement sets aside no more
/// than the vault is worth, burns no more shares than were asked back, takes no more than
/// waits and never past the cap. And one depositor's part of it is no more shares than they
/// asked back and no more money than is left of what was set aside, so however many
/// depositors are paid, in whatever order, they are paid no more in all than was set aside.
#[kani::proof]
#[kani::stub(crate::vault::floor, rounded_down)]
fn a_settlement_never_pays_out_more_than_the_vault_holds() {
    let (value, shares, waiting, asked, cap): (i64, i64, i64, i64, i64) = (
        kani::any(),
        kani::any(),
        kani::any(),
        kani::any(),
        kani::any(),
    );
    let Ok(settled) = vault::settle(value, shares, waiting, asked, cap) else {
        return;
    };
    kani::cover!(settled.out > 0 && settled.take > 0);
    assert!(settled.out >= 0 && settled.out <= value);
    assert!(settled.burn >= 0 && settled.burn <= asked && asked <= shares);
    assert!(settled.take >= 0 && settled.take <= waiting);
    assert!(
        settled.value_after as i128 == value as i128 - settled.out as i128 + settled.take as i128
    );
    assert!(settled.value_after >= 0);
    if settled.take > 0 {
        assert!(settled.value_after <= cap);
    }

    // one depositor, with any part of what was set aside still unpaid
    let (theirs, reserve): (i64, i64) = (kani::any(), kani::any());
    kani::assume(reserve >= 0 && reserve <= settled.out);
    if let Ok(part) = vault::withdrawal(theirs, asked, settled.burn, value, shares, reserve) {
        kani::cover!(part.paid > 0 && part.burned < theirs);
        assert!(part.burned >= 0 && part.burned <= theirs);
        assert!(part.paid >= 0 && part.paid <= reserve);
    }
}

/// A depositor's part of the deposits a settlement took: what is taken and what goes back
/// are together exactly what they had waiting, neither below nothing. They are given shares
/// for what is taken or nothing is taken, and never more shares than the vault can count.
#[kani::proof]
#[kani::stub(crate::vault::floor, rounded_down)]
fn a_deposit_is_taken_or_goes_back_and_none_of_it_is_lost() {
    let (waiting, waiting_total, take_total): (i64, i64, i64) =
        (kani::any(), kani::any(), kani::any());
    let (value, shares, in_issue): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    let Ok(dealt) = vault::deposit(waiting, waiting_total, take_total, value, shares, in_issue)
    else {
        return;
    };
    kani::cover!(dealt.taken > 0 && dealt.back > 0);
    assert!(dealt.taken >= 0 && dealt.back >= 0 && dealt.minted >= 0);
    assert!(dealt.taken as i128 + dealt.back as i128 == waiting as i128);
    assert!((dealt.minted == 0) == (dealt.taken == 0));
    assert!(in_issue.checked_add(dealt.minted).is_some());
}

/// A target that stands between settlements is followed only as far as the vault can pay:
/// a position is added to no further than is affordable, a position at or past its target is
/// brought back to it whatever is affordable, and what a rebalance works to is between what
/// is held and the target. For every target, position and number of lots affordable.
#[kani::proof]
fn a_standing_target_is_followed_within_the_vaults_means() {
    let (target, current, affordable): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    let reach = vault::within_means(target, current, affordable);
    kani::cover!(reach != target && reach != current);
    let (wanted, held) = (target.unsigned_abs(), current.unsigned_abs());
    if (target >= 0 && current >= 0) || (target <= 0 && current <= 0) {
        assert!(reach >= current.min(target) && reach <= current.max(target));
    }
    if reach.unsigned_abs() > held {
        assert!(affordable > 0 && reach.unsigned_abs() <= affordable as u64);
    }
    if wanted <= held || (affordable >= 0 && affordable as u64 >= wanted) {
        assert!(reach == target);
    }
}

/// A rebalance trades only toward its rule's target and never past it: what the vault holds
/// after is between what it held and the target, it never passes through nothing to the
/// other side, and the lots that post new margin are all of them when the position grows and
/// none when it shrinks. For every position, target, side and size.
#[kani::proof]
fn a_rebalance_steps_toward_its_target_and_never_past_it() {
    let (current, target, buying, lots): (i64, i64, bool, i64) =
        (kani::any(), kani::any(), kani::any(), kani::any());
    let Ok(opening) = vault::step(current, target, buying, lots) else {
        return;
    };
    kani::cover!(opening > 0);
    kani::cover!(opening == 0);
    let moved = if buying {
        lots as i128
    } else {
        -(lots as i128)
    };
    let after = current as i128 + moved;
    assert!(after != current as i128);
    assert!(after >= current.min(target) as i128 && after <= current.max(target) as i128);
    assert!(!(current > 0 && after < 0) && !(current < 0 && after > 0));
    assert!(opening == 0 || opening == lots);
    assert!((opening == lots) == (after.abs() > (current as i128).abs()));
}

/// The margin takes no more of the vault's cash than is free, and never carries a position
/// past 1x. While the cash is short of what is set aside, it gives up exactly the shortfall.
/// For every amount of free cash, equity and notional.
#[kani::proof]
fn the_margin_takes_no_more_cash_than_is_free() {
    let (free, equity, notional): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    let moved = vault::margin_move(free, equity, notional);
    kani::cover!(moved > 0 && moved < free);
    if free < 0 {
        assert!(moved == free);
    } else {
        assert!(moved >= 0 && moved <= free);
        assert!(equity as i128 + moved as i128 <= (notional as i128).max(equity as i128));
    }
}

/// The limit a rebalance trades at is within a hundredth of the index, on the side that
/// lets a fill happen: at or above the index for a buy, at or below it for a sale. For every
/// index.
#[kani::proof]
fn a_rebalance_trades_within_a_hundredth_of_the_index() {
    let (index, buying): (i64, bool) = (kani::any(), kani::any());
    let limit = vault::limit(index, buying);
    let away = limit as i128 - index as i128;
    kani::cover!(away != 0);
    assert!(if buying { away >= 0 } else { away <= 0 });
    assert!(away.abs() * 100 <= (index as i128).abs());
}

// ─── positions and their margin (the collateral rules, docs/collateral_and_makers_spec.md) ──
//
// What a position has made is `lots * (price moved) * point value / VALUE_ONE`, a product of
// three 64-bit numbers. That every change to a position balances its money does not depend
// on what that product is: the rules pay the same amount out of one account that they pay
// into another, whatever the amount. So these harnesses replace the product with any value
// it could return, or its refusal (`any_profit`, by Kani's stubbing), and prove the balance
// for every such value. What is proved of every value is proved of the real one.

use crate::collateral::{
    add_margin, decrease, increase, liquidatable, liquidate, remove_margin, requirement, Error,
    Flows, Position, Terms, VALUE_ONE,
};
use crate::MAX_LOTS;

/// Anything `pnl_wide` could return: a refusal, or any value a 128-bit product over
/// `VALUE_ONE`, rounded down, can be. No lots have made exactly nothing, which the rules lean
/// on when a position is closed whole: the funding on the rest is the funding on no lots.
#[allow(clippy::too_many_arguments)]
fn any_profit(
    lots: i64,
    _entry: i64,
    _funding_entry: i64,
    _price: i64,
    _funding_now: i64,
    _point_value: i64,
) -> Result<i128, Error> {
    if lots == 0 {
        return Ok(0);
    }
    if kani::any() {
        return Err(Error::Overflow);
    }
    let value: i128 = kani::any();
    let most = i128::MAX / VALUE_ONE;
    kani::assume(value >= -most - 1 && value <= most);
    Ok(value)
}

/// Anything `floor` could return for a divisor of one or more: a number no larger than the
/// one divided, and of its sign or nothing. The share of its margin a part closed takes is
/// such a division, and the balance does not depend on what the share is.
fn any_share(a: i128, _b: i128) -> i128 {
    let share: i128 = kani::any();
    kani::assume(share.unsigned_abs() <= a.unsigned_abs());
    kani::assume(share == 0 || (share > 0) == (a > 0));
    share
}

fn any_terms() -> Terms {
    let terms = Terms {
        point_value: kani::any(),
        initial_per_lot: kani::any(),
        maintenance_per_lot: kani::any(),
        penalty_per_lot: kani::any(),
        min_close_share: kani::any(),
        min_left: kani::any(),
    };
    kani::assume(terms.validate().is_ok());
    terms
}

/// A position as the program holds one: some lots one way, no more than the most a position
/// may be (`Market::quote` refuses a larger one), and a margin of nothing or more.
fn any_position() -> Position {
    let position = Position {
        lots: kani::any(),
        entry: kani::any(),
        margin: kani::any(),
        funding_entry: kani::any(),
    };
    kani::assume(position.lots != 0 && position.margin >= 0);
    kani::assume(position.lots >= -MAX_LOTS * 1_000 && position.lots <= MAX_LOTS * 1_000);
    position
}

/// What every change to a position must keep: its money balances, no flow one way is below
/// nothing, its margin is never below nothing, and what stays open holds lots on one side.
fn keeps_its_books(flows: &Flows, before: &Position, after: Option<&Position>) {
    assert!(flows.balances(before.margin, after.map_or(0, |held| held.margin)));
    for value in [
        flows.from_trader,
        flows.to_trader,
        flows.to_keeper,
        flows.to_insurance,
        flows.from_insurance,
        flows.maker_bears,
        flows.unpaid,
    ] {
        assert!(value >= 0);
    }
    if let Some(held) = after {
        assert!(held.margin >= 0);
        assert!(held.lots != 0 && held.lots.signum() == before.lots.signum());
    }
}

/// Margin paid in is margin held, for every position and amount.
#[kani::proof]
fn adding_margin_balances() {
    let (position, added) = (any_position(), kani::any());
    if let Ok((after, flows)) = add_margin(&position, added) {
        kani::cover!(after.margin > position.margin);
        keeps_its_books(&flows, &position, Some(&after));
        assert_eq!(after.lots, position.lots);
    }
}

/// Margin taken out balances, and never leaves a position below its initial margin: for every
/// position, amount and set of terms, whatever the position has made.
#[kani::proof]
#[kani::solver(kissat)]
#[kani::stub(crate::collateral::pnl_wide, any_profit)]
fn removing_margin_balances_and_leaves_enough() {
    let (position, terms) = (any_position(), any_terms());
    let (removed, mark, funding): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    if let Ok((after, flows)) = remove_margin(&position, removed, mark, funding, &terms) {
        kani::cover!(after.margin > 0);
        keeps_its_books(&flows, &position, Some(&after));
        let needed = requirement(terms.initial_per_lot, position.lots).unwrap();
        assert!(after.margin >= needed);
    }
}

/// Opening a position balances: the trader pays its margin, and nothing else moves.
#[kani::proof]
fn opening_balances() {
    let terms = any_terms();
    let (lots, price, mark, funding): (i64, i64, i64, i64) =
        (kani::any(), kani::any(), kani::any(), kani::any());
    if let Ok((after, flows)) = increase(None, lots, price, mark, funding, &terms) {
        kani::cover!(after.margin > 0 && lots < 0);
        let nothing = Position {
            lots,
            entry: price,
            margin: 0,
            funding_entry: funding,
        };
        keeps_its_books(&flows, &nothing, Some(&after));
        assert_eq!(flows.from_trader, after.margin);
    }
}

/// Adding to a position balances, for every position, size, price, mark and funding.
#[kani::proof]
fn adding_balances() {
    let (position, terms) = (any_position(), any_terms());
    let (lots, price, mark, funding): (i64, i64, i64, i64) =
        (kani::any(), kani::any(), kani::any(), kani::any());
    kani::assume(lots.signum() == position.lots.signum());
    if let Ok((after, flows)) = increase(Some(&position), lots, price, mark, funding, &terms) {
        kani::cover!(flows.from_trader > 0);
        keeps_its_books(&flows, &position, Some(&after));
    }
}

/// Closing part or all of a position balances: for every position, size and insurance fund,
/// whatever the part closed has made, whatever funding the rest owes and whatever share of
/// the margin the part closed takes.
#[kani::proof]
#[kani::stub(crate::collateral::pnl_wide, any_profit)]
#[kani::stub(crate::collateral::floor, any_share)]
fn closing_balances() {
    let (position, terms) = (any_position(), any_terms());
    let (closed, price, funding, fund): (i64, i64, i64, i64) =
        (kani::any(), kani::any(), kani::any(), kani::any());
    if let Ok((after, flows)) = decrease(&position, closed, price, funding, &terms, fund) {
        kani::cover!(after.is_some() && flows.to_trader > 0);
        kani::cover!(after.is_none());
        kani::cover!(flows.maker_bears > 0);
        keeps_its_books(&flows, &position, after.as_ref());
    }
}

/// A liquidation balances, and closes some of the position and no more than all of it: for
/// every position and insurance fund, whatever the position has made.
#[kani::proof]
#[kani::stub(crate::collateral::pnl_wide, any_profit)]
fn a_liquidation_balances() {
    let (position, terms) = (any_position(), any_terms());
    let (mark, exit, funding, fund): (i64, i64, i64, i64) =
        (kani::any(), kani::any(), kani::any(), kani::any());
    if let Ok((after, flows, closed)) = liquidate(&position, mark, exit, funding, &terms, fund) {
        kani::cover!(after.is_some());
        kani::cover!(after.is_none() && flows.to_keeper > 0);
        assert!(closed > 0 && closed as i128 <= (position.lots as i128).abs());
        keeps_its_books(&flows, &position, after.as_ref());
    }
}

/// What `any_profit` was first asked, and what it answered: whether it has been asked, the six
/// numbers of the question, whether the answer was a refusal, and the answer's two halves.
/// Atomics, because the crate forbids unsafe code and a harness runs on one thread.
static ASKED: AtomicBool = AtomicBool::new(false);
static QUESTION: [AtomicI64; 6] = [
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
    AtomicI64::new(0),
];
static REFUSED: AtomicBool = AtomicBool::new(false);
static ANSWER: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// `any_profit`, but asked its first question again it gives its first answer again. Whether
/// a position is below its maintenance margin is one such question, and the rule that
/// liquidates must be held to the answer the harness was given.
fn the_same_profit(
    lots: i64,
    entry: i64,
    funding_entry: i64,
    price: i64,
    funding_now: i64,
    point_value: i64,
) -> Result<i128, Error> {
    let asked = [lots, entry, funding_entry, price, funding_now, point_value];
    let first = ASKED.load(Ordering::Relaxed);
    if first && (0..6).all(|at| QUESTION[at].load(Ordering::Relaxed) == asked[at]) {
        if REFUSED.load(Ordering::Relaxed) {
            return Err(Error::Overflow);
        }
        let high = ANSWER[0].load(Ordering::Relaxed) as u128;
        let low = ANSWER[1].load(Ordering::Relaxed) as u128;
        return Ok(((high << 64) | low) as i128);
    }
    let answer = any_profit(lots, entry, funding_entry, price, funding_now, point_value);
    if !first {
        ASKED.store(true, Ordering::Relaxed);
        for at in 0..6 {
            QUESTION[at].store(asked[at], Ordering::Relaxed);
        }
        REFUSED.store(answer.is_err(), Ordering::Relaxed);
        let bits = answer.unwrap_or(0) as u128;
        ANSWER[0].store((bits >> 64) as u64, Ordering::Relaxed);
        ANSWER[1].store(bits as u64, Ordering::Relaxed);
    }
    answer
}

/// Only a position below its maintenance margin is liquidated: a liquidation of any other is
/// refused, for every position, mark, exit price, funding and set of terms, whatever the
/// position has made.
#[kani::proof]
#[kani::solver(kissat)]
#[kani::stub(crate::collateral::pnl_wide, the_same_profit)]
fn only_a_position_below_maintenance_is_liquidated() {
    let (position, terms) = (any_position(), any_terms());
    let (mark, exit, funding, fund): (i64, i64, i64, i64) =
        (kani::any(), kani::any(), kani::any(), kani::any());
    let below = liquidatable(&position, mark, funding, &terms);
    kani::cover!(below == Ok(false));
    if below != Ok(true) {
        assert!(liquidate(&position, mark, exit, funding, &terms, fund).is_err());
    }
}

// ─── funding ────────────────────────────────────────────────────────────────────────────────

use crate::collateral::apply_funding;

/// Anything `skew` could return: a refusal or any charge. When funding is added does not
/// depend on what the charge is.
fn any_skew(_net_lots: i64, _scale: i64, _cap: i64) -> Result<i64, Error> {
    if kani::any() {
        return Err(Error::BadTerms);
    }
    Ok(kani::any())
}

/// Funding is added once for a day and never for a day already counted: for every index,
/// pair of days, roll and skew charge. A day that is not due is refused as not due.
#[kani::proof]
#[kani::stub(crate::collateral::skew, any_skew)]
fn funding_is_added_once_a_day() {
    let (index, roll, net, scale, cap): (i64, i64, i64, i64, i64) = (
        kani::any(),
        kani::any(),
        kani::any(),
        kani::any(),
        kani::any(),
    );
    let (last_day, day): (u64, u64) = (kani::any(), kani::any());
    match apply_funding(index, last_day, day, roll, net, scale, cap) {
        Ok((after, applied)) => {
            kani::cover!(after != index);
            assert!(day > last_day && applied == day);
        }
        Err(refusal) => assert!(day > last_day || refusal == Error::NotDue),
    }
}

// ─── the fill rule (docs/execution_design.md) ───────────────────────────────────────────────
//
// What a fill costs is a curve: products of the house's inventory, its square and its cube
// with the slope, divided down. The limits a fill keeps do not depend on that price. How much
// fills, what the house holds after it, what the slot has taken and what the traders hold are
// sums and comparisons. So these harnesses replace the curve's checked multiplication and its
// division with anything those could return (`any_product`, `any_quotient`) and prove the
// limits for every such value. What they return is held to the size the real answer could
// have, so a later step that could wrap for the real numbers is still caught.

use crate::{
    exposure_added, Entry, Error as Refusal, Market, Order, Settings, Side, MAX_PRICE,
    STALE_REFUSE_MULTIPLE,
};

/// How many bits the size of a number takes.
fn bits(value: i128) -> u32 {
    128 - value.unsigned_abs().leading_zeros()
}

/// Anything `mul` could return: a refusal, or a number with the sign of the product and as
/// many bits as its two factors have together, or one fewer.
fn any_product(a: i128, b: i128) -> Result<i128, Refusal> {
    if a == 0 || b == 0 {
        return Ok(0);
    }
    if kani::any() {
        return Err(Refusal::Overflow);
    }
    let product: i128 = kani::any();
    kani::assume(product != 0 && (product > 0) == ((a > 0) == (b > 0)));
    kani::assume(bits(product) <= bits(a) + bits(b));
    kani::assume(bits(product) + 1 >= bits(a) + bits(b));
    Ok(product)
}

/// Anything `div_nearest` could return: a refusal, or a number of the quotient's sign or
/// nothing, no larger than the one divided, and with no more bits than the number divided has
/// over its divisor, and two.
fn any_quotient(a: i128, b: i128) -> Result<i128, Refusal> {
    if kani::any() {
        return Err(Refusal::Overflow);
    }
    let quotient: i128 = kani::any();
    kani::assume(quotient.unsigned_abs() <= a.unsigned_abs());
    kani::assume(quotient == 0 || (quotient > 0) == ((a > 0) == (b > 0)));
    kani::assume(quotient == 0 || bits(quotient) + bits(b) <= bits(a) + 2);
    Ok(quotient)
}

/// Anything `held_until` could return: a refusal, or a point of the stretch it was given.
fn any_point(_slope: i64, _convex: i128, _room: i128, low: i64, high: i64) -> Result<i64, Refusal> {
    if kani::any() {
        return Err(Refusal::Overflow);
    }
    let point: i64 = kani::any();
    kani::assume(low <= point && point <= high);
    Ok(point)
}

/// The most bits a mean of the curve has (`the_curve_stays_in_range`).
const MEAN_BITS: u32 = 120;

/// Anything `Market::mean` could return: a refusal, or a number of no more than `MEAN_BITS`
/// bits.
fn any_mean(_market: &Market, _start: i64, _end: i64) -> Result<i128, Refusal> {
    if kani::any() {
        return Err(Refusal::Overflow);
    }
    let mean: i128 = kani::any();
    kani::assume(bits(mean) <= MEAN_BITS);
    Ok(mean)
}

/// Anything `Market::mean_above` could return: the same.
fn any_mean_above(market: &Market, _floor: i64, start: i64, end: i64) -> Result<i128, Refusal> {
    any_mean(market, start, end)
}

/// Anything `Market::held` could return: the same (`a_held_curve_stays_in_range`).
fn any_held(market: &Market, start: i64, end: i64) -> Result<i128, Refusal> {
    any_mean(market, start, end)
}

/// The curve's arithmetic never wraps, and a mean of the curve is a number of no more than
/// `MEAN_BITS` bits, which is what the fill's harness takes a mean to be: for every market,
/// with a floor and without one, and every stretch a fill can move its inventory along.
#[kani::proof]
#[kani::stub(crate::mul, any_product)]
#[kani::stub(crate::div_nearest, any_quotient)]
#[kani::stub(crate::held_until, any_point)]
fn the_curve_stays_in_range() {
    let market = any_market();
    let (start, moved): (i64, i64) = (market.inventory, kani::any());
    kani::assume(moved != 0 && (-MAX_LOTS..=MAX_LOTS).contains(&moved));
    let end = start + moved;
    if let Ok(mean) = market.mean(start, end) {
        kani::cover!(mean < 0);
        assert!(bits(mean) <= MEAN_BITS);
    }
    if let Some(floor) = market.settings.floor {
        if let Ok(mean) = market.mean_above(floor, start, end) {
            kani::cover!(mean > 0);
            assert!(bits(mean) <= MEAN_BITS);
        }
    }
}

/// The mean of a curve held inside a floor and a cap is a number of no more than `MEAN_BITS`
/// bits too, and nothing on the way to it wraps: for every market with a cap, every stretch a
/// fill can move its inventory along, and whatever the curve's own means are within their
/// range (`the_curve_stays_in_range`). So is the mean against a cap alone, which is the
/// floor's mean on the mirrored market turned over.
#[kani::proof]
#[kani::stub(crate::mul, any_product)]
#[kani::stub(crate::div_nearest, any_quotient)]
#[kani::stub(crate::Market::mean, any_mean)]
#[kani::stub(crate::Market::mean_above, any_mean_above)]
fn a_held_curve_stays_in_range() {
    let market = any_market();
    let (start, moved): (i64, i64) = (market.inventory, kani::any());
    kani::assume(moved != 0 && (-MAX_LOTS..=MAX_LOTS).contains(&moved));
    let end = start + moved;
    if let Ok(mean) = market.held(start, end) {
        kani::cover!(market.settings.cap.is_some() && market.settings.floor.is_some());
        kani::cover!(market.settings.cap.is_some() && market.settings.floor.is_none());
        kani::cover!(start < 0 && end > 0 && market.settings.cap.is_some());
        assert!(bits(mean) <= MEAN_BITS);
    }
    if let Some(cap) = market.settings.cap {
        if let Ok(mean) = market.mean_below(cap, start, end) {
            kani::cover!(mean != 0);
            assert!(bits(mean) <= MEAN_BITS);
        }
    }
}

/// A 128-bit number a stand-in below answers with, kept in two halves: atomics, because the
/// crate forbids unsafe code and a harness runs on one thread.
struct Kept([AtomicU64; 2]);

impl Kept {
    const fn new() -> Self {
        Kept([AtomicU64::new(0), AtomicU64::new(0)])
    }
    fn put(&self, value: i128) {
        self.0[0].store((value as u128 >> 64) as u64, Ordering::Relaxed);
        self.0[1].store(value as u128 as u64, Ordering::Relaxed);
    }
    fn get(&self) -> i128 {
        let high = self.0[0].load(Ordering::Relaxed) as u128;
        ((high << 64) | self.0[1].load(Ordering::Relaxed) as u128) as i128
    }
}

/// What the stand-ins below were asked, and what they answer.
static ASKED_FAIR: AtomicI64 = AtomicI64::new(0);
static ASKED_BOUND: AtomicI64 = AtomicI64::new(0);
static ASKED_START: AtomicI64 = AtomicI64::new(0);
static ASKED_END: AtomicI64 = AtomicI64::new(0);
static MEAN_ANSWER: Kept = Kept::new();

/// `Market::mean` that answers 1 and keeps the stretch it was asked for.
fn mean_marked(_market: &Market, start: i64, end: i64) -> Result<i128, Refusal> {
    ASKED_START.store(start, Ordering::Relaxed);
    ASKED_END.store(end, Ordering::Relaxed);
    Ok(1)
}

/// `Market::mean_above` that answers what the harness chose and keeps what it was asked: the
/// market's fair value, the floor and the stretch.
fn mean_above_marked(market: &Market, floor: i64, start: i64, end: i64) -> Result<i128, Refusal> {
    ASKED_FAIR.store(market.fair, Ordering::Relaxed);
    ASKED_BOUND.store(floor, Ordering::Relaxed);
    ASKED_START.store(start, Ordering::Relaxed);
    ASKED_END.store(end, Ordering::Relaxed);
    Ok(MEAN_ANSWER.get())
}

/// A market with no cap is priced as it was before there were caps: its mean is asked of
/// `Market::mean` if it has no floor and of `Market::mean_above` with its floor if it has
/// one, for the stretch it was given, and what that answers is the mean. For every market
/// with no cap, every stretch and every answer.
#[kani::proof]
#[kani::stub(crate::Market::mean, mean_marked)]
#[kani::stub(crate::Market::mean_above, mean_above_marked)]
fn a_market_with_no_cap_is_priced_as_before() {
    let market = any_market();
    kani::assume(market.settings.cap.is_none());
    let (start, end, answer): (i64, i64, i128) = (kani::any(), kani::any(), kani::any());
    kani::assume(answer != 1);
    MEAN_ANSWER.put(answer);
    let mean = market.held(start, end);
    let asked = (
        ASKED_START.load(Ordering::Relaxed),
        ASKED_END.load(Ordering::Relaxed),
    );
    assert_eq!(asked, (start, end));
    match market.settings.floor {
        None => assert_eq!(mean, Ok(1)),
        Some(floor) => {
            kani::cover!(floor != 0);
            assert_eq!(mean, Ok(answer));
            assert_eq!(ASKED_BOUND.load(Ordering::Relaxed), floor);
            assert_eq!(ASKED_FAIR.load(Ordering::Relaxed), market.fair);
        }
    }
}

/// The mean against a cap is the floor's mean in a mirror: `Market::mean_above` is asked for
/// the market with its fair value turned over, a floor of minus the cap and the stretch
/// turned over, and the mean is its answer turned over. For every market, cap, stretch and
/// answer. That the mirrored curve is the curve turned over is `proofs/cap.smt2`.
#[kani::proof]
#[kani::stub(crate::Market::mean_above, mean_above_marked)]
fn a_cap_is_priced_as_a_floor_in_a_mirror() {
    let market = any_market();
    let (cap, start, end, answer): (i64, i64, i64, i128) =
        (kani::any(), kani::any(), kani::any(), kani::any());
    MEAN_ANSWER.put(answer);
    match market.mean_below(cap, start, end) {
        Ok(mean) => {
            kani::cover!(mean > 0 && cap > 0 && start < 0);
            assert_eq!(mean, -answer);
            assert_eq!(ASKED_FAIR.load(Ordering::Relaxed), -market.fair);
            assert_eq!(ASKED_BOUND.load(Ordering::Relaxed), -cap);
            assert_eq!(ASKED_START.load(Ordering::Relaxed), -start);
            assert_eq!(ASKED_END.load(Ordering::Relaxed), -end);
        }
        // only a number with no negative is refused
        Err(_) => {
            assert!(cap == i64::MIN || start == i64::MIN || end == i64::MIN || answer == i128::MIN)
        }
    }
}

/// How far the curve of `over_chosen` is above its cap at the low end of a stretch and above
/// its floor at the high end, and the cap, by which the two are told apart.
static OVER_CAP: Kept = Kept::new();
static OVER_FLOOR: Kept = Kept::new();
static THE_CAP: AtomicI64 = AtomicI64::new(0);

/// `Market::over` for a curve the harness chose.
fn over_chosen(_market: &Market, bound: i64, _x: i64) -> Result<i128, Refusal> {
    Ok(if bound == THE_CAP.load(Ordering::Relaxed) {
        OVER_CAP.get()
    } else {
        OVER_FLOOR.get()
    })
}

/// What `mean_below_marked` was asked, and what it answers.
static BELOW_CAP: AtomicI64 = AtomicI64::new(0);
static BELOW_START: AtomicI64 = AtomicI64::new(0);
static BELOW_END: AtomicI64 = AtomicI64::new(0);
static BELOW_ANSWER: Kept = Kept::new();

/// `Market::mean_below` that answers what the harness chose and keeps what it was asked.
fn mean_below_marked(_market: &Market, cap: i64, start: i64, end: i64) -> Result<i128, Refusal> {
    BELOW_CAP.store(cap, Ordering::Relaxed);
    BELOW_START.store(start, Ordering::Relaxed);
    BELOW_END.store(end, Ordering::Relaxed);
    Ok(BELOW_ANSWER.get())
}

/// A stretch of a market with a floor and a cap is priced against the ends of the collar it
/// meets, for every market, every stretch, every curve and whatever its means are:
///
/// - where the curve is not above the cap at the stretch's low end, by the floor's rule on
///   the whole stretch, which is the curve's plain mean where the floor is not met either
///   (`the_search_finds_where_a_curve_meets_its_floor`): the collar changes nothing there;
/// - where it is above the cap there and not below the floor at the high end, by the cap's
///   rule on the whole stretch;
/// - where it meets both, the stretch crosses zero inventory or is refused, the part where
///   the house is short is priced by the cap's rule and the part where it is long by the
///   floor's, and the mean is between the two parts' means.
#[kani::proof]
#[kani::stub(crate::mul, any_product)]
#[kani::stub(crate::div_nearest, any_quotient)]
#[kani::stub(crate::Market::over, over_chosen)]
#[kani::stub(crate::Market::mean_above, mean_above_marked)]
#[kani::stub(crate::Market::mean_below, mean_below_marked)]
fn a_stretch_is_priced_against_the_ends_of_the_collar_it_meets() {
    let market = any_market();
    let (Some(floor), Some(cap)) = (market.settings.floor, market.settings.cap) else {
        return;
    };
    let (start, end): (i64, i64) = (kani::any(), kani::any());
    kani::assume(start != end);
    let (low, high) = (start.min(end), start.max(end));
    let (over_cap, over_floor): (i128, i128) = (kani::any(), kani::any());
    let (long, short): (i128, i128) = (kani::any(), kani::any());
    THE_CAP.store(cap, Ordering::Relaxed);
    OVER_CAP.put(over_cap);
    OVER_FLOOR.put(over_floor);
    MEAN_ANSWER.put(long);
    BELOW_ANSWER.put(short);
    let mean = market.held(start, end);
    let above = (
        ASKED_BOUND.load(Ordering::Relaxed),
        ASKED_START.load(Ordering::Relaxed),
        ASKED_END.load(Ordering::Relaxed),
    );
    let below = (
        BELOW_CAP.load(Ordering::Relaxed),
        BELOW_START.load(Ordering::Relaxed),
        BELOW_END.load(Ordering::Relaxed),
    );
    if over_cap <= 0 {
        assert_eq!(mean, Ok(long));
        assert_eq!(above, (floor, start, end));
    } else if over_floor >= 0 {
        assert_eq!(mean, Ok(short));
        assert_eq!(below, (cap, start, end));
    } else if low >= 0 || high <= 0 {
        assert_eq!(mean, Err(Refusal::BadEntry));
    } else if let Ok(mean) = mean {
        kani::cover!(short > long);
        assert_eq!(below, (cap, low, 0));
        assert_eq!(above, (floor, 0, high));
        assert!((long.min(short)..=long.max(short)).contains(&mean));
    }
}

/// The inventory up to which the curve of `above_until` is above its floor.
static MEETS: AtomicI64 = AtomicI64::new(0);

/// `above_floor` for a curve that is above its floor up to an inventory the harness chooses
/// and below it beyond. A curve that only falls as the inventory rises is one of these, and
/// the program's is such a curve (`proofs/floor.smt2`).
fn above_until(_slope: i64, _convex: i128, _room: i128, x: i64) -> Result<bool, Refusal> {
    Ok(x <= MEETS.load(Ordering::Relaxed))
}

/// One halving keeps the point where the curve meets its floor between its two ends, never
/// widens the stretch, and leaves it no longer than the halvings still to come can close:
/// for every curve that only falls, every stretch and every count of halvings left. A fill's
/// stretch is no longer than two to the 24th, so after the 24 halvings `held_until` makes,
/// its two ends are one apart and the lower one is the last point above the floor.
#[kani::proof]
#[kani::stub(crate::above_floor, above_until)]
fn a_halving_keeps_the_crossing_and_halves_the_stretch() {
    let (above, below, meets): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    let left: u32 = kani::any();
    kani::assume((1..=crate::HALVINGS).contains(&left));
    // above the floor at `above`, below it at `below`, and close enough for `left` halvings
    kani::assume(above <= meets && meets < below);
    kani::assume(below as i128 - above as i128 <= 1i128 << left);
    MEETS.store(meets, Ordering::Relaxed);
    let (lower, upper) = crate::halve(kani::any(), kani::any(), kani::any(), above, below).unwrap();
    kani::cover!(lower > above);
    kani::cover!(upper < below);
    assert!(lower <= meets && meets < upper);
    assert!(above <= lower && upper <= below);
    assert!(upper as i128 - lower as i128 <= 1i128 << (left - 1));
}

/// Anything one halving could return, by the harness above: two ends inside the two it was
/// given, with the crossing still between them, and no more than half as far apart, rounded
/// up.
fn any_halving(
    _slope: i64,
    _convex: i128,
    _room: i128,
    above: i64,
    below: i64,
) -> Result<(i64, i64), Refusal> {
    let meets = MEETS.load(Ordering::Relaxed);
    let (lower, upper): (i64, i64) = (kani::any(), kani::any());
    kani::assume(above <= lower && upper <= below);
    kani::assume(lower <= meets && meets < upper);
    kani::assume(upper - lower <= (below - above + 1) / 2);
    Ok((lower, upper))
}

/// The search finds where a curve meets its floor: for every curve that only falls and every
/// stretch as long as a fill can be, it returns the last point of the stretch at which the
/// curve is above the floor, the high end where it is above the floor all the way, the low
/// end where it is below the floor all the way, and it never gives up.
#[kani::proof]
#[kani::unwind(26)]
#[kani::stub(crate::above_floor, above_until)]
#[kani::stub(crate::halve, any_halving)]
fn the_search_finds_where_a_curve_meets_its_floor() {
    let (low, high, meets): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    kani::assume(low < high && high as i128 - low as i128 <= MAX_LOTS as i128);
    MEETS.store(meets, Ordering::Relaxed);
    let found = crate::held_until(kani::any(), kani::any(), kani::any(), low, high);
    kani::cover!(low < meets && meets < high);
    assert_eq!(found, Ok(meets.clamp(low, high)));
}

/// The curve's rounding to the nearest never wraps and never aborts: for every number and
/// every divisor but nothing it answers or it refuses.
#[kani::proof]
fn rounding_to_the_nearest_never_wraps() {
    let (a, b): (i128, i128) = (kani::any(), kani::any());
    kani::assume(b != 0);
    let rounded = crate::div_nearest(a, b);
    kani::cover!(rounded.is_ok() && a < 0 && b < 0);
    kani::cover!(rounded.is_err());
}

/// The most a market's inventory is taken to be: four times the largest limit a market may be
/// given. A fill alone never carries it past its limit, which is proved below. A liquidation
/// the curve refuses moves a position to the maker whatever its limit says (`take_at_mark`),
/// so the limit itself is not a bound on what a market holds.
const MOST_INVENTORY: i64 = 4 * MAX_LOTS;
/// The most open interest a market is taken to hold each way.
const MOST_OPEN: i64 = i64::MAX / 4;

/// A market as the program can hold one: settings that pass their check, the numbers of an
/// update that passes its own, and an inventory, a slot's flow and an open interest within the
/// bounds above. Whether an update is in force, the slots, the pause and the rest are any.
fn any_market() -> Market {
    let settings = Settings {
        convex_inventory: kani::any(),
        slot_cap: kani::any(),
        surge: kani::any(),
        max_inventory: kani::any(),
        floor: kani::any(),
        cap: kani::any(),
    };
    kani::assume(settings.validate().is_ok());
    let entry = Entry {
        fair: kani::any(),
        half_spread: kani::any(),
        slope: kani::any(),
        release_slot: kani::any(),
        release_window_slots: kani::any(),
        stale_after_slots: kani::any(),
    };
    kani::assume(entry.validate().is_ok());
    let market = Market {
        settings,
        fair: entry.fair,
        half_spread: entry.half_spread,
        slope: entry.slope,
        sequence: kani::any(),
        updated_slot: kani::any(),
        release_slot: entry.release_slot,
        release_window_slots: entry.release_window_slots,
        stale_after_slots: entry.stale_after_slots,
        inventory: kani::any(),
        slot: kani::any(),
        slot_flow: kani::any(),
        slot_exposure: kani::any(),
        open_long: kani::any(),
        open_short: kani::any(),
        paused: kani::any(),
    };
    kani::assume((-MOST_INVENTORY..=MOST_INVENTORY).contains(&market.inventory));
    // the slot's flow is the inventory at the slot's start less the inventory now
    kani::assume((-2 * MOST_INVENTORY..=2 * MOST_INVENTORY).contains(&market.slot_flow));
    kani::assume((0..=MAX_LOTS).contains(&market.slot_exposure));
    kani::assume((0..=MOST_OPEN).contains(&market.open_long));
    kani::assume((0..=MOST_OPEN).contains(&market.open_short));
    market
}

fn any_order() -> Order {
    Order {
        side: if kani::any() { Side::Buy } else { Side::Sell },
        lots: kani::any(),
        limit_price: kani::any(),
        expected_sequence: kani::any(),
        position: kani::any(),
    }
}

/// A fill keeps the books and the limits, for every market, slot and order, whatever the
/// curve prices it at:
///
/// - what fills and what does not are the order, and something fills;
/// - the house takes the other side of exactly what filled, and the traders' open interest
///   moves by the same lots, so the house's inventory is always the traders' net position,
///   reversed;
/// - a fill never carries the house's inventory past its limit, and past the limit it only
///   reduces;
/// - the new exposure of one slot stays within the slot's cap;
/// - a paused market, and one whose price is too stale, only reduce;
/// - the price is within the trader's limit, at or above the market's floor and at or below
///   its cap for a buy and for a sale, and within the range the program works in;
/// - a market with a cap fills only while its fair value is inside its collar;
/// - the trade names the update it filled against, and nothing else about the market changes;
/// - no step of the rule wraps or aborts.
#[kani::proof]
#[kani::stub(crate::mul, any_product)]
#[kani::stub(crate::div_nearest, any_quotient)]
#[kani::stub(crate::Market::held, any_held)]
fn a_fill_keeps_the_books_and_the_limits() {
    let before = any_market();
    let (slot, order): (u64, Order) = (kani::any(), any_order());
    let mut market = before;
    if let Ok(filled) = market.trade(slot, &order) {
        let signed = order.side.sign() * filled.lots;
        let added = exposure_added(before.inventory, signed);
        kani::cover!(filled.refused > 0);
        kani::cover!(added > 0 && slot == before.slot);
        kani::cover!(order.side == Side::Sell && before.settings.floor == Some(filled.price));
        kani::cover!(order.side == Side::Buy && before.settings.floor.is_some());
        kani::cover!(order.side == Side::Buy && before.settings.cap == Some(filled.price));
        kani::cover!(order.side == Side::Sell && before.settings.cap.is_some());
        kani::cover!(before.settings.cap.is_some() && before.settings.floor.is_some());
        kani::cover!(before.inventory.abs() > before.settings.max_inventory);

        assert!(filled.lots > 0 && filled.refused >= 0);
        assert_eq!(filled.lots + filled.refused, order.lots);
        assert_eq!(filled.position, order.position + signed);
        assert!(before.sequence != 0 && filled.sequence == before.sequence);
        assert!(order
            .expected_sequence
            .is_none_or(|named| named == before.sequence));

        assert_eq!(market.inventory, before.inventory - signed);
        assert_eq!(
            market.inventory + market.open_long - market.open_short,
            before.inventory + before.open_long - before.open_short
        );

        let limit = before.settings.max_inventory;
        assert!(market.inventory.abs() <= before.inventory.abs().max(limit));

        let (flow, exposure) = if slot == before.slot {
            (before.slot_flow, before.slot_exposure)
        } else {
            (0, 0)
        };
        assert_eq!(market.slot, slot);
        assert_eq!(market.slot_flow, flow + signed);
        assert_eq!(market.slot_exposure, exposure + added);
        assert!(added == 0 || market.slot_exposure <= before.settings.slot_cap);
        assert!((0..=MAX_LOTS).contains(&market.slot_exposure));
        if before.paused || before.widening(slot).refuse_adding {
            assert_eq!(added, 0);
        }

        match (order.side, order.limit_price) {
            (Side::Buy, Some(most)) => assert!(filled.price <= most),
            (Side::Sell, Some(least)) => assert!(filled.price >= least),
            _ => {}
        }
        if let Some(floor) = before.settings.floor {
            assert!(filled.price >= floor);
        }
        if let Some(cap) = before.settings.cap {
            assert!(filled.price <= cap);
            assert!(before.fair <= cap);
            assert!(before
                .settings
                .floor
                .is_none_or(|floor| before.fair >= floor));
        }
        assert!((-2 * MAX_PRICE..=2 * MAX_PRICE).contains(&filled.price));

        let unchanged = Market {
            inventory: before.inventory,
            slot: before.slot,
            slot_flow: before.slot_flow,
            slot_exposure: before.slot_exposure,
            open_long: before.open_long,
            open_short: before.open_short,
            ..market
        };
        assert!(unchanged == before);
    }
}

/// What widens the spread never narrows it and never divides by nothing, and the house stops
/// adding only once its price is at least four refresh intervals old: for every market and
/// slot.
#[kani::proof]
fn a_widening_never_narrows_the_spread() {
    let market = any_market();
    let slot: u64 = kani::any();
    let widening = market.widening(slot);
    kani::cover!(widening.numerator > widening.denominator && !widening.refuse_adding);
    kani::cover!(widening.refuse_adding);
    assert!(widening.denominator > 0 && widening.numerator >= widening.denominator);
    if widening.refuse_adding {
        let age = slot - market.updated_slot;
        assert!(market.stale_after_slots > 0);
        assert!(age / market.stale_after_slots >= STALE_REFUSE_MULTIPLE);
    }
}

// ─── an index and its contracts (docs/zkpi_program.md, part B) ───────────────────────────────
//
// The three properties the specification of the zKPI markets asks for: the index is never
// outside its collar, an entry adds exactly one payout a unit to the escrow from the two sides
// together, and a settlement or a refund pays out exactly what the escrow holds for a stake.
// And those of a slope (part C): its split is never more than the escrow, its two parts make
// exactly the escrow, and the high side's part does not fall as the value rises.

use crate::kpi::{
    self, Contract, Index, Kind, Stake, Vote, MAX_EPOCHS, MAX_FEE_BPS, MAX_LEVELS, MAX_UNITS,
    MAX_VALUE, PAYOUT, PRICE_ONE, SLOPE_FEE_PART,
};

fn any_vote() -> Vote {
    Vote {
        epoch: kani::any(),
        value: kani::any(),
        inputs: kani::any(),
    }
}

/// An index as the program can hold one: a collar that passes its check, and anything at all
/// for where its average stands and what waits.
fn any_index() -> Index {
    let index = Index {
        floor: kani::any(),
        cap: kani::any(),
        steps: kani::any(),
        average: kani::any(),
        index: kani::any(),
        epoch: kani::any(),
        votes: [
            kani::any::<bool>().then(any_vote),
            kani::any::<bool>().then(any_vote),
            kani::any::<bool>().then(any_vote),
        ],
        agreed: kani::any::<bool>().then(|| kpi::Agreed {
            epoch: kani::any(),
            value: kani::any(),
            inputs: kani::any(),
            before: kani::any(),
            slot: kani::any(),
        }),
    };
    kani::assume(Index::new(index.floor, index.cap, index.steps, None, 0).is_ok());
    index
}

/// Anything `kpi::step` could return: a refusal, or any number at all. The collar does not
/// depend on what the average is.
fn any_step(_average: Option<i64>, _observation: i64, _steps: u16) -> Result<i64, kpi::Error> {
    if kani::any() {
        return Err(kpi::Error::Overflow);
    }
    Ok(kani::any())
}

/// The index is never outside its collar: when it is listed, after every observation that is
/// agreed and after every replacement, whatever the average is. An observation that is
/// refused, and one that is only kept, leave the index where it was.
#[kani::proof]
#[kani::stub(crate::kpi::step, any_step)]
fn the_index_is_never_outside_its_collar() {
    let (floor, cap, steps): (i64, i64, u16) = (kani::any(), kani::any(), kani::any());
    if let Ok(listed) = Index::new(floor, cap, steps, kani::any(), kani::any()) {
        kani::cover!(listed.index == cap && listed.average != Some(cap));
        assert!(floor <= listed.index && listed.index <= cap);
    }

    let before = any_index();
    let mut posted = before;
    match posted.post(kani::any(), any_vote(), kani::any(), kani::any()) {
        Ok(kpi::Posted::Agreed) => {
            kani::cover!(posted.index == posted.floor && posted.average != Some(posted.floor));
            assert!(posted.floor <= posted.index && posted.index <= posted.cap);
            assert!(posted.agreed.is_some() && before.agreed.is_none());
        }
        _ => assert!(posted.index == before.index && posted.average == before.average),
    }
    let mut replaced = before;
    match replaced.replace(any_vote(), kani::any(), kani::any()) {
        Ok(()) => {
            kani::cover!(replaced.index != before.index);
            assert!(replaced.floor <= replaced.index && replaced.index <= replaced.cap);
        }
        Err(_) => assert!(replaced == before),
    }
    // the collar itself, the weight of a step and the last epoch are never moved by either
    assert!((posted.floor, posted.cap, posted.steps) == (before.floor, before.cap, before.steps));
    assert!(
        (replaced.floor, replaced.cap, replaced.steps, replaced.epoch)
            == (before.floor, before.cap, before.steps, before.epoch)
    );
}

/// An observation is final only once its window has passed, and then exactly as it was
/// agreed: for every index, slot and window. Making it final moves nothing else.
#[kani::proof]
fn an_observation_is_final_only_after_its_window() {
    let before = any_index();
    let (slot, window): (u64, u64) = (kani::any(), kani::any());
    let mut index = before;
    match index.finalize(slot, window) {
        Ok(made) => {
            let agreed = before.agreed.unwrap();
            kani::cover!(window > 0);
            assert!(slot >= agreed.slot && slot - agreed.slot >= window);
            assert!((made.epoch, made.value) == (agreed.epoch, agreed.value));
            assert!(index.agreed.is_none());
            assert!(
                Index {
                    agreed: before.agreed,
                    ..index
                } == before
            );
        }
        Err(_) => assert!(index == before),
    }
}

/// Anything at all, where `kpi::up` rounds a division up. An entry's two amounts and its fee
/// are held to their limits after the division, so what it returns does not matter here.
/// That the division's real answer always passes those limits is `proofs/kpi.smt2`.
fn any_rounded_up(_a: u64, _b: u64) -> u64 {
    kani::any()
}

/// An entry adds exactly one payout a unit to the escrow, from the two sides together, and
/// each side puts in something: for every size, price and fee, whatever the division that
/// rounds its amounts gives. The fee is never below nothing and never more than a tenth of
/// the payout.
#[kani::proof]
#[kani::stub(crate::kpi::up, any_rounded_up)]
fn an_entry_adds_exactly_one_payout_a_unit() {
    let (units, price, fee_bps): (i64, i64, u16) = (kani::any(), kani::any(), kani::any());
    if let Ok(entry) = kpi::enter(units, price, fee_bps) {
        kani::cover!(units > 1 && entry.fee > 0);
        assert!((1..=MAX_UNITS).contains(&units));
        assert!(0 < price && price < PRICE_ONE && fee_bps <= MAX_FEE_BPS);
        assert!(entry.taker > 0 && entry.maker > 0);
        assert!(entry.taker as i128 + entry.maker as i128 == units as i128 * PAYOUT as i128);
        assert!(entry.fee >= 0 && entry.fee as i128 * 10 <= units as i128 * PAYOUT as i128);
    }
}

/// An entry into a slope adds exactly one payout a unit to the escrow, as an entry into any
/// contract does, and its fee is never more than the fee on the payout allows nor more than
/// one part in ten of what the taker pays, rounded up: for every size, price and fee, whatever
/// the division that rounds its amounts gives.
#[kani::proof]
#[kani::stub(crate::kpi::up, any_rounded_up)]
fn an_entry_into_a_slope_adds_exactly_one_payout_a_unit() {
    let (units, price, fee_bps): (i64, i64, u16) = (kani::any(), kani::any(), kani::any());
    if let Ok(entry) = kpi::enter_as(Kind::Slope, units, price, fee_bps) {
        kani::cover!(units > 1 && entry.fee > 0);
        kani::cover!(entry.fee as i128 * 10 < units as i128 * PAYOUT as i128);
        assert!((1..=MAX_UNITS).contains(&units));
        assert!(0 < price && price < PRICE_ONE && fee_bps <= MAX_FEE_BPS);
        assert!(entry.taker > 0 && entry.maker > 0);
        assert!(entry.taker as i128 + entry.maker as i128 == units as i128 * PAYOUT as i128);
        assert!(entry.fee >= 0 && entry.fee as i128 * 10 <= units as i128 * PAYOUT as i128);
        // no more than a tenth of what the taker pays, rounded up
        assert!(entry.fee as i128 * (SLOPE_FEE_PART as i128) < entry.taker as i128 + 10);
    }
}

/// The split of a slope never pays more than its units' escrow, and its two parts make
/// exactly the escrow: one payout a unit, neither part below nothing. At or below the low
/// level the high side is paid nothing, and at or above the high level the low side is. For
/// every size, value and pair of levels, with the rule's own multiplication and division:
/// nothing stands in for them, and neither overflows.
#[kani::proof]
fn a_slope_splits_exactly_the_escrow_of_its_units() {
    let (units, value, low, high): (i64, i64, i64, i64) =
        (kani::any(), kani::any(), kani::any(), kani::any());
    if let Ok(parts) = kpi::slope(units, value, low, high) {
        kani::cover!(parts.high > 0 && parts.low > 0);
        kani::cover!(value > high && units == MAX_UNITS);
        assert!((1..=MAX_UNITS).contains(&units));
        assert!(0 <= low && low < high && value >= 0);
        let escrow = units as i128 * PAYOUT as i128;
        assert!(parts.high >= 0 && parts.low >= 0);
        assert!(parts.high as i128 <= escrow && parts.low as i128 <= escrow);
        assert!(parts.high as i128 + parts.low as i128 == escrow);
        assert!(value > low || parts.high == 0);
        assert!(value < high || parts.low == 0);
    }
}

/// What the division of a slope's split was last asked, and what it answered: whether it has
/// been asked, the escrow, what was above the low level, the width, and the answer.
static SHARE_ASKED: AtomicBool = AtomicBool::new(false);
static SHARE_OF: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
static SHARE_ANSWER: Kept = Kept::new();

/// What `kpi::share` gives, as far as this matters: for one escrow and one width, a share that
/// does not fall as what is above the low level rises. That is a lemma of `proofs/kpi.smt2`,
/// of the real division, for every whole number. Beyond that, anything at all.
fn a_share_that_does_not_fall(total: u64, above: u64, width: u64) -> u128 {
    let share: u128 = kani::any();
    let asked = [total, above, width];
    if SHARE_ASKED.load(Ordering::Relaxed)
        && SHARE_OF[0].load(Ordering::Relaxed) == total
        && SHARE_OF[2].load(Ordering::Relaxed) == width
    {
        let (above_before, share_before) = (
            SHARE_OF[1].load(Ordering::Relaxed),
            SHARE_ANSWER.get() as u128,
        );
        kani::assume(above < above_before || share >= share_before);
        kani::assume(above > above_before || share <= share_before);
    }
    SHARE_ASKED.store(true, Ordering::Relaxed);
    for at in 0..3 {
        SHARE_OF[at].store(asked[at], Ordering::Relaxed);
    }
    SHARE_ANSWER.put(share as i128);
    share
}

/// The high side's part of a slope does not fall as the value rises, and so the low side's
/// part does not rise: for every size, every pair of levels and every two values, the one at
/// or above the other. The rule's own part of that is proved here: holding the value between
/// the levels, the two ends that take no division, and the hold of the share to the escrow.
/// That a division rounded down does not fall as what it divides rises is the lemma of
/// `proofs/kpi.smt2` the stub states.
#[kani::proof]
#[kani::stub(crate::kpi::share, a_share_that_does_not_fall)]
fn the_high_side_of_a_slope_does_not_fall_as_the_value_rises() {
    let (units, low, high): (i64, i64, i64) = (kani::any(), kani::any(), kani::any());
    let (lower, higher): (i64, i64) = (kani::any(), kani::any());
    kani::assume(lower <= higher);
    let (at_lower, at_higher) = (
        kpi::slope(units, lower, low, high),
        kpi::slope(units, higher, low, high),
    );
    if let (Ok(at_lower), Ok(at_higher)) = (at_lower, at_higher) {
        kani::cover!(at_lower.high > 0 && at_lower.high < at_higher.high && at_higher.low > 0);
        kani::cover!(lower < low && higher > high);
        assert!(at_lower.high <= at_higher.high);
        assert!(at_lower.low >= at_higher.low);
    }
}

/// What is true of every contract the program holds: what `Contract::of` makes true
/// (`a_listed_contract_is_well_formed`) and every rule keeps true, which each harness below
/// asserts of what it leaves.
fn well_formed(contract: &Contract) -> bool {
    (1..=MAX_EPOCHS as u8).contains(&contract.epochs)
        && contract
            .first_epoch
            .checked_add(contract.epochs as u64)
            .is_some()
        && (1..=MAX_LEVELS as u8).contains(&contract.level_count)
        && (contract.kind == Kind::Levels || contract.level_count == 2)
        && contract.levels[0] >= 0
        && (contract.level_count == 1 || contract.levels[0] < contract.levels[1])
        && contract.close_slot < contract.timeout_slot
        && contract.counted <= contract.epochs
        && contract.settled == (contract.counted == contract.epochs)
        && contract.sum >= 0
        && contract.open_units >= 0
}

fn any_kind() -> Kind {
    if kani::any() {
        Kind::Slope
    } else {
        Kind::Levels
    }
}

/// A contract as the program can hold one, with any count of open units up to a bound far
/// past what the escrow could ever hold.
fn any_contract() -> Contract {
    let contract = Contract {
        kind: any_kind(),
        first_epoch: kani::any(),
        epochs: kani::any(),
        levels: kani::any(),
        level_count: kani::any(),
        close_slot: kani::any(),
        timeout_slot: kani::any(),
        counted: kani::any(),
        sum: kani::any(),
        settled: kani::any(),
        outcome: kani::any(),
        open_units: kani::any(),
    };
    kani::assume(well_formed(&contract));
    kani::assume(contract.open_units <= i64::MAX / PAYOUT);
    contract
}

/// The contract with its open units as they were: what a rule that moves only those leaves.
fn but_open(contract: &Contract, open_units: i64) -> Contract {
    Contract {
        open_units,
        ..*contract
    }
}

/// A contract is well formed when it is listed, with nothing counted and nothing open: for
/// either kind, every window, every one or two levels and every pair of slots. A slope has
/// two levels and two sides.
#[kani::proof]
#[kani::unwind(20)]
fn a_listed_contract_is_well_formed() {
    let levels: [i64; MAX_LEVELS] = kani::any();
    let count: usize = kani::any();
    kani::assume(count <= MAX_LEVELS);
    let kind = any_kind();
    let made = Contract::of(
        kind,
        kani::any(),
        kani::any(),
        &levels[..count],
        kani::any(),
        kani::any(),
    );
    if let Ok(contract) = made {
        kani::cover!(contract.level_count == 2 && kind == Kind::Levels);
        kani::cover!(kind == Kind::Slope && contract.epochs == MAX_EPOCHS as u8);
        assert!(well_formed(&contract) && count >= 1 && contract.kind == kind);
        assert!(kind == Kind::Levels || (count == 2 && contract.sides() == 2));
        assert!(contract.counted == 0 && contract.sum == 0 && contract.open_units == 0);
        assert!(!contract.settled && contract.level_count as usize == count);
        assert!(contract.levels[0] == levels[0]);
        assert!(count == 1 || contract.levels[1] == levels[1]);
    }
}

fn any_stake() -> Stake {
    Stake {
        side: kani::any(),
        units: kani::any(),
        taker_paid: kani::any(),
        maker_locked: kani::any(),
    }
}

/// What `kpi::enter_as` returns, by `an_entry_adds_exactly_one_payout_a_unit` and
/// `an_entry_into_a_slope_adds_exactly_one_payout_a_unit`: a refusal, or two amounts above
/// nothing that make exactly one payout a unit.
fn any_entry(
    _kind: Kind,
    units: i64,
    _price: i64,
    _fee_bps: u16,
) -> Result<kpi::Entry, kpi::Error> {
    if kani::any() || !(1..=MAX_UNITS).contains(&units) {
        return Err(kpi::Error::BadSize);
    }
    let (taker, fee): (i64, i64) = (kani::any(), kani::any());
    kani::assume(0 < taker && taker < units * PAYOUT && fee >= 0);
    Ok(kpi::Entry {
        taker,
        maker: units * PAYOUT - taker,
        fee,
    })
}

/// An entry keeps the escrow at one payout for every open unit: the contract's open units and
/// the taker's stake both grow by the units entered, and the stake by exactly what each side
/// put into the escrow, which together is one payout for each of those units
/// (`an_entry_adds_exactly_one_payout_a_unit`). Entries stop at the contract's close, a side
/// is one the contract has, and an entry that is refused changes nothing. For every
/// contract of either kind, stake, size, price and slot.
#[kani::proof]
#[kani::stub(crate::kpi::enter_as, any_entry)]
fn an_entry_keeps_one_payout_for_every_open_unit() {
    let (before, held) = (any_contract(), any_stake());
    let (mut contract, mut stake) = (before, held);
    let (units, slot): (i64, u64) = (kani::any(), kani::any());
    match contract.enter(&mut stake, units, kani::any(), kani::any(), slot) {
        Ok(entry) => {
            kani::cover!(held.units > 0);
            kani::cover!(before.kind == Kind::Slope && stake.side == 1);
            assert!(before.kind == Kind::Levels || stake.side < 2);
            assert!(entry.taker as i128 + entry.maker as i128 == units as i128 * PAYOUT as i128);
            assert!(contract.open_units == before.open_units + units && units > 0);
            assert!(stake.units == held.units + units && stake.side == held.side);
            assert!(stake.taker_paid == held.taker_paid + entry.taker);
            assert!(stake.maker_locked == held.maker_locked + entry.maker);
            assert!(!before.settled && slot < before.close_slot && stake.side < before.sides());
            assert!(but_open(&contract, before.open_units) == before);
            assert!(well_formed(&contract));
        }
        Err(_) => assert!(contract == before && stake == held),
    }
}

/// What `kpi::slope` returns, by `a_slope_splits_exactly_the_escrow_of_its_units`: a refusal,
/// or two parts, neither below nothing, that make exactly one payout a unit.
fn any_split(units: i64, _value: i64, _low: i64, _high: i64) -> Result<kpi::Split, kpi::Error> {
    if kani::any() || !(1..=MAX_UNITS).contains(&units) {
        return Err(kpi::Error::BadSize);
    }
    let high: i64 = kani::any();
    kani::assume(0 <= high && high <= units * PAYOUT);
    Ok(kpi::Split {
        high,
        low: units * PAYOUT - high,
    })
}

/// A claim pays out exactly what the escrow holds for a stake: one payout for each of its
/// units, which is what its two sides put in, and only once the contract has settled. By
/// levels the whole of it goes to one side, the taker if their side is the outcome and the
/// maker if not. On a slope the taker is paid their side's part of the split and the maker
/// the other, neither below nothing (`a_slope_splits_exactly_the_escrow_of_its_units`). The
/// contract's open units fall by the stake's, so the escrow stays at one payout for every
/// open unit. A stake that does not hold one payout a unit is refused, and a refusal changes
/// nothing. For every contract of either kind and every stake.
#[kani::proof]
#[kani::stub(crate::kpi::slope, any_split)]
fn a_claim_pays_out_exactly_what_the_escrow_holds() {
    let (before, stake) = (any_contract(), any_stake());
    let mut contract = before;
    match contract.claim(&stake) {
        Ok(paid) => {
            kani::cover!(paid.to_taker > 0);
            kani::cover!(paid.to_maker > 0);
            kani::cover!(before.kind == Kind::Slope && paid.to_taker > 0 && paid.to_maker > 0);
            let out = paid.to_taker as i128 + paid.to_maker as i128;
            assert!(before.settled && stake.units > 0);
            assert!(out == stake.units as i128 * PAYOUT as i128);
            assert!(out == stake.taker_paid as i128 + stake.maker_locked as i128);
            assert!(contract.open_units == before.open_units - stake.units);
            assert!(paid.to_taker >= 0 && paid.to_maker >= 0);
            if before.kind == Kind::Levels {
                assert!(paid.to_taker == 0 || paid.to_maker == 0);
                assert!((paid.to_maker == 0) == (stake.side == before.outcome));
            } else {
                assert!(stake.side < 2);
            }
            assert!(but_open(&contract, before.open_units) == before);
            assert!(well_formed(&contract));
        }
        Err(_) => assert!(contract == before),
    }
}

/// A refund returns to each side exactly what it put in, which together is one payout for
/// each of the stake's units, and only once the contract's time has run out unsettled. The
/// contract's open units fall by the stake's. A refusal changes nothing. For every contract,
/// stake and slot.
#[kani::proof]
fn a_refund_returns_exactly_what_each_side_put_in() {
    let (before, stake) = (any_contract(), any_stake());
    let slot: u64 = kani::any();
    let mut contract = before;
    match contract.refund(&stake, slot) {
        Ok(paid) => {
            kani::cover!(paid.to_taker > 0 && paid.to_maker > 0);
            let out = paid.to_taker as i128 + paid.to_maker as i128;
            assert!(!before.settled && slot >= before.timeout_slot && stake.units > 0);
            assert!((paid.to_taker, paid.to_maker) == (stake.taker_paid, stake.maker_locked));
            assert!(out == stake.units as i128 * PAYOUT as i128);
            assert!(contract.open_units == before.open_units - stake.units);
            assert!(but_open(&contract, before.open_units) == before);
            assert!(well_formed(&contract));
        }
        Err(_) => assert!(contract == before),
    }
}

/// A contract settles only on the final observations of its own epochs, each once and in
/// order, and never once its time has run out: its value is their sum, and its outcome how
/// many of its levels that reaches. Counting moves nothing of the money. For every contract,
/// observation and slot.
#[kani::proof]
#[kani::unwind(20)]
fn a_contract_settles_on_the_sum_of_its_epochs() {
    let before = any_contract();
    let (made, slot) = (
        kpi::Final {
            epoch: kani::any(),
            value: kani::any(),
        },
        kani::any::<u64>(),
    );
    let mut contract = before;
    match contract.count(made, slot) {
        Ok(()) => {
            kani::cover!(contract.settled && contract.outcome == 2);
            kani::cover!(!contract.settled);
            assert!(!before.settled && slot < before.timeout_slot);
            assert!(made.epoch == before.first_epoch + before.counted as u64);
            assert!(contract.sum == before.sum + made.value && made.value >= 0);
            assert!(contract.counted == before.counted + 1);
            if contract.settled {
                // how many of its rising levels the sum reaches
                assert!((contract.outcome >= 1) == (contract.sum >= contract.levels[0]));
                if contract.level_count == 2 {
                    assert!((contract.outcome == 2) == (contract.sum >= contract.levels[1]));
                } else {
                    assert!(contract.outcome <= 1);
                }
            }
            assert!(well_formed(&contract));
            assert!(contract.open_units == before.open_units);
            assert!(
                (contract.close_slot, contract.timeout_slot)
                    == (before.close_slot, before.timeout_slot)
            );
        }
        Err(_) => assert!(contract == before),
    }
}
