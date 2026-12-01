//! What the localnet tests stand on: a localnet with Helius's pool, the perps program with
//! collateral and the ring program (upgradeable, so each can be initialized by its upgrade
//! authority), the pool's proof of a ring transaction, USDC, and the chain's clock.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use solana_signature::Signature;
use solana_signer::Signer;
use spr_client::{
    input_utxos_from_nullifiers, prover::transact::anonymous_ring_eddsa::anonymous_signer_pk_hashes,
    AnonymousRingEddsaProver, ComputeBudgetConfig, IndexerRequirement, ProofAuthority, ProofCompressed,
    ProofDataSource, Prover, ProverClient, ProverExt, ProverLaunch, RingTransferProver, Rpc, Shape, SolanaRpc,
    SpendProof, SprClient, SprIndexer, TransferInputUtxo,
};
use spr_interface::{
    instruction::instruction_data::transact::{CircuitId, TransactIxData},
    pda,
    state::tree::read_tree_id,
    verifying_keys::AnonymousRingEddsaProofData,
    N_PUBLIC_SLOTS, SHIELDED_POOL_PROGRAM_ID,
};
use spr_keypair::{ShieldedKeypair, SigningKey, X25519Pubkey};
use spr_program_test::{
    fixture::{self, write_test_fixture},
    localnet::{LocalnetPorts, LocalnetValidator, UpgradeableProgram},
};
use spr_test_utils::test_validator_asserts::{wait_for_merkle_proofs, wait_for_non_inclusion_proofs};
use spr_transaction::{
    instructions::transact::{SettlementTransfer, SppProofInputs, SppProofOutputUtxo},
    utxo::SppProofInputUtxo,
};
use whether_perps_ring_sdk as sdk;

pub mod steps;

/// The pool rail a ring transaction proves on.
pub enum Rail<'a> {
    /// The owner's key signs inside the proof (the pool's AnonymousRingEddsa): the transaction
    /// names no owner, and anyone may send it.
    Anonymous(&'a ShieldedKeypair),
    /// The owners sign the transaction (ConfidentialRingEddsa): for notes only the authority owns,
    /// for which the program signs.
    Confidential,
}

/// Every transaction's compute ceiling: each of the ring's instructions forwards a whole pool
/// transaction.
pub const COMPUTE_UNIT_LIMIT: u32 = 1_400_000;

pub const TOKEN_PROGRAM: Pubkey = Pubkey::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
pub const ATA_PROGRAM: Pubkey = Pubkey::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
pub use whether_perps_ring_sdk::collateral::{SYSTEM_PROGRAM, UPGRADEABLE_LOADER};
pub const CLOCK_SYSVAR: Pubkey = Pubkey::from_str_const("SysvarC1ock11111111111111111111111111111111");

fn to_address(key: &Pubkey) -> Address {
    Address::new_from_array(key.to_bytes())
}

fn to_pubkey(address: &Address) -> Pubkey {
    Pubkey::new_from_array(address.to_bytes())
}

/// The localnet's working directory `run-tests.sh` prepares (the localnets' scratch, the processes,
/// the proving keys).
fn artifacts() -> Result<PathBuf> {
    std::env::var_os("ZOLANA_TEST_ARTIFACTS_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("run run-tests.sh: ZOLANA_TEST_ARTIFACTS_DIR names the localnet's working directory"))
}

/// A file of Helius's release that `run-tests.sh` names by the variable its CLI's
/// `zolana dev artifacts` prints for it (`ZOLANA_CLI_BIN`, `SHIELDED_POOL_PROGRAM_PATH`).
fn release_file(variable: &str) -> Result<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("run run-tests.sh: {variable} names a file of Helius's release"))
}

/// A localnet: surfpool and Photon through Helius's CLI, the pool program and Whether's programs
/// loaded (upgradeable, with the fixture payer as their upgrade authority), and the prover.
pub struct Localnet {
    pub client: SprClient<SolanaRpc>,
    pub tree: Address,
    pub tree_id: u16,
    pub rpc_url: String,
    /// The pool's indexer on this localnet.
    pub indexer_url: String,
    /// The prover the pool transactions are proven by: the localnet's.
    pub prover_url: String,
    validator: LocalnetValidator,
}

