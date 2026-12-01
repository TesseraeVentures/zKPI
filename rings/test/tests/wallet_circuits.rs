//! A member's wallet against the ring's circuits, with no chain
//! (`docs/collateral_and_makers_spec.md`, sections 14 to 16). Each request the wallet signs is
//! rebuilt as the venue rebuilds it, and the ring's proof is made from what the request carries
//! and nothing else. The proof must verify under the program's own key for that instruction. So
//! what a wallet sends is enough to prove, and the transaction it signed is one the circuits take.

use anyhow::{anyhow, ensure, Result};
use serde_json::{json, Value};
use solana_pubkey::Pubkey;
use spr_keypair::{ShieldedKeypair, SigningKey};
use whether_perps_ring::{
    instructions::shared::{verify, Proof, VerifyingKey},
    verifying_keys,
};
use whether_perps_ring_sdk as sdk;
use whether_perps_ring_wallet::{AccountWallet, Answer, Built, Instance, Parts, Quoted, Request, Seen, Side};

const NOW: u64 = 1_794_573_000;
const DEADLINE: u64 = NOW + 600;
const USDC: u64 = 1_000_000;
const PRICE: i64 = 1_000_000;

fn instance() -> Result<Instance> {
    let venue = ShieldedKeypair::from_keypair(SigningKey::from_ed25519_bytes(&[9u8; 32]))?;
    Ok(Instance {
        ring_program: sdk::program_id().to_string(),
        usdc_mint: Pubkey::new_from_array([3u8; 32]).to_string(),
        usdc_asset_id: 2,
        tree: Pubkey::new_from_array([4u8; 32]).to_string(),
        tree_id: 1,
        relayer: Pubkey::new_from_array([5u8; 32]).to_string(),
        venue_viewing_key: hex::encode(venue.viewing_pubkey().as_bytes()),
        till: Pubkey::new_from_array([8u8; 32]).to_string(),
    })
}

fn quote(side: Side, lots: u64, limit: i64) -> Value {
    let terms = Quoted {
        market: "dallas_tavg".into(),
        tenor: "1W".into(),
        number: 4,
        days: 7,
        maker: Pubkey::new_from_array([6u8; 32]).to_string(),
        side,
        lots,
        limit,
        sequence: 412,
        deadline: DEADLINE,
        point_value: 1_000_000,
        initial_per_lot: 8_000_000,
        maintenance_per_lot: 4_000_000,
        penalty_per_lot: 1_000_000,
        min_close_share: 200,
        min_left: 100,
        fee_per_lot: 100_000,
        funding_index: -250_000,
        token: "0a0b".into(),
    };
    json!({
        "market": terms.market, "tenor": terms.tenor,
        "side": if side == Side::Sell { "sell" } else { "buy" },
        "ring": terms.ring_json(),
    })
}

fn grant(amount: u64, fill: u8) -> Answer {
    let mut blinding = [fill; 32];
    blinding[0] = 0;
    Answer::Grant {
        amount,
        blinding: hex::encode(blinding),
        signature: "faucet-signature".into(),
    }
}

/// Says every note the wallet asks after is in the tree.
fn locate(wallet: &mut AccountWallet, from: u64) {
    let found: Vec<(String, u64)> = wallet
        .missing()
        .into_iter()
        .enumerate()
        .map(|(index, hash)| (hash, from + index as u64))
        .collect();
    wallet.located(&found);
}

fn err(error: impl core::fmt::Display) -> anyhow::Error {
    anyhow!("{error}")
}

