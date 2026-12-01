//! The circuits of a member's account note on their own, with no chain
//! (`docs/collateral_and_makers_spec.md`, section 14): each proves what the rules allow, its proof
//! verifies under the program's own key for the public values it was made for and for no others,
//! and each refuses what would let a member have a second account note, change their list, or
//! hold a position that is not on it.

use anyhow::{anyhow, ensure, Result};
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use spr_keypair::{random_blinding, ShieldedKeypair};
use spr_transaction::{
    instructions::transact::{PrivateTxHash, SppProofInputs, SppProofOutputUtxo},
    utxo::SppProofInputUtxo,
    Mint,
};
use whether_perps_ring::{
    instructions::shared::{price_field, public_input, right_align, verify, Proof, VerifyingKey},
    verifying_keys,
};
use whether_perps_ring_prover::ProofInputUtxo;
use whether_perps_ring_sdk as sdk;
use whether_perps_ring_test::{address, compact, member_input, ring_transaction, shielded, untraced_tag};

const TREE: u16 = 1;
const DEADLINE: u64 = 1_800_000_000;
const HELD: u64 = 500_000_000;
const ADDED: u64 = 120_000_000;
const TAKEN: u64 = 75_000_000;

struct World {
    member: ShieldedKeypair,
    other: ShieldedKeypair,
    usdc: Mint,
    payer: Pubkey,
}

fn world() -> Result<World> {
    Ok(World {
        member: shielded(&Keypair::new())?,
        other: shielded(&Keypair::new())?,
        usdc: Mint::new(address(&Pubkey::new_unique()), 1),
        payer: Pubkey::new_unique(),
    })
}

/// A list with one position on it, as an account that has traded would hold.
fn one_position() -> Result<[u8; 32]> {
    let mut list = sdk::empty_list();
    list[3] = sdk::close_key(&random_blinding())?;
    sdk::list_hash(&list)
}

impl World {
    fn plain(&self, of: &ShieldedKeypair, amount: u64, in_ring: bool, leaf: u64) -> Result<SppProofInputUtxo> {
        member_input(
            &of.shielded_address()?,
            &of.nullifier_key,
            self.usdc,
            amount,
            random_blinding(),
            in_ring,
            TREE,
            leaf,
        )
    }

    fn account(&self, amount: u64, list: [u8; 32], leaf: u64) -> Result<SppProofInputUtxo> {
        sdk::account_input(
            &self.member.shielded_address()?,
            &self.member.nullifier_key,
            self.usdc,
            amount,
            random_blinding(),
            list,
            TREE,
            leaf,
        )
    }

    fn account_out(&self, amount: u64, list: [u8; 32]) -> Result<SppProofOutputUtxo> {
        sdk::account_output(self.usdc, amount, self.member.shielded_address()?, list)
    }