impl Localnet {
    /// Boots the localnet with `programs` loaded beside the pool.
    pub fn start(label: &str, test: u16, programs: &[(Pubkey, &Path)]) -> Result<Self> {
        let dir = artifacts()?;
        let ports = LocalnetPorts::for_test(test)?;
        let scratch = dir.join("localnet").join(format!("{label}-{}", ports.rpc));
        if scratch.exists() {
            std::fs::remove_dir_all(&scratch)?;
        }
        let account_dir = scratch.join("accounts");
        let spp_so = release_file("SHIELDED_POOL_PROGRAM_PATH")?;
        let cli_bin = release_file("ZOLANA_CLI_BIN")?;
        write_test_fixture(&spp_so, &account_dir)?;

        let spp = Address::new_from_array(SHIELDED_POOL_PROGRAM_ID);
        let validator = LocalnetValidator {
            cli_bin: cli_bin.clone(),
            working_dir: dir.clone(),
            ports,
            account_dir,
            log_dir: scratch.join("logs"),
            programs: vec![(spp, spp_so)],
            slot_time: Some(Duration::from_millis(50)),
        };
        let upgradeable: Vec<UpgradeableProgram> = programs
            .iter()
            .map(|(id, path)| UpgradeableProgram {
                address: to_address(id),
                path: path.to_path_buf(),
                authority: to_address(&fixture::payer().pubkey()),
            })
            .collect();
        validator.start_with_upgradeable_programs(&upgradeable)?;

        let connected = (|| -> Result<(SprClient<SolanaRpc>, u16, String)> {
            ProverLaunch::new_with_cli(cli_bin.clone())?
                .with_keys_dir(dir.join("proving-keys"))?
                .with_indexer(LocalnetPorts::checkout_photon_url()?, IndexerRequirement::Optional)
                .spawn()?;
            let rpc = SolanaRpc::new(ports.rpc_url()).with_poll_interval(Duration::from_millis(20));
            let tree = pda::tree(0);
            let tree_id = rpc
                .get_account(tree)?
                .and_then(|account| read_tree_id(&account.data))
                .ok_or_else(|| anyhow!("default tree {tree} is missing"))?;
            let prover_url = prover_url()?;
            let client = SprClient::new(
                rpc,
                SprIndexer::new(ports.photon_url()),
                ProverClient::new(prover_url.clone()),
            )
            .with_proof_data_source(ProofDataSource::Client);
            Ok((client, tree_id, prover_url))
        })();
        match connected {
            Ok((client, tree_id, prover_url)) => Ok(Self {
                client,
                tree: pda::tree(0),
                tree_id,
                rpc_url: ports.rpc_url(),
                indexer_url: ports.photon_url(),
                prover_url,
                validator,
            }),
            Err(error) => {
                if let Err(stop) = validator.stop() {
                    eprintln!("failed to stop the localnet after a failed start: {stop}");
                }
                Err(error)
            }
        }
    }