/// Makes the ring's proof for a request from what the request carries, as the venue will, and
/// returns it with its public input and the key of the instruction it is for.
fn proved(instance: &Instance, built: &Built) -> Result<(Proof, [u8; 32], &'static VerifyingKey)> {
    let usdc = instance.usdc().map_err(err)?.asset;
    let tree = instance.tree_id;
    let transaction = &built.transaction;
    let blinding = transaction.private_tx_blinding()?;
    let pool_hash = transaction.padding_independent_private_tx_hash()?;
    let failed = |error| anyhow!("the proof: {error:?}");
    Ok(match &built.parts {
        Parts::Open { funding } => {
            let (witness, tag) = sdk::open_witness(
                &usdc,
                funding,
                built.account(),
                &built.owner.signing_pubkey,
                &built.nullifier_key,
                blinding,
                tree,
                &pool_hash,
            )?;
            ensure!(
                tag == sdk::member_tag(&built.owner.owner_hash()?, &built.nullifier_key)?,
                "the tag is the member's"
            );
            (
                sdk::proof_of(&witness.prove().map_err(failed)?),
                witness.public_input_hash,
                &verifying_keys::open::VERIFYINGKEY,
            )
        }
        Parts::Fund { account, funding } => {
            let witness = sdk::fund_witness(&usdc, account, funding, built.account(), blinding, tree, &pool_hash)?;
            (
                sdk::proof_of(&witness.prove().map_err(failed)?),
                witness.public_input_hash,
                &verifying_keys::fund::VERIFYINGKEY,
            )
        }
        Parts::Trade {
            terms,
            account,
            list,
            place,
            held,
            close_key,
            ..
        } => {
            let witness = sdk::open_position_witness(
                &sdk::OpenPositionFacts {
                    usdc_mint: usdc,
                    position: *held,
                    margin_per_lot: u64::try_from(terms.initial_per_lot)?,
                    deadline: terms.deadline,
                },
                account,
                built.position().ok_or_else(|| anyhow!("a trade writes its position"))?,
                built.account(),
                list,
                *place,
                *close_key,
                blinding,
                tree,
                &pool_hash,
            )?;
            (
                sdk::proof_of(&witness.prove().map_err(failed)?),
                witness.public_input_hash,
                &verifying_keys::open_position::VERIFYINGKEY,
            )
        }
        Parts::Close {
            terms,
            account,
            list,
            place,
            position,
            held,
            margin,
            close_secret,
            ..
        } => {
            let witness = sdk::close_position_witness(
                &sdk::ClosePositionFacts {
                    usdc_mint: usdc,
                    position: *held,
                    margin: *margin,
                    deadline: terms.deadline,
                },
                account,
                position,
                built.account(),
                list,
                *place,
                *close_secret,
                blinding,
                tree,
                &pool_hash,
            )?;
            (
                sdk::proof_of(&witness.prove().map_err(failed)?),
                witness.public_input_hash,
                &verifying_keys::close_position::VERIFYINGKEY,
            )
        }
        Parts::Margin {
            account,
            position,
            held,
            margin_before,
            margin_after,
            close_secret,
        } => {
            let witness = sdk::margin_witness(
                &sdk::MarginFacts {
                    usdc_mint: usdc,
                    position: *held,
                    margin_before: *margin_before,
                    margin_after: *margin_after,
                    deadline: transaction.external_data.expiry_unix_ts,
                },
                account,
                position,
                built
                    .position()
                    .ok_or_else(|| anyhow!("a change of margin writes its position"))?,
                built.account(),
                *close_secret,
                blinding,
                tree,
                &pool_hash,
            )?;
            (
                sdk::proof_of(&witness.prove().map_err(failed)?),
                witness.public_input_hash,
                &verifying_keys::margin::VERIFYINGKEY,
            )
        }
        Parts::Claim {
            account,
            list,
            place,
            settlement,
            close_secret,
            ..
        } => {
            let witness = sdk::claim_witness(
                &usdc,
                account,
                settlement,
                built.account(),
                list,
                *place,
                *close_secret,
                transaction.external_data.expiry_unix_ts,
                blinding,
                tree,
                &pool_hash,
            )?;
            (
                sdk::proof_of(&witness.prove().map_err(failed)?),
                witness.public_input_hash,
                &verifying_keys::claim::VERIFYINGKEY,
            )
        }
        Parts::Withdraw { account, .. } => {
            let witness = sdk::withdraw_witness(&usdc, account, built.account(), None, blinding, tree, &pool_hash)?;
            (
                sdk::proof_of(&witness.prove().map_err(failed)?),
                witness.public_input_hash,
                &verifying_keys::withdraw::VERIFYINGKEY,
            )
        }
    })
}

/// Rebuilds a request as the venue does, proves it, checks the proof under the program's key,
/// and tells the wallet it landed.
fn carry(instance: &Instance, wallet: &mut AccountWallet, request: &Request, what: &str) -> Result<Built> {
    // it reaches the venue as JSON
    let received: Request = serde_json::from_str(&serde_json::to_string(request)?)?;
    let built = received.rebuild(instance).map_err(err)?;
    let (proof, input, key) = proved(instance, &built)?;
    ensure!(
        verify(&proof, input, key).is_ok(),
        "the program's key does not accept the proof of {what}"
    );
    // and under the key of another instruction it is no proof
    let other = if std::ptr::eq(key, &verifying_keys::claim::VERIFYINGKEY) {
        &verifying_keys::fund::VERIFYINGKEY
    } else {
        &verifying_keys::claim::VERIFYINGKEY
    };
    ensure!(
        verify(&proof, input, other).is_err(),
        "the proof of {what} verifies under another instruction's key"
    );
    wallet
        .settle(&Answer::Done {
            id: built.id().map_err(err)?,
            landed: true,
            signature: None,
        })
        .map_err(err)?;
    Ok(built)
}