    /// The transaction the member signs: `inputs` in, `outputs` out, the first `shown` of them
    /// encrypted to the member and the rest padding.
    fn transaction(
        &self,
        inputs: Vec<SppProofInputUtxo>,
        outputs: &mut [SppProofOutputUtxo],
        shown: usize,
    ) -> Result<SppProofInputs> {
        let tags = (0..shown)
            .map(|index| {
                Ok((
                    self.member.get_recipient_request_view_tag(index as u64)?,
                    self.member.viewing_pubkey(),
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        ring_transaction(TREE, &self.member, inputs, outputs, &tags, &self.payer, DEADLINE, None)
    }
}

fn tx_hash(inputs: &[&ProofInputUtxo], outputs: &[&ProofInputUtxo], blinding: &[u8; 32]) -> Result<[u8; 32]> {
    let inputs: Vec<[u8; 32]> = inputs.iter().map(|n| n.hash()).collect::<Result<_, _>>()?;
    let outputs: Vec<[u8; 32]> = outputs.iter().map(|n| n.hash()).collect::<Result<_, _>>()?;
    Ok(PrivateTxHash::new(&inputs, &outputs, blinding).hash()?)
}

fn public(parts: &[&[u8; 32]]) -> Result<[u8; 32]> {
    let parts: Vec<&[u8]> = parts.iter().map(|part| part.as_slice()).collect();
    public_input(&parts).map_err(|e| anyhow!("{e:?}"))
}

fn accepts(proof: &Proof, input: [u8; 32], key: &VerifyingKey) -> bool {
    verify(proof, input, key).is_ok()
}

/// An account opened from a plain note of the member, in the ring or outside every ring.
struct Opened {
    transaction: SppProofInputs,
    funding: SppProofInputUtxo,
    account: SppProofOutputUtxo,
}

fn opened(w: &World, in_ring: bool) -> Result<Opened> {
    let funding = w.plain(&w.member, HELD, in_ring, 5)?;
    let mut outputs = vec![w.account_out(HELD, sdk::list_hash(&sdk::empty_list())?)?, compact()];
    let transaction = w.transaction(vec![funding.clone()], &mut outputs, 1)?;
    Ok(Opened {
        transaction,
        funding,
        account: outputs.swap_remove(0),
    })
}

impl Opened {
    fn witness(&self, w: &World) -> Result<(sdk::OpenWitness, [u8; 32])> {
        sdk::open_witness(
            &w.usdc.asset,
            &self.funding,
            &self.account,
            &w.member.signing_pubkey(),
            &w.member.nullifier_key,
            self.transaction.private_tx_blinding()?,
            TREE,
            &self.transaction.padding_independent_private_tx_hash()?,
        )
    }
}

/// Puts the witness's hashes right again after a change to its notes, so that only the rule under
/// test can refuse it.
fn rehash_open(witness: &mut sdk::OpenWitness) -> Result<()> {
    witness.private_tx_hash = tx_hash(&[&witness.funding], &[&witness.account], &witness.private_tx_blinding)?;
    witness.public_input_hash = public(&[
        &witness.private_tx_hash,
        &witness.ring,
        &witness.usdc_asset,
        &witness.tag,
    ])?;
    Ok(())
}

#[test]
fn an_account_is_opened_once_with_an_empty_list_under_the_members_own_tag() -> Result<()> {
    let w = world()?;
    let key = &verifying_keys::open::VERIFYINGKEY;
    let owner = w.member.shielded_address()?.owner_hash()?;
    for in_ring in [true, false] {
        let open = opened(&w, in_ring)?;
        let (witness, tag) = open.witness(&w)?;
        ensure!(
            tag == sdk::member_tag(&owner, &w.member.nullifier_key)?,
            "the tag is the member's"
        );
        let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("open proof: {e:?}"))?);
        ensure!(
            accepts(&proof, witness.public_input_hash, key),
            "the program's key accepts the proof"
        );
        ensure!(
            witness.public_input_hash == public(&[&witness.private_tx_hash, &witness.ring, &witness.usdc_asset, &tag])?,
            "the witness's public input is the one the program computes"
        );
        // registered under another tag, the member could open a second account
        let another = sdk::member_tag(&owner, &w.other.nullifier_key)?;
        ensure!(
            !accepts(
                &proof,
                public(&[&witness.private_tx_hash, &witness.ring, &witness.usdc_asset, &another])?,
                key
            ),
            "a proof must not verify under another tag"
        );
    }

    // the same member always has the same tag, and no one else has it
    ensure!(
        sdk::member_tag(&owner, &w.member.nullifier_key)? == opened(&w, true)?.witness(&w)?.1,
        "a member's tag does not change"
    );
    ensure!(
        sdk::member_tag(&w.other.shielded_address()?.owner_hash()?, &w.other.nullifier_key)?
            != sdk::member_tag(&owner, &w.member.nullifier_key)?,
        "two members have two tags"
    );

    let honest = opened(&w, true)?;

    // a tag made from a secret that is not the member's
    let (mut witness, _) = honest.witness(&w)?;
    witness.tag = sdk::member_tag(&owner, &w.other.nullifier_key)?;
    rehash_open(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a tag that is not the member's"
    );

    // an opening of the owner hash with another nullifier secret, and the tag that follows from it
    let (mut witness, _) = honest.witness(&w)?;
    witness.nullifier_secret = sdk::nullifier_secret_field(&w.other.nullifier_key);
    witness.tag = sdk::member_tag(&owner, &w.other.nullifier_key)?;
    rehash_open(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a secret that does not open the member's owner hash"
    );

    // an account that starts with a position already on its list
    let (mut witness, _) = honest.witness(&w)?;
    witness.account.ring_data_hash = one_position()?;
    rehash_open(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses a list that is not empty");

    // an account note with no list at all is a plain note, and opens nothing
    let (mut witness, _) = honest.witness(&w)?;
    witness.account.ring_data_hash = [0u8; 32];
    rehash_open(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses an account with no list");

    // an account made for someone other than the member whose note went in
    let (mut witness, _) = honest.witness(&w)?;
    witness.account.owner_hash = w.other.shielded_address()?.owner_hash()?;
    rehash_open(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses an account for another owner"
    );

    // opened from an account note: a member with an account would hold two
    let (mut witness, _) = honest.witness(&w)?;
    witness.funding.ring_data_hash = one_position()?;
    rehash_open(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses to open an account from an account note"
    );

    // the SDK says the same before any proof is asked for
    let mut listed = opened(&w, true)?;
    listed.account.ring_data_hash = Some(one_position()?);
    ensure!(listed.witness(&w).is_err(), "the SDK refuses a list that is not empty");
    Ok(())
}

/// An account funded with a plain note of `from`.
struct Funded {
    transaction: SppProofInputs,
    account: SppProofInputUtxo,
    funding: SppProofInputUtxo,
    after: SppProofOutputUtxo,
}

fn funded(w: &World, from: &ShieldedKeypair, list: [u8; 32], after_list: [u8; 32]) -> Result<Funded> {
    let account = w.account(HELD, list, 8)?;
    let funding = w.plain(from, ADDED, true, 9)?;
    let mut outputs = vec![w.account_out(HELD + ADDED, after_list)?, compact()];
    let transaction = w.transaction(vec![account.clone(), funding.clone()], &mut outputs, 1)?;
    Ok(Funded {
        transaction,
        account,
        funding,
        after: outputs.swap_remove(0),
    })
}

impl Funded {
    fn witness(&self, w: &World) -> Result<sdk::FundWitness> {
        sdk::fund_witness(
            &w.usdc.asset,
            &self.account,
            &self.funding,
            &self.after,
            self.transaction.private_tx_blinding()?,
            TREE,
            &self.transaction.padding_independent_private_tx_hash()?,
        )
    }
}

fn rehash_fund(witness: &mut sdk::FundWitness) -> Result<()> {
    witness.private_tx_hash = tx_hash(
        &[&witness.account, &witness.funding],
        &[&witness.after],
        &witness.private_tx_blinding,
    )?;
    witness.public_input_hash = public(&[&witness.private_tx_hash, &witness.ring, &witness.usdc_asset])?;
    Ok(())
}

#[test]
fn funding_an_account_keeps_its_member_and_its_list() -> Result<()> {
    let w = world()?;
    let key = &verifying_keys::fund::VERIFYINGKEY;
    for list in [sdk::list_hash(&sdk::empty_list())?, one_position()?] {
        let fund = funded(&w, &w.member, list, list)?;
        let witness = fund.witness(&w)?;
        let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("fund proof: {e:?}"))?);
        ensure!(
            accepts(&proof, witness.public_input_hash, key),
            "the program's key accepts the proof"
        );
        // under the key of another circuit it is no proof
        ensure!(
            !accepts(
                &proof,
                witness.public_input_hash,
                &verifying_keys::withdraw::VERIFYINGKEY
            ),
            "a fund's proof is not a withdrawal's"
        );
    }

    let list = one_position()?;
    let honest = funded(&w, &w.member, list, list)?;

    // the position dropped from the list while funding: it would be left out of every later proof
    let mut witness = honest.witness(&w)?;
    witness.after.ring_data_hash = sdk::list_hash(&sdk::empty_list())?;
    rehash_fund(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses a changed list");
    ensure!(
        funded(&w, &w.member, list, sdk::list_hash(&sdk::empty_list())?)?
            .witness(&w)
            .is_err(),
        "the SDK refuses a changed list"
    );

    // the account written for someone else
    let mut witness = honest.witness(&w)?;
    witness.after.owner_hash = w.other.shielded_address()?.owner_hash()?;
    rehash_fund(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses a changed owner");

    // two account notes merged into one: the second one's list would vanish
    let mut witness = honest.witness(&w)?;
    witness.funding.ring_data_hash = one_position()?;
    rehash_fund(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses an account note as the note added"
    );

    // two plain notes in, an account note out: an account made without Open
    let mut witness = honest.witness(&w)?;
    witness.account.ring_data_hash = [0u8; 32];
    witness.after.ring_data_hash = [0u8; 32];
    rehash_fund(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a plain note in the account's place"
    );

    // a note of someone else's added: the pool's proof has one hidden signer, the member
    ensure!(
        funded(&w, &w.other, list, list)?.witness(&w).is_err(),
        "the SDK refuses another member's note"
    );
    let mut witness = honest.witness(&w)?;
    witness.funding.owner_hash = w.other.shielded_address()?.owner_hash()?;
    rehash_fund(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses another member's note");
    Ok(())
}

/// A withdrawal from an account: into a plain note of the member, or with none, out of the pool.
struct Withdrawn {
    transaction: SppProofInputs,
    account: SppProofInputUtxo,
    after: SppProofOutputUtxo,
    paid: Option<SppProofOutputUtxo>,
}

fn withdrawn(w: &World, list: [u8; 32], into_a_note: bool) -> Result<Withdrawn> {
    let account = w.account(HELD, list, 11)?;
    let mut outputs = vec![
        w.account_out(HELD - TAKEN, list)?,
        if into_a_note {
            sdk::member_output(w.usdc, TAKEN, w.member.shielded_address()?)?
        } else {
            compact()
        },
    ];
    let transaction = w.transaction(vec![account.clone()], &mut outputs, if into_a_note { 2 } else { 1 })?;
    let [after, second]: [SppProofOutputUtxo; 2] = outputs.try_into().map_err(|_| anyhow!("two outputs"))?;
    Ok(Withdrawn {
        transaction,
        account,
        after,
        paid: into_a_note.then_some(second),
    })
}

impl Withdrawn {
    fn witness(&self, w: &World) -> Result<sdk::WithdrawWitness> {
        sdk::withdraw_witness(
            &w.usdc.asset,
            &self.account,
            &self.after,
            self.paid.as_ref(),
            self.transaction.private_tx_blinding()?,
            TREE,
            &self.transaction.padding_independent_private_tx_hash()?,
        )
    }
}

fn rehash_withdraw(witness: &mut sdk::WithdrawWitness) -> Result<()> {
    let mut outputs = vec![&witness.after];
    outputs.extend(witness.paid.as_ref());
    witness.private_tx_hash = tx_hash(&[&witness.account], &outputs, &witness.private_tx_blinding)?;
    witness.public_input_hash = public(&[&witness.private_tx_hash, &witness.ring, &witness.usdc_asset])?;
    Ok(())
}

#[test]
fn a_withdrawal_leaves_the_account_its_list_and_pays_only_a_plain_note() -> Result<()> {
    let w = world()?;
    let key = &verifying_keys::withdraw::VERIFYINGKEY;
    let list = one_position()?;
    for into_a_note in [true, false] {
        let take = withdrawn(&w, list, into_a_note)?;
        let witness = take.witness(&w)?;
        let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("withdraw proof: {e:?}"))?);
        ensure!(
            accepts(&proof, witness.public_input_hash, key),
            "the program's key accepts the proof"
        );
        ensure!(
            !accepts(&proof, witness.public_input_hash, &verifying_keys::fund::VERIFYINGKEY),
            "a withdrawal's proof is not a fund's"
        );
    }

    let honest = withdrawn(&w, list, true)?;

    // the list dropped on the way out
    let mut witness = honest.witness(&w)?;
    witness.after.ring_data_hash = sdk::list_hash(&sdk::empty_list())?;
    rehash_withdraw(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses a changed list");

    // the note paid out is itself an account note: the member would hold two accounts
    let mut witness = honest.witness(&w)?;
    witness.paid.as_mut().expect("a note").ring_data_hash = sdk::list_hash(&sdk::empty_list())?;
    rehash_withdraw(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a second account note as the note paid"
    );
    let mut forged = withdrawn(&w, list, true)?;
    forged.paid.as_mut().expect("a note").ring_data_hash = Some(sdk::list_hash(&sdk::empty_list())?);
    ensure!(
        forged.witness(&w).is_err(),
        "the SDK refuses a second account note as the note paid"
    );

    // the note paid out carries data: only the authority's notes do
    let mut witness = honest.witness(&w)?;
    witness.paid.as_mut().expect("a note").data_hash = sdk::close_key(&random_blinding())?;
    rehash_withdraw(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses data on the note paid");

    // the account written for someone else
    let mut witness = honest.witness(&w)?;
    witness.after.owner_hash = w.other.shielded_address()?.owner_hash()?;
    rehash_withdraw(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses a changed owner");

    // a note paid out that the witness says is not there: its hash would be left out of the
    // transaction's, so the pool's own hash would not be this one
    let mut witness = honest.witness(&w)?;
    let paid = witness.paid.take();
    witness.public_input_hash = public(&[&witness.private_tx_hash, &witness.ring, &witness.usdc_asset])?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a transaction hash that leaves the paid note out"
    );
    ensure!(paid.is_some(), "the note was there");
    Ok(())
}

const MARKET: (u16, u16) = (7, 30);
/// 5 USDC a lot.
const MARGIN_PER_LOT: u64 = 5_000_000;
/// What the trade pays out of the pool: the taker fee. The circuit does not read it.
const FEE: u64 = 60_000;

/// A position opened from an account whose list already holds another.
struct Positioned {
    transaction: SppProofInputs,
    facts: sdk::OpenPositionFacts,
    account: SppProofInputUtxo,
    position: SppProofOutputUtxo,
    after: SppProofOutputUtxo,
    list: sdk::List,
    place: usize,
    close_key: [u8; 32],
}

/// The list every position in these tests is opened onto: one other position, in place 3.
fn held_list() -> Result<sdk::List> {
    let mut list = sdk::empty_list();
    list[3] = sdk::commitment(
        &sdk::close_key(&random_blinding())?,
        &sdk::close_key(&random_blinding())?,
    )?;
    Ok(list)
}

#[allow(clippy::too_many_arguments)]
fn positioned(
    w: &World,
    list: sdk::List,
    place: usize,
    sell: bool,
    lots: u64,
    entry: i64,
    funding_entry: i64,
    posted: Option<u64>,
) -> Result<Positioned> {
    let close_key = sdk::close_key(&random_blinding())?;
    let owner = w.member.shielded_address()?.owner_hash()?;
    let terms = sdk::Held {
        maker: Pubkey::new_from_array([9u8; 32]).to_bytes(),
        market: MARKET.0,
        days: MARKET.1,
        sell,
        lots,
        entry,
        funding_entry,
        commitment: sdk::commitment(&owner, &close_key)?,
    };
    let (margin, _) = sdk::margin_of(MARGIN_PER_LOT, lots)?;
    let posted = posted.unwrap_or(margin);
    let account = w.account(HELD, sdk::list_hash(&list)?, 14)?;
    let listed = sdk::list_with(&list, place, &terms.commitment)?;
    let mut outputs = vec![
        sdk::authority_output(
            w.other.viewing_pubkey(),
            w.usdc,
            posted,
            random_blinding(),
            Some(terms.data_hash()?),
        )?,
        w.account_out(HELD - posted - FEE, sdk::list_hash(&listed)?)?,
    ];
    let tags = [
        (untraced_tag(), w.other.viewing_pubkey()),
        (w.member.get_recipient_request_view_tag(1)?, w.member.viewing_pubkey()),
    ];
    let transaction = ring_transaction(
        TREE,
        &w.member,
        vec![account.clone()],
        &mut outputs,
        &tags,
        &w.payer,
        DEADLINE,
        None,
    )?;
    let [position, after]: [SppProofOutputUtxo; 2] = outputs.try_into().map_err(|_| anyhow!("two outputs"))?;
    Ok(Positioned {
        transaction,
        facts: sdk::OpenPositionFacts {
            usdc_mint: w.usdc.asset,
            position: terms,
            margin_per_lot: MARGIN_PER_LOT,
            deadline: DEADLINE,
        },
        account,
        position,
        after,
        list,
        place,
        close_key,
    })
}

impl Positioned {
    fn witness(&self) -> Result<sdk::OpenPositionWitness> {
        sdk::open_position_witness(
            &self.facts,
            &self.account,
            &self.position,
            &self.after,
            &self.list,
            self.place,
            self.close_key,
            self.transaction.private_tx_blinding()?,
            TREE,
            &self.transaction.padding_independent_private_tx_hash()?,
        )
    }
}

/// Another value than `field`, for what an instruction might state that its note does not hold.
fn another(field: &[u8; 32]) -> [u8; 32] {
    let mut other = *field;
    other[31] ^= 1;
    other
}

/// The public input of an opening that states `commitment` and `blinding` of the position's note.
fn position_public_stating(
    witness: &sdk::OpenPositionWitness,
    commitment: &[u8; 32],
    blinding: &[u8; 32],
) -> Result<[u8; 32]> {
    let named = public(&[
        &witness.maker,
        &witness.market,
        &witness.side,
        &witness.lots,
        &witness.price,
        &witness.funding_entry,
    ])?;
    public(&[
        &witness.private_tx_hash,
        &witness.ring,
        &witness.usdc_asset,
        &witness.authority,
        &named,
        &witness.margin_per_lot,
        &witness.deadline,
        &sdk::stated_field(commitment, blinding)?,
    ])
}

/// The public input of an opening that states its note as it is.
fn position_public(witness: &sdk::OpenPositionWitness) -> Result<[u8; 32]> {
    position_public_stating(
        witness,
        &sdk::commitment(&witness.account.owner_hash, &witness.close_key)?,
        &witness.position.blinding,
    )
}

fn rehash_position(witness: &mut sdk::OpenPositionWitness) -> Result<()> {
    witness.private_tx_hash = tx_hash(
        &[&witness.account],
        &[&witness.position, &witness.after],
        &witness.private_tx_blinding,
    )?;
    witness.public_input_hash = position_public(witness)?;
    Ok(())
}

fn amount(value: u64) -> [u8; 32] {
    right_align(u128::from(value))
}

#[test]
fn a_position_is_opened_only_onto_the_members_list() -> Result<()> {
    let w = world()?;
    let key = &verifying_keys::open_position::VERIFYINGKEY;
    let list = held_list()?;
    for (place, sell, lots, entry, funding_entry) in [
        (0, false, 3_000, 18_512_345, 0),
        (15, true, 1_250, -2_250_000, -40_000),
        (4, false, 1, 0, 123_456),
    ] {
        let open = positioned(&w, list, place, sell, lots, entry, funding_entry, None)?;
        let witness = open.witness()?;
        let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("position proof: {e:?}"))?);
        ensure!(
            accepts(&proof, witness.public_input_hash, key),
            "the program's key accepts the proof"
        );
        let usdc_asset = witness.usdc_asset;
        ensure!(
            witness.public_input_hash
                == sdk::open_position_public(
                    &witness.private_tx_hash,
                    &usdc_asset,
                    &open.facts,
                    &witness.position.blinding
                )?,
            "the witness's public input is the one the program computes"
        );
        // The instruction states the position's commitment and its note's blinding. Stated
        // otherwise, the proof is of another note: no one could open the note it wrote.
        let commitment = open.facts.position.commitment;
        ensure!(
            !accepts(
                &proof,
                position_public_stating(&witness, &another(&commitment), &witness.position.blinding)?,
                key
            ),
            "a proof must not verify for another commitment stated"
        );
        ensure!(
            !accepts(
                &proof,
                position_public_stating(&witness, &commitment, &another(&witness.position.blinding))?,
                key
            ),
            "a proof must not verify for another blinding stated"
        );
        ensure!(
            !accepts(
                &proof,
                position_public_stating(&witness, &commitment, &witness.after.blinding)?,
                key
            ),
            "the blinding stated is the position note's, not the account note's"
        );
        // sent with another limit, another funding index or another maker: another trade
        let mut other = witness.clone();
        other.price = price_field(entry + 1);
        ensure!(
            !accepts(&proof, position_public(&other)?, key),
            "a proof must not verify for another price"
        );
        let mut other = witness.clone();
        other.funding_entry = price_field(funding_entry + 1);
        ensure!(
            !accepts(&proof, position_public(&other)?, key),
            "a proof must not verify for another funding index"
        );
        let mut other = witness.clone();
        other.maker = witness.market;
        ensure!(
            !accepts(&proof, position_public(&other)?, key),
            "a proof must not verify for another maker"
        );
    }

    let honest = positioned(&w, list, 0, false, 3_000, 18_500_000, 0, None)?;
    let commitment = honest.facts.position.commitment;
    let listed = sdk::list_with(&list, 0, &commitment)?;

    // the position made and the list left as it was: the position would be on no list
    let mut witness = honest.witness()?;
    witness.after.ring_data_hash = sdk::list_hash(&list)?;
    rehash_position(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a position the list does not take"
    );

    // the position put where another already is: that one would drop off the list
    let mut witness = honest.witness()?;
    witness.place = 3;
    let mut over = list;
    over[3] = commitment;
    witness.after.ring_data_hash = sdk::list_hash(&over)?;
    rehash_position(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses a place that is taken");
    ensure!(
        sdk::list_with(&list, 3, &commitment).is_err(),
        "the SDK refuses a place that is taken"
    );

    // the position listed, and the other one dropped in the same step
    let mut witness = honest.witness()?;
    let mut dropped = listed;
    dropped[3] = [0u8; 32];
    witness.after.ring_data_hash = sdk::list_hash(&dropped)?;
    rehash_position(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a list that loses another position"
    );

    // a commitment that is on the list already: two places would stand for one position
    let mut twice = list;
    twice[9] = commitment;
    let mut witness = honest.witness()?;
    witness.list = twice;
    witness.account.ring_data_hash = sdk::list_hash(&twice)?;
    let mut both = twice;
    both[0] = commitment;
    witness.after.ring_data_hash = sdk::list_hash(&both)?;
    rehash_position(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a commitment that is on the list already"
    );
    ensure!(
        sdk::list_with(&twice, 0, &commitment).is_err(),
        "the SDK refuses a commitment that is on the list already"
    );

    // a position whose commitment is of another member: this member's list would hold a
    // position they cannot close, and the other member's would not hold it
    let theirs = sdk::commitment(&w.other.shielded_address()?.owner_hash()?, &honest.close_key)?;
    let mut terms = honest.facts.position;
    terms.commitment = theirs;
    let mut witness = honest.witness()?;
    witness.position.data_hash = terms.data_hash()?;
    witness.after.ring_data_hash = sdk::list_hash(&sdk::list_with(&list, 0, &theirs)?)?;
    rehash_position(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a commitment of another member"
    );

    // a position that posts one raw USDC less than the terms ask, the rest kept in the account
    let (margin, _) = sdk::margin_of(MARGIN_PER_LOT, 3_000)?;
    ensure!(
        positioned(&w, list, 0, false, 3_000, 18_500_000, 0, Some(margin - 1))?
            .witness()
            .is_err(),
        "the SDK refuses a position below its margin"
    );
    let mut witness = honest.witness()?;
    witness.position.amount = amount(margin - 1);
    witness.after.amount = amount(HELD - margin - FEE + 1);
    rehash_position(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a position below its margin"
    );

    // a position note the member owns: they could spend the margin
    let mut witness = honest.witness()?;
    witness.position.owner_hash = witness.account.owner_hash;
    rehash_position(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a position the authority does not own"
    );

    // the account written for someone else
    let mut witness = honest.witness()?;
    witness.after.owner_hash = w.other.shielded_address()?.owner_hash()?;
    rehash_position(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses a changed owner");

    // paid for from a plain note: a position with no account behind it
    let mut witness = honest.witness()?;
    witness.account.ring_data_hash = [0u8; 32];
    rehash_position(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a plain note in the account's place"
    );

    // a list that is not the account note's
    let mut witness = honest.witness()?;
    witness.list = sdk::empty_list();
    witness.after.ring_data_hash = sdk::list_hash(&sdk::list_with(&sdk::empty_list(), 0, &commitment)?)?;
    rehash_position(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a list that is not the account's"
    );

    // a full list takes no more
    let mut full = sdk::empty_list();
    for place in full.iter_mut() {
        *place = sdk::close_key(&random_blinding())?;
    }
    ensure!(sdk::empty_place(&full).is_none(), "a full list has no empty place");
    ensure!(sdk::empty_place(&list) == Some(0), "the first empty place is found");
    Ok(())
}

/// A position of the member's closed into their account, whose list holds it in `place` and
/// another position in place 3.
struct Closed {
    transaction: SppProofInputs,
    facts: sdk::ClosePositionFacts,
    account: SppProofInputUtxo,
    position: SppProofInputUtxo,
    after: SppProofOutputUtxo,
    list: sdk::List,
    place: usize,
    secret: [u8; 32],
}

/// What the tests' closes pay into the account: the circuit does not read it.
const PAID: u64 = 26_500_000;

fn closed(w: &World, place: usize, sell: bool, lots: u64, entry: i64, funding_entry: i64) -> Result<Closed> {
    let secret = random_blinding();
    let owner = w.member.shielded_address()?.owner_hash()?;
    let terms = sdk::Held {
        maker: Pubkey::new_from_array([9u8; 32]).to_bytes(),
        market: MARKET.0,
        days: MARKET.1,
        sell,
        lots,
        entry,
        funding_entry,
        commitment: sdk::commitment(&owner, &sdk::close_key(&secret)?)?,
    };
    let (margin, _) = sdk::margin_of(MARGIN_PER_LOT, lots)?;
    let list = sdk::list_with(&held_list()?, place, &terms.commitment)?;
    let account = w.account(HELD, sdk::list_hash(&list)?, 17)?;
    let position = sdk::authority_input(w.usdc, margin, random_blinding(), Some(terms.data_hash()?), TREE, 18)?;
    let cleared = sdk::list_without(&list, place, &terms.commitment)?;
    let mut outputs = vec![w.account_out(HELD + PAID, sdk::list_hash(&cleared)?)?, compact()];
    let transaction = w.transaction(vec![account.clone(), position.clone()], &mut outputs, 1)?;
    Ok(Closed {
        transaction,
        facts: sdk::ClosePositionFacts {
            usdc_mint: w.usdc.asset,
            position: terms,
            margin,
            deadline: DEADLINE,
        },
        account,
        position,
        after: outputs.swap_remove(0),
        list,
        place,
        secret,
    })
}

impl Closed {
    fn witness(&self) -> Result<sdk::ClosePositionWitness> {
        sdk::close_position_witness(
            &self.facts,
            &self.account,
            &self.position,
            &self.after,
            &self.list,
            self.place,
            self.secret,
            self.transaction.private_tx_blinding()?,
            TREE,
            &self.transaction.padding_independent_private_tx_hash()?,
        )
    }
}

fn close_public(witness: &sdk::ClosePositionWitness) -> Result<[u8; 32]> {
    public(&[
        &witness.private_tx_hash,
        &witness.ring,
        &witness.usdc_asset,
        &witness.authority,
        &witness.maker,
        &witness.market,
        &witness.side,
        &witness.lots,
        &witness.entry,
        &witness.funding_entry,
        &witness.margin,
        &witness.deadline,
    ])
}

fn rehash_close(witness: &mut sdk::ClosePositionWitness) -> Result<()> {
    witness.private_tx_hash = tx_hash(
        &[&witness.account, &witness.position],
        &[&witness.after],
        &witness.private_tx_blinding,
    )?;
    witness.public_input_hash = close_public(witness)?;
    Ok(())
}

#[test]
fn only_its_member_closes_a_position_and_the_list_lets_go_of_that_one_alone() -> Result<()> {
    let w = world()?;
    let key = &verifying_keys::close_position::VERIFYINGKEY;
    for (place, sell, lots, entry, funding_entry) in [
        (0, false, 3_000, 18_512_345, 0),
        (15, true, 1_250, -2_250_000, -40_000),
        (4, false, 1, 0, 123_456),
    ] {
        let close = closed(&w, place, sell, lots, entry, funding_entry)?;
        let witness = close.witness()?;
        let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("close proof: {e:?}"))?);
        ensure!(
            accepts(&proof, witness.public_input_hash, key),
            "the program's key accepts the proof"
        );
        let usdc_asset = witness.usdc_asset;
        ensure!(
            witness.public_input_hash
                == sdk::close_position_public(&witness.private_tx_hash, &usdc_asset, &close.facts)?,
            "the witness's public input is the one the program computes"
        );
        // The program runs the rules on the position the instruction names. Named with another
        // entry, another margin or another size, the proof is of another position.
        let mut other = witness.clone();
        other.entry = price_field(entry + 1);
        ensure!(
            !accepts(&proof, close_public(&other)?, key),
            "a proof must not verify for another entry"
        );
        let mut other = witness.clone();
        other.margin = amount(close.facts.margin + 1);
        ensure!(
            !accepts(&proof, close_public(&other)?, key),
            "a proof must not verify for another margin"
        );
        let mut other = witness.clone();
        other.lots = amount(lots + 1);
        ensure!(
            !accepts(&proof, close_public(&other)?, key),
            "a proof must not verify for another size"
        );
        ensure!(
            !accepts(
                &proof,
                witness.public_input_hash,
                &verifying_keys::open_position::VERIFYINGKEY
            ),
            "a close's proof is not an open's"
        );
    }

    let honest = closed(&w, 0, false, 3_000, 18_500_000, 0)?;
    let commitment = honest.facts.position.commitment;
    let other_owner = w.other.shielded_address()?.owner_hash()?;

    // a secret that is not the position's
    let mut witness = honest.witness()?;
    witness.close_secret = random_blinding();
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a secret that does not open the position"
    );
    let mut wrong = closed(&w, 0, false, 3_000, 18_500_000, 0)?;
    wrong.secret = random_blinding();
    ensure!(
        wrong.witness().is_err(),
        "the SDK refuses a secret that does not open it"
    );

    // a position of another member, with its own secret, closed into this member's account:
    // its commitment is of the other member, so this account's owner does not open it
    let mut theirs = honest.facts.position;
    theirs.commitment = sdk::commitment(&other_owner, &sdk::close_key(&honest.secret)?)?;
    let mut witness = honest.witness()?;
    witness.position.data_hash = theirs.data_hash()?;
    let mut list = honest.list;
    list[0] = theirs.commitment;
    witness.list = list;
    witness.account.ring_data_hash = sdk::list_hash(&list)?;
    rehash_close(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses another member's position"
    );

    // the place marked is the other position's: that one would leave the list, and this one stay
    let mut witness = honest.witness()?;
    witness.place = 3;
    let mut wrong_one = honest.list;
    wrong_one[3] = [0u8; 32];
    witness.after.ring_data_hash = sdk::list_hash(&wrong_one)?;
    rehash_close(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a place that does not hold the position"
    );
    ensure!(
        sdk::list_without(&honest.list, 3, &commitment).is_err(),
        "the SDK refuses a place that does not hold the position"
    );

    // the position closed and both positions taken off the list
    let mut witness = honest.witness()?;
    witness.after.ring_data_hash = sdk::list_hash(&sdk::empty_list())?;
    rehash_close(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a list that loses another position"
    );

    // the position closed and left on the list
    let mut witness = honest.witness()?;
    witness.after.ring_data_hash = witness.account.ring_data_hash;
    rehash_close(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a list that keeps a closed position"
    );

    // a margin named that is not the note's: the rules would pay on a margin that is not there
    let mut witness = honest.witness()?;
    witness.margin = amount(honest.facts.margin + 1);
    rehash_close(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a margin that is not the note's"
    );

    // an entry named that is not the note's
    let mut witness = honest.witness()?;
    witness.entry = price_field(18_400_000);
    rehash_close(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses an entry that is not the note's"
    );

    // the account written for someone else: the payout would be theirs
    let mut witness = honest.witness()?;
    witness.after.owner_hash = other_owner;
    rehash_close(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses a changed owner");

    // closed into a plain note: the member would hold a balance outside their account
    let mut witness = honest.witness()?;
    witness.after.ring_data_hash = [0u8; 32];
    rehash_close(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a plain note in the account's place"
    );
    Ok(())
}

/// Margin moved between a position of the member's and their account.
struct Moved {
    transaction: SppProofInputs,
    facts: sdk::MarginFacts,
    account: SppProofInputUtxo,
    position: SppProofInputUtxo,
    position_after: SppProofOutputUtxo,
    after: SppProofOutputUtxo,
    secret: [u8; 32],
}

fn moved(w: &World, margin_before: u64, margin_after: u64, after_list: Option<[u8; 32]>) -> Result<Moved> {
    let secret = random_blinding();
    let owner = w.member.shielded_address()?.owner_hash()?;
    let terms = sdk::Held {
        maker: Pubkey::new_from_array([9u8; 32]).to_bytes(),
        market: MARKET.0,
        days: MARKET.1,
        sell: false,
        lots: 3_000,
        entry: 18_500_000,
        funding_entry: -40_000,
        commitment: sdk::commitment(&owner, &sdk::close_key(&secret)?)?,
    };
    let list = sdk::list_hash(&sdk::list_with(&held_list()?, 0, &terms.commitment)?)?;
    let account = w.account(HELD, list, 21)?;
    let data = terms.data_hash()?;
    let position = sdk::authority_input(w.usdc, margin_before, random_blinding(), Some(data), TREE, 22)?;
    let mut outputs = vec![
        sdk::authority_output(
            w.other.viewing_pubkey(),
            w.usdc,
            margin_after,
            random_blinding(),
            Some(data),
        )?,
        w.account_out(HELD + margin_before - margin_after, after_list.unwrap_or(list))?,
    ];
    let tags = [
        (untraced_tag(), w.other.viewing_pubkey()),
        (w.member.get_recipient_request_view_tag(1)?, w.member.viewing_pubkey()),
    ];
    let transaction = ring_transaction(
        TREE,
        &w.member,
        vec![account.clone(), position.clone()],
        &mut outputs,
        &tags,
        &w.payer,
        DEADLINE,
        None,
    )?;
    let [position_after, after]: [SppProofOutputUtxo; 2] = outputs.try_into().map_err(|_| anyhow!("two outputs"))?;
    Ok(Moved {
        transaction,
        facts: sdk::MarginFacts {
            usdc_mint: w.usdc.asset,
            position: terms,
            margin_before,
            margin_after,
            deadline: DEADLINE,
        },
        account,
        position,
        position_after,
        after,
        secret,
    })
}

impl Moved {
    fn witness(&self) -> Result<sdk::MarginWitness> {
        sdk::margin_witness(
            &self.facts,
            &self.account,
            &self.position,
            &self.position_after,
            &self.after,
            self.secret,
            self.transaction.private_tx_blinding()?,
            TREE,
            &self.transaction.padding_independent_private_tx_hash()?,
        )
    }
}

/// The public input of a change of margin that states its note as it is.
fn margin_public(witness: &sdk::MarginWitness) -> Result<[u8; 32]> {
    margin_public_stating(
        witness,
        &sdk::commitment(&witness.account.owner_hash, &sdk::close_key(&witness.close_secret)?)?,
        &witness.position_after.blinding,
    )
}

/// The public input of a change of margin that states `commitment` and `blinding` of the
/// position note it writes.
fn margin_public_stating(witness: &sdk::MarginWitness, commitment: &[u8; 32], blinding: &[u8; 32]) -> Result<[u8; 32]> {
    let named = public(&[
        &witness.maker,
        &witness.market,
        &witness.side,
        &witness.lots,
        &witness.entry,
        &witness.funding_entry,
    ])?;
    public(&[
        &witness.private_tx_hash,
        &witness.ring,
        &witness.usdc_asset,
        &witness.authority,
        &named,
        &witness.margin_before,
        &witness.margin_after,
        &witness.deadline,
        &sdk::stated_field(commitment, blinding)?,
    ])
}

fn rehash_margin(witness: &mut sdk::MarginWitness) -> Result<()> {
    witness.private_tx_hash = tx_hash(
        &[&witness.account, &witness.position],
        &[&witness.position_after, &witness.after],
        &witness.private_tx_blinding,
    )?;
    witness.public_input_hash = margin_public(witness)?;
    Ok(())
}

#[test]
fn margin_moves_between_a_position_and_its_members_account_and_changes_nothing_else() -> Result<()> {
    let w = world()?;
    let key = &verifying_keys::margin::VERIFYINGKEY;
    // added, and taken out
    for (before, after) in [(24_000_000, 29_000_000), (29_000_000, 26_000_000)] {
        let change = moved(&w, before, after, None)?;
        let witness = change.witness()?;
        let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("margin proof: {e:?}"))?);
        ensure!(
            accepts(&proof, witness.public_input_hash, key),
            "the program's key accepts the proof"
        );
        let usdc_asset = witness.usdc_asset;
        ensure!(
            witness.public_input_hash
                == sdk::margin_public(
                    &witness.private_tx_hash,
                    &usdc_asset,
                    &change.facts,
                    &witness.position_after.blinding
                )?,
            "the witness's public input is the one the program computes"
        );
        // The instruction states the position's commitment and the blinding of the note written.
        let commitment = change.facts.position.commitment;
        ensure!(
            !accepts(
                &proof,
                margin_public_stating(&witness, &another(&commitment), &witness.position_after.blinding)?,
                key
            ),
            "a proof must not verify for another commitment stated"
        );
        ensure!(
            !accepts(
                &proof,
                margin_public_stating(&witness, &commitment, &witness.position.blinding)?,
                key
            ),
            "the blinding stated is that of the note written, not of the note spent"
        );
        // The program holds the change to the rules on the margins the instruction names. Named
        // with other margins, or as another position, the proof is of another change.
        let mut other = witness.clone();
        other.margin_after = amount(after - 1);
        ensure!(
            !accepts(&proof, margin_public(&other)?, key),
            "a proof must not verify for another margin"
        );
        let mut other = witness.clone();
        other.margin_before = amount(before + 1);
        ensure!(
            !accepts(&proof, margin_public(&other)?, key),
            "a proof must not verify for another margin before"
        );
        let mut other = witness.clone();
        other.entry = price_field(18_400_000);
        ensure!(
            !accepts(&proof, margin_public(&other)?, key),
            "a proof must not verify for another entry"
        );
    }

    let honest = moved(&w, 29_000_000, 26_000_000, None)?;

    // a secret that is not the position's: someone else taking a member's margin
    let mut witness = honest.witness()?;
    witness.close_secret = random_blinding();
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a secret that does not open the position"
    );

