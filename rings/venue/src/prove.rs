//! The proofs the venue makes for a member: the pool's own proof of a ring transaction, from the
//! pool's prover server. The ring's own proofs are made where each request is handled, from the
//! circuits in `rings/prover`.
//!
//! The venue runs both provers itself. Each sees its witness: for the pool's proof of a member's
//! transaction, every note opened and the member's nullifier secret. The member's signing key is
//! not in it. Their signature is, and the pool's circuit checks it.

use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use solana_pubkey::Pubkey;
use spr_client::{
    input_utxos_from_nullifiers, prover::transact::anonymous_ring_eddsa::anonymous_signer_pk_hashes,
    AnonymousRingEddsaProver, OwnerAuthorization, ProofAuthority, ProofCompressed, Prover, ProverClient, ProverExt,
    RingTransferProver, Shape, SpendProof, TransferInput, TransferInputUtxo,
};
use spr_interface::{
    instruction::instruction_data::transact::{CircuitId, TransactIxData},
    verifying_keys::AnonymousRingEddsaProofData,
    N_PUBLIC_SLOTS,
};
use spr_keypair::{NullifierKey, ShieldedAddress};
use spr_transaction::{instructions::transact::SppProofInputs, utxo::SppProofInputUtxo};
use whether_perps_ring_sdk as sdk;

use crate::chain::Chain;

fn pool(error: impl core::fmt::Debug) -> anyhow::Error {
    anyhow!("{error:?}")
}

/// How long the indexer is given to show a note the chain has just taken.
pub const INDEXER_PATIENCE: Duration = Duration::from_secs(20);

pub struct Proofs<'a> {
    pub chain: &'a Chain,
    pub tree: Pubkey,
    pub prover_url: String,
}

/// Gives every input that still lacks one its nullifier secret, from whichever of `keys` the
/// note is under. A key completes only a note whose nullifier it derives, so a note under none of
/// them stops the proof here.
fn complete(inputs: &mut [TransferInput], keys: &[&NullifierKey]) -> Result<()> {
    for (index, input) in inputs.iter_mut().enumerate() {
        if input.nullifier_secret.is_some() {
            continue;
        }
        let completed = keys
            .iter()
            .any(|key| key.complete_inputs(std::slice::from_mut(input)).is_ok());
        if !completed {
            return Err(anyhow!(
                "input {index} is a note of neither the member nor the ring's authority"
            ));
        }
    }
    Ok(())
}