#[test]
fn every_request_a_wallet_signs_carries_what_the_rings_proof_needs() -> Result<()> {
    let instance = instance()?;
    let mut wallet = AccountWallet::create(instance.clone(), [7u8; 32]).map_err(err)?;

    // the account, made from one grant and added to from the next
    wallet.settle(&grant(500 * USDC, 1)).map_err(err)?;
    locate(&mut wallet, 11);
    let request = wallet.deposit(DEADLINE).map_err(err)?;
    carry(&instance, &mut wallet, &request, "an account opened")?;
    locate(&mut wallet, 12);
    wallet.settle(&grant(50 * USDC, 2)).map_err(err)?;
    locate(&mut wallet, 13);
    let request = wallet.deposit(DEADLINE).map_err(err)?;
    carry(&instance, &mut wallet, &request, "an account funded")?;
    locate(&mut wallet, 14);
    ensure!(wallet.balance() == 550 * USDC, "the account holds both grants");

    // a long of three lots, and a short of one beside it
    let entry = 100 * PRICE + 10_000;
    let request = wallet.trade(&quote(Side::Buy, 3_000, entry), NOW).map_err(err)?;
    let built = carry(&instance, &mut wallet, &request, "a position opened")?;
    ensure!(
        built.transaction.external_data.expiry_unix_ts == DEADLINE,
        "a trade runs out when its quote does"
    );
    locate(&mut wallet, 20);
    let request = wallet.trade(&quote(Side::Sell, 1_000, entry), NOW).map_err(err)?;
    carry(&instance, &mut wallet, &request, "a second position opened")?;
    locate(&mut wallet, 22);
    let (long, short) = (wallet.positions()[0].id.clone(), wallet.positions()[1].id.clone());
    ensure!(
        wallet.balance() == 550 * USDC - 32 * USDC - 400_000,
        "the account posted both margins and paid both fees"
    );

    // margin added to the long and taken out again
    let request = wallet.margin(&long, 29 * USDC, DEADLINE).map_err(err)?;
    carry(&instance, &mut wallet, &request, "margin added")?;
    locate(&mut wallet, 24);
    let request = wallet.margin(&long, 26 * USDC, DEADLINE).map_err(err)?;
    carry(&instance, &mut wallet, &request, "margin taken out")?;
    locate(&mut wallet, 26);

    // the long closed at a profit and the short at a loss, each from the place it holds
    let balance = wallet.balance();
    let request = wallet
        .close(&long, &quote(Side::Sell, 3_000, entry + 2 * PRICE), NOW)
        .map_err(err)?;
    carry(&instance, &mut wallet, &request, "a position closed at a profit")?;
    locate(&mut wallet, 28);
    ensure!(
        wallet.balance() == balance + 26 * USDC + 5_700_000,
        "the account took the margin back with the profit less the fee"
    );
    let balance = wallet.balance();
    let request = wallet
        .close(&short, &quote(Side::Buy, 1_000, entry + 2 * PRICE), NOW)
        .map_err(err)?;
    carry(&instance, &mut wallet, &request, "a position closed at a loss")?;
    locate(&mut wallet, 29);
    ensure!(
        wallet.balance() == balance + 8 * USDC - 2_100_000,
        "the account took the margin back less the loss and the fee"
    );

    // a position a keeper ended, and what was left claimed
    let request = wallet.trade(&quote(Side::Buy, 2_000, entry), NOW).map_err(err)?;
    carry(&instance, &mut wallet, &request, "a third position opened")?;
    locate(&mut wallet, 30);
    let ended = wallet.positions()[2].id.clone();
    let mut blinding = [5u8; 32];
    blinding[0] = 0;
    wallet
        .seen(
            &ended,
            &Seen::Ended {
                amount: 3_250_000,
                blinding: hex::encode(blinding),
                leaf: 32,
            },
        )
        .map_err(err)?;
    let balance = wallet.balance();
    let request = wallet.claim(&ended, DEADLINE).map_err(err)?;
    carry(&instance, &mut wallet, &request, "a settlement note claimed")?;
    ensure!(
        wallet.balance() == balance + 3_250_000,
        "the account took what the keeper left"
    );
    ensure!(
        wallet
            .account()
            .is_some_and(|account| account.list.iter().all(|place| *place == hex::encode([0u8; 32]))),
        "the list is empty once every position is closed or claimed"
    );

    // test USDC taken out of the account and out of the pool, to an address the member names
    locate(&mut wallet, 34);
    let balance = wallet.balance();
    let paid = Pubkey::new_from_array([21u8; 32]);
    let request = wallet.withdraw(40 * USDC, &paid.to_string(), DEADLINE).map_err(err)?;
    let built = carry(&instance, &mut wallet, &request, "a withdrawal")?;
    let Parts::Withdraw { token_account, .. } = &built.parts else {
        return Err(anyhow!("a withdrawal did not build as one"));
    };
    ensure!(
        *token_account == sdk::token_account(&paid, &Pubkey::new_from_array([3u8; 32])),
        "a withdrawal pays the token account of the address it names"
    );
    ensure!(
        built.transaction.external_data.interface_transfers.len() == 1,
        "a withdrawal has one public amount"
    );
    ensure!(
        wallet.balance() == balance - 40 * USDC,
        "the account holds what was not taken"
    );
    Ok(())
}
