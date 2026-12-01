//! What needs a prover or a chain: deposits into the ring, the circuits' witnesses, built from
//! the same ring transaction the pool's own proof covers, and the program's instructions.

use anyhow::{anyhow, bail, ensure, Result};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_pubkey::Pubkey;
use spr_client::ProofInputUtxo;
use spr_interface::{
    instruction::{instruction_data::transact::TransactIxData, EncryptedRingDepositData},
    pda, SHIELDED_POOL_PROGRAM_ID,
};
use spr_program::instruction::{
    DepositAsset, RingAssetDeposit, RingDeposit, RingTransact, TransactInterfaceTransferAccounts,
};
use spr_transaction::{
    instructions::transact::{PrivateTxHash, SppProofOutputUtxo},
    utxo::{owner_utxo_hash, Blinding, SppProofInputUtxo},
};
use whether_perps_ring::{
    instructions::{
        account::{MoveIxData, OpenIxData},
        contract::{ClaimContractIxData, EnterContractIxData},
        keeper::LiquidateIxData,
        position::{AdjustMarginIxData, ClosePositionIxData, OpenPositionIxData},
        shared::{asset_field, market_field, price_field, public_input, right_align, side_field, Proof, Stated},
    },
    tag, AUTHORITY_OWNER,
};
pub use whether_perps_ring_prover::{
    AuditWitness, ClaimContractWitness, ClaimWitness, ClosePositionWitness, EndWitness, EnterContractWitness,
    FundWitness, LiquidateWitness, MarginWitness, MerkleProof, Named, NonInclusionProof, OpenPositionWitness,
    OpenWitness, WithdrawWitness,
};

use crate::notes::*;

/// A ring deposit of `amount` to `owner_hash` (the authority's, or a member's), its owner hidden:
/// the pool publishes only `Poseidon(owner hash, blinding)`, so the depositor keeps the blinding.
pub fn ring_deposit(
    asset: DepositAsset,
    owner_hash: &[u8; 32],
    amount: u64,
    blinding: &Blinding,
    tag: [u8; 32],
) -> Result<RingAssetDeposit> {
    Ok(RingAssetDeposit {
        asset,
        view_tag: tag,
        owner_utxo_hash: owner_utxo_hash(owner_hash, blinding).map_err(err)?,
        amount,
        ring_data_hash: [0u8; 32],
        encrypted: EncryptedRingDepositData {
            tx_viewing_pk: [0u8; 33],
            salt: [0u8; 16],
            ciphertext: Vec::new(),
        },
    })
}

/// A note as the circuits take it: the output that made it, under the tree it lives in.
pub fn proof_note(note: &SppProofOutputUtxo, tree_id: u16) -> Result<ProofInputUtxo> {
    ProofInputUtxo::try_from((note, tree_id)).map_err(err)
}

/// An input note as the circuits take it, from its opening.
pub fn proof_input(input: &SppProofInputUtxo) -> Result<ProofInputUtxo> {
    let note = ProofInputUtxo::try_from(input).map_err(err)?;
    ensure!(
        note.hash().map_err(err)? == input.utxo_hash,
        "input note does not hash to its utxo hash"
    );
    Ok(note)
}

fn amount_of(note: &ProofInputUtxo) -> Result<u64> {
    let mut b = [0u8; 16];
    b.copy_from_slice(&note.amount[16..]);
    u64::try_from(u128::from_be_bytes(b)).map_err(|_| anyhow!("a note's amount is above 2^64"))
}

/// The private transaction hash of `inputs` and `outputs` under `blinding`, checked against the
/// one the pool's proof was made for.
fn matching_private_tx_hash(
    inputs: &[[u8; 32]],
    outputs: &[[u8; 32]],
    blinding: &[u8; 32],
    spp_private_tx_hash: &[u8; 32],
    what: &str,
) -> Result<[u8; 32]> {
    let hash = PrivateTxHash::new(inputs, outputs, blinding).hash().map_err(err)?;
    if &hash != spp_private_tx_hash {
        bail!("the {what}'s notes do not make the pool transaction's private transaction hash");
    }
    Ok(hash)
}

fn is_zero(field: &[u8; 32]) -> bool {
    field.iter().all(|byte| *byte == 0)
}

/// Holds a note to what the circuits ask of a plain note: USDC, no data and no ring data, in the
/// perps ring or outside every ring.
fn ensure_plain(note: &ProofInputUtxo, ring: &[u8; 32], usdc_asset: &[u8; 32], what: &str) -> Result<()> {
    ensure!(&note.asset == usdc_asset, "{what} is not USDC");
    ensure!(
        is_zero(&note.data_hash) && is_zero(&note.ring_data_hash),
        "{what} carries data"
    );
    ensure!(
        is_zero(&note.ring_program_id) || &note.ring_program_id == ring,
        "{what} is in another ring"
    );
    Ok(())
}

/// Holds a note to what the circuits ask of an account note: USDC in the perps ring, no data, and
/// a list.
fn ensure_account(note: &ProofInputUtxo, ring: &[u8; 32], usdc_asset: &[u8; 32], what: &str) -> Result<()> {
    ensure!(&note.asset == usdc_asset, "{what} is not USDC");
    ensure!(&note.ring_program_id == ring, "{what} is not in the perps ring");
    ensure!(is_zero(&note.data_hash), "{what} carries data");
    ensure!(!is_zero(&note.ring_data_hash), "{what} has no list: it is a plain note");
    Ok(())
}

/// The open circuit's witness for the transaction the pool proves, and the member's tag, which
/// the instruction carries. `signing_pubkey` and `nullifier_key` are the member's: the tag is
/// made from their nullifier secret.
#[allow(clippy::too_many_arguments)]
pub fn open_witness(
    usdc_mint: &Address,
    funding: &SppProofInputUtxo,
    account: &SppProofOutputUtxo,
    signing_pubkey: &spr_keypair::PublicKey,
    nullifier_key: &spr_keypair::NullifierKey,
    private_tx_blinding: [u8; 32],
    output_tree_id: u16,
    spp_private_tx_hash: &[u8; 32],
) -> Result<(OpenWitness, [u8; 32])> {
    let funding = proof_input(funding)?;
    let account = proof_note(account, output_tree_id)?;
    let ring = ring_field()?;
    let usdc_asset = asset_field(usdc_mint.as_array()).map_err(err)?;
    ensure_plain(&funding, &ring, &usdc_asset, "the note the account is opened from")?;
    let key_hash = signing_pubkey.owner_proof_input_hash().map_err(err)?;
    let owner = spr_keypair::hash::owner_hash(signing_pubkey, &nullifier_key.pubkey().map_err(err)?).map_err(err)?;
    ensure!(
        owner == funding.owner_hash,
        "the note the account is opened from is not this member's"
    );
    ensure!(account.owner_hash == owner, "the account note is not the member's own");
    ensure_account(&account, &ring, &usdc_asset, "the account note")?;
    ensure!(
        account.ring_data_hash == list_hash(&empty_list())?,
        "a new account's list is empty"
    );
    let tag = member_tag(&owner, nullifier_key)?;
    let private_tx_hash = matching_private_tx_hash(
        &[funding.hash().map_err(err)?],
        &[account.hash().map_err(err)?],
        &private_tx_blinding,
        spp_private_tx_hash,
        "open",
    )?;
    let public_input_hash = public_input(&[&private_tx_hash, &ring, &usdc_asset, &tag]).map_err(err)?;
    Ok((
        OpenWitness {
            public_input_hash,
            private_tx_hash,
            ring,
            usdc_asset,
            tag,
            funding,
            account,
            key_hash,
            nullifier_secret: nullifier_secret_field(nullifier_key),
            private_tx_blinding,
        },
        tag,
    ))
}

/// The fund circuit's witness for the transaction the pool proves.
pub fn fund_witness(
    usdc_mint: &Address,
    account: &SppProofInputUtxo,
    funding: &SppProofInputUtxo,
    after: &SppProofOutputUtxo,
    private_tx_blinding: [u8; 32],
    output_tree_id: u16,
    spp_private_tx_hash: &[u8; 32],
) -> Result<FundWitness> {
    let account = proof_input(account)?;
    let funding = proof_input(funding)?;
    let after = proof_note(after, output_tree_id)?;
    let ring = ring_field()?;
    let usdc_asset = asset_field(usdc_mint.as_array()).map_err(err)?;
    ensure_account(&account, &ring, &usdc_asset, "the account note")?;
    ensure_plain(&funding, &ring, &usdc_asset, "the note added to the account")?;
    ensure!(
        funding.owner_hash == account.owner_hash,
        "the note added to the account is not its member's"
    );
    ensure_account(&after, &ring, &usdc_asset, "the account note written")?;
    ensure!(
        after.owner_hash == account.owner_hash && after.ring_data_hash == account.ring_data_hash,
        "funding an account changes neither its member nor its list"
    );
    let private_tx_hash = matching_private_tx_hash(
        &[account.hash().map_err(err)?, funding.hash().map_err(err)?],
        &[after.hash().map_err(err)?],
        &private_tx_blinding,
        spp_private_tx_hash,
        "fund",
    )?;
    let public_input_hash = public_input(&[&private_tx_hash, &ring, &usdc_asset]).map_err(err)?;
    Ok(FundWitness {
        public_input_hash,
        private_tx_hash,
        ring,
        usdc_asset,
        account,
        funding,
        after,
        private_tx_blinding,
    })
}