    /// Proves a transaction of the perps ring through `prover_url`, on `rail`, and returns it as
    /// the pool takes it. Every input's state and nullifier proofs come from the indexer; `keys`
    /// completes the inputs it owns with their nullifier secrets.
    pub fn prove_ring(&self, inputs: &SppProofInputs, keys: &dyn ProofAuthority, rail: Rail) -> Result<TransactIxData> {
        let ring = sdk::ring();
        let tx_shape = inputs.check_shape().map_err(|e| anyhow!("{e:?}"))?;
        let shape = Shape::new(tx_shape.n_inputs(), tx_shape.n_outputs());
        let slots = self.input_slots(&inputs.input_utxos)?;
        let external = &inputs.external_data;
        let public_transfers = inputs.public_transfers().map_err(|e| anyhow!("{e:?}"))?;
        let prover = ProverClient::new(self.prover_url.clone());
        let (proof, circuit, private_tx_hash, tree_contexts, input_utxos) = match rail {
            Rail::Anonymous(owner) => {
                let mut result = AnonymousRingEddsaProver {
                    inputs: slots,
                    outputs: inputs.output_utxos.clone(),
                    blinding_seed: inputs.blinding_seed,
                    output_tree_id: inputs.output_tree_id,
                    external_data: external.clone(),
                    public_transfers,
                    signer_pk_hashes: anonymous_signer_pk_hashes(inputs, &owner.signing_pubkey())
                        .map_err(|e| anyhow!("{e:?}"))?,
                    allow_dummy_inputs: true,
                    owner: (&owner.signing_key).into(),
                    ring_program_id: Some(ring),
                    shape,
                }
                .build()
                .map_err(|e| anyhow!("{e:?}"))?;
                keys.complete_inputs(&mut result.inputs.transfer.inputs)
                    .map_err(|e| anyhow!("{e:?}"))?;
                let proof = prover.prove(&result.inputs).map_err(|e| anyhow!("{e:?}"))?;
                let (proof, commitment) = ProofCompressed::try_from(proof)
                    .and_then(|compressed| compressed.into_committed_transact_parts())
                    .map_err(|e| anyhow!("{e:?}"))?;
                let circuit = CircuitId::AnonymousRingEddsa(
                    u8::try_from(shape.n_inputs())?,
                    u8::try_from(shape.n_outputs())?,
                    N_PUBLIC_SLOTS as u8,
                    AnonymousRingEddsaProofData {
                        bsb22_commitment: commitment,
                        default_owner_tag: result.default_owner_tag,
                    },
                );
                let input_utxos = input_utxos_from_nullifiers(&result.nullifiers, &result.input_tree_indexes)
                    .map_err(|e| anyhow!("{e:?}"))?;
                (
                    proof,
                    circuit,
                    result.private_tx_hash,
                    result.tree_contexts,
                    input_utxos,
                )
            }
            Rail::Confidential => {
                let mut result = RingTransferProver {
                    inputs: slots,
                    outputs: inputs.output_utxos.clone(),
                    blinding_seed: inputs.blinding_seed,
                    output_tree_id: inputs.output_tree_id,
                    external_data: external.clone(),
                    public_transfers,
                    signer_pk_hashes: inputs
                        .signer_pk_hashes(shape.signer_width())
                        .map_err(|e| anyhow!("{e:?}"))?,
                    allow_dummy_inputs: true,
                    ring_program_id: Some(ring),
                    shape,
                }
                .build()
                .map_err(|e| anyhow!("{e:?}"))?;
                keys.complete_inputs(&mut result.inputs.inputs)
                    .map_err(|e| anyhow!("{e:?}"))?;
                let proof = prover
                    .prove_transfer_ring(&result.inputs)
                    .map_err(|e| anyhow!("{e:?}"))?;
                let proof = ProofCompressed::try_from(proof)
                    .map_err(|e| anyhow!("{e:?}"))?
                    .to_transact_proof();
                let circuit = CircuitId::ConfidentialRingEddsa(
                    u8::try_from(shape.n_inputs())?,
                    u8::try_from(shape.n_outputs())?,
                    N_PUBLIC_SLOTS as u8,
                );
                let input_utxos = input_utxos_from_nullifiers(&result.nullifiers, &result.input_tree_indexes)
                    .map_err(|e| anyhow!("{e:?}"))?;
                (
                    proof,
                    circuit,
                    result.private_tx_hash,
                    result.tree_contexts,
                    input_utxos,
                )
            }
        };
        Ok(TransactIxData {
            proof,
            expiry_unix_ts: external.expiry_unix_ts,
            private_tx_hash,
            circuit,
            inputs: input_utxos,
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
        })
    }

