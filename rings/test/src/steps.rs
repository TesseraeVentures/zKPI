//! Steps the localnet tests of the account note share: a public deposit, where a note sits in the
//! pool's tree, a member's account opened, a keeper's liquidation, and what a refusal looks like.

use anyhow::{anyhow, ensure, Result};
use serde_json::json;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use solana_signature::Signature;
use solana_signer::Signer;
use spr_client::Rpc;
use spr_interface::{pda, state::SplAssetRegistry};
use spr_keypair::random_blinding;
use spr_keypair::{ShieldedAddress, ShieldedKeypair};
use spr_program::instruction::{
    AssetDeposit, Deposit, DepositAsset, DepositSplAccounts, TransactInterfaceTransferAccounts,
    TransactSplWithdrawalAccounts,
};
use spr_test_utils::{
    test_validator_asserts::{wait_for_indexed_utxo, wait_for_merkle_proof},
    utxo::ProofKeys,
};
use spr_transaction::{
    instructions::transact::{SettlementTransfer, SppProofOutputUtxo},
    utxo::SppProofInputUtxo,
    Mint,
};
use whether_perps_ring::{
    error::RingError,
    instructions::{
        keeper::LiquidateIxData,
        position::{AdjustMarginIxData, OpenPositionIxData},
    },
};
use whether_perps_ring_sdk::{self as sdk, collateral};

use crate::{
    address, compact, member_input, ring_transaction, token_balance, untraced_tag, Localnet, Rail, TOKEN_PROGRAM,
};

/// A program's custom error code, as the RPC reports a failed simulation ("custom program error:
/// 0x1b7f") or the runtime an instruction error ("Custom(7039)").
pub fn custom_error(error: &anyhow::Error) -> Option<u32> {
    let text = format!("{error:?}");
    if let Some(at) = text.find("custom program error: 0x") {
        let hex: String = text[at + 24..].chars().take_while(char::is_ascii_hexdigit).collect();
        return u32::from_str_radix(&hex, 16).ok();
    }
    let at = text.find("Custom(")?;
    text[at + 7..].split(')').next()?.parse().ok()
}

/// Holds a send to the custom error `expected`, of any program.
pub fn expect_code(result: Result<Signature>, expected: u32, what: &str) -> Result<()> {
    match result {
        Ok(signature) => Err(anyhow!("{what}: expected error {expected}, but {signature} landed")),
        Err(error) => {
            ensure!(
                custom_error(&error) == Some(expected),
                "{what}: expected error {expected}, got {error:?}"
            );
            Ok(())
        }
    }
}

/// Holds a send to one of the ring's own refusals.
pub fn expect_refused(result: Result<Signature>, expected: RingError, what: &str) -> Result<()> {
    expect_code(result, expected as u32, what)
}

/// `instruction` with its data, after the tag, read as the program reads it, changed by `change`
/// and written back.
macro_rules! restate {
    ($instruction:expr, $change:expr) => {{
        let mut instruction = $instruction.clone();
        let (tag, rest) = instruction
            .data
            .split_first()
            .ok_or_else(|| anyhow!("an instruction with no data"))?;
        let mut data = wincode::deserialize(rest).map_err(|e| anyhow!("the instruction's data: {e:?}"))?;
        $change(&mut data);
        let mut bytes = vec![*tag];
        bytes.extend(wincode::serialize(&data).map_err(|e| anyhow!("the instruction's data: {e:?}"))?);
        instruction.data = bytes;
        Ok(instruction)
    }};
}

/// An OpenPosition that states something else of the note it writes than `instruction` does: how
/// a test tries an instruction whose words are not its note's.
pub fn restated_open(instruction: &Instruction, change: impl FnOnce(&mut OpenPositionIxData)) -> Result<Instruction> {
    restate!(instruction, change)
}

/// An AdjustMargin that states something else of the note it writes.
pub fn restated_margin(instruction: &Instruction, change: impl FnOnce(&mut AdjustMarginIxData)) -> Result<Instruction> {
    restate!(instruction, change)
}