/// The withdraw circuit's witness for the transaction the pool proves. `paid` is the plain note
/// the amount goes into, or `None` when it leaves the pool.
pub fn withdraw_witness(
    usdc_mint: &Address,
    account: &SppProofInputUtxo,
    after: &SppProofOutputUtxo,
    paid: Option<&SppProofOutputUtxo>,
    private_tx_blinding: [u8; 32],
    output_tree_id: u16,
    spp_private_tx_hash: &[u8; 32],
) -> Result<WithdrawWitness> {
    let account = proof_input(account)?;
    let after = proof_note(after, output_tree_id)?;
    let paid = paid.map(|note| proof_note(note, output_tree_id)).transpose()?;
    let ring = ring_field()?;
    let usdc_asset = asset_field(usdc_mint.as_array()).map_err(err)?;
    ensure_account(&account, &ring, &usdc_asset, "the account note")?;
    ensure_account(&after, &ring, &usdc_asset, "the account note written")?;
    ensure!(
        after.owner_hash == account.owner_hash && after.ring_data_hash == account.ring_data_hash,
        "a withdrawal changes neither the account's member nor its list"
    );
    let mut outputs = vec![after.hash().map_err(err)?];
    if let Some(paid) = &paid {
        ensure_plain(paid, &ring, &usdc_asset, "the note the withdrawal goes into")?;
        outputs.push(paid.hash().map_err(err)?);
    }
    let private_tx_hash = matching_private_tx_hash(
        &[account.hash().map_err(err)?],
        &outputs,
        &private_tx_blinding,
        spp_private_tx_hash,
        "withdrawal",
    )?;
    let public_input_hash = public_input(&[&private_tx_hash, &ring, &usdc_asset]).map_err(err)?;
    Ok(WithdrawWitness {
        public_input_hash,
        private_tx_hash,
        ring,
        usdc_asset,
        account,
        after,
        paid,
        private_tx_blinding,
    })
}

/// A position's commitment and the blinding of a note written for it, as the circuits take the
/// two among their public values (`position.Stated`). The instruction that writes the note states
/// both in the clear (`docs/collateral_and_makers_spec.md`, section 17).
pub fn stated_field(commitment: &[u8; 32], blinding: &[u8; 32]) -> Result<[u8; 32]> {
    public_input(&[commitment, blinding]).map_err(err)
}

/// The public facts a position opened from an account note is checked against: USDC, the
/// position (its entry the member's limit, its funding index the market's), and the margin a lot
/// posts at the market's terms.
pub struct OpenPositionFacts {
    pub usdc_mint: Address,
    pub position: Held,
    /// The initial margin per lot, raw USDC.
    pub margin_per_lot: u64,
    /// The pool transaction's expiry, unix seconds.
    pub deadline: u64,
}

/// The public input of a position opened from an account note, as the program recomputes it:
/// the position's terms hashed on their own first. `blinding` is the position note's, which the
/// instruction states with the position's commitment.
pub fn open_position_public(
    private_tx_hash: &[u8; 32],
    usdc_asset: &[u8; 32],
    facts: &OpenPositionFacts,
    blinding: &[u8; 32],
) -> Result<[u8; 32]> {
    let terms = &facts.position;
    let named = public_input(&[
        &terms.maker_field()?,
        &market_field(terms.market, terms.days),
        &side_field(terms.sell),
        &right_align(u128::from(terms.lots)),
        &price_field(terms.entry),
        &price_field(terms.funding_entry),
    ])
    .map_err(err)?;
    public_input(&[
        private_tx_hash,
        &ring_field()?,
        usdc_asset,
        &AUTHORITY_OWNER,
        &named,
        &right_align(u128::from(facts.margin_per_lot)),
        &right_align(u128::from(facts.deadline)),
        &stated_field(&terms.commitment, blinding)?,
    ])
    .map_err(err)
}

/// The witness of a position opened from an account note, for the transaction the pool proves:
/// the account note in, the position and the account note out. `list` is the account's list
/// before, `place` the empty place the position's commitment goes into, and `close_key` what the
/// commitment is made from with the member's owner hash.
#[allow(clippy::too_many_arguments)]
pub fn open_position_witness(
    facts: &OpenPositionFacts,
    account: &SppProofInputUtxo,
    position: &SppProofOutputUtxo,
    after: &SppProofOutputUtxo,
    list: &List,
    place: usize,
    close_key: [u8; 32],
    private_tx_blinding: [u8; 32],
    output_tree_id: u16,
    spp_private_tx_hash: &[u8; 32],
) -> Result<OpenPositionWitness> {
    let account = proof_input(account)?;
    let position = proof_note(position, output_tree_id)?;
    let after = proof_note(after, output_tree_id)?;
    let ring = ring_field()?;
    let usdc_asset = asset_field(facts.usdc_mint.as_array()).map_err(err)?;
    let terms = &facts.position;
    ensure_account(&account, &ring, &usdc_asset, "the account note")?;
    ensure!(
        account.ring_data_hash == list_hash(list)?,
        "the list is not the account note's"
    );
    ensure!(
        terms.commitment == commitment(&account.owner_hash, &close_key)?,
        "the position's commitment is not of this member and this close key"
    );
    let listed = list_with(list, place, &terms.commitment)?;
    ensure!(
        position.owner_hash == AUTHORITY_OWNER && position.ring_program_id == ring && position.asset == usdc_asset,
        "the position note is not the authority's USDC in the perps ring"
    );
    ensure!(
        position.data_hash == terms.data_hash()? && is_zero(&position.ring_data_hash),
        "the position note's data is not the position's"
    );
    let (margin, margin_remainder) = margin_of(facts.margin_per_lot, terms.lots)?;
    ensure!(
        amount_of(&position)? == margin,
        "the position note does not hold the margin the terms ask"
    );
    ensure_account(&after, &ring, &usdc_asset, "the account note written")?;
    ensure!(
        after.owner_hash == account.owner_hash,
        "the account note written is not the member's"
    );
    ensure!(
        after.ring_data_hash == list_hash(&listed)?,
        "the account note written does not list the position"
    );
    let private_tx_hash = matching_private_tx_hash(
        &[account.hash().map_err(err)?],
        &[position.hash().map_err(err)?, after.hash().map_err(err)?],
        &private_tx_blinding,
        spp_private_tx_hash,
        "trade",
    )?;
    Ok(OpenPositionWitness {
        public_input_hash: open_position_public(&private_tx_hash, &usdc_asset, facts, &position.blinding)?,
        private_tx_hash,
        ring,
        usdc_asset,
        authority: AUTHORITY_OWNER,
        maker: terms.maker_field()?,
        market: market_field(terms.market, terms.days),
        side: side_field(terms.sell),
        lots: right_align(u128::from(terms.lots)),
        price: price_field(terms.entry),
        funding_entry: price_field(terms.funding_entry),
        margin_per_lot: right_align(u128::from(facts.margin_per_lot)),
        deadline: right_align(u128::from(facts.deadline)),
        account,
        position,
        after,
        list: *list,
        place,
        close_key,
        margin_remainder: right_align(u128::from(margin_remainder)),
        private_tx_blinding,
    })
}

/// The public facts a close is checked against: USDC, the position as its note says it, its
/// margin, and the deadline. They are in the clear in the instruction.
pub struct ClosePositionFacts {
    pub usdc_mint: Address,
    pub position: Held,
    /// The position's margin, raw USDC: its note's amount.
    pub margin: u64,
    /// The pool transaction's expiry, unix seconds.
    pub deadline: u64,
}

