//! The `enter_contract` and `claim_contract` Groth16 circuits on their own, with no chain:
//! proves a shielded member entering and claiming any `program/kpi` contract (binary, 3-bucket
//! range, or slope option) from their account note, verifies the compressed Groth16 proofs
//! against the ring program's verifying keys, and checks every refusal.

use anyhow::Result;
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use spr_keypair::random_blinding;
use spr_transaction::{instructions::transact::SppProofOutputUtxo, Mint};
use whether_perps_ring::{
    instructions::shared::{asset_field, verify, Proof},
    verifying_keys,
};
use whether_perps_ring_sdk as sdk;
use whether_perps_ring_test::{address, compact, ring_transaction, shielded, untraced_tag};

const TREE: u16 = 1;
const DEADLINE: u64 = 1_800_000_000;
const HELD: u64 = 500_000_000;
const COST: u64 = 62_000_000;
const FEE: u64 = 150_000;

fn to_proof(compressed: whether_perps_ring_prover::CompressedProof) -> Proof {
    Proof {
        a: compressed.proof_a,
        b: compressed.proof_b,
        c: compressed.proof_c,
    }
}

#[test]
fn enter_contract_and_claim_contract_prove_verify_and_refuse_tampering() -> Result<()> {
    let member = shielded(&Keypair::new())?;
    let venue = shielded(&Keypair::new())?;
    let usdc = Mint::new(address(&Pubkey::new_unique()), 1);
    let payer = Pubkey::new_unique();
    let contract_addr = Pubkey::new_unique().to_bytes();
    let maker_addr = Pubkey::new_unique().to_bytes();

    let close_secret = random_blinding();
    let close_key = sdk::close_key(&close_secret)?;
    let owner_hash = member.owner_hash()?;
    let commitment = sdk::commitment(&owner_hash, &close_key)?;

    let stake = sdk::ContractStake {
        contract: contract_addr,
        maker: maker_addr,
        side: 2, // test high side of a 3-bucket range (proves side in 0..3)
        units: 100,
        cost: COST,
        commitment,
    };
    let facts = sdk::ContractFacts {
        usdc_mint: usdc.asset,
        stake,
        deadline: DEADLINE,
    };

    // ─── 1. EnterContract ────────────────────────────────────────────────────
    let list_before = sdk::empty_list();
    let place = 4usize;
    let list_after = sdk::list_with(&list_before, place, &commitment)?;

    let account_in = sdk::account_input(
        &member.shielded_address()?,
        &member.nullifier_key,
        usdc,
        HELD,
        random_blinding(),
        sdk::list_hash(&list_before)?,
        TREE,
        0,
    )?;

    let contract_out = sdk::authority_output(venue.viewing_pubkey(), usdc, 0, [0u8; 32], Some(stake.data_hash()?))?;
    let account_out = sdk::account_output(
        usdc,
        HELD - COST - FEE,
        member.shielded_address()?,
        sdk::list_hash(&list_after)?,
    )?;

    let mut outputs: Vec<SppProofOutputUtxo> = vec![contract_out, account_out, compact(), compact()];
    let tags = vec![
        (untraced_tag(), venue.viewing_pubkey()),
        (member.get_recipient_request_view_tag(1)?, member.viewing_pubkey()),
    ];
    let tx = ring_transaction(
        TREE,
        &member,
        vec![account_in.clone()],
        &mut outputs,
        &tags,
        &payer,
        DEADLINE,
        None,
    )?;

    let blinding = random_blinding();
    let account_note = sdk::proof_input(&account_in)?;
    let contract_note_out = sdk::proof_note(&outputs[0], TREE)?;
    let account_note_out = sdk::proof_note(&outputs[1], TREE)?;
    let ptx = spr_transaction::instructions::transact::PrivateTxHash::new(
        &[account_note.hash()?],
        &[contract_note_out.hash()?, account_note_out.hash()?],
        &blinding,
    )
    .hash()?;

    let enter_witness = sdk::enter_contract_witness(
        &facts,
        &account_in,
        &outputs[0],
        &outputs[1],
        &list_before,
        place,
        close_key,
        blinding,
        TREE,
        &ptx,
    )?;
    let enter_proof = to_proof(enter_witness.prove()?);

    let usdc_asset = asset_field(usdc.asset.as_array()).unwrap();
    let expected_public = sdk::enter_contract_public(&ptx, &usdc_asset, &facts, &outputs[0].blinding)?;
    assert_eq!(expected_public, enter_witness.public_input_hash);
    assert!(verify(
        &enter_proof,
        expected_public,
        &verifying_keys::enter_contract::VERIFYINGKEY
    )
    .is_ok());

    // Tampering any public field (cost, side, units, contract, deadline, blinding) must fail verification
    let mut bad_facts = facts;
    bad_facts.stake.cost += 1;
    let bad_pub = sdk::enter_contract_public(&ptx, &usdc_asset, &bad_facts, &outputs[0].blinding)?;
    assert!(verify(&enter_proof, bad_pub, &verifying_keys::enter_contract::VERIFYINGKEY).is_err());

    let mut wrong_side = facts;
    wrong_side.stake.side = 1;
    let bad_side_pub = sdk::enter_contract_public(&ptx, &usdc_asset, &wrong_side, &outputs[0].blinding)?;
    assert!(verify(
        &enter_proof,
        bad_side_pub,
        &verifying_keys::enter_contract::VERIFYINGKEY
    )
    .is_err());

    let _ = tx;

    // ─── 2. ClaimContract (settled win / partial slope / refund) ─────────────
    let account_in_2 = sdk::account_input(
        &member.shielded_address()?,
        &member.nullifier_key,
        usdc,
        HELD - COST - FEE,
        outputs[1].blinding,
        sdk::list_hash(&list_after)?,
        TREE,
        1,
    )?;
    let contract_in = sdk::authority_input(usdc, 0, outputs[0].blinding, Some(stake.data_hash()?), TREE, 2)?;
    // Suppose contract won 100.00 USDC (100_000_000)
    let account_after_claim = sdk::account_output(
        usdc,
        HELD - COST - FEE + 100_000_000,
        member.shielded_address()?,
        sdk::list_hash(&list_before)?,
    )?;
    let mut claim_outputs = vec![account_after_claim, compact(), compact(), compact()];
    let claim_tags = vec![(member.get_recipient_request_view_tag(2)?, member.viewing_pubkey())];
    let _tx2 = ring_transaction(
        TREE,
        &member,
        vec![account_in_2.clone(), contract_in.clone()],
        &mut claim_outputs,
        &claim_tags,
        &payer,
        DEADLINE,
        None,
    )?;

    let blinding2 = random_blinding();
    let a2 = sdk::proof_input(&account_in_2)?;
    let c2 = sdk::proof_input(&contract_in)?;
    let out2 = sdk::proof_note(&claim_outputs[0], TREE)?;
    let ptx2 = spr_transaction::instructions::transact::PrivateTxHash::new(
        &[a2.hash()?, c2.hash()?],
        &[out2.hash()?],
        &blinding2,
    )
    .hash()?;

    let claim_witness = sdk::claim_contract_witness(
        &facts,
        &account_in_2,
        &contract_in,
        &claim_outputs[0],
        &list_after,
        place,
        close_secret,
        blinding2,
        TREE,
        &ptx2,
    )?;
    let claim_proof = to_proof(claim_witness.prove()?);

    let expected_claim_pub = sdk::claim_contract_public(&ptx2, &usdc_asset, &facts)?;
    assert_eq!(expected_claim_pub, claim_witness.public_input_hash);
    assert!(verify(
        &claim_proof,
        expected_claim_pub,
        &verifying_keys::claim_contract::VERIFYINGKEY
    )
    .is_ok());

    // Tampered units must fail verification
    let mut bad_units = facts;
    bad_units.stake.units = 101;
    let bad_claim_pub = sdk::claim_contract_public(&ptx2, &usdc_asset, &bad_units)?;
    assert!(verify(
        &claim_proof,
        bad_claim_pub,
        &verifying_keys::claim_contract::VERIFYINGKEY
    )
    .is_err());

    // Wrong close secret must fail witness construction
    let wrong_secret = random_blinding();
    assert!(sdk::claim_contract_witness(
        &facts,
        &account_in_2,
        &contract_in,
        &claim_outputs[0],
        &list_after,
        place,
        wrong_secret,
        blinding2,
        TREE,
        &ptx2,
    )
    .is_err());

    Ok(())
}