/// A Liquidate or a Reduce that states something else of the note it writes.
pub fn restated_keeper(instruction: &Instruction, change: impl FnOnce(&mut LiquidateIxData)) -> Result<Instruction> {
    restate!(instruction, change)
}

/// Another value than `field`, for a commitment or a blinding stated that the note does not hold.
pub fn another(field: &[u8; 32]) -> [u8; 32] {
    let mut other = *field;
    other[31] ^= 1;
    other
}

/// Holds a send to the runtime's refusal of data the program takes as no instruction of its own:
/// no custom error, and the runtime's "invalid instruction data".
pub fn expect_no_such_instruction(result: Result<Signature>, what: &str) -> Result<()> {
    match result {
        Ok(signature) => Err(anyhow!("{what}: expected a refusal, but {signature} landed")),
        Err(error) => {
            let text = format!("{error:?}").to_lowercase();
            ensure!(
                custom_error(&error).is_none()
                    && (text.contains("invalid instruction data") || text.contains("invalidinstructiondata")),
                "{what}: expected the program to take it as no instruction, got {error:?}"
            );
            Ok(())
        }
    }
}

/// A mint's asset id in the pool.
pub fn asset_id(net: &Localnet, mint: &Pubkey) -> Result<u64> {
    let account = net
        .client
        .rpc()
        .get_account(pda::spl_asset_registry(&address(mint)))?
        .ok_or_else(|| anyhow!("no asset registry for {mint}"))?;
    Ok(SplAssetRegistry::from_account_bytes(&account.data)
        .map_err(|e| anyhow!("{e:?}"))?
        .asset_id)
}

/// A public deposit into the pool's default ring and the note it made, read back by its view tag:
/// the leaf it sits at and its blinding.
pub fn deposit(
    net: &Localnet,
    depositor: &Keypair,
    recipient: &ShieldedAddress,
    asset: Mint,
    token_account: Pubkey,
    amount: u64,
) -> Result<(u64, [u8; 32])> {
    let view_tag = recipient.confidential_view_tag()?;
    let ix = Deposit {
        tree: net.tree,
        depositor: address(&depositor.pubkey()),
        deposits: vec![AssetDeposit {
            asset: DepositAsset::Spl(DepositSplAccounts {
                mint: asset.asset,
                user_token: address(&token_account),
                token_program: address(&TOKEN_PROGRAM),
            }),
            view_tag,
            owner: recipient.owner_hash()?,
            amount,
            memo: None,
        }],
    }
    .instruction()?;
    let signature = net.send(&[ix], depositor, &[depositor])?;
    let indexed = wait_for_indexed_utxo(&net.client, view_tag, signature);
    let note = indexed
        .output_slot
        .proofless_output()
        .ok_or_else(|| anyhow!("the deposit's note is not proofless"))?;
    ensure!(
        note.amount == amount,
        "the deposit's note holds {} not {amount}",
        note.amount
    );
    Ok((indexed.output_slot.output_context.leaf_index, note.blinding))
}

/// Where a note sits in the pool's tree, once the indexer has it.
pub fn leaf_of(net: &Localnet, hash: [u8; 32]) -> Result<u64> {
    Ok(wait_for_merkle_proof(net.client.indexer(), net.tree, hash).leaf_index)
}

/// A landed transaction's cost, as the reports keep it.
pub fn cost(net: &Localnet, signature: &Signature) -> Result<serde_json::Value> {
    let (units, bytes) = net.cost(signature)?;
    Ok(json!({"compute_units": units, "transaction_bytes": bytes}))
}