/// The public input of a close, as the program recomputes it.
pub fn close_position_public(
    private_tx_hash: &[u8; 32],
    usdc_asset: &[u8; 32],
    facts: &ClosePositionFacts,
) -> Result<[u8; 32]> {
    let terms = &facts.position;
    public_input(&[
        private_tx_hash,
        &ring_field()?,
        usdc_asset,
        &AUTHORITY_OWNER,
        &terms.maker_field()?,
        &market_field(terms.market, terms.days),
        &side_field(terms.sell),
        &right_align(u128::from(terms.lots)),
        &price_field(terms.entry),
        &price_field(terms.funding_entry),
        &right_align(u128::from(facts.margin)),
        &right_align(u128::from(facts.deadline)),
    ])
    .map_err(err)
}

/// The witness of a position closed into an account note, for the transaction the pool proves:
/// the account note and the position in, the account note out. `list` is the account's list
/// before, `place` the place that holds the position's commitment, and `close_secret` the
/// member's: this is the proof only they can make.
#[allow(clippy::too_many_arguments)]
pub fn close_position_witness(
    facts: &ClosePositionFacts,
    account: &SppProofInputUtxo,
    position: &SppProofInputUtxo,
    after: &SppProofOutputUtxo,
    list: &List,
    place: usize,
    close_secret: [u8; 32],
    private_tx_blinding: [u8; 32],
    output_tree_id: u16,
    spp_private_tx_hash: &[u8; 32],
) -> Result<ClosePositionWitness> {
    let account = proof_input(account)?;
    let position = proof_input(position)?;
    let after = proof_note(after, output_tree_id)?;
    let ring = ring_field()?;
    let usdc_asset = asset_field(facts.usdc_mint.as_array()).map_err(err)?;
    let terms = &facts.position;
    ensure_account(&account, &ring, &usdc_asset, "the account note")?;
    ensure!(
        account.ring_data_hash == list_hash(list)?,
        "the list is not the account note's"
    );
    ensure!(
        terms.commitment == commitment(&account.owner_hash, &close_key(&close_secret)?)?,
        "the secret and this member do not open the position's commitment"
    );
    let cleared = list_without(list, place, &terms.commitment)?;
    ensure!(
        position.owner_hash == AUTHORITY_OWNER && position.ring_program_id == ring && position.asset == usdc_asset,
        "the position note is not the authority's USDC in the perps ring"
    );
    ensure!(
        position.data_hash == terms.data_hash()? && is_zero(&position.ring_data_hash),
        "the position note's data is not the position's"
    );
    ensure!(
        amount_of(&position)? == facts.margin,
        "the position note does not hold the margin named"
    );
    ensure_account(&after, &ring, &usdc_asset, "the account note written")?;
    ensure!(
        after.owner_hash == account.owner_hash,
        "the account note written is not the member's"
    );
    ensure!(
        after.ring_data_hash == list_hash(&cleared)?,
        "the account note written still lists the position, or has lost another"
    );
    let private_tx_hash = matching_private_tx_hash(
        &[account.hash().map_err(err)?, position.hash().map_err(err)?],
        &[after.hash().map_err(err)?],
        &private_tx_blinding,
        spp_private_tx_hash,
        "close",
    )?;
    Ok(ClosePositionWitness {
        public_input_hash: close_position_public(&private_tx_hash, &usdc_asset, facts)?,
        private_tx_hash,
        ring,
        usdc_asset,
        authority: AUTHORITY_OWNER,
        maker: terms.maker_field()?,
        market: market_field(terms.market, terms.days),
        side: side_field(terms.sell),
        lots: right_align(u128::from(terms.lots)),
        entry: price_field(terms.entry),
        funding_entry: price_field(terms.funding_entry),
        margin: right_align(u128::from(facts.margin)),
        deadline: right_align(u128::from(facts.deadline)),
        account,
        position,
        after,
        list: *list,
        place,
        close_secret,
        private_tx_blinding,
    })
}

/// The public facts a change of margin is checked against: USDC, the position as its note says
/// it, its margin now and the margin it is to hold, and the deadline.
pub struct MarginFacts {
    pub usdc_mint: Address,
    pub position: Held,
    pub margin_before: u64,
    pub margin_after: u64,
    /// The pool transaction's expiry, unix seconds.
    pub deadline: u64,
}

/// The public input of a change of margin, as the program recomputes it: the position's terms
/// hashed on their own first. `blinding` is that of the position note written, which the
/// instruction states with the position's commitment.
pub fn margin_public(
    private_tx_hash: &[u8; 32],
    usdc_asset: &[u8; 32],
    facts: &MarginFacts,
    blinding: &[u8; 32],
) -> Result<[u8; 32]> {
    let terms = &facts.position;
    let named = public_input(&[
        &terms.maker_field()?,
        &market_field(terms.market, terms.days),
        &side_field(terms.sell),
        &right_align(u128::from(terms.lots)),
        &price_field(terms.entry),
        &price_field(terms.funding_entry),
    ])
    .map_err(err)?;
    public_input(&[
        private_tx_hash,
        &ring_field()?,
        usdc_asset,
        &AUTHORITY_OWNER,
        &named,
        &right_align(u128::from(facts.margin_before)),
        &right_align(u128::from(facts.margin_after)),
        &right_align(u128::from(facts.deadline)),
        &stated_field(&terms.commitment, blinding)?,
    ])
    .map_err(err)
}

/// The witness of a change of margin, for the transaction the pool proves: the account note
/// and the position in, the position and the account note out. `close_secret` is the member's.
#[allow(clippy::too_many_arguments)]
pub fn margin_witness(
    facts: &MarginFacts,
    account: &SppProofInputUtxo,
    position: &SppProofInputUtxo,
    position_after: &SppProofOutputUtxo,
    after: &SppProofOutputUtxo,
    close_secret: [u8; 32],
    private_tx_blinding: [u8; 32],
    output_tree_id: u16,
    spp_private_tx_hash: &[u8; 32],
) -> Result<MarginWitness> {
    let account = proof_input(account)?;
    let position = proof_input(position)?;
    let position_after = proof_note(position_after, output_tree_id)?;
    let after = proof_note(after, output_tree_id)?;
    let ring = ring_field()?;
    let usdc_asset = asset_field(facts.usdc_mint.as_array()).map_err(err)?;
    let terms = &facts.position;
    ensure_account(&account, &ring, &usdc_asset, "the account note")?;
    ensure!(
        terms.commitment == commitment(&account.owner_hash, &close_key(&close_secret)?)?,
        "the secret and this member do not open the position's commitment"
    );
    let data = terms.data_hash()?;
    for (note, margin, what) in [
        (&position, facts.margin_before, "the position note"),
        (&position_after, facts.margin_after, "the position note written"),
    ] {
        ensure!(
            note.owner_hash == AUTHORITY_OWNER && note.ring_program_id == ring && note.asset == usdc_asset,
            "{what} is not the authority's USDC in the perps ring"
        );
        ensure!(
            note.data_hash == data && is_zero(&note.ring_data_hash),
            "{what}'s data is not the position's"
        );
        ensure!(amount_of(note)? == margin, "{what} does not hold the margin named");
    }
    ensure_account(&after, &ring, &usdc_asset, "the account note written")?;
    ensure!(
        after.owner_hash == account.owner_hash && after.ring_data_hash == account.ring_data_hash,
        "a change of margin changes neither the account's member nor its list"
    );
    let private_tx_hash = matching_private_tx_hash(
        &[account.hash().map_err(err)?, position.hash().map_err(err)?],
        &[position_after.hash().map_err(err)?, after.hash().map_err(err)?],
        &private_tx_blinding,
        spp_private_tx_hash,
        "change of margin",
    )?;
    Ok(MarginWitness {
        public_input_hash: margin_public(&private_tx_hash, &usdc_asset, facts, &position_after.blinding)?,
        private_tx_hash,
        ring,
        usdc_asset,
        authority: AUTHORITY_OWNER,
        maker: terms.maker_field()?,
        market: market_field(terms.market, terms.days),
        side: side_field(terms.sell),
        lots: right_align(u128::from(terms.lots)),
        entry: price_field(terms.entry),
        funding_entry: price_field(terms.funding_entry),
        margin_before: right_align(u128::from(facts.margin_before)),
        margin_after: right_align(u128::from(facts.margin_after)),
        deadline: right_align(u128::from(facts.deadline)),
        account,
        position,
        position_after,
        after,
        close_secret,
        private_tx_blinding,
    })
}

/// The public facts a keeper's liquidation is checked against: USDC, the position as its note
/// says it, its margin, and the deadline. They are in the clear in the instruction.
pub struct KeeperFacts {
    pub usdc_mint: Address,
    pub position: Held,
    /// The position's margin, raw USDC: its note's amount.
    pub margin: u64,
    /// The pool transaction's expiry, unix seconds.
    pub deadline: u64,
}

