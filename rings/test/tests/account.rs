//! A member's account note in the perps ring inside Helius's pool, on a localnet
//! (`docs/collateral_and_makers_spec.md`, section 14):
//!
//!  1. The ring program registers its ring with the pool.
//!  2. The member shields USDC into the pool's default ring, and opens their account from that
//!     note. The program registers the member's tag.
//!  3. The venue shields test USDC to the member, as a faucet would: a plain note of the ring.
//!     The member funds their account with it: two notes in, one out.
//!  4. The member withdraws into a plain note of the ring, and then out of the pool to a fresh
//!     token account.
//!
//! Each account note is spent by the next step, which shows the pool holds it with its list.
//!
//! Along the way the ring refuses a second account for the same member, a deposit that names
//! ring data, a proof sent under another instruction, and a member's own transaction sent with
//! no proof of the ring's, which is what the first ring's Transfer forwarded. The compute and
//! sizes are written to `build/account.json`.

use std::path::PathBuf;

use anyhow::{anyhow, ensure, Result};
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use solana_signer::Signer;
use spr_client::Rpc;
use spr_interface::pda;
use spr_keypair::random_blinding;
use spr_program::instruction::{
    CreateSplInterface, DepositAsset, DepositSplAccounts, RingTransact, TransactInterfaceTransferAccounts,
    TransactSplWithdrawalAccounts,
};
use spr_program_test::fixture;
use spr_test_utils::utxo::ProofKeys;
use spr_transaction::{instructions::transact::SettlementTransfer, Mint};
use whether_perps_ring::{error::RingError, state::member, tag};
use whether_perps_ring_sdk as sdk;
use whether_perps_ring_test::{
    address, ata, compact, create_ata, create_usdc, member_input, mint_usdc, ring_transaction, shielded,
    steps::{account_of, asset_id, cost, deposit, expect_no_such_instruction, expect_refused, leaf_of},
    token_balance, untraced_tag, Localnet, Rail, TOKEN_PROGRAM,
};

/// The perps program the ring's config names. Nothing here calls it.
const PERPS_PROGRAM: Pubkey = Pubkey::from_str_const("7kMKedjYdAfB4JtX8zfj1sdP39mW66RefnngX6oQX7of");
const MEMBER_USDC: u64 = 500_000_000;
/// What the venue gives the member, as a faucet would.
const GIVEN: u64 = 50_000_000;
/// What the member moves into a plain note, and what they take out of the pool.
const INTO_A_NOTE: u64 = 30_000_000;
const TAKEN_OUT: u64 = 10_000_000;

fn here(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path)
}