/// The member's account note as the next step spends it: the output a step wrote, found in the
/// pool's tree. Finding it there, under its hash with this list, is what shows the pool holds an
/// account note and not a plain one.
pub fn account_of(
    net: &Localnet,
    member: &ShieldedKeypair,
    asset: Mint,
    written: &SppProofOutputUtxo,
    list: [u8; 32],
) -> Result<SppProofInputUtxo> {
    ensure!(
        written.ring_data_hash == Some(list),
        "the note written is not an account note with this list"
    );
    sdk::account_input(
        &member.shielded_address()?,
        &member.nullifier_key,
        asset,
        written.amount,
        written.blinding,
        list,
        net.tree_id,
        leaf_of(net, written.hash(net.tree_id)?)?,
    )
}

/// A member's account, opened from `amount` of their USDC: a public deposit into the pool's
/// default ring, then Open, sent by `payer`. Returns the account note.
pub fn open_account(
    net: &Localnet,
    payer: &Keypair,
    member_key: &Keypair,
    member: &ShieldedKeypair,
    asset: Mint,
    token_account: Pubkey,
    amount: u64,
) -> Result<SppProofInputUtxo> {
    let owner = member.shielded_address()?;
    let (leaf, blinding) = deposit(net, member_key, &owner, asset, token_account, amount)?;
    let funding = member_input(
        &owner,
        &member.nullifier_key,
        asset,
        amount,
        blinding,
        false,
        net.tree_id,
        leaf,
    )?;
    let empty = sdk::list_hash(&sdk::empty_list())?;
    let mut outputs = vec![sdk::account_output(asset, amount, owner, empty)?, compact()];
    let inputs = ring_transaction(
        net.tree_id,
        member,
        vec![funding.clone()],
        &mut outputs,
        &[(member.get_recipient_request_view_tag(0)?, member.viewing_pubkey())],
        &payer.pubkey(),
        u64::try_from(net.now()? + 600)?,
        None,
    )?;
    let spp = net.prove_ring(&inputs, &ProofKeys(&[&member.nullifier_key]), Rail::Anonymous(member))?;
    let (witness, tag) = sdk::open_witness(
        &asset.asset,
        &funding,
        &outputs[0],
        &member.signing_pubkey(),
        &member.nullifier_key,
        inputs.private_tx_blinding()?,
        net.tree_id,
        &spp.private_tx_hash,
    )?;
    let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("open proof: {e:?}"))?);
    let signature = net.send(
        &[sdk::open(payer.pubkey(), net.tree, proof, tag, spp)?],
        payer,
        &[payer],
    )?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the open indexed: {e:?}"))?;
    account_of(net, member, asset, &outputs[0], empty)
}

/// A keeper of the ring's positions, as a test stands in for one: who pays and sends, whose
/// viewing key the authority's notes are encrypted to, and the perps program's accounts.
pub struct Keeper<'a> {
    pub net: &'a Localnet,
    pub payer: &'a Keypair,
    pub viewer: &'a ShieldedKeypair,
    pub usdc: Pubkey,
    pub asset: Mint,
    pub perps: &'a sdk::CollateralAccounts,
}

/// A liquidation a keeper has made both proofs for: what the rules do, and the note it writes,
/// which is what is left of the position or the member's settlement note.
pub struct KeeperMade {
    pub instruction: Instruction,
    pub worked_out: collateral::Liquidation,
    pub written: SppProofOutputUtxo,
}