/// What a partial liquidation leaves open, as the public input takes it: its size, the funding
/// index it is settled to and its margin, hashed together.
pub fn left_field(lots_left: u64, funding_now: i64, margin_left: u64) -> Result<[u8; 32]> {
    public_input(&[
        &right_align(u128::from(lots_left)),
        &price_field(funding_now),
        &right_align(u128::from(margin_left)),
    ])
    .map_err(err)
}

/// The public input of a keeper's liquidation, as the program recomputes it. `written` is what
/// the transaction writes: [`left_field`] of what stays open, or what the member is owed when
/// the whole position closed. `blinding` is that of the note written, which the instruction
/// states with the position's commitment.
pub fn keeper_public(
    private_tx_hash: &[u8; 32],
    usdc_asset: &[u8; 32],
    facts: &KeeperFacts,
    written: &[u8; 32],
    blinding: &[u8; 32],
) -> Result<[u8; 32]> {
    let terms = &facts.position;
    let named = public_input(&[
        &terms.maker_field()?,
        &market_field(terms.market, terms.days),
        &side_field(terms.sell),
        &right_align(u128::from(terms.lots)),
        &price_field(terms.entry),
        &price_field(terms.funding_entry),
    ])
    .map_err(err)?;
    public_input(&[
        private_tx_hash,
        &ring_field()?,
        usdc_asset,
        &AUTHORITY_OWNER,
        &named,
        &right_align(u128::from(facts.margin)),
        written,
        &right_align(u128::from(facts.deadline)),
        &stated_field(&terms.commitment, blinding)?,
    ])
    .map_err(err)
}

/// Holds a note to being the authority's USDC in the perps ring with this data and this amount.
fn ensure_authority_note(note: &ProofInputUtxo, data: &[u8; 32], amount: u64, what: &str) -> Result<()> {
    let ring = ring_field()?;
    ensure!(
        note.owner_hash == AUTHORITY_OWNER && note.ring_program_id == ring,
        "{what} is not the authority's in the perps ring"
    );
    ensure!(
        &note.data_hash == data && is_zero(&note.ring_data_hash),
        "{what}'s data is not what it should be"
    );
    ensure!(amount_of(note)? == amount, "{what} does not hold the amount named");
    Ok(())
}

/// What a keeper's two witnesses share, for the transaction the pool proves: the position in,
/// and the one note `written` out.
fn named_witness(
    facts: &KeeperFacts,
    position: &SppProofInputUtxo,
    written: &ProofInputUtxo,
    written_field: &[u8; 32],
    private_tx_blinding: [u8; 32],
    spp_private_tx_hash: &[u8; 32],
    what: &str,
) -> Result<Named> {
    let position = proof_input(position)?;
    let usdc_asset = asset_field(facts.usdc_mint.as_array()).map_err(err)?;
    let terms = &facts.position;
    ensure!(position.asset == usdc_asset, "the position note is not USDC");
    ensure_authority_note(&position, &terms.data_hash()?, facts.margin, "the position note")?;
    let private_tx_hash = matching_private_tx_hash(
        &[position.hash().map_err(err)?],
        &[written.hash().map_err(err)?],
        &private_tx_blinding,
        spp_private_tx_hash,
        what,
    )?;
    Ok(Named {
        public_input_hash: keeper_public(&private_tx_hash, &usdc_asset, facts, written_field, &written.blinding)?,
        private_tx_hash,
        ring: ring_field()?,
        usdc_asset,
        authority: AUTHORITY_OWNER,
        maker: terms.maker_field()?,
        market: market_field(terms.market, terms.days),
        side: side_field(terms.sell),
        lots: right_align(u128::from(terms.lots)),
        entry: price_field(terms.entry),
        funding_entry: price_field(terms.funding_entry),
        margin: right_align(u128::from(facts.margin)),
        deadline: right_align(u128::from(facts.deadline)),
        position,
        commitment: terms.commitment,
        private_tx_blinding,
    })
}

/// The witness of part of a position liquidated, for the transaction the pool proves: the
/// position in, and what is left of it out, with `lots_left` open, its funding settled to
/// `funding_now`, and `margin_left`. Any keeper can make it: it takes no secret.
#[allow(clippy::too_many_arguments)]
pub fn liquidate_witness(
    facts: &KeeperFacts,
    position: &SppProofInputUtxo,
    left: &SppProofOutputUtxo,
    lots_left: u64,
    funding_now: i64,
    margin_left: u64,
    private_tx_blinding: [u8; 32],
    output_tree_id: u16,
    spp_private_tx_hash: &[u8; 32],
) -> Result<LiquidateWitness> {
    let left = proof_note(left, output_tree_id)?;
    let after = Held {
        lots: lots_left,
        funding_entry: funding_now,
        ..facts.position
    };
    ensure_authority_note(&left, &after.data_hash()?, margin_left, "what is left of the position")?;
    let named = named_witness(
        facts,
        position,
        &left,
        &left_field(lots_left, funding_now, margin_left)?,
        private_tx_blinding,
        spp_private_tx_hash,
        "liquidation",
    )?;
    Ok(LiquidateWitness {
        named,
        lots_left: right_align(u128::from(lots_left)),
        funding_now: price_field(funding_now),
        margin_left: right_align(u128::from(margin_left)),
        left,
    })
}

/// The witness of a whole position ended by a keeper, for the transaction the pool proves: the
/// position in, and a settlement note for `owed` out. It serves a liquidation that leaves
/// nothing open and a winner closed against a short pool alike.
pub fn end_witness(
    facts: &KeeperFacts,
    position: &SppProofInputUtxo,
    settlement: &SppProofOutputUtxo,
    owed: u64,
    private_tx_blinding: [u8; 32],
    output_tree_id: u16,
    spp_private_tx_hash: &[u8; 32],
) -> Result<EndWitness> {
    let settlement = proof_note(settlement, output_tree_id)?;
    ensure_authority_note(
        &settlement,
        &end_hash(&facts.position.commitment)?,
        owed,
        "the settlement note",
    )?;
    let owed_field = right_align(u128::from(owed));
    let named = named_witness(
        facts,
        position,
        &settlement,
        &owed_field,
        private_tx_blinding,
        spp_private_tx_hash,
        "liquidation",
    )?;
    Ok(EndWitness {
        named,
        owed: owed_field,
        settlement,
    })
}

/// The public input of a member's claim, as the program recomputes it.
pub fn claim_public(private_tx_hash: &[u8; 32], usdc_asset: &[u8; 32], deadline: u64) -> Result<[u8; 32]> {
    public_input(&[
        private_tx_hash,
        &ring_field()?,
        usdc_asset,
        &AUTHORITY_OWNER,
        &right_align(u128::from(deadline)),
    ])
    .map_err(err)
}

/// The witness of a member's claim, for the transaction the pool proves: the account note and
/// the settlement note in, the account note out. `list` is the account's list before, `place`
/// the place that holds the position's commitment, and `close_secret` the member's.
#[allow(clippy::too_many_arguments)]
pub fn claim_witness(
    usdc_mint: &Address,
    account: &SppProofInputUtxo,
    settlement: &SppProofInputUtxo,
    after: &SppProofOutputUtxo,
    list: &List,
    place: usize,
    close_secret: [u8; 32],
    deadline: u64,
    private_tx_blinding: [u8; 32],
    output_tree_id: u16,
    spp_private_tx_hash: &[u8; 32],
) -> Result<ClaimWitness> {
    let account = proof_input(account)?;
    let settlement = proof_input(settlement)?;
    let after = proof_note(after, output_tree_id)?;
    let ring = ring_field()?;
    let usdc_asset = asset_field(usdc_mint.as_array()).map_err(err)?;
    ensure_account(&account, &ring, &usdc_asset, "the account note")?;
    ensure!(
        account.ring_data_hash == list_hash(list)?,
        "the list is not the account note's"
    );
    let commitment = commitment(&account.owner_hash, &close_key(&close_secret)?)?;
    let cleared = list_without(list, place, &commitment)?;
    ensure!(settlement.asset == usdc_asset, "the settlement note is not USDC");
    let held = amount_of(&settlement)?;
    ensure_authority_note(&settlement, &end_hash(&commitment)?, held, "the settlement note")?;
    ensure_account(&after, &ring, &usdc_asset, "the account note written")?;
    ensure!(
        after.owner_hash == account.owner_hash,
        "the account note written is not the member's"
    );
    ensure!(
        after.ring_data_hash == list_hash(&cleared)?,
        "the account note written still lists the position, or has lost another"
    );
    let private_tx_hash = matching_private_tx_hash(
        &[account.hash().map_err(err)?, settlement.hash().map_err(err)?],
        &[after.hash().map_err(err)?],
        &private_tx_blinding,
        spp_private_tx_hash,
        "claim",
    )?;
    Ok(ClaimWitness {
        public_input_hash: claim_public(&private_tx_hash, &usdc_asset, deadline)?,
        private_tx_hash,
        ring,
        usdc_asset,
        authority: AUTHORITY_OWNER,
        deadline: right_align(u128::from(deadline)),
        account,
        settlement,
        after,
        list: *list,
        place,
        close_secret,
        private_tx_blinding,
    })
}