    // the position written with another entry: its data is no longer the position's
    let mut cheaper = honest.facts.position;
    cheaper.entry = 18_000_000;
    let mut witness = honest.witness()?;
    witness.position_after.data_hash = cheaper.data_hash()?;
    rehash_margin(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a position written with other terms"
    );

    // the position written holding more than the margin named, the account less
    let mut witness = honest.witness()?;
    witness.position_after.amount = amount(26_000_001);
    witness.after.amount = amount(HELD + 3_000_000 - 1);
    rehash_margin(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a margin that is not the one named"
    );

    // the position written for the member: they could spend its margin
    let mut witness = honest.witness()?;
    witness.position_after.owner_hash = witness.account.owner_hash;
    rehash_margin(&mut witness)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a position the authority does not own"
    );

    // the list changed while the margin moved
    let mut witness = honest.witness()?;
    witness.after.ring_data_hash = sdk::list_hash(&sdk::empty_list())?;
    rehash_margin(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses a changed list");
    ensure!(
        moved(&w, 29_000_000, 26_000_000, Some(sdk::list_hash(&sdk::empty_list())?))?
            .witness()
            .is_err(),
        "the SDK refuses a changed list"
    );

    // the account written for someone else
    let mut witness = honest.witness()?;
    witness.after.owner_hash = w.other.shielded_address()?.owner_hash()?;
    rehash_margin(&mut witness)?;
    ensure!(witness.prove().is_err(), "the circuit refuses a changed owner");
    Ok(())
}