impl Keeper<'_> {
    fn account_data(&self, key: &Pubkey) -> Result<Vec<u8>> {
        Ok(self
            .net
            .client
            .rpc()
            .get_account(address(key))?
            .ok_or_else(|| anyhow!("no account {key}"))?
            .data)
    }

    /// Liquidates the position `held`, whose note has `blinding` and holds `margin`. The
    /// keeper's half of the penalty goes to `keeper_tokens`. The keeper is not the member: it
    /// needs the note's opening and nothing else.
    pub fn liquidate(
        &self,
        blinding: [u8; 32],
        held: &sdk::Held,
        margin: u64,
        keeper_tokens: Pubkey,
    ) -> Result<KeeperMade> {
        let net = self.net;
        let house = self.payer.pubkey();
        let worked_out = collateral::liquidation(
            held,
            margin,
            &self.account_data(&self.perps.terms)?,
            token_balance(net, &self.perps.insurance)?,
        )?;
        let data = held.data_hash()?;
        let hash = sdk::authority_input(self.asset, margin, blinding, Some(data), net.tree_id, 0)?.utxo_hash;
        let position_in = sdk::authority_input(
            self.asset,
            margin,
            blinding,
            Some(data),
            net.tree_id,
            leaf_of(net, hash)?,
        )?;
        // what the transaction writes: the rest of the position, or what the member is left
        let left = worked_out.left.map(|left| {
            (
                left.lots.unsigned_abs(),
                left.funding_entry,
                u64::try_from(left.margin).expect("a margin is not negative"),
            )
        });
        let owed = u64::try_from(worked_out.flows.to_trader)?;
        let (amount, data) = match left {
            Some((lots_left, funding_now, margin_left)) => (
                margin_left,
                sdk::Held {
                    lots: lots_left,
                    funding_entry: funding_now,
                    ..*held
                }
                .data_hash()?,
            ),
            None => (owed, sdk::end_hash(&held.commitment)?),
        };
        let mut outputs = vec![
            sdk::authority_output(
                self.viewer.viewing_pubkey(),
                self.asset,
                amount,
                random_blinding(),
                Some(data),
            )?,
            compact(),
        ];
        let crossing = u64::try_from(worked_out.out_of_the_notes)?;
        let settlement = (crossing > 0).then_some(SettlementTransfer::Spl {
            mint: address(&self.usdc),
            is_deposit: false,
            amount: crossing,
            user_spl_token: address(&self.perps.till),
        });
        let deadline = u64::try_from(net.now()? + 600)?;
        let inputs = ring_transaction(
            net.tree_id,
            self.viewer,
            vec![position_in.clone()],
            &mut outputs,
            &[(untraced_tag(), self.viewer.viewing_pubkey())],
            &house,
            deadline,
            settlement,
        )?;
        // no member's key: the authority's note needs no secret, and the program signs for it
        let authority_key = sdk::authority_nullifier_key();
        let spp = net.prove_ring(&inputs, &ProofKeys(&[&authority_key]), Rail::Confidential)?;
        let written = outputs.swap_remove(0);
        let facts = sdk::KeeperFacts {
            usdc_mint: address(&self.usdc),
            position: *held,
            margin,
            deadline,
        };
        let blinding = inputs.private_tx_blinding()?;
        let proof = match left {
            Some((lots_left, funding_now, margin_left)) => sdk::liquidate_witness(
                &facts,
                &position_in,
                &written,
                lots_left,
                funding_now,
                margin_left,
                blinding,
                net.tree_id,
                &spp.private_tx_hash,
            )?
            .prove(),
            None => sdk::end_witness(
                &facts,
                &position_in,
                &written,
                owed,
                blinding,
                net.tree_id,
                &spp.private_tx_hash,
            )?
            .prove(),
        }
        .map_err(|e| anyhow!("keeper's proof: {e:?}"))?;
        let crossing_accounts = (crossing > 0).then_some(TransactInterfaceTransferAccounts::SplWithdrawal(
            TransactSplWithdrawalAccounts {
                mint: self.usdc,
                spl_interface: pda::spl_interface(&self.usdc),
                user_token_account: self.perps.till,
                token_program: TOKEN_PROGRAM,
            },
        ));
        let instruction = sdk::liquidate(
            house,
            self.perps,
            keeper_tokens,
            net.tree,
            sdk::proof_of(&proof),
            held,
            margin,
            &sdk::Left {
                lots: left.map_or(0, |(lots_left, _, _)| lots_left),
                funding: worked_out.funding,
                amount,
                blinding: written.blinding,
            },
            spp,
            crossing_accounts,
        )?;
        Ok(KeeperMade {
            instruction,
            worked_out,
            written,
        })
    }
}