impl Proofs<'_> {
    /// Each input with its state proof and its nullifier's non-inclusion proof, from the indexer
    /// (a padding input carries only the latter).
    fn input_slots(&self, inputs: &[SppProofInputUtxo]) -> Result<Vec<TransferInputUtxo>> {
        let real: Vec<[u8; 32]> = inputs
            .iter()
            .filter(|input| !input.is_dummy())
            .map(|input| input.utxo_hash)
            .collect();
        let nullifiers: Vec<[u8; 32]> = inputs.iter().map(|input| input.nullifier).collect();
        let mut states = self
            .chain
            .state_proofs(&self.tree, &real, INDEXER_PATIENCE)?
            .into_iter();
        let absent = self.chain.unspent_proofs(&self.tree, &nullifiers, INDEXER_PATIENCE)?;
        inputs
            .iter()
            .zip(absent)
            .map(|(utxo, nullifier)| {
                if utxo.is_dummy() {
                    return Ok(TransferInputUtxo {
                        utxo: utxo.clone(),
                        proof: None,
                        nullifier_proof: Some(nullifier),
                    });
                }
                let state = states
                    .next()
                    .ok_or_else(|| anyhow!("the indexer returned too few state proofs"))?;
                Ok(TransferInputUtxo {
                    utxo: utxo.clone(),
                    proof: Some(SpendProof { state, nullifier }),
                    nullifier_proof: None,
                })
            })
            .collect()
    }

    fn assembled(
        transaction: &SppProofInputs,
        proof: spr_interface::instruction::instruction_data::transact::TransactProof,
        circuit: CircuitId,
        private_tx_hash: [u8; 32],
        tree_contexts: Vec<spr_interface::instruction::instruction_data::transact::TreeContext>,
        inputs: Vec<spr_interface::instruction::instruction_data::transact::InputUtxo>,
    ) -> TransactIxData {
        let external = &transaction.external_data;
        TransactIxData {
            proof,
            expiry_unix_ts: external.expiry_unix_ts,
            private_tx_hash,
            circuit,
            inputs,
            tree_contexts,
            interface_transfers: external
                .interface_transfers
                .iter()
                .map(|transfer| transfer.interface_transfer())
                .collect(),
            data_hash: external.data_hash,
            ring_data_hash: external.ring_data_hash,
            tx_viewing_pk: external.tx_viewing_pk,
            salt: external.salt,
            outputs: external.outputs.clone(),
            messages: external.messages.clone(),
        }
    }

    /// The pool's proof of a member's own transaction, on the anonymous rail: the member's
    /// signature over the transaction's message is checked inside the proof, so the transaction
    /// names no owner and anyone may send it.
    pub fn member(
        &self,
        transaction: &SppProofInputs,
        owner: &ShieldedAddress,
        signature: [u8; 64],
        nullifier_key: &NullifierKey,
    ) -> Result<TransactIxData> {
        let tx_shape = transaction.check_shape().map_err(pool)?;
        let shape = Shape::new(tx_shape.n_inputs(), tx_shape.n_outputs());
        let mut result = AnonymousRingEddsaProver {
            inputs: self.input_slots(&transaction.input_utxos)?,
            outputs: transaction.output_utxos.clone(),
            blinding_seed: transaction.blinding_seed,
            output_tree_id: transaction.output_tree_id,
            external_data: transaction.external_data.clone(),
            public_transfers: transaction.public_transfers().map_err(pool)?,
            signer_pk_hashes: anonymous_signer_pk_hashes(transaction, &owner.signing_pubkey).map_err(pool)?,
            allow_dummy_inputs: true,
            owner: OwnerAuthorization::Prepared {
                owner: owner.signing_pubkey,
                signature,
            },
            ring_program_id: Some(sdk::ring()),
            shape,
        }
        .build()
        .map_err(pool)?;
        // A request made from an account spends the member's account note beside a note of the
        // authority's: a position or a settlement note. The authority's secret is zero.
        complete(
            &mut result.inputs.transfer.inputs,
            &[nullifier_key, &sdk::authority_nullifier_key()],
        )?;
        let proof = ProverClient::new(self.prover_url.clone())
            .prove(&result.inputs)
            .map_err(pool)
            .context("the pool's prover")?;
        let (proof, commitment) = ProofCompressed::try_from(proof)
            .and_then(|compressed| compressed.into_committed_transact_parts())
            .map_err(pool)?;
        let circuit = CircuitId::AnonymousRingEddsa(
            u8::try_from(shape.n_inputs())?,
            u8::try_from(shape.n_outputs())?,
            N_PUBLIC_SLOTS as u8,
            AnonymousRingEddsaProofData {
                bsb22_commitment: commitment,
                default_owner_tag: result.default_owner_tag,
            },
        );
        let inputs = input_utxos_from_nullifiers(&result.nullifiers, &result.input_tree_indexes).map_err(pool)?;
        Ok(Self::assembled(
            transaction,
            proof,
            circuit,
            result.private_tx_hash,
            result.tree_contexts,
            inputs,
        ))
    }

    /// The pool's proof of a transaction that spends only the authority's notes, on the
    /// confidential ring rail: the program signs for the authority, and the authority's
    /// nullifier secret is zero, so the proof needs no secret of anyone's.
    pub fn authority(&self, transaction: &SppProofInputs) -> Result<TransactIxData> {
        let tx_shape = transaction.check_shape().map_err(pool)?;
        let shape = Shape::new(tx_shape.n_inputs(), tx_shape.n_outputs());
        let mut result = RingTransferProver {
            inputs: self.input_slots(&transaction.input_utxos)?,
            outputs: transaction.output_utxos.clone(),
            blinding_seed: transaction.blinding_seed,
            output_tree_id: transaction.output_tree_id,
            external_data: transaction.external_data.clone(),
            public_transfers: transaction.public_transfers().map_err(pool)?,
            signer_pk_hashes: transaction.signer_pk_hashes(shape.signer_width()).map_err(pool)?,
            allow_dummy_inputs: true,
            ring_program_id: Some(sdk::ring()),
            shape,
        }
        .build()
        .map_err(pool)?;
        complete(&mut result.inputs.inputs, &[&sdk::authority_nullifier_key()])?;
        let proof = ProverClient::new(self.prover_url.clone())
            .prove_transfer_ring(&result.inputs)
            .map_err(pool)
            .context("the pool's prover")?;
        let proof = ProofCompressed::try_from(proof).map_err(pool)?.to_transact_proof();
        let circuit = CircuitId::ConfidentialRingEddsa(
            u8::try_from(shape.n_inputs())?,
            u8::try_from(shape.n_outputs())?,
            N_PUBLIC_SLOTS as u8,
        );
        let inputs = input_utxos_from_nullifiers(&result.nullifiers, &result.input_tree_indexes).map_err(pool)?;
        Ok(Self::assembled(
            transaction,
            proof,
            circuit,
            result.private_tx_hash,
            result.tree_contexts,
            inputs,
        ))
    }
}