/// A position of the member's as a keeper finds it: its terms, its note, and the secret only
/// the member holds.
struct Found {
    terms: sdk::Held,
    margin: u64,
    position: SppProofInputUtxo,
    secret: [u8; 32],
}

fn found(w: &World) -> Result<Found> {
    let secret = random_blinding();
    let owner = w.member.shielded_address()?.owner_hash()?;
    let terms = sdk::Held {
        maker: Pubkey::new_from_array([9u8; 32]).to_bytes(),
        market: MARKET.0,
        days: MARKET.1,
        sell: false,
        lots: 3_000,
        entry: 18_500_000,
        funding_entry: -40_000,
        commitment: sdk::commitment(&owner, &sdk::close_key(&secret)?)?,
    };
    let (margin, _) = sdk::margin_of(MARGIN_PER_LOT, terms.lots)?;
    let position = sdk::authority_input(w.usdc, margin, random_blinding(), Some(terms.data_hash()?), TREE, 31)?;
    Ok(Found {
        terms,
        margin,
        position,
        secret,
    })
}

impl Found {
    fn facts(&self, w: &World) -> sdk::KeeperFacts {
        sdk::KeeperFacts {
            usdc_mint: w.usdc.asset,
            position: self.terms,
            margin: self.margin,
            deadline: DEADLINE,
        }
    }

