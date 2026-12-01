//! The privacy ring entry points of `program/kpi` on LiteSVM: SetRing, EnterRing, ClaimRing
//! (binaries, 3-bucket ranges, and slope options) and RefundRing, plus every unauthorized or
//! tampered refusal.

mod common;

use common::*;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_kpi::instruction::Quote;
use whether_kpi::KpiError;
use whether_program_core::kpi::{enter_as, slope, Kind, PAYOUT};

const BINARY: Named = Named {
    first_epoch: 10,
    epochs: 2,
    levels: [1_000 * USDC, 0],
    level_count: 1,
    kind: 0,
    number: 0,
};

const SLOPE: Named = Named {
    first_epoch: 10,
    epochs: 2,
    levels: [800 * USDC, 1_200 * USDC],
    level_count: 2,
    kind: 1,
    number: 4,
};

const CLOSE: u64 = 1_000;
const TIMEOUT: u64 = 5_000;

fn parse_i64s(bytes: &[u8]) -> Vec<i64> {
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|chunk| i64::from_le_bytes(*chunk))
        .collect()
}

fn quote(side: u8, units: i64, price: i64, id: u64) -> Quote {
    Quote {
        side,
        units,
        price,
        last_slot: 900,
        id,
    }
}

fn setup_with_ring() -> (World, Keypair) {
    let mut w = World::live();
    let ring = Keypair::new();
    w.svm.airdrop(&ring.pubkey(), 10_000_000_000).unwrap();
    let _ = w.wallet(&ring.pubkey());
    let platform = w.platform.insecure_clone();
    ok(w.set_ring(&platform, Some(&ring.pubkey())));
    ok(w.list_contract(&platform, &BINARY, CLOSE, TIMEOUT));
    ok(w.list_contract(&platform, &SLOPE, CLOSE, TIMEOUT));
    (w, ring)
}

#[test]
fn set_ring_requires_platform_and_supports_update_and_clear() {
    let mut w = World::live();
    let platform = w.platform.insecure_clone();
    let other = w.other.insecure_clone();
    let ring = Keypair::new();
    let ring2 = Keypair::new();

    assert_eq!(
        failed(w.set_ring(&other, Some(&ring.pubkey()))),
        custom(KpiError::NotPlatform)
    );
    let zero = solana_address::Address::new_from_array([0u8; 32]);
    assert_eq!(
        failed(w.set_ring(&platform, Some(&zero))),
        custom(KpiError::ZeroKey)
    );
    ok(w.set_ring(&platform, Some(&ring.pubkey())));
    assert_eq!(w.ring_state().authority, Some(ring.pubkey().to_bytes()));

    // Update to a new authority
    ok(w.set_ring(&platform, Some(&ring2.pubkey())));
    assert_eq!(w.ring_state().authority, Some(ring2.pubkey().to_bytes()));

    // Disable ring
    ok(w.set_ring(&platform, None));
    assert_eq!(w.ring_state().authority, None);
}

#[test]
fn ring_enters_and_claims_binary_win_and_loss_with_exact_return_data() {
    let (mut w, ring) = setup_with_ring();
    let payer = w.other.insecure_clone();
    let house = w.house.pubkey();
    let till = w.wallet(&ring.pubkey());

    let q_yes = quote(1, 200, 620_000, 1);
    let q_no = quote(0, 100, 380_000, 2);

    let till_before = w.balance(&till);
    let pool_before = w.balance(&w.pool(&house));
    let treasury_before = w.balance(&w.treasury());

    // Enter 150 YES via ring (partial fill of 200 quote)
    let meta_yes = ok(w.enter_ring(&ring, &payer, &BINARY, 150, &q_yes));
    let expected_yes = enter_as(Kind::Levels, 150, 620_000, FEE_BPS).unwrap();
    assert_eq!(
        parse_i64s(&meta_yes.return_data.data),
        vec![
            expected_yes.taker,
            expected_yes.maker,
            expected_yes.fee,
            150,
            620_000,
        ]
    );
    // Replay of quote 1 must be refused
    assert_eq!(
        failed(w.enter_ring(&ring, &payer, &BINARY, 10, &q_yes)),
        second(KpiError::QuoteUsed)
    );

    // Enter 50 NO via ring
    let meta_no = ok(w.enter_ring(&ring, &payer, &BINARY, 50, &q_no));
    let expected_no = enter_as(Kind::Levels, 50, 380_000, FEE_BPS).unwrap();
    assert_eq!(
        parse_i64s(&meta_no.return_data.data),
        vec![
            expected_no.taker,
            expected_no.maker,
            expected_no.fee,
            50,
            380_000,
        ]
    );

    // Verify no per-member Stake account was created on program/kpi
    let binary_addr = w.contract(&BINARY);
    assert!(w
        .svm
        .get_account(&w.stake(&binary_addr, &ring.pubkey(), &house, 1))
        .is_none());
    w.escrow_is_whole(&BINARY);
    assert_eq!(
        w.balance(&till),
        till_before - expected_yes.taker - expected_yes.fee - expected_no.taker - expected_no.fee
    );
    assert_eq!(
        w.balance(&w.treasury()),
        treasury_before + expected_yes.fee + expected_no.fee
    );
    assert_eq!(
        w.balance(&w.pool(&house)),
        pool_before - expected_yes.maker - expected_no.maker
    );

    // Claiming before settlement is refused
    assert_eq!(
        failed(w.claim_ring(&ring, &BINARY, 1, 150, expected_yes.taker)),
        custom(KpiError::NotSettled)
    );

    // Settle BINARY at 1,100 USDC (>= 1,000 => YES wins)
    w.observe(10, 550 * USDC);
    w.observe(11, 550 * USDC);
    ok(w.settle(&BINARY));

    // Claim winning YES stake -> 150 USDC to till, 0 to pool
    let till_pre_claim = w.balance(&till);
    let pool_pre_claim = w.balance(&w.pool(&house));
    let win_meta = ok(w.claim_ring(&ring, &BINARY, 1, 150, expected_yes.taker));
    assert_eq!(
        parse_i64s(&win_meta.return_data.data),
        vec![150 * PAYOUT, 0]
    );
    assert_eq!(w.balance(&till), till_pre_claim + 150 * PAYOUT);
    assert_eq!(w.balance(&w.pool(&house)), pool_pre_claim);

    // Claim losing NO stake -> 0 to till, 50 USDC to pool
    let lose_meta = ok(w.claim_ring(&ring, &BINARY, 0, 50, expected_no.taker));
    assert_eq!(
        parse_i64s(&lose_meta.return_data.data),
        vec![0, 50 * PAYOUT]
    );
    assert_eq!(w.balance(&till), till_pre_claim + 150 * PAYOUT);
    assert_eq!(w.balance(&w.pool(&house)), pool_pre_claim + 50 * PAYOUT);
    assert_eq!(w.contract_state(&BINARY).state.open_units, 0);
    w.escrow_is_whole(&BINARY);
}