    /// Each input with its state proof and its nullifier's non-inclusion proof, from one read of
    /// the indexer (a padding input carries only the latter).
    fn input_slots(&self, input_utxos: &[SppProofInputUtxo]) -> Result<Vec<TransferInputUtxo>> {
        let real: Vec<[u8; 32]> = input_utxos
            .iter()
            .filter(|u| !u.is_dummy())
            .map(|u| u.utxo_hash)
            .collect();
        let nullifiers: Vec<[u8; 32]> = input_utxos.iter().map(|u| u.nullifier).collect();
        let mut states = if real.is_empty() {
            Vec::new()
        } else {
            wait_for_merkle_proofs(self.client.indexer(), self.tree, &real)
        }
        .into_iter();
        let absent = wait_for_non_inclusion_proofs(self.client.indexer(), self.tree, &nullifiers);
        input_utxos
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

    /// Sends `instructions` in one transaction under the full compute ceiling.
    pub fn send(&self, instructions: &[Instruction], payer: &Keypair, signers: &[&Keypair]) -> Result<Signature> {
        let signers: Vec<&dyn Signer> = signers.iter().map(|k| *k as &dyn Signer).collect();
        Ok(self.client.rpc().create_and_send_transaction(
            instructions,
            to_address(&payer.pubkey()),
            &signers,
            ComputeBudgetConfig::new(COMPUTE_UNIT_LIMIT),
        )?)
    }

    fn rpc_call(&self, method: &str, params: Value) -> Result<Value> {
        let response: Value = reqwest::blocking::Client::new()
            .post(&self.rpc_url)
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .send()?
            .json()?;
        if let Some(error) = response.get("error") {
            bail!("{method}: {error}");
        }
        Ok(response["result"].clone())
    }

    /// The chain's clock, unix seconds.
    pub fn now(&self) -> Result<i64> {
        let clock = self
            .client
            .rpc()
            .get_account(to_address(&CLOCK_SYSVAR))?
            .ok_or_else(|| anyhow!("no clock sysvar"))?;
        Ok(i64::from_le_bytes(clock.data[32..40].try_into()?))
    }

    /// The chain's slot.
    pub fn slot(&self) -> Result<u64> {
        let clock = self
            .client
            .rpc()
            .get_account(to_address(&CLOCK_SYSVAR))?
            .ok_or_else(|| anyhow!("no clock sysvar"))?;
        Ok(u64::from_le_bytes(clock.data[..8].try_into()?))
    }

    /// Moves surfpool's clock to `unix_seconds` (`surfnet_timeTravel`), and waits for a slot to land
    /// under it.
    pub fn travel_to(&self, unix_seconds: i64) -> Result<()> {
        self.rpc_call(
            "surfnet_timeTravel",
            json!([{"absoluteTimestamp": unix_seconds * 1000}]),
        )?;
        for _ in 0..200 {
            if self.now()? >= unix_seconds {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        bail!("the clock did not reach {unix_seconds}: it reads {}", self.now()?)
    }

    /// A landed transaction's bytes on the wire.
    pub fn raw_transaction(&self, signature: &Signature) -> Result<Vec<u8>> {
        for _ in 0..100 {
            let result = self.rpc_call(
                "getTransaction",
                json!([signature.to_string(), {"encoding": "base64", "commitment": "confirmed", "maxSupportedTransactionVersion": 1}]),
            )?;
            if !result.is_null() {
                let wire = result["transaction"][0].as_str().context("no transaction bytes")?;
                return Ok(base64::engine::general_purpose::STANDARD.decode(wire)?);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        bail!("transaction {signature} not found")
    }

    /// Whether a landed transaction carries `key` anywhere: an account, a signer, instruction
    /// data.
    pub fn names(&self, signature: &Signature, key: &[u8; 32]) -> Result<bool> {
        Ok(self.raw_transaction(signature)?.windows(32).any(|window| window == key))
    }

    /// A landed transaction's compute units and its size on the wire.
    pub fn cost(&self, signature: &Signature) -> Result<(u64, usize)> {
        for _ in 0..100 {
            let result = self.rpc_call(
                "getTransaction",
                json!([signature.to_string(), {"encoding": "base64", "commitment": "confirmed", "maxSupportedTransactionVersion": 1}]),
            )?;
            if !result.is_null() {
                let units = result["meta"]["computeUnitsConsumed"]
                    .as_u64()
                    .context("no computeUnitsConsumed")?;
                let wire = result["transaction"][0].as_str().context("no transaction bytes")?;
                let size = base64_len(wire);
                return Ok((units, size));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        bail!("transaction {signature} not found")
    }
}

impl Drop for Localnet {
    fn drop(&mut self) {
        if let Err(error) = self.validator.stop() {
            eprintln!("failed to stop the localnet: {error}");
        }
    }
}

/// The prover the localnet launched (`ZOLANA_PROVER_URL`, as `run-tests.sh` sets it).
fn prover_url() -> Result<String> {
    std::env::var("ZOLANA_PROVER_URL").context("ZOLANA_PROVER_URL names the localnet's prover")
}

fn base64_len(encoded: &str) -> usize {
    let padding = encoded.bytes().rev().take_while(|b| *b == b'=').count();
    encoded.len() / 4 * 3 - padding
}

/// An associated token account's address.
pub fn ata(owner: &Pubkey, mint: &Pubkey, token_program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[owner.as_ref(), token_program.as_ref(), mint.as_ref()], &ATA_PROGRAM).0
}

/// Creates `owner`'s associated token account, if it is not there yet.
pub fn create_ata(payer: &Pubkey, owner: &Pubkey, mint: &Pubkey, token_program: &Pubkey) -> Instruction {
    Instruction {
        program_id: ATA_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(ata(owner, mint, token_program), false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
            AccountMeta::new_readonly(*token_program, false),
        ],
        data: vec![1],
    }
}

/// A USDC stand-in: an SPL Token mint of 6 decimals, its authority the payer.
pub fn create_usdc(net: &Localnet, payer: &Keypair) -> Result<Pubkey> {
    let mint = Keypair::new();
    let rent = net.client.rpc().get_minimum_balance_for_rent_exemption(82)?;
    let payer_key = payer.pubkey();
    net.send(
        &[
            solana_system_interface::instruction::create_account(&payer_key, &mint.pubkey(), rent, 82, &TOKEN_PROGRAM),
            spl_token_interface::instruction::initialize_mint2(&TOKEN_PROGRAM, &mint.pubkey(), &payer_key, None, 6)?,
        ],
        payer,
        &[payer, &mint],
    )?;
    Ok(mint.pubkey())
}

/// USDC minted to `owner`'s associated account, created if need be.
pub fn mint_usdc(net: &Localnet, payer: &Keypair, mint: &Pubkey, owner: &Pubkey, amount: u64) -> Result<Pubkey> {
    let account = ata(owner, mint, &TOKEN_PROGRAM);
    net.send(
        &[
            create_ata(&payer.pubkey(), owner, mint, &TOKEN_PROGRAM),
            spl_token_interface::instruction::mint_to(&TOKEN_PROGRAM, mint, &account, &payer.pubkey(), &[], amount)?,
        ],
        payer,
        &[payer],
    )?;
    Ok(account)
}

/// A token account's balance.
pub fn token_balance(net: &Localnet, account: &Pubkey) -> Result<u64> {
    let data = net
        .client
        .rpc()
        .get_account(to_address(account))?
        .ok_or_else(|| anyhow!("no token account {account}"))?
        .data;
    Ok(u64::from_le_bytes(data[64..72].try_into()?))
}

/// The addresses the tests share, as the SDK's types take them.
pub fn address(key: &Pubkey) -> Address {
    to_address(key)
}

pub fn pubkey(address: &Address) -> Pubkey {
    to_pubkey(address)
}

/// A member's or the venue's keys in the pool, from a Solana keypair: the same Ed25519 key signs.
pub fn shielded(keypair: &Keypair) -> Result<ShieldedKeypair> {
    let seed: [u8; 32] = keypair.to_bytes()[..32].try_into()?;
    Ok(ShieldedKeypair::from_keypair(SigningKey::from_ed25519_bytes(&seed))?)
}

pub use whether_perps_ring_sdk::{compact, member_input, untraced_tag};

/// A ring transaction to prove, as the SDK builds it for whoever views it.
#[allow(clippy::too_many_arguments)]
pub fn ring_transaction(
    tree_id: u16,
    viewer: &ShieldedKeypair,
    inputs: Vec<SppProofInputUtxo>,
    outputs: &mut [SppProofOutputUtxo],
    tagged: &[([u8; 32], X25519Pubkey)],
    payer: &Pubkey,
    expiry: u64,
    withdrawal: Option<SettlementTransfer>,
) -> Result<SppProofInputs> {
    Ok(sdk::ring_transaction(tree_id, viewer, inputs, outputs, tagged, payer, expiry, withdrawal)?.0)
}