    /// The keeper's transaction: the position in, and one note of the authority's out.
    fn transaction(&self, w: &World, written: SppProofOutputUtxo) -> Result<(SppProofInputs, SppProofOutputUtxo)> {
        let mut outputs = vec![written, compact()];
        let transaction = ring_transaction(
            TREE,
            &w.other,
            vec![self.position.clone()],
            &mut outputs,
            &[(untraced_tag(), w.other.viewing_pubkey())],
            &w.payer,
            DEADLINE,
            None,
        )?;
        Ok((transaction, outputs.swap_remove(0)))
    }
}

fn rehash_named(named: &mut sdk::Named, written: &ProofInputUtxo, written_field: &[u8; 32]) -> Result<()> {
    named.private_tx_hash = tx_hash(&[&named.position], &[written], &named.private_tx_blinding)?;
    let terms = public(&[
        &named.maker,
        &named.market,
        &named.side,
        &named.lots,
        &named.entry,
        &named.funding_entry,
    ])?;
    named.public_input_hash = public(&[
        &named.private_tx_hash,
        &named.ring,
        &named.usdc_asset,
        &named.authority,
        &terms,
        &named.margin,
        written_field,
        &named.deadline,
        &sdk::stated_field(&named.commitment, &written.blinding)?,
    ])?;
    Ok(())
}