/// The audit circuit's witness: a member's account note shown to the auditor who chose
/// `challenge`, with the indexer's proofs that the note is in the pool's tree (`state`) and that
/// its nullifier is not in the nullifier tree (`absent`). `signing_pubkey` and `nullifier_key`
/// are the member's. Nothing is spent, and no instruction carries the proof
/// (`docs/collateral_and_makers_spec.md`, section 17.12).
pub fn audit_witness(
    usdc_mint: &Address,
    account: &SppProofInputUtxo,
    signing_pubkey: &spr_keypair::PublicKey,
    nullifier_key: &spr_keypair::NullifierKey,
    challenge: &[u8; 32],
    state: MerkleProof,
    absent: NonInclusionProof,
) -> Result<AuditWitness> {
    let nullifier = account.nullifier;
    let account = proof_input(account)?;
    let ring = ring_field()?;
    let usdc_asset = asset_field(usdc_mint.as_array()).map_err(err)?;
    ensure_account(&account, &ring, &usdc_asset, "the account note")?;
    let owner = spr_keypair::hash::owner_hash(signing_pubkey, &nullifier_key.pubkey().map_err(err)?).map_err(err)?;
    ensure!(account.owner_hash == owner, "the account note is not this member's");
    let hash = account.hash().map_err(err)?;
    ensure!(
        nullifier_key.nullifier(&hash, &account.blinding).map_err(err)? == nullifier,
        "the nullifier is not the account note's"
    );
    ensure!(state.leaf == hash, "the tree's proof is of another note");
    ensure!(
        absent.leaf == nullifier,
        "the nullifier tree's proof is of another nullifier"
    );
    let public_input_hash = crate::audit::account_public_of(
        &usdc_asset,
        &owner,
        &account.ring_data_hash,
        &account.tree_id,
        challenge,
        &nullifier,
        &state.root,
        &absent.root,
    )?;
    Ok(AuditWitness {
        public_input_hash,
        ring,
        usdc_asset,
        challenge: crate::audit::challenge_field(challenge)?,
        nullifier,
        utxo_root: state.root,
        nullifier_root: absent.root,
        account,
        key_hash: signing_pubkey.owner_proof_input_hash().map_err(err)?,
        nullifier_secret: nullifier_secret_field(nullifier_key),
        state,
        absent,
    })
}

/// A circuit's compressed proof as the program takes it.
pub fn proof_of(compressed: &whether_perps_ring_prover::CompressedProof) -> Proof {
    Proof {
        a: compressed.proof_a,
        b: compressed.proof_b,
        c: compressed.proof_c,
    }
}

/// Initialize, by the program's upgrade authority: the config, and the ring registered with the
/// pool.
pub fn initialize(upgrade_authority: Pubkey, perps_program: Pubkey, usdc_mint: Pubkey) -> Instruction {
    let program_data = Pubkey::find_program_address(
        &[program_id().as_ref()],
        &Pubkey::new_from_array(whether_perps_ring::instructions::initialize::BPF_LOADER_UPGRADEABLE_ID.to_bytes()),
    )
    .0;
    let mut data = vec![tag::INITIALIZE];
    data.extend_from_slice(perps_program.as_ref());
    data.extend_from_slice(usdc_mint.as_ref());
    Instruction {
        program_id: program_id(),
        accounts: vec![
            AccountMeta::new(upgrade_authority, true),
            AccountMeta::new(config_pda(), false),
            AccountMeta::new_readonly(program_data, false),
            AccountMeta::new_readonly(Pubkey::default(), false),
            AccountMeta::new_readonly(pda::protocol_config(), false),
            AccountMeta::new(ring_auth_pda(), false),
            AccountMeta::new_readonly(Pubkey::new_from_array(SHIELDED_POOL_PROGRAM_ID), false),
        ],
        data,
    }
}

/// A ring transaction's accounts as the pool takes them (payer, output tree, the pool, the system
/// program, `ring_auth`, the input tree, the nullifier accounts, the owner signers, then any
/// withdrawal's accounts), under this program. The authority is listed but does not sign: the
/// program signs for it.
fn ring_transact_accounts(
    payer: Pubkey,
    tree: Pubkey,
    transact: &TransactIxData,
    owner_signers: Vec<Pubkey>,
    withdrawals: Vec<TransactInterfaceTransferAccounts>,
) -> Instruction {
    let mut instruction = RingTransact {
        payer,
        input_trees: vec![tree],
        output_tree: tree,
        ring_program_id: program_id(),
        owner_signers,
        interface_transfer_accounts: withdrawals,
        data: transact.clone(),
    }
    .instruction();
    let authority = authority_pda();
    for meta in &mut instruction.accounts {
        if meta.pubkey == authority {
            meta.is_signer = false;
        }
    }
    instruction
}

/// What a keeper's instruction states of the note it writes
/// (`docs/collateral_and_makers_spec.md`, section 17): what the rules leave of the position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Left {
    /// The size left open, in thousandths of a lot. Nothing when the whole position ends: the
    /// note written is then a settlement note.
    pub lots: u64,
    /// The market's funding index the position is settled to.
    pub funding: i64,
    /// The amount of the note written, raw USDC: the margin of what is left open, or what the
    /// member is owed.
    pub amount: u64,
    /// The blinding of the note written.
    pub blinding: [u8; 32],
}

/// A member's own transaction on their account note, under `tag`: the config, then the ring
/// transaction's accounts with no owner signer, since the member's key signs inside the pool's
/// proof.
fn account_move(
    tag: u8,
    payer: Pubkey,
    tree: Pubkey,
    proof: Proof,
    transact: TransactIxData,
    withdrawals: Vec<TransactInterfaceTransferAccounts>,
) -> Result<Instruction> {
    let mut accounts = vec![AccountMeta::new_readonly(config_pda(), false)];
    accounts.extend(ring_transact_accounts(payer, tree, &transact, Vec::new(), withdrawals).accounts);
    let mut data = vec![tag];
    data.extend(wincode::serialize(&MoveIxData { proof, transact }).map_err(err)?);
    Ok(Instruction {
        program_id: program_id(),
        accounts,
        data,
    })
}

/// Open: a member's account note, made once. Anyone pays and sends, and `payer` also pays the
/// rent of the member's place in the register.
pub fn open(
    payer: Pubkey,
    tree: Pubkey,
    proof: Proof,
    member: [u8; 32],
    transact: TransactIxData,
) -> Result<Instruction> {
    let mut accounts = vec![
        AccountMeta::new_readonly(config_pda(), false),
        AccountMeta::new(payer, true),
        AccountMeta::new(member_pda(&member), false),
        AccountMeta::new_readonly(Pubkey::default(), false),
    ];
    accounts.extend(ring_transact_accounts(payer, tree, &transact, Vec::new(), Vec::new()).accounts);
    let mut data = vec![tag::OPEN];
    data.extend(
        wincode::serialize(&OpenIxData {
            proof,
            tag: member,
            transact,
        })
        .map_err(err)?,
    );
    Ok(Instruction {
        program_id: program_id(),
        accounts,
        data,
    })
}

/// Fund: a plain note of the member added to their account note.
pub fn fund(payer: Pubkey, tree: Pubkey, proof: Proof, transact: TransactIxData) -> Result<Instruction> {
    account_move(tag::FUND, payer, tree, proof, transact, Vec::new())
}

/// Withdraw: USDC out of a member's account note, into a plain note or, with `withdrawals`, out
/// of the pool.
pub fn withdraw(
    payer: Pubkey,
    tree: Pubkey,
    proof: Proof,
    transact: TransactIxData,
    withdrawals: Vec<TransactInterfaceTransferAccounts>,
) -> Result<Instruction> {
    account_move(tag::WITHDRAW, payer, tree, proof, transact, withdrawals)
}

/// The accounts of the perps program with collateral that a member's trade touches: the
/// program, its config, the market's terms, the maker, the maker market, the maker's pool, the
/// ring's till (the authority's token account), the insurance fund, the treasury and the token
/// program.
pub struct CollateralAccounts {
    pub program: Pubkey,
    pub config: Pubkey,
    pub terms: Pubkey,
    pub maker: Pubkey,
    pub market: Pubkey,
    pub pool: Pubkey,
    pub till: Pubkey,
    pub insurance: Pubkey,
    pub treasury: Pubkey,
    pub token_program: Pubkey,
}