#[test]
fn an_account_is_opened_funded_and_withdrawn_from_in_the_perps_ring() -> Result<()> {
    let ring_so = here("../target/deploy/whether_perps_ring.so");
    let net = Localnet::start("perps-ring-account", 3, &[(sdk::program_id(), &ring_so)])?;
    let payer = fixture::payer();
    let house = payer.pubkey();
    let member_key = fixture::actor(2);
    let member = shielded(&member_key)?;
    let member_address = member.shielded_address()?;
    let member_owner = member_address.owner_hash()?;
    let member_named = member_key.pubkey().to_bytes();
    let keys = ProofKeys(&[&member.nullifier_key]);
    let empty = sdk::list_hash(&sdk::empty_list())?;
    let mut report = serde_json::Map::new();

    // 1. USDC, and the ring program's config with its ring in the pool.
    let usdc = create_usdc(&net, &payer)?;
    let house_usdc = mint_usdc(&net, &payer, &usdc, &house, 10_000_000_000)?;
    mint_usdc(&net, &payer, &usdc, &member_key.pubkey(), MEMBER_USDC)?;
    net.send(&[sdk::initialize(house, PERPS_PROGRAM, usdc)], &payer, &[&payer])?;
    net.send(
        &[CreateSplInterface {
            authority: address(&house),
            mint: address(&usdc),
            token_program: address(&TOKEN_PROGRAM),
        }
        .instruction()],
        &payer,
        &[&payer],
    )?;
    let usdc_asset = Mint::new(address(&usdc), asset_id(&net, &usdc)?);
    let usdc_address = address(&usdc);
    let deadline = |net: &Localnet| -> Result<u64> { Ok(u64::try_from(net.now()? + 600)?) };

    // 2. The member's USDC: public into the pool's default ring, then their account opened from
    //    that note. The whole note becomes the account's balance.
    let (default_leaf, default_blinding) = deposit(
        &net,
        &member_key,
        &member_address,
        usdc_asset,
        ata(&member_key.pubkey(), &usdc, &TOKEN_PROGRAM),
        MEMBER_USDC,
    )?;
    let in_default = member_input(
        &member_address,
        &member.nullifier_key,
        usdc_asset,
        MEMBER_USDC,
        default_blinding,
        false,
        net.tree_id,
        default_leaf,
    )?;
    let mut outputs = vec![
        sdk::account_output(usdc_asset, MEMBER_USDC, member_address, empty)?,
        compact(),
    ];
    let open_inputs = ring_transaction(
        net.tree_id,
        &member,
        vec![in_default.clone()],
        &mut outputs,
        &[(member.get_recipient_request_view_tag(0)?, member.viewing_pubkey())],
        &house,
        deadline(&net)?,
        None,
    )?;
    let open_spp = net.prove_ring(&open_inputs, &keys, Rail::Anonymous(&member))?;
    let (witness, member_tag) = sdk::open_witness(
        &usdc_address,
        &in_default,
        &outputs[0],
        &member.signing_pubkey(),
        &member.nullifier_key,
        open_inputs.private_tx_blinding()?,
        net.tree_id,
        &open_spp.private_tx_hash,
    )?;
    ensure!(
        member_tag == sdk::member_tag(&member_owner, &member.nullifier_key)?,
        "the tag is the member's"
    );
    let open_proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("open proof: {e:?}"))?);
    let register = sdk::member_pda(&member_tag);
    ensure!(
        net.client.rpc().get_account(address(&register))?.is_none(),
        "the member is not registered before they open an account"
    );

    // refused: the account registered under a tag that is not the proof's
    let other_tag = sdk::member_tag(&member_owner, &sdk::authority_nullifier_key())?;
    expect_refused(
        net.send(
            &[sdk::open(house, net.tree, open_proof, other_tag, open_spp.clone())?],
            &payer,
            &[&payer],
        ),
        RingError::ProofVerificationFailed,
        "an account opened under another tag",
    )?;

    let signature = net.send(
        &[sdk::open(house, net.tree, open_proof, member_tag, open_spp)?],
        &payer,
        &[&payer],
    )?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the open indexed: {e:?}"))?;
    report.insert("open".into(), cost(&net, &signature)?);
    let registered = net
        .client
        .rpc()
        .get_account(address(&register))?
        .ok_or_else(|| anyhow!("the member's place in the register was not made"))?;
    ensure!(
        registered.owner == address(&sdk::program_id())
            && registered.data.len() == member::LEN
            && registered.data[0] == member::KIND,
        "the register holds the member's tag, under the ring program"
    );
    let account = account_of(&net, &member, usdc_asset, &outputs[0], empty)?;

    // 3. The venue shields test USDC to the member, as a faucet would: a plain note of the ring.
    let given_blinding = random_blinding();
    let spl = || {
        DepositAsset::Spl(DepositSplAccounts {
            mint: usdc_asset.asset,
            user_token: address(&house_usdc),
            token_program: address(&TOKEN_PROGRAM),
        })
    };
    // refused: a deposit that names ring data. It would write an account note with no proof.
    let mut forged = sdk::ring_deposit(spl(), &member_owner, GIVEN, &random_blinding(), untraced_tag())?;
    forged.ring_data_hash = empty;
    expect_refused(
        net.send(&[sdk::shield(net.tree, house, vec![forged])?], &payer, &[&payer]),
        RingError::RingDataInDeposit,
        "a deposit that names ring data",
    )?;
    let given = sdk::ring_deposit(spl(), &member_owner, GIVEN, &given_blinding, untraced_tag())?;
    net.send(&[sdk::shield(net.tree, house, vec![given])?], &payer, &[&payer])?;
    let plain_at = |leaf: u64| {
        member_input(
            &member_address,
            &member.nullifier_key,
            usdc_asset,
            GIVEN,
            given_blinding,
            true,
            net.tree_id,
            leaf,
        )
    };
    let plain = plain_at(leaf_of(&net, plain_at(0)?.utxo_hash)?)?;

    // refused: a second account for the same member, opened from the note they were given. The
    // proof is sound and its tag is the member's own, which is registered.
    let mut second = vec![
        sdk::account_output(usdc_asset, GIVEN, member_address, empty)?,
        compact(),
    ];
    let second_inputs = ring_transaction(
        net.tree_id,
        &member,
        vec![plain.clone()],
        &mut second,
        &[(member.get_recipient_request_view_tag(1)?, member.viewing_pubkey())],
        &house,
        deadline(&net)?,
        None,
    )?;
    let second_spp = net.prove_ring(&second_inputs, &keys, Rail::Anonymous(&member))?;
    let (second_witness, second_tag) = sdk::open_witness(
        &usdc_address,
        &plain,
        &second[0],
        &member.signing_pubkey(),
        &member.nullifier_key,
        second_inputs.private_tx_blinding()?,
        net.tree_id,
        &second_spp.private_tx_hash,
    )?;
    ensure!(second_tag == member_tag, "a member has one tag");

    // refused: the same transaction sent with no proof of the ring's, as the first ring's
    // Transfer forwarded a member's own transaction. The pool's proof is sound, and the pool
    // would write the note with the ring data its maker gave: a second account note. The
    // program takes none of the first ring's four instructions any more.
    for (gone, name) in [(1u8, "SetTerms"), (3, "Transfer"), (4, "Trade"), (5, "Close")] {
        let mut as_it_came = RingTransact {
            payer: house,
            input_trees: vec![net.tree],
            output_tree: net.tree,
            ring_program_id: sdk::program_id(),
            owner_signers: Vec::new(),
            interface_transfer_accounts: Vec::new(),
            data: second_spp.clone(),
        }
        .instruction();
        as_it_came.data[0] = gone;
        expect_no_such_instruction(
            net.send(&[as_it_came], &payer, &[&payer]),
            &format!("a member's own transaction sent as the first ring's {name}"),
        )?;
    }
    let second_proof = sdk::proof_of(&second_witness.prove().map_err(|e| anyhow!("open proof: {e:?}"))?);
    expect_refused(
        net.send(
            &[sdk::open(house, net.tree, second_proof, second_tag, second_spp)?],
            &payer,
            &[&payer],
        ),
        RingError::AlreadyRegistered,
        "a second account for the same member",
    )?;

    // The member funds their account with the note: two notes of theirs in, the account out.
    let mut outputs = vec![
        sdk::account_output(usdc_asset, MEMBER_USDC + GIVEN, member_address, empty)?,
        compact(),
    ];
    let fund_inputs = ring_transaction(
        net.tree_id,
        &member,
        vec![account.clone(), plain.clone()],
        &mut outputs,
        &[(member.get_recipient_request_view_tag(2)?, member.viewing_pubkey())],
        &house,
        deadline(&net)?,
        None,
    )?;
    let fund_spp = net.prove_ring(&fund_inputs, &keys, Rail::Anonymous(&member))?;
    let witness = sdk::fund_witness(
        &usdc_address,
        &account,
        &plain,
        &outputs[0],
        fund_inputs.private_tx_blinding()?,
        net.tree_id,
        &fund_spp.private_tx_hash,
    )?;
    let fund_proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("fund proof: {e:?}"))?);

    // refused: the fund's proof sent as a withdrawal
    let mut as_withdrawal = sdk::fund(house, net.tree, fund_proof, fund_spp.clone())?;
    as_withdrawal.data[0] = tag::WITHDRAW;
    expect_refused(
        net.send(&[as_withdrawal], &payer, &[&payer]),
        RingError::ProofVerificationFailed,
        "a fund's proof sent as a withdrawal",
    )?;

    let signature = net.send(&[sdk::fund(house, net.tree, fund_proof, fund_spp)?], &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the fund indexed: {e:?}"))?;
    ensure!(!net.names(&signature, &member_named)?, "funding names the member");
    report.insert("fund".into(), cost(&net, &signature)?);
    let account = account_of(&net, &member, usdc_asset, &outputs[0], empty)?;
    ensure!(
        account.utxo.amount == MEMBER_USDC + GIVEN,
        "the account holds both notes"
    );

    // 4. A withdrawal into a plain note of the ring.
    let mut outputs = vec![
        sdk::account_output(usdc_asset, MEMBER_USDC + GIVEN - INTO_A_NOTE, member_address, empty)?,
        sdk::member_output(usdc_asset, INTO_A_NOTE, member_address)?,
    ];
    let take_inputs = ring_transaction(
        net.tree_id,
        &member,
        vec![account.clone()],
        &mut outputs,
        &[
            (member.get_recipient_request_view_tag(3)?, member.viewing_pubkey()),
            (member.get_recipient_request_view_tag(4)?, member.viewing_pubkey()),
        ],
        &house,
        deadline(&net)?,
        None,
    )?;
    let take_spp = net.prove_ring(&take_inputs, &keys, Rail::Anonymous(&member))?;
    let witness = sdk::withdraw_witness(
        &usdc_address,
        &account,
        &outputs[0],
        Some(&outputs[1]),
        take_inputs.private_tx_blinding()?,
        net.tree_id,
        &take_spp.private_tx_hash,
    )?;
    let take_proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("withdraw proof: {e:?}"))?);
    let signature = net.send(
        &[sdk::withdraw(house, net.tree, take_proof, take_spp, Vec::new())?],
        &payer,
        &[&payer],
    )?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the withdrawal indexed: {e:?}"))?;
    ensure!(!net.names(&signature, &member_named)?, "a withdrawal names the member");
    report.insert("withdraw_to_a_note".into(), cost(&net, &signature)?);
    ensure!(
        leaf_of(&net, outputs[1].hash(net.tree_id)?)? > 0,
        "the pool holds the plain note the member took"
    );
    let account = account_of(&net, &member, usdc_asset, &outputs[0], empty)?;

    // And one out of the pool, to a fresh token account, the house relaying.
    let fresh = Keypair::new();
    let fresh_usdc = ata(&fresh.pubkey(), &usdc, &TOKEN_PROGRAM);
    net.send(
        &[create_ata(&house, &fresh.pubkey(), &usdc, &TOKEN_PROGRAM)],
        &payer,
        &[&payer],
    )?;
    let left = MEMBER_USDC + GIVEN - INTO_A_NOTE - TAKEN_OUT;
    let mut outputs = vec![sdk::account_output(usdc_asset, left, member_address, empty)?, compact()];
    let exit_inputs = ring_transaction(
        net.tree_id,
        &member,
        vec![account.clone()],
        &mut outputs,
        &[(member.get_recipient_request_view_tag(5)?, member.viewing_pubkey())],
        &house,
        deadline(&net)?,
        Some(SettlementTransfer::Spl {
            mint: address(&usdc),
            is_deposit: false,
            amount: TAKEN_OUT,
            user_spl_token: address(&fresh_usdc),
        }),
    )?;
    let exit_spp = net.prove_ring(&exit_inputs, &keys, Rail::Anonymous(&member))?;
    let witness = sdk::withdraw_witness(
        &usdc_address,
        &account,
        &outputs[0],
        None,
        exit_inputs.private_tx_blinding()?,
        net.tree_id,
        &exit_spp.private_tx_hash,
    )?;
    let exit_proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("withdraw proof: {e:?}"))?);
    let withdrawal = TransactInterfaceTransferAccounts::SplWithdrawal(TransactSplWithdrawalAccounts {
        mint: usdc,
        spl_interface: pda::spl_interface(&usdc),
        user_token_account: fresh_usdc,
        token_program: TOKEN_PROGRAM,
    });
    let signature = net.send(
        &[sdk::withdraw(house, net.tree, exit_proof, exit_spp, vec![withdrawal])?],
        &payer,
        &[&payer],
    )?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the exit indexed: {e:?}"))?;
    ensure!(
        token_balance(&net, &fresh_usdc)? == TAKEN_OUT,
        "the fresh account holds what the member took out"
    );
    ensure!(
        !net.names(&signature, &member_named)?,
        "a withdrawal out of the pool names the member"
    );
    report.insert("withdraw_out_of_the_pool".into(), cost(&net, &signature)?);
    let account = account_of(&net, &member, usdc_asset, &outputs[0], empty)?;
    ensure!(
        account.utxo.amount == left,
        "the account holds what is left: {}",
        account.utxo.amount
    );

    std::fs::create_dir_all(here("../build"))?;
    std::fs::write(here("../build/account.json"), serde_json::to_vec_pretty(&report)?)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