#[test]
fn a_keeper_writes_what_the_rules_leave_with_the_positions_own_commitment() -> Result<()> {
    let w = world()?;
    let find = found(&w)?;
    let facts = find.facts(&w);
    let (lots_left, funding_now, margin_left) = (857u64, 12_000i64, 11_142_000u64);
    let after = sdk::Held {
        lots: lots_left,
        funding_entry: funding_now,
        ..find.terms
    };

    // part of the position closed: it comes out smaller, with the same commitment and entry
    let written = sdk::authority_output(
        w.other.viewing_pubkey(),
        w.usdc,
        margin_left,
        random_blinding(),
        Some(after.data_hash()?),
    )?;
    let (transaction, left) = find.transaction(&w, written)?;
    let part = || {
        sdk::liquidate_witness(
            &facts,
            &find.position,
            &left,
            lots_left,
            funding_now,
            margin_left,
            transaction.private_tx_blinding()?,
            TREE,
            &transaction.padding_independent_private_tx_hash()?,
        )
    };
    let witness = part()?;
    let key = &verifying_keys::liquidate::VERIFYINGKEY;
    let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("liquidate proof: {e:?}"))?);
    ensure!(
        accepts(&proof, witness.named.public_input_hash, key),
        "the program's key accepts the proof"
    );
    let usdc_asset = witness.named.usdc_asset;
    // The program gives what is left from its own run of the rules. A proof for another size
    // or another margin left is of another liquidation.
    for other in [
        sdk::left_field(lots_left + 1, funding_now, margin_left)?,
        sdk::left_field(lots_left, funding_now, margin_left + 1)?,
        sdk::left_field(lots_left, funding_now + 1, margin_left)?,
    ] {
        ensure!(
            !accepts(
                &proof,
                sdk::keeper_public(
                    &witness.named.private_tx_hash,
                    &usdc_asset,
                    &facts,
                    &other,
                    &witness.left.blinding
                )?,
                key
            ),
            "a proof must not verify for another position left"
        );
    }
    // The keeper's instruction states the position's commitment and the blinding of the note it
    // writes. Stated otherwise, the member could not open what the keeper left them.
    let left_as_it_is = sdk::left_field(lots_left, funding_now, margin_left)?;
    ensure!(
        !accepts(
            &proof,
            sdk::keeper_public(
                &witness.named.private_tx_hash,
                &usdc_asset,
                &facts,
                &left_as_it_is,
                &another(&witness.left.blinding)
            )?,
            key
        ),
        "a proof must not verify for another blinding stated"
    );
    let mut misnamed = find.facts(&w);
    misnamed.position.commitment = another(&facts.position.commitment);
    ensure!(
        !accepts(
            &proof,
            sdk::keeper_public(
                &witness.named.private_tx_hash,
                &usdc_asset,
                &misnamed,
                &left_as_it_is,
                &witness.left.blinding
            )?,
            key
        ),
        "a proof must not verify for another commitment stated"
    );
    ensure!(
        !accepts(
            &proof,
            witness.named.public_input_hash,
            &verifying_keys::end::VERIFYINGKEY
        ),
        "a partial liquidation's proof does not end a position"
    );
    let left_field = sdk::left_field(lots_left, funding_now, margin_left)?;

    // what is left written with another commitment: the member could never close it, and
    // whoever the commitment is of could
    let mut stolen = after;
    stolen.commitment = sdk::commitment(
        &w.other.shielded_address()?.owner_hash()?,
        &sdk::close_key(&find.secret)?,
    )?;
    let mut witness = part()?;
    witness.left.data_hash = stolen.data_hash()?;
    rehash_named(&mut witness.named, &witness.left.clone(), &left_field)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses what is left under another commitment"
    );

    // what is left written with a better entry
    let mut kinder = after;
    kinder.entry = 18_000_000;
    let mut witness = part()?;
    witness.left.data_hash = kinder.data_hash()?;
    rehash_named(&mut witness.named, &witness.left.clone(), &left_field)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses what is left at another entry"
    );

    // what is left holding less than the margin the rules leave
    let mut witness = part()?;
    witness.left.amount = amount(margin_left - 1);
    rehash_named(&mut witness.named, &witness.left.clone(), &left_field)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a margin that is not the one left"
    );

    // what is left owned by someone other than the authority
    let mut witness = part()?;
    witness.left.owner_hash = w.other.shielded_address()?.owner_hash()?;
    rehash_named(&mut witness.named, &witness.left.clone(), &left_field)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses what is left outside the authority's hands"
    );

    // The whole position closed: a settlement note for its commitment, holding what the member
    // is owed. Also when that is nothing.
    for owed in [3_250_000u64, 0] {
        let written = sdk::authority_output(
            w.other.viewing_pubkey(),
            w.usdc,
            owed,
            random_blinding(),
            Some(sdk::end_hash(&find.terms.commitment)?),
        )?;
        let (transaction, settlement) = find.transaction(&w, written)?;
        let whole = || {
            sdk::end_witness(
                &facts,
                &find.position,
                &settlement,
                owed,
                transaction.private_tx_blinding()?,
                TREE,
                &transaction.padding_independent_private_tx_hash()?,
            )
        };
        let witness = whole()?;
        let key = &verifying_keys::end::VERIFYINGKEY;
        let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("end proof: {e:?}"))?);
        ensure!(
            accepts(&proof, witness.named.public_input_hash, key),
            "the program's key accepts the proof"
        );
        ensure!(
            !accepts(
                &proof,
                sdk::keeper_public(
                    &witness.named.private_tx_hash,
                    &usdc_asset,
                    &facts,
                    &amount(owed + 1),
                    &witness.settlement.blinding
                )?,
                key
            ),
            "a proof must not verify for another amount owed"
        );
        ensure!(
            !accepts(
                &proof,
                sdk::keeper_public(
                    &witness.named.private_tx_hash,
                    &usdc_asset,
                    &facts,
                    &amount(owed),
                    &another(&witness.settlement.blinding)
                )?,
                key
            ),
            "a proof must not verify for another blinding stated"
        );
        let mut misnamed = find.facts(&w);
        misnamed.position.commitment = another(&facts.position.commitment);
        ensure!(
            !accepts(
                &proof,
                sdk::keeper_public(
                    &witness.named.private_tx_hash,
                    &usdc_asset,
                    &misnamed,
                    &amount(owed),
                    &witness.settlement.blinding
                )?,
                key
            ),
            "a proof must not verify for another commitment stated"
        );

        // a settlement note for another commitment: the member could not claim it
        let mut witness = whole()?;
        witness.settlement.data_hash = sdk::end_hash(&sdk::close_key(&random_blinding())?)?;
        rehash_named(&mut witness.named, &witness.settlement.clone(), &amount(owed))?;
        ensure!(
            witness.prove().is_err(),
            "the circuit refuses a settlement note for another commitment"
        );

        // a settlement note that holds more than is owed
        let mut witness = whole()?;
        witness.settlement.amount = amount(owed + 1);
        rehash_named(&mut witness.named, &witness.settlement.clone(), &amount(owed))?;
        ensure!(
            witness.prove().is_err(),
            "the circuit refuses a settlement note that is not what is owed"
        );

        // what is left paid straight to someone as a plain note
        let mut witness = whole()?;
        witness.settlement.data_hash = [0u8; 32];
        witness.settlement.owner_hash = w.other.shielded_address()?.owner_hash()?;
        rehash_named(&mut witness.named, &witness.settlement.clone(), &amount(owed))?;
        ensure!(
            witness.prove().is_err(),
            "the circuit refuses a plain note in the settlement note's place"
        );
    }
    Ok(())
}