/// OpenPosition: a position opened from a member's account note. Anyone pays and sends, and
/// the member's key signs inside the pool's proof. The authority owns the position, so it is the
/// pool transaction's one owner signer, and the program signs for it. `held` is the position as
/// its note says it, entered at the member's limit, `margin` and `blinding` are that note's
/// amount and blinding, and `sequence` is the update the quote was made on. `fee` is the accounts
/// of the transaction's one withdrawal: the taker fee, paid to the till.
#[allow(clippy::too_many_arguments)]
pub fn open_position(
    payer: Pubkey,
    perps: &CollateralAccounts,
    tree: Pubkey,
    proof: Proof,
    held: &Held,
    margin: u64,
    blinding: [u8; 32],
    sequence: u64,
    transact: TransactIxData,
    fee: TransactInterfaceTransferAccounts,
) -> Result<Instruction> {
    let mut accounts = vec![
        AccountMeta::new_readonly(config_pda(), false),
        AccountMeta::new_readonly(perps.program, false),
        AccountMeta::new_readonly(perps.config, false),
        AccountMeta::new(perps.terms, false),
        AccountMeta::new(perps.maker, false),
        AccountMeta::new(perps.market, false),
        AccountMeta::new_readonly(perps.pool, false),
        AccountMeta::new(perps.till, false),
        AccountMeta::new(perps.insurance, false),
        AccountMeta::new(perps.treasury, false),
        AccountMeta::new_readonly(perps.token_program, false),
        AccountMeta::new_readonly(authority_pda(), false),
    ];
    accounts.extend(ring_transact_accounts(payer, tree, &transact, vec![authority_pda()], vec![fee]).accounts);
    let mut data = vec![tag::OPEN_POSITION];
    data.extend(
        wincode::serialize(&OpenPositionIxData {
            proof,
            sell: held.sell,
            lots: held.lots,
            limit: held.entry,
            sequence,
            funding_entry: held.funding_entry,
            margin,
            note: Stated {
                commitment: held.commitment,
                blinding,
            },
            transact,
        })
        .map_err(err)?,
    );
    Ok(Instruction {
        program_id: program_id(),
        accounts,
        data,
    })
}

/// ClosePosition: the whole of a position closed into the member's account note. Anyone pays
/// and sends, and the member's key signs inside the pool's proof. `held` and `margin` are the
/// position as its note says it, `limit` the member's limit for the close and `sequence` the
/// update the quote was made on. `crossing` is the accounts of the transaction's one public
/// amount, to or from the till, when the close moves one.
#[allow(clippy::too_many_arguments)]
pub fn close_position(
    payer: Pubkey,
    perps: &CollateralAccounts,
    tree: Pubkey,
    proof: Proof,
    held: &Held,
    margin: u64,
    limit: i64,
    sequence: u64,
    transact: TransactIxData,
    crossing: Option<TransactInterfaceTransferAccounts>,
) -> Result<Instruction> {
    let mut accounts = vec![
        AccountMeta::new_readonly(config_pda(), false),
        AccountMeta::new_readonly(perps.program, false),
        AccountMeta::new_readonly(perps.config, false),
        AccountMeta::new(perps.terms, false),
        AccountMeta::new(perps.maker, false),
        AccountMeta::new(perps.market, false),
        AccountMeta::new(perps.pool, false),
        AccountMeta::new(perps.till, false),
        AccountMeta::new(perps.insurance, false),
        AccountMeta::new(perps.treasury, false),
        AccountMeta::new_readonly(perps.token_program, false),
        AccountMeta::new_readonly(authority_pda(), false),
    ];
    accounts.extend(
        ring_transact_accounts(
            payer,
            tree,
            &transact,
            vec![authority_pda()],
            crossing.into_iter().collect(),
        )
        .accounts,
    );
    let mut data = vec![tag::CLOSE_POSITION];
    data.extend(
        wincode::serialize(&ClosePositionIxData {
            proof,
            sell: held.sell,
            lots: held.lots,
            entry: held.entry,
            funding_entry: held.funding_entry,
            margin,
            limit,
            sequence,
            transact,
        })
        .map_err(err)?,
    );
    Ok(Instruction {
        program_id: program_id(),
        accounts,
        data,
    })
}

/// AdjustMargin: margin added to a position from the member's account note, or taken out of it.
/// Anyone pays and sends, and the member's key signs inside the pool's proof. `blinding` is that
/// of the position note written.
#[allow(clippy::too_many_arguments)]
pub fn adjust_margin(
    payer: Pubkey,
    perps: &CollateralAccounts,
    tree: Pubkey,
    proof: Proof,
    held: &Held,
    margin_before: u64,
    margin_after: u64,
    blinding: [u8; 32],
    transact: TransactIxData,
) -> Result<Instruction> {
    let mut accounts = vec![
        AccountMeta::new_readonly(config_pda(), false),
        AccountMeta::new_readonly(perps.terms, false),
        AccountMeta::new_readonly(perps.maker, false),
        AccountMeta::new_readonly(authority_pda(), false),
    ];
    accounts.extend(ring_transact_accounts(payer, tree, &transact, vec![authority_pda()], Vec::new()).accounts);
    let mut data = vec![tag::ADJUST_MARGIN];
    data.extend(
        wincode::serialize(&AdjustMarginIxData {
            proof,
            sell: held.sell,
            lots: held.lots,
            entry: held.entry,
            funding_entry: held.funding_entry,
            margin_before,
            margin_after,
            note: Stated {
                commitment: held.commitment,
                blinding,
            },
            transact,
        })
        .map_err(err)?,
    );
    Ok(Instruction {
        program_id: program_id(),
        accounts,
        data,
    })
}

/// What Liquidate and Reduce carry: the position as its note says it, and the note written.
fn keeper_data(proof: Proof, held: &Held, margin: u64, left: &Left, transact: TransactIxData) -> LiquidateIxData {
    LiquidateIxData {
        proof,
        sell: held.sell,
        lots: held.lots,
        entry: held.entry,
        funding_entry: held.funding_entry,
        margin,
        lots_left: left.lots,
        funding_now: left.funding,
        amount: left.amount,
        note: Stated {
            commitment: held.commitment,
            blinding: left.blinding,
        },
        transact,
    }
}

/// Liquidate: a keeper liquidates the position `held`, whose note holds `margin`. Anyone may
/// send it. `left` is the note the transaction writes, as the rules leave it. `keeper_tokens` is
/// where the keeper's half of the penalty is paid, and `crossing` the accounts of the
/// transaction's one public amount, to the till, when it has one.
#[allow(clippy::too_many_arguments)]
pub fn liquidate(
    payer: Pubkey,
    perps: &CollateralAccounts,
    keeper_tokens: Pubkey,
    tree: Pubkey,
    proof: Proof,
    held: &Held,
    margin: u64,
    left: &Left,
    transact: TransactIxData,
    crossing: Option<TransactInterfaceTransferAccounts>,
) -> Result<Instruction> {
    let mut accounts = vec![
        AccountMeta::new_readonly(config_pda(), false),
        AccountMeta::new_readonly(perps.program, false),
        AccountMeta::new_readonly(perps.config, false),
        AccountMeta::new(perps.terms, false),
        AccountMeta::new(perps.maker, false),
        AccountMeta::new(perps.market, false),
        AccountMeta::new(perps.pool, false),
        AccountMeta::new(perps.till, false),
        AccountMeta::new(perps.insurance, false),
        AccountMeta::new(perps.treasury, false),
        AccountMeta::new_readonly(perps.token_program, false),
        AccountMeta::new_readonly(authority_pda(), false),
        AccountMeta::new(keeper_tokens, false),
    ];
    accounts.extend(
        ring_transact_accounts(
            payer,
            tree,
            &transact,
            vec![authority_pda()],
            crossing.into_iter().collect(),
        )
        .accounts,
    );
    let mut data = vec![tag::LIQUIDATE];
    data.extend(wincode::serialize(&keeper_data(proof, held, margin, left, transact)).map_err(err)?);
    Ok(Instruction {
        program_id: program_id(),
        accounts,
        data,
    })
}