#[test]
fn ring_enters_and_claims_slope_option_with_partial_split() {
    let (mut w, ring) = setup_with_ring();
    let payer = w.other.insecure_clone();
    let house = w.house.pubkey();
    let till = w.wallet(&ring.pubkey());

    // Enter 100 units of high side (call spread 800..1200) at price 0.25
    let q = quote(1, 100, 250_000, 10);
    let meta = ok(w.enter_ring(&ring, &payer, &SLOPE, 100, &q));
    let expected = enter_as(Kind::Slope, 100, 250_000, FEE_BPS).unwrap();
    assert_eq!(
        parse_i64s(&meta.return_data.data),
        vec![expected.taker, expected.maker, expected.fee, 100, 250_000]
    );

    // Settle SLOPE at 900 USDC -> 25% of the 800..1200 band
    w.observe(10, 450 * USDC);
    w.observe(11, 450 * USDC);
    ok(w.settle(&SLOPE));

    let split = slope(100, 900 * USDC, 800 * USDC, 1_200 * USDC).unwrap();
    let till_before = w.balance(&till);
    let pool_before = w.balance(&w.pool(&house));
    let claim = ok(w.claim_ring(&ring, &SLOPE, 1, 100, expected.taker));
    assert_eq!(
        parse_i64s(&claim.return_data.data),
        vec![split.high, split.low]
    );
    assert_eq!(w.balance(&till), till_before + split.high);
    assert_eq!(w.balance(&w.pool(&house)), pool_before + split.low);
    assert_eq!(w.contract_state(&SLOPE).state.open_units, 0);
}

#[test]
fn ring_refunds_timed_out_contract_and_refuses_unauthorized_callers() {
    let (mut w, ring) = setup_with_ring();
    let payer = w.other.insecure_clone();
    let stranger = Keypair::new();
    w.svm.airdrop(&stranger.pubkey(), 10_000_000_000).unwrap();
    let _ = w.wallet(&stranger.pubkey());

    let q = quote(1, 100, 500_000, 20);
    // Stranger cannot call EnterRing
    assert_eq!(
        failed(w.enter_ring(&stranger, &payer, &BINARY, 100, &q)),
        second(KpiError::NotRing)
    );

    // Genuine ring enters
    ok(w.enter_ring(&ring, &payer, &BINARY, 100, &q));
    let expected = enter_as(Kind::Levels, 100, 500_000, FEE_BPS).unwrap();

    // Refund before timeout refused
    assert_eq!(
        failed(w.refund_ring(&ring, &BINARY, 1, 100, expected.taker)),
        custom(KpiError::NotRefundable)
    );

    // Warp past timeout
    w.svm.warp_to_slot(TIMEOUT);
    // Stranger cannot refund
    assert_eq!(
        failed(w.refund_ring(&stranger, &BINARY, 1, 100, expected.taker)),
        custom(KpiError::NotRing)
    );
    // Bad taker_paid refused
    assert_eq!(
        failed(w.refund_ring(&ring, &BINARY, 1, 100, 0)),
        custom(KpiError::BadAmount)
    );
    assert_eq!(
        failed(w.refund_ring(&ring, &BINARY, 1, 100, 100 * PAYOUT)),
        custom(KpiError::BadAmount)
    );

    // Genuine refund succeeds
    let till = w.wallet(&ring.pubkey());
    let house = w.house.pubkey();
    let till_before = w.balance(&till);
    let pool_before = w.balance(&w.pool(&house));
    let meta = ok(w.refund_ring(&ring, &BINARY, 1, 100, expected.taker));
    assert_eq!(
        parse_i64s(&meta.return_data.data),
        vec![expected.taker, expected.maker]
    );
    assert_eq!(w.balance(&till), till_before + expected.taker);
    assert_eq!(w.balance(&w.pool(&house)), pool_before + expected.maker);
    assert_eq!(w.contract_state(&BINARY).state.open_units, 0);
}