#[test]
fn only_its_member_claims_what_a_keeper_left_and_the_list_lets_go_of_the_position() -> Result<()> {
    let w = world()?;
    let key = &verifying_keys::claim::VERIFYINGKEY;
    let owner = w.member.shielded_address()?.owner_hash()?;
    for owed in [3_250_000u64, 0] {
        let secret = random_blinding();
        let commitment = sdk::commitment(&owner, &sdk::close_key(&secret)?)?;
        let list = sdk::list_with(&held_list()?, 5, &commitment)?;
        let cleared = sdk::list_without(&list, 5, &commitment)?;
        let account = w.account(HELD, sdk::list_hash(&list)?, 41)?;
        let settlement = sdk::authority_input(
            w.usdc,
            owed,
            random_blinding(),
            Some(sdk::end_hash(&commitment)?),
            TREE,
            42,
        )?;
        let mut outputs = vec![w.account_out(HELD + owed, sdk::list_hash(&cleared)?)?, compact()];
        let transaction = w.transaction(vec![account.clone(), settlement.clone()], &mut outputs, 1)?;
        let after = outputs.swap_remove(0);
        let claim = |with: [u8; 32]| {
            sdk::claim_witness(
                &w.usdc.asset,
                &account,
                &settlement,
                &after,
                &list,
                5,
                with,
                DEADLINE,
                transaction.private_tx_blinding()?,
                TREE,
                &transaction.padding_independent_private_tx_hash()?,
            )
        };
        let rehash = |witness: &mut sdk::ClaimWitness| -> Result<()> {
            witness.private_tx_hash = tx_hash(
                &[&witness.account, &witness.settlement],
                &[&witness.after],
                &witness.private_tx_blinding,
            )?;
            witness.public_input_hash = public(&[
                &witness.private_tx_hash,
                &witness.ring,
                &witness.usdc_asset,
                &witness.authority,
                &witness.deadline,
            ])?;
            Ok(())
        };
        let witness = claim(secret)?;
        let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("claim proof: {e:?}"))?);
        ensure!(
            accepts(&proof, witness.public_input_hash, key),
            "the program's key accepts the proof"
        );
        let usdc_asset = witness.usdc_asset;
        ensure!(
            witness.public_input_hash == sdk::claim_public(&witness.private_tx_hash, &usdc_asset, DEADLINE)?,
            "the witness's public input is the one the program computes"
        );

        // a secret that is not the position's
        ensure!(
            claim(random_blinding()).is_err(),
            "the SDK refuses a secret that does not open the settlement note"
        );
        let mut witness = claim(secret)?;
        witness.close_secret = random_blinding();
        ensure!(
            witness.prove().is_err(),
            "the circuit refuses a secret that does not open the settlement note"
        );

        // a settlement note of another member's position, claimed into this member's account
        let theirs = sdk::commitment(&w.other.shielded_address()?.owner_hash()?, &sdk::close_key(&secret)?)?;
        let mut witness = claim(secret)?;
        witness.settlement.data_hash = sdk::end_hash(&theirs)?;
        let mut held = list;
        held[5] = theirs;
        witness.list = held;
        witness.account.ring_data_hash = sdk::list_hash(&held)?;
        rehash(&mut witness)?;
        ensure!(
            witness.prove().is_err(),
            "the circuit refuses another member's settlement note"
        );

        // the other position taken off the list, and this one left on it
        let mut witness = claim(secret)?;
        witness.place = 3;
        let mut wrong_one = list;
        wrong_one[3] = [0u8; 32];
        witness.after.ring_data_hash = sdk::list_hash(&wrong_one)?;
        rehash(&mut witness)?;
        ensure!(
            witness.prove().is_err(),
            "the circuit refuses a place that does not hold the position"
        );

        // claimed, and the position left on the list
        let mut witness = claim(secret)?;
        witness.after.ring_data_hash = witness.account.ring_data_hash;
        rehash(&mut witness)?;
        ensure!(
            witness.prove().is_err(),
            "the circuit refuses a list that keeps a claimed position"
        );

        // a plain note of the authority's in the settlement note's place
        let mut witness = claim(secret)?;
        witness.settlement.data_hash = [0u8; 32];
        rehash(&mut witness)?;
        ensure!(
            witness.prove().is_err(),
            "the circuit refuses a note that is not this position's settlement"
        );
    }
    Ok(())
}

/// The root a leaf at `index` gives with `siblings` beside its path, as the pool's trees hash:
/// the lower child first.
fn root_of(leaf: &[u8; 32], index: u64, siblings: &[[u8; 32]]) -> Result<[u8; 32]> {
    let mut hash = *leaf;
    for (level, sibling) in siblings.iter().enumerate() {
        hash = if (index >> level) & 1 == 0 {
            public(&[&hash, sibling])?
        } else {
            public(&[sibling, &hash])?
        };
    }
    Ok(hash)
}

/// The largest value of the circuits' field: the far end of a nullifier tree that holds nothing.
const FIELD_MAX: [u8; 32] = [
    0x30, 0x64, 0x4e, 0x72, 0xe1, 0x31, 0xa0, 0x29, 0xb8, 0x50, 0x45, 0xb6, 0x81, 0x81, 0x58, 0x5d, 0x28, 0x33, 0xe8,
    0x48, 0x79, 0xb9, 0x70, 0x91, 0x43, 0xe1, 0xf5, 0x93, 0xf0, 0x00, 0x00, 0x00,
];

/// Makes the witness's two trees again from its note, as a pool whose trees hold that note and
/// do not hold its nullifier would have them, and its public input from those. With
/// `own_nullifier` the nullifier is the note's own, from the secret the witness carries.
fn retree(witness: &mut sdk::AuditWitness, own_nullifier: bool) -> Result<()> {
    let hash = witness.account.hash()?;
    witness.state.leaf = hash;
    witness.state.root = root_of(&hash, witness.state.leaf_index, &witness.state.path)?;
    witness.utxo_root = witness.state.root;
    if own_nullifier {
        witness.nullifier = public(&[&hash, &witness.account.blinding, &witness.nullifier_secret])?;
    }
    witness.absent.leaf = witness.nullifier;
    let low_leaf = public(&[&witness.absent.low_element, &witness.absent.high_element])?;
    witness.absent.root = root_of(&low_leaf, witness.absent.low_element_index, &witness.absent.path)?;
    witness.nullifier_root = witness.absent.root;
    witness.public_input_hash = public(&[
        &witness.ring,
        &witness.usdc_asset,
        &witness.account.owner_hash,
        &witness.account.ring_data_hash,
        &witness.account.tree_id,
        &witness.challenge,
        &witness.nullifier,
        &witness.utxo_root,
        &witness.nullifier_root,
    ])?;
    Ok(())
}

/// A member's account note in a pool's trees, shown to the auditor who chose `challenge`: the
/// note at leaf 41 of a tree of notes, and a nullifier tree that holds no nullifier.
fn audited(w: &World, account: &SppProofInputUtxo, challenge: &[u8; 32]) -> Result<sdk::AuditWitness> {
    let context = spr_client::MerkleContext {
        tree_type: 0,
        tree: address(&Pubkey::new_unique()),
    };
    let state_path: Vec<[u8; 32]> = (0..32).map(|_| random_blinding()).collect();
    let state = sdk::MerkleProof {
        leaf: account.utxo_hash,
        merkle_context: context.clone(),
        root: root_of(&account.utxo_hash, 41, &state_path)?,
        path: state_path,
        leaf_index: 41,
        root_seq: 7,
        root_index: 3,
    };
    let low_path: Vec<[u8; 32]> = (0..40).map(|_| random_blinding()).collect();
    let absent = sdk::NonInclusionProof {
        leaf: account.nullifier,
        merkle_context: context,
        root: root_of(&public(&[&[0u8; 32], &FIELD_MAX])?, 0, &low_path)?,
        path: low_path,
        low_element: [0u8; 32],
        low_element_index: 0,
        high_element: FIELD_MAX,
        high_element_index: 1,
        root_seq: 2,
        root_index: 1,
    };
    sdk::audit_witness(
        &w.usdc.asset,
        account,
        &w.member.shielded_address()?.signing_pubkey,
        &w.member.nullifier_key,
        challenge,
        state,
        absent,
    )
}