/// Reduce: a keeper closes the winning position `held`, whose note holds `margin`, against its
/// maker's short pool. Anyone may send it. `left` is the settlement note the transaction writes:
/// no size, and what the rule pays the member. `crossing` is the accounts of the transaction's
/// one public amount, a deposit from the till, when the rule pays anything above the margin.
#[allow(clippy::too_many_arguments)]
pub fn reduce(
    payer: Pubkey,
    perps: &CollateralAccounts,
    tree: Pubkey,
    proof: Proof,
    held: &Held,
    margin: u64,
    left: &Left,
    transact: TransactIxData,
    crossing: Option<TransactInterfaceTransferAccounts>,
) -> Result<Instruction> {
    let mut accounts = vec![
        AccountMeta::new_readonly(config_pda(), false),
        AccountMeta::new_readonly(perps.program, false),
        AccountMeta::new_readonly(perps.config, false),
        AccountMeta::new(perps.terms, false),
        AccountMeta::new(perps.maker, false),
        AccountMeta::new(perps.market, false),
        AccountMeta::new(perps.pool, false),
        AccountMeta::new(perps.till, false),
        AccountMeta::new(perps.insurance, false),
        AccountMeta::new(perps.treasury, false),
        AccountMeta::new_readonly(perps.token_program, false),
        AccountMeta::new_readonly(authority_pda(), false),
    ];
    accounts.extend(
        ring_transact_accounts(
            payer,
            tree,
            &transact,
            vec![authority_pda()],
            crossing.into_iter().collect(),
        )
        .accounts,
    );
    let mut data = vec![tag::REDUCE];
    data.extend(wincode::serialize(&keeper_data(proof, held, margin, left, transact)).map_err(err)?);
    Ok(Instruction {
        program_id: program_id(),
        accounts,
        data,
    })
}

/// Claim: a settlement note taken into the member's account note. Anyone pays and sends, and
/// the member's key signs inside the pool's proof.
pub fn claim(payer: Pubkey, tree: Pubkey, proof: Proof, transact: TransactIxData) -> Result<Instruction> {
    let mut accounts = vec![AccountMeta::new_readonly(config_pda(), false)];
    accounts.extend(ring_transact_accounts(payer, tree, &transact, vec![authority_pda()], Vec::new()).accounts);
    let mut data = vec![tag::CLAIM];
    data.extend(wincode::serialize(&MoveIxData { proof, transact }).map_err(err)?);
    Ok(Instruction {
        program_id: program_id(),
        accounts,
        data,
    })
}

/// Shield: a ring deposit by `depositor`, forwarded by the program with the ring's signature.
pub fn shield(tree: Pubkey, depositor: Pubkey, deposits: Vec<RingAssetDeposit>) -> Result<Instruction> {
    let mut instruction = RingDeposit {
        tree,
        depositor,
        ring_program_id: program_id(),
        deposits,
    }
    .instruction()
    .map_err(err)?;
    *instruction
        .data
        .first_mut()
        .ok_or_else(|| anyhow!("empty ring deposit"))? = tag::SHIELD;
    Ok(instruction)
}

/// The ring program's config account, decoded: the perps program it trades on and its USDC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingConfig {
    pub perps_program: Pubkey,
    pub usdc_mint: Pubkey,
}

pub fn ring_config_of(data: &[u8]) -> Result<RingConfig> {
    use whether_perps_ring::state::config;
    ensure!(
        data.len() == config::LEN && data[0] == config::KIND && data[1] == config::VERSION,
        "the account is not the ring program's config"
    );
    let key = |at: usize| Pubkey::new_from_array(data[at..at + 32].try_into().expect("32 bytes"));
    Ok(RingConfig {
        perps_program: key(config::PERPS),
        usdc_mint: key(config::USDC_MINT),
    })
}

/// Where the pool's own config for a ring keeps the ring's program and whether it is active.
const POOL_RING_PROGRAM: usize = 33;
const POOL_RING_ACTIVATED: usize = 67;

/// Whether the pool's config for this ring (the account at [`ring_auth_pda`]) names this program
/// and is active. A ring that is registered and not active moves nothing.
pub fn pool_ring_is_active(data: &[u8]) -> bool {
    data.len() > POOL_RING_ACTIVATED
        && data[POOL_RING_PROGRAM..POOL_RING_PROGRAM + 32] == program_id().to_bytes()
        && data[POOL_RING_ACTIVATED] == 1
}

// ─── program/kpi private contracts (binaries, ranges, slope options) ─────────

/// The public facts of a `program/kpi` contract entry or claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContractFacts {
    pub usdc_mint: Address,
    pub stake: ContractStake,
    pub deadline: u64,
}

fn contract_terms(stake: &ContractStake) -> Result<[u8; 32]> {
    public_input(&[
        &stake.contract_field()?,
        &stake.maker_field()?,
        &right_align(u128::from(stake.side)),
        &right_align(u128::from(stake.units)),
        &right_align(u128::from(stake.cost)),
    ])
    .map_err(err)
}

/// The public input of `EnterContract`, as the ring program recomputes it.
pub fn enter_contract_public(
    private_tx_hash: &[u8; 32],
    usdc_asset: &[u8; 32],
    facts: &ContractFacts,
    blinding: &[u8; 32],
) -> Result<[u8; 32]> {
    let terms = contract_terms(&facts.stake)?;
    public_input(&[
        private_tx_hash,
        &ring_field()?,
        usdc_asset,
        &AUTHORITY_OWNER,
        &terms,
        &right_align(u128::from(facts.deadline)),
        &stated_field(&facts.stake.commitment, blinding)?,
    ])
    .map_err(err)
}

/// The public input of `ClaimContract`, as the ring program recomputes it.
pub fn claim_contract_public(
    private_tx_hash: &[u8; 32],
    usdc_asset: &[u8; 32],
    facts: &ContractFacts,
) -> Result<[u8; 32]> {
    let terms = contract_terms(&facts.stake)?;
    public_input(&[
        private_tx_hash,
        &ring_field()?,
        usdc_asset,
        &AUTHORITY_OWNER,
        &terms,
        &right_align(u128::from(facts.deadline)),
    ])
    .map_err(err)
}

/// Builds the witness for `EnterContract`: member's account note in, 0-amount authority
/// contract note + updated account note out.
#[allow(clippy::too_many_arguments)]
pub fn enter_contract_witness(
    facts: &ContractFacts,
    account: &SppProofInputUtxo,
    contract_note: &SppProofOutputUtxo,
    after: &SppProofOutputUtxo,
    list: &List,
    place: usize,
    close_key: [u8; 32],
    private_tx_blinding: [u8; 32],
    output_tree_id: u16,
    spp_private_tx_hash: &[u8; 32],
) -> Result<EnterContractWitness> {
    let account = proof_input(account)?;
    let contract_note = proof_note(contract_note, output_tree_id)?;
    let after = proof_note(after, output_tree_id)?;
    let ring = ring_field()?;
    let usdc_asset = asset_field(facts.usdc_mint.as_array()).map_err(err)?;
    let stake = &facts.stake;
    ensure_account(&account, &ring, &usdc_asset, "the account note")?;
    ensure!(
        account.ring_data_hash == list_hash(list)?,
        "the list is not the account note's"
    );
    ensure!(
        stake.commitment == commitment(&account.owner_hash, &close_key)?,
        "the contract commitment is not of this member and this close key"
    );
    let listed = list_with(list, place, &stake.commitment)?;
    ensure!(
        contract_note.owner_hash == AUTHORITY_OWNER
            && contract_note.ring_program_id == ring
            && contract_note.asset == usdc_asset,
        "the contract note is not the authority's USDC in the ring"
    );
    ensure!(
        contract_note.data_hash == stake.data_hash()? && is_zero(&contract_note.ring_data_hash),
        "the contract note's data does not match the contract stake"
    );
    ensure!(amount_of(&contract_note)? == 0, "the contract note's amount must be 0");
    ensure_account(&after, &ring, &usdc_asset, "the account note written")?;
    ensure!(
        after.owner_hash == account.owner_hash,
        "the account note written is not the member's"
    );
    ensure!(
        after.ring_data_hash == list_hash(&listed)?,
        "the account note written does not list the contract commitment"
    );
    let private_tx_hash = matching_private_tx_hash(
        &[account.hash().map_err(err)?],
        &[contract_note.hash().map_err(err)?, after.hash().map_err(err)?],
        &private_tx_blinding,
        spp_private_tx_hash,
        "contract entry",
    )?;
    Ok(EnterContractWitness {
        public_input_hash: enter_contract_public(&private_tx_hash, &usdc_asset, facts, &contract_note.blinding)?,
        private_tx_hash,
        ring,
        usdc_asset,
        authority: AUTHORITY_OWNER,
        contract: stake.contract_field()?,
        maker: stake.maker_field()?,
        side: right_align(u128::from(stake.side)),
        units: right_align(u128::from(stake.units)),
        cost: right_align(u128::from(stake.cost)),
        deadline: right_align(u128::from(facts.deadline)),
        account,
        contract_note,
        after,
        list: *list,
        place,
        close_key,
        private_tx_blinding,
    })
}

/// Builds the witness for `ClaimContract` (settled claim or timed-out refund): member's account
/// note + authority contract note in, updated account note out.
#[allow(clippy::too_many_arguments)]
pub fn claim_contract_witness(
    facts: &ContractFacts,
    account: &SppProofInputUtxo,
    contract_note: &SppProofInputUtxo,
    after: &SppProofOutputUtxo,
    list: &List,
    place: usize,
    close_secret: [u8; 32],
    private_tx_blinding: [u8; 32],
    output_tree_id: u16,
    spp_private_tx_hash: &[u8; 32],
) -> Result<ClaimContractWitness> {
    let account = proof_input(account)?;
    let contract_note = proof_input(contract_note)?;
    let after = proof_note(after, output_tree_id)?;
    let ring = ring_field()?;
    let usdc_asset = asset_field(facts.usdc_mint.as_array()).map_err(err)?;
    let stake = &facts.stake;
    ensure_account(&account, &ring, &usdc_asset, "the account note")?;
    ensure!(
        account.ring_data_hash == list_hash(list)?,
        "the list is not the account note's"
    );
    let expected_commit = commitment(&account.owner_hash, &close_key(&close_secret)?)?;
    ensure!(
        stake.commitment == expected_commit,
        "the close secret does not open this contract commitment"
    );
    let unlisted = list_without(list, place, &stake.commitment)?;
    ensure!(
        contract_note.owner_hash == AUTHORITY_OWNER
            && contract_note.ring_program_id == ring
            && contract_note.asset == usdc_asset,
        "the contract note is not the authority's USDC in the ring"
    );
    ensure!(
        contract_note.data_hash == stake.data_hash()? && is_zero(&contract_note.ring_data_hash),
        "the contract note's data does not match the contract stake"
    );
    ensure!(amount_of(&contract_note)? == 0, "the contract note's amount must be 0");
    ensure_account(&after, &ring, &usdc_asset, "the account note written")?;
    ensure!(
        after.owner_hash == account.owner_hash,
        "the account note written is not the member's"
    );
    ensure!(
        after.ring_data_hash == list_hash(&unlisted)?,
        "the account note written still lists the contract commitment"
    );
    let private_tx_hash = matching_private_tx_hash(
        &[account.hash().map_err(err)?, contract_note.hash().map_err(err)?],
        &[after.hash().map_err(err)?],
        &private_tx_blinding,
        spp_private_tx_hash,
        "contract claim",
    )?;
    Ok(ClaimContractWitness {
        public_input_hash: claim_contract_public(&private_tx_hash, &usdc_asset, facts)?,
        private_tx_hash,
        ring,
        usdc_asset,
        authority: AUTHORITY_OWNER,
        contract: stake.contract_field()?,
        maker: stake.maker_field()?,
        side: right_align(u128::from(stake.side)),
        units: right_align(u128::from(stake.units)),
        cost: right_align(u128::from(stake.cost)),
        deadline: right_align(u128::from(facts.deadline)),
        account,
        contract_note,
        after,
        list: *list,
        place,
        close_secret,
        private_tx_blinding,
    })
}

/// SetKpi (tag 15): upgrade authority registers the `program/kpi` program id on the ring.
pub fn set_kpi_ix(upgrade_authority: Pubkey, kpi_program: Pubkey) -> Instruction {
    let loader =
        Pubkey::new_from_array(whether_perps_ring::instructions::initialize::BPF_LOADER_UPGRADEABLE_ID.to_bytes());
    let program_data = Pubkey::find_program_address(&[program_id().as_ref()], &loader).0;
    let mut data = Vec::with_capacity(33);
    data.push(tag::SET_KPI);
    data.extend_from_slice(kpi_program.as_ref());
    Instruction {
        program_id: program_id(),
        accounts: vec![
            AccountMeta::new(upgrade_authority, true),
            AccountMeta::new(kpi_config_pda(), false),
            AccountMeta::new_readonly(program_data, false),
            AccountMeta::new_readonly(Pubkey::default(), false),
        ],
        data,
    }
}

/// Accounts for `program/kpi` contract ring instructions.
pub struct KpiAccounts {
    pub program: Pubkey,
    pub config: Pubkey,
    pub ring_pda: Pubkey,
    pub contract: Pubkey,
    pub escrow: Pubkey,
    pub maker: Pubkey,
    pub pool: Pubkey,
    pub used: Pubkey,
    pub till: Pubkey,
    pub treasury: Pubkey,
    pub instructions_sysvar: Pubkey,
    pub token_program: Pubkey,
}

/// EnterContract (tag 16): enter a `program/kpi` contract privately out of an account note.
#[allow(clippy::too_many_arguments)]
pub fn enter_contract_ix(
    payer: Pubkey,
    tree: Pubkey,
    kpi: &KpiAccounts,
    proof: Proof,
    stake: &ContractStake,
    quote_units: u64,
    price: i64,
    last_slot: u64,
    quote_id: u64,
    blinding: [u8; 32],
    transact: TransactIxData,
    crossing: TransactInterfaceTransferAccounts,
) -> Result<Instruction> {
    let mut accounts = vec![
        AccountMeta::new_readonly(config_pda(), false),
        AccountMeta::new_readonly(kpi_config_pda(), false),
        AccountMeta::new_readonly(kpi.program, false),
        AccountMeta::new(payer, true),
        AccountMeta::new_readonly(kpi.config, false),
        AccountMeta::new_readonly(kpi.ring_pda, false),
        AccountMeta::new(kpi.contract, false),
        AccountMeta::new(kpi.escrow, false),
        AccountMeta::new_readonly(kpi.maker, false),
        AccountMeta::new(kpi.pool, false),
        AccountMeta::new(kpi.used, false),
        AccountMeta::new(kpi.till, false),
        AccountMeta::new(kpi.treasury, false),
        AccountMeta::new_readonly(kpi.instructions_sysvar, false),
        AccountMeta::new_readonly(kpi.token_program, false),
        AccountMeta::new_readonly(Pubkey::default(), false),
        AccountMeta::new_readonly(authority_pda(), false),
    ];
    accounts.extend(ring_transact_accounts(payer, tree, &transact, vec![authority_pda()], vec![crossing]).accounts);
    let mut data = vec![tag::ENTER_CONTRACT];
    data.extend(
        wincode::serialize(&EnterContractIxData {
            proof,
            side: stake.side,
            units: stake.units,
            cost: stake.cost,
            quote_units,
            price,
            last_slot,
            quote_id,
            note: Stated {
                commitment: stake.commitment,
                blinding,
            },
            transact,
        })
        .map_err(err)?,
    );
    Ok(Instruction {
        program_id: program_id(),
        accounts,
        data,
    })
}

/// ClaimContract (tag 17): claim a settled contract or refund a timed-out contract privately.
#[allow(clippy::too_many_arguments)]
pub fn claim_contract_ix(
    payer: Pubkey,
    tree: Pubkey,
    kpi: &KpiAccounts,
    proof: Proof,
    stake: &ContractStake,
    refund: bool,
    transact: TransactIxData,
    crossing: Option<TransactInterfaceTransferAccounts>,
) -> Result<Instruction> {
    let mut accounts = vec![
        AccountMeta::new_readonly(config_pda(), false),
        AccountMeta::new_readonly(kpi_config_pda(), false),
        AccountMeta::new_readonly(kpi.program, false),
        AccountMeta::new_readonly(kpi.config, false),
        AccountMeta::new_readonly(kpi.ring_pda, false),
        AccountMeta::new(kpi.contract, false),
        AccountMeta::new(kpi.escrow, false),
        AccountMeta::new(kpi.till, false),
        AccountMeta::new_readonly(kpi.maker, false),
        AccountMeta::new(kpi.pool, false),
        AccountMeta::new_readonly(kpi.token_program, false),
        AccountMeta::new_readonly(authority_pda(), false),
    ];
    accounts.extend(
        ring_transact_accounts(
            payer,
            tree,
            &transact,
            vec![authority_pda()],
            crossing.into_iter().collect(),
        )
        .accounts,
    );
    let mut data = vec![tag::CLAIM_CONTRACT];
    data.extend(
        wincode::serialize(&ClaimContractIxData {
            proof,
            side: stake.side,
            units: stake.units,
            cost: stake.cost,
            refund,
            transact,
        })
        .map_err(err)?,
    );
    Ok(Instruction {
        program_id: program_id(),
        accounts,
        data,
    })
}