#[test]
fn an_account_note_is_shown_whole_and_unspent_and_its_balance_is_not() -> Result<()> {
    let w = world()?;
    let key = &verifying_keys::audit::VERIFYINGKEY;
    let member = w.member.shielded_address()?;
    let list = held_list()?;
    let account = w.account(HELD, sdk::list_hash(&list)?, 41)?;
    let challenge = [0xfeu8; 32];
    let witness = audited(&w, &account, &challenge)?;
    let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("audit proof: {e:?}"))?);
    ensure!(
        accepts(&proof, witness.public_input_hash, key),
        "the auditor's key accepts the proof"
    );
    // What the test's own trees were made of is what the circuit holds the proof to.
    let mut again = witness.clone();
    retree(&mut again, true)?;
    ensure!(
        (
            again.public_input_hash,
            again.nullifier,
            again.utxo_root,
            again.nullifier_root
        ) == (
            witness.public_input_hash,
            witness.nullifier,
            witness.utxo_root,
            witness.nullifier_root
        ),
        "the witness's public input is the one made from its note and its trees"
    );

    // What the member hands the auditor, and what the auditor checks of it with no chain.
    let shown = |keys: &ShieldedKeypair, value: [u8; 32], list: sdk::List| -> Result<sdk::audit::ShownAccount> {
        Ok(sdk::audit::ShownAccount {
            address: keys.shielded_address()?,
            challenge: value,
            list,
            nullifier: witness.nullifier,
            utxo_root: witness.utxo_root,
            nullifier_root: witness.nullifier_root,
            proof,
            signature: sdk::audit::ShownAccount::sign(keys, &value, &witness.nullifier, &list)?,
        })
    };
    let held = shown(&w.member, challenge, list)?;
    held.check(&w.usdc.asset, TREE, &challenge)?;
    ensure!(
        held.address == member && held.nullifier == account.nullifier,
        "what is shown names the member and the note's own nullifier"
    );
    // The same account with another balance gives the same statement but for the nullifier and
    // the proof: nothing an auditor checks is made of the amount.
    let richer = w.account(HELD + 1, sdk::list_hash(&list)?, 41)?;
    let other = audited(&w, &richer, &challenge)?;
    ensure!(
        other.public_input_hash != witness.public_input_hash && other.account.amount != witness.account.amount,
        "another note is another statement"
    );

    // refused: shown to another auditor, also when the member signs again for them, because the
    // proof was made for the first one's value
    ensure!(
        held.check(&w.usdc.asset, TREE, &[0xfdu8; 32]).is_err(),
        "a statement made for one auditor held for another"
    );
    let said = shown(&w.member, [0xfdu8; 32], list)?
        .check(&w.usdc.asset, TREE, &[0xfdu8; 32])
        .unwrap_err()
        .to_string();
    ensure!(said.contains("the proof does not hold"), "{said}");
    // refused: a list with a position left out, signed by the member as theirs
    let mut short = list;
    short[3] = [0u8; 32];
    let said = shown(&w.member, challenge, short)?
        .check(&w.usdc.asset, TREE, &challenge)
        .unwrap_err()
        .to_string();
    ensure!(
        said.contains("the proof does not hold"),
        "a list with a position left out held: {said}"
    );
    // refused: the member's list with one position more on it than the account holds
    let mut long = list;
    long[9] = sdk::close_key(&random_blinding())?;
    ensure!(
        shown(&w.member, challenge, long)?
            .check(&w.usdc.asset, TREE, &challenge)
            .is_err(),
        "a list with a position added held"
    );
    // refused: another member shows this account as theirs, with their own signature
    let said = shown(&w.other, challenge, list)?
        .check(&w.usdc.asset, TREE, &challenge)
        .unwrap_err()
        .to_string();
    ensure!(
        said.contains("the proof does not hold"),
        "another member's account held: {said}"
    );
    // refused: the member's statement under another address, with the member's signature kept
    let mut claimed = held.clone();
    claimed.address = w.other.shielded_address()?;
    ensure!(
        claimed
            .check(&w.usdc.asset, TREE, &challenge)
            .unwrap_err()
            .to_string()
            .contains("the signature is not the member's"),
        "a statement held under an address that did not sign it"
    );
    // refused: another nullifier, another root of either tree, another tree, another asset
    for change in 0..5 {
        let mut changed = held.clone();
        let (mut tree, mut asset) = (TREE, w.usdc.asset);
        match change {
            0 => changed.nullifier = another(&changed.nullifier),
            1 => changed.utxo_root = another(&changed.utxo_root),
            2 => changed.nullifier_root = another(&changed.nullifier_root),
            3 => tree = TREE + 1,
            _ => asset = address(&Pubkey::new_unique()),
        }
        changed.signature = sdk::audit::ShownAccount::sign(&w.member, &challenge, &changed.nullifier, &changed.list)?;
        ensure!(
            changed.check(&asset, tree, &challenge).is_err(),
            "a statement held with one of its values changed ({change})"
        );
    }

    // What the circuit itself refuses, each with trees made to fit the note it is given.
    // A nullifier that is not the note's: one whose account the chain would not hold.
    let mut witness = audited(&w, &account, &challenge)?;
    witness.nullifier = another(&witness.nullifier);
    retree(&mut witness, false)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a nullifier that is not the note's"
    );
    // A nullifier made with another secret than the one the owner hash opens to.
    let mut witness = audited(&w, &account, &challenge)?;
    witness.nullifier_secret = sdk::nullifier_secret_field(&w.other.nullifier_key);
    retree(&mut witness, true)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a nullifier secret that is not the owner's"
    );
    // The note's nullifier in the nullifier tree, as the low value of the range or its far end.
    for in_tree in 0..2 {
        let mut witness = audited(&w, &account, &challenge)?;
        if in_tree == 0 {
            witness.absent.low_element = witness.nullifier;
        } else {
            witness.absent.high_element = witness.nullifier;
        }
        retree(&mut witness, true)?;
        ensure!(
            witness.prove().is_err(),
            "the circuit refuses a note whose nullifier the tree holds"
        );
    }
    // A note that is not in the tree at the root named.
    let mut witness = audited(&w, &account, &challenge)?;
    witness.utxo_root = another(&witness.utxo_root);
    witness.public_input_hash = public(&[
        &witness.ring,
        &witness.usdc_asset,
        &witness.account.owner_hash,
        &witness.account.ring_data_hash,
        &witness.account.tree_id,
        &witness.challenge,
        &witness.nullifier,
        &witness.utxo_root,
        &witness.nullifier_root,
    ])?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses a root the note is not under"
    );
    // A plain note of the member's, a note with data, a note of another ring and one in another
    // asset: none is an account note of this ring.
    for wrong in 0..4 {
        let mut witness = audited(&w, &account, &challenge)?;
        match wrong {
            0 => witness.account.ring_data_hash = [0u8; 32],
            1 => witness.account.data_hash = sdk::end_hash(&random_blinding())?,
            2 => witness.account.ring_program_id = another(&witness.account.ring_program_id),
            _ => witness.account.asset = another(&witness.account.asset),
        }
        retree(&mut witness, true)?;
        ensure!(
            witness.prove().is_err(),
            "the circuit refuses a note that is not an account note of the ring ({wrong})"
        );
    }
    // Another member's account note, shown with this member's secrets.
    let mut witness = audited(&w, &account, &challenge)?;
    witness.account.owner_hash = w.other.shielded_address()?.owner_hash()?;
    retree(&mut witness, true)?;
    ensure!(
        witness.prove().is_err(),
        "the circuit refuses an account note of another member"
    );
    // The SDK refuses the same before a proof is tried, and a proof of another note.
    let plain = w.plain(&w.member, HELD, true, 41)?;
    ensure!(audited(&w, &plain, &challenge).is_err(), "the SDK refuses a plain note");
    let mut theirs = audited(&w, &account, &challenge)?;
    theirs.state.leaf = another(&theirs.state.leaf);
    ensure!(
        sdk::audit_witness(
            &w.usdc.asset,
            &account,
            &member.signing_pubkey,
            &w.member.nullifier_key,
            &challenge,
            theirs.state,
            theirs.absent,
        )
        .is_err(),
        "the SDK refuses a tree's proof of another note"
    );
    Ok(())
}
