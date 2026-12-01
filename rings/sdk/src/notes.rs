//! The ring's notes, by whoever builds them: the ring in Helius's pool, the authority's identity
//! in it, an account note's list, a position and what its data says, the margin as the circuits
//! take it, the quote a trade must match and the limit a member signs, and the notes a ring
//! transaction carries with the tags they are published under.
//!
//! Nothing here proves, sends or reads a chain, so a member's wallet builds on this alone.

use anyhow::{anyhow, bail, ensure, Result};
use borsh::BorshDeserialize;
use solana_address::Address;
use solana_pubkey::Pubkey;
use spr_event::OutputDataEncoding;
use spr_interface::{
    instruction::{OwnerTag, TransactOutput},
    RING_AUTH_PDA_SEED,
};
use spr_keypair::{
    constants::{BLINDING_LEN, SALT_LEN},
    hash::poseidon,
    random_blinding, random_salt, NullifierKey, PublicKey, ShieldedAddress, ShieldedKeypair, ViewingKey, X25519Pubkey,
};
use spr_transaction::{
    instructions::transact::{ExternalData, SettlementTransfer, SppProofInputs, SppProofOutputUtxo},
    serialization::{
        confidential::{Confidential, ConfidentialEncode, ConfidentialOutputPlaintext},
        UtxoSerialization,
    },
    utxo::{derive_output_blinding_seed, derive_transact_output_blinding, Blinding, SppProofInputUtxo, Utxo},
    Data, EncryptedScheme, Mint, WalletUtxo,
};
use whether_perps_ring::{
    instructions::shared::{asset_field, market_field, price_field, right_align, side_field},
    ACCOUNT_DOMAIN, AUTHORITY_SEED, CLOSE_DOMAIN, COMMIT_DOMAIN, CONFIG_SEED, END_DOMAIN, HELD_DOMAIN, KPI_CONFIG_SEED,
    KPI_DOMAIN, LIST_LEN, MEMBER_DOMAIN, MEMBER_SEED,
};
use whether_program_core::{Market, Order, Side};

pub(crate) fn err(e: impl core::fmt::Debug) -> anyhow::Error {
    anyhow!("{e:?}")
}

pub fn program_id() -> Pubkey {
    Pubkey::new_from_array(whether_perps_ring::ID.to_bytes())
}

/// The perps ring: the program's id, which every note of the ring carries.
pub fn ring() -> Address {
    Address::new_from_array(program_id().to_bytes())
}

/// The ring as the circuits and the pool's proof take it: `hash_bytes` of the program's id.
pub fn ring_field() -> Result<[u8; 32]> {
    whether_perps_ring::instructions::ring::ring_field().map_err(err)
}

/// The ring's config in the pool, `["ring_auth"]`: the account only this program signs as.
pub fn ring_auth_pda() -> Pubkey {
    Pubkey::find_program_address(&[RING_AUTH_PDA_SEED], &program_id()).0
}

/// The authority of a ring program at `program`, `["authority"]`.
pub fn authority_pda_of(program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[AUTHORITY_SEED], program).0
}

/// The authority, `["authority"]`: the address the platform registers with the perps program's
/// `SetRing`, the holder of the till, and the owner of the positions and the settlement notes.
pub fn authority_pda() -> Pubkey {
    authority_pda_of(&program_id())
}

pub const TOKEN_PROGRAM: Pubkey = Pubkey::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
pub const ATA_PROGRAM: Pubkey = Pubkey::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");

/// An owner's associated token account for a mint: where USDC taken out of the pool is paid.
pub fn token_account(owner: &Pubkey, mint: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[owner.as_ref(), TOKEN_PROGRAM.as_ref(), mint.as_ref()], &ATA_PROGRAM).0
}

/// The program's config, `["config"]`.
pub fn config_pda() -> Pubkey {
    Pubkey::find_program_address(&[CONFIG_SEED], &program_id()).0
}

/// The program's `program/kpi` config, `["kpi_config"]`.
pub fn kpi_config_pda() -> Pubkey {
    Pubkey::find_program_address(&[KPI_CONFIG_SEED], &program_id()).0
}

/// The nullifier key of every note the authority owns: secret zero, as in Helius's timelock
/// escrow, so the program's rules alone decide what spends them.
pub fn authority_nullifier_key() -> NullifierKey {
    NullifierKey::from_secret([0u8; BLINDING_LEN])
}

/// The authority as the pool addresses it, encrypting its notes to `viewing_pubkey`: the venue's.
/// Nothing depends on that ciphertext: the instruction that writes a note of the authority's
/// states it in the clear ([`crate::read`]).
pub fn authority_address(viewing_pubkey: X25519Pubkey) -> Result<ShieldedAddress> {
    Ok(ShieldedAddress {
        signing_pubkey: PublicKey::from_ed25519(authority_pda().as_array()),
        nullifier_pubkey: authority_nullifier_key().pubkey().map_err(err)?,
        viewing_pubkey,
    })
}

/// The owner hash of the authority of a ring program at `program`: what a build of the program
/// for that address must carry as `AUTHORITY_OWNER`.
pub fn authority_owner_of(program: &Pubkey) -> Result<[u8; 32]> {
    spr_keypair::hash::owner_hash(
        &PublicKey::from_ed25519(authority_pda_of(program).as_array()),
        &authority_nullifier_key().pubkey().map_err(err)?,
    )
    .map_err(err)
}

/// The authority's owner hash, derived; the program carries it as `AUTHORITY_OWNER`.
pub fn authority_owner() -> Result<[u8; 32]> {
    authority_owner_of(&program_id())
}

/// `deployments/devnet/deployment.rs` for a ring program at `program`: the source the program's
/// `devnet` feature includes, with the address and the authority's owner hash that follows from
/// it.
pub fn deployment_source(program: &Pubkey) -> Result<String> {
    let owner = authority_owner_of(program)?;
    let bytes: Vec<String> = owner.iter().map(|byte| format!("0x{byte:02x}")).collect();
    Ok(format!(
        "// Written by `whether-ring-setup ids`. Do not edit by hand: the second value follows from the first,\n\
         // and the SDK's tests check that it does.\n\
         pinocchio::address::declare_id!(\"{program}\");\n\n\
         pub const AUTHORITY_OWNER: [u8; 32] = [\n    {}\n];\n",
        bytes
            .chunks(8)
            .map(|row| row.join(", ") + ",")
            .collect::<Vec<_>>()
            .join("\n    ")
    ))
}

/// The list an account note commits to: the commitment of each position its member has open,
/// zero for an empty place (`docs/collateral_and_makers_spec.md`, section 14).
pub type List = [[u8; 32]; LIST_LEN];

/// The list of an account with no position open.
pub fn empty_list() -> List {
    [[0u8; 32]; LIST_LEN]
}

/// An account note's ring data: the hash of its list, as the circuits' `position.ListHash`. It is
/// never zero, which is what tells an account note from a plain one.
pub fn list_hash(list: &List) -> Result<[u8; 32]> {
    let half = |places: &[[u8; 32]]| {
        let places: Vec<&[u8]> = places.iter().map(|place| place.as_slice()).collect();
        poseidon(&places).map_err(err)
    };
    let (first, second) = list.split_at(LIST_LEN / 2);
    poseidon(&[&right_align(u128::from(ACCOUNT_DOMAIN)), &half(first)?, &half(second)?]).map_err(err)
}

/// A position's commitment, as the circuits' `position.Commitment`: what its data carries of its
/// member and its close key together, and what the member's list holds for it. It is different
/// for every position, because the close key is.
pub fn commitment(owner_hash: &[u8; 32], close_key: &[u8; 32]) -> Result<[u8; 32]> {
    poseidon(&[&right_align(u128::from(COMMIT_DOMAIN)), owner_hash, close_key]).map_err(err)
}

/// A settlement note's data hash, as the circuits' `position.EndHash`: what a keeper's ending of
/// the position with this commitment left its member. Only that member can claim it.
pub fn end_hash(commitment: &[u8; 32]) -> Result<[u8; 32]> {
    poseidon(&[&right_align(u128::from(END_DOMAIN)), commitment]).map_err(err)
}

/// A `program/kpi` contract stake held as an authority-owned shielded note (amount 0; backing
/// USDC sits in `program/kpi`'s Escrow). Works for binaries, 3-bucket ranges, and slope options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContractStake {
    pub contract: [u8; 32],
    pub maker: [u8; 32],
    pub side: u8,
    pub units: u64,
    pub cost: u64,
    pub commitment: [u8; 32],
}

impl ContractStake {
    pub fn contract_field(&self) -> Result<[u8; 32]> {
        asset_field(&self.contract).map_err(err)
    }

    pub fn maker_field(&self) -> Result<[u8; 32]> {
        asset_field(&self.maker).map_err(err)
    }

    /// The contract note's data hash, as the circuits' `position.ContractHash`.
    pub fn data_hash(&self) -> Result<[u8; 32]> {
        ensure!(self.side < 3, "a contract side is 0, 1, or 2");
        poseidon(&[
            &right_align(u128::from(KPI_DOMAIN)),
            &self.contract_field()?,
            &self.maker_field()?,
            &right_align(u128::from(self.side)),
            &right_align(u128::from(self.units)),
            &right_align(u128::from(self.cost)),
            &self.commitment,
        ])
        .map_err(err)
    }
}

/// `list` with `commitment` in `place`. The place must be empty and the commitment on the list
/// nowhere else, as the circuit asks: no two places stand for one position.
pub fn list_with(list: &List, place: usize, commitment: &[u8; 32]) -> Result<List> {
    ensure!(place < LIST_LEN, "an account's list has {LIST_LEN} places");
    ensure!(commitment != &[0u8; 32], "a commitment is never zero");
    ensure!(list[place] == [0u8; 32], "place {place} of the list is taken");
    ensure!(!list.contains(commitment), "the position is on the list already");
    let mut with = *list;
    with[place] = *commitment;
    Ok(with)
}

/// `list` with `commitment` taken out of `place`, which must hold it.
pub fn list_without(list: &List, place: usize, commitment: &[u8; 32]) -> Result<List> {
    ensure!(place < LIST_LEN, "an account's list has {LIST_LEN} places");
    ensure!(commitment != &[0u8; 32], "a commitment is never zero");
    ensure!(
        &list[place] == commitment,
        "place {place} of the list does not hold the position"
    );
    let mut without = *list;
    without[place] = [0u8; 32];
    Ok(without)
}

/// The first empty place of a list, if it has one.
pub fn empty_place(list: &List) -> Option<usize> {
    list.iter().position(|place| place == &[0u8; 32])
}

/// A position under the collateral rules, as its note's data says it
/// (`docs/collateral_and_makers_spec.md`, sections 6 and 14). Its margin is the note's amount.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    /// The maker whose curve it traded on, by its key.
    pub maker: [u8; 32],
    pub market: u16,
    pub days: u16,
    /// False for a long, true for a short.
    pub sell: bool,
    /// Thousandths of a lot.
    pub lots: u64,
    /// The entry price, in millionths of the market's unit: the limit the member signed.
    pub entry: i64,
    /// The market's funding index when the position was last settled.
    pub funding_entry: i64,
    /// What stands for the member and the close key ([`commitment`]).
    pub commitment: [u8; 32],
}

impl Held {
    /// The maker as the circuits take it: `hash_bytes` of its key.
    pub fn maker_field(&self) -> Result<[u8; 32]> {
        asset_field(&self.maker).map_err(err)
    }

    /// The position note's data hash, as the circuits' `position.HeldHash`.
    pub fn data_hash(&self) -> Result<[u8; 32]> {
        poseidon(&[
            &right_align(u128::from(HELD_DOMAIN)),
            &self.maker_field()?,
            &market_field(self.market, self.days),
            &side_field(self.sell),
            &right_align(u128::from(self.lots)),
            &price_field(self.entry),
            &price_field(self.funding_entry),
            &self.commitment,
        ])
        .map_err(err)
    }
}

/// What a note of the authority's is: a position, or what a keeper's ending of one left. The
/// instruction that writes the note states it in the clear ([`crate::read`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening {
    /// A position, with everything its data hash commits to.
    Position(Held),
    /// What a keeper's ending of the position with this commitment left its member.
    Settlement { commitment: [u8; 32] },
}

impl Opening {
    /// The data hash of the note this opens.
    pub fn data_hash(&self) -> Result<[u8; 32]> {
        match self {
            Opening::Position(held) => held.data_hash(),
            Opening::Settlement { commitment } => end_hash(commitment),
        }
    }

    /// The position's commitment, which names it to the venue and to its member's wallet.
    pub fn commitment(&self) -> [u8; 32] {
        match self {
            Opening::Position(held) => held.commitment,
            Opening::Settlement { commitment } => *commitment,
        }
    }
}

/// A nullifier key's secret as the circuits take it: the field element the pool's own proof
/// hashes into the key's public half.
pub fn nullifier_secret_field(key: &NullifierKey) -> [u8; 32] {
    let secret = key.secret();
    let mut field = [0u8; 32];
    field[32 - BLINDING_LEN..].copy_from_slice(secret.as_slice());
    field
}

/// The tag a member's account is registered under, as the circuits' `position.MemberTag`. It
/// takes the member's nullifier secret, so only the member can work it out, and it is one value
/// per owner hash.
pub fn member_tag(owner_hash: &[u8; 32], nullifier_key: &NullifierKey) -> Result<[u8; 32]> {
    poseidon(&[
        &right_align(u128::from(MEMBER_DOMAIN)),
        owner_hash,
        &nullifier_secret_field(nullifier_key),
    ])
    .map_err(err)
}

/// A member's place in the register, `["member", tag]`.
pub fn member_pda(tag: &[u8; 32]) -> Pubkey {
    Pubkey::find_program_address(&[MEMBER_SEED, tag], &program_id()).0
}

/// What a position's data carries of the secret that closes it. The member keeps the secret and
/// shows it to no one: the close circuit proves they know it.
pub fn close_key(secret: &[u8; 32]) -> Result<[u8; 32]> {
    poseidon(&[&right_align(u128::from(CLOSE_DOMAIN)), secret]).map_err(err)
}

/// What `lots` post or pay at an amount per lot, in raw USDC, rounded up as the rules round it
/// ([`crate::rules::requirement`]), and what the rounding added in thousandths, which the
/// circuits take beside it (`circuits/account`, `OpenPosition`).
pub fn margin_of(margin_per_lot: u64, lots: u64) -> Result<(u64, u64)> {
    let product = u128::from(margin_per_lot) * u128::from(lots);
    let size_one = whether_program_core::LOT_ONE as u128;
    let margin = u64::try_from(product.div_ceil(size_one)).map_err(|_| anyhow!("margin above 2^64"))?;
    Ok((margin, (u128::from(margin) * size_one - product) as u64))
}

/// What a maker's curve would fill the whole size at, on the market as it stands: the perps
/// program's own fill rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quote {
    pub price: i64,
    pub sequence: u64,
}

/// Prices `lots` on `market` at `slot` for a member who holds `position`. The price does not
/// depend on the slot while the market's price is fresh, no release widening is running and no
/// other trade has landed in the slot. Anything else moves it, which is what a limit's
/// allowance is for ([`limit_for`]).
pub fn quote(market: &Market, slot: u64, sell: bool, lots: u64, position: i64) -> Result<Quote> {
    let order = Order {
        side: if sell { Side::Sell } else { Side::Buy },
        lots: i64::try_from(lots)?,
        limit_price: None,
        expected_sequence: None,
        position,
    };
    let filled = market.quote(slot, &order).map_err(err)?;
    ensure!(
        filled.refused == 0,
        "the maker would fill only {} of {lots}",
        filled.lots
    );
    Ok(Quote {
        price: filled.price,
        sequence: filled.sequence,
    })
}

/// The limit a member signs for a quote: the quoted price, moved against the member by
/// `allowance` (millionths of the market's unit). The member trades at this limit and no other
/// price. The trade fails if the curve would fill worse. When the curve fills better, as it does
/// whenever it has not moved by the whole allowance, the maker keeps the difference, so the
/// allowance is what the member pays for a trade that does not fail on a small move. A venue
/// must show the limit as the member's price, and say this, before the member signs.
pub fn limit_for(quote: &Quote, sell: bool, allowance: u32) -> i64 {
    if sell {
        quote.price - i64::from(allowance)
    } else {
        quote.price + i64::from(allowance)
    }
}

/// A note the authority owns, as an output: a position or a settlement note, with its data hash.
pub fn authority_output(
    viewing_pubkey: X25519Pubkey,
    asset: Mint,
    amount: u64,
    blinding: Blinding,
    data_hash: Option<[u8; 32]>,
) -> Result<SppProofOutputUtxo> {
    let output = SppProofOutputUtxo {
        asset,
        amount,
        blinding,
        owner_address: Some(authority_address(viewing_pubkey)?),
        ring_program_id: Some(ring()),
        ..Default::default()
    };
    Ok(match data_hash {
        Some(hash) => output.with_utxo_data(Vec::new(), hash),
        None => output,
    })
}

/// A note the authority owns, as an input: its opening, where it sits in the tree, and its
/// nullifier under secret zero.
pub fn authority_input(
    asset: Mint,
    amount: u64,
    blinding: Blinding,
    data_hash: Option<[u8; 32]>,
    tree_id: u16,
    leaf_index: u64,
) -> Result<SppProofInputUtxo> {
    let utxo = Utxo {
        owner: PublicKey::from_ed25519(authority_pda().as_array()),
        asset,
        amount,
        blinding,
        ring_program_id: Some(ring()),
        data: Data::default(),
    };
    let key = authority_nullifier_key();
    let nullifier_pubkey = key.pubkey().map_err(err)?;
    let data = data_hash.unwrap_or([0u8; 32]);
    let utxo_hash = utxo.hash(&nullifier_pubkey, &data, &[0; 32], tree_id).map_err(err)?;
    let nullifier = key.nullifier(&utxo_hash, &utxo.blinding).map_err(err)?;
    Ok(SppProofInputUtxo {
        utxo,
        utxo_hash,
        nullifier,
        nullifier_pubkey,
        data_hash,
        ring_data_hash: None,
        tree_id,
        leaf_index,
        cache_slot: None,
        compact: false,
        address: false,
    })
}

/// A member's note of the ring, as an output (their change, a payout, what they entered with).
pub fn member_output(asset: Mint, amount: u64, owner: ShieldedAddress) -> Result<SppProofOutputUtxo> {
    Ok(SppProofOutputUtxo {
        ring_program_id: Some(ring()),
        ..SppProofOutputUtxo::new(asset, amount, owner)?
    })
}

/// A member's account note, as an output: their free balance, with the hash of their list as
/// its ring data.
pub fn account_output(
    asset: Mint,
    amount: u64,
    owner: ShieldedAddress,
    list_hash: [u8; 32],
) -> Result<SppProofOutputUtxo> {
    Ok(SppProofOutputUtxo {
        ring_data_hash: Some(list_hash),
        ..member_output(asset, amount, owner)?
    })
}

/// A member's account note, as an input.
#[allow(clippy::too_many_arguments)]
pub fn account_input(
    owner: &ShieldedAddress,
    nullifier_key: &NullifierKey,
    asset: Mint,
    amount: u64,
    blinding: [u8; 32],
    list_hash: [u8; 32],
    tree_id: u16,
    leaf_index: u64,
) -> Result<SppProofInputUtxo> {
    let utxo = Utxo {
        owner: owner.signing_pubkey,
        asset,
        amount,
        blinding,
        ring_program_id: Some(ring()),
        data: Data::default(),
    };
    let nullifier_pubkey = nullifier_key.pubkey().map_err(err)?;
    let utxo_hash = utxo
        .hash(&nullifier_pubkey, &[0u8; 32], &list_hash, tree_id)
        .map_err(err)?;
    let nullifier = nullifier_key.nullifier(&utxo_hash, &utxo.blinding).map_err(err)?;
    Ok(WalletUtxo {
        utxo,
        nullifier_pubkey,
        utxo_hash,
        nullifier,
        tx_viewing_key: None,
        data_hash: None,
        ring_data_hash: Some(list_hash),
        tree_id,
        leaf_index,
        latest_tree_id: None,
        slot: 0,
        tx_signature: Default::default(),
        slot_index: 0,
    }
    .into())
}

/// A ring output, its recipient's viewing key and the tag it is published under.
///
/// The default ring tags each note by its owner's key, so anyone sees whose it is. A note of the
/// perps ring takes one of zolana's view tags instead, which only its recipient's wallet derives:
/// a member's note takes its owner's next request tag (an order carries them), and the
/// authority's notes take tags no wallet derives, the venue and the member keeping their
/// openings.
pub struct RingOutput<'a> {
    pub note: &'a SppProofOutputUtxo,
    pub tag: [u8; 32],
    pub recipient: X25519Pubkey,
}

/// A ring transaction's outputs as the pool publishes them.
pub struct EncryptedRingOutputs {
    pub salt: [u8; SALT_LEN],
    pub outputs: Vec<TransactOutput>,
    pub resolved_owner_tags: Vec<[u8; 32]>,
}

/// Encrypts each output to its recipient under the transaction's viewing key, in zolana's ring
/// confidential scheme, and publishes it under its tag.
pub fn encrypt_ring_outputs(
    outputs: &[RingOutput],
    tx: &ViewingKey,
    output_tree_id: u16,
) -> Result<EncryptedRingOutputs> {
    let salt = random_salt();
    let mut published = Vec::with_capacity(outputs.len());
    let mut tags = Vec::with_capacity(outputs.len());
    for (slot_index, output) in outputs.iter().enumerate() {
        let note = output.note;
        ensure!(
            note.ring_program_id == Some(ring()),
            "output {slot_index} is not a note of the perps ring"
        );
        let mut message = Confidential::encode_plaintext(
            &ConfidentialOutputPlaintext {
                asset_id: note.asset.asset_id,
                amount: note.amount,
                blinding: note.blinding,
                ring_program_id: note.ring_program_id,
                data: note.data.clone(),
            },
            output.tag,
            &ConfidentialEncode {
                tx: tx.clone(),
                recipient_pubkey: output.recipient,
                salt,
                slot_index: u32::try_from(slot_index)?,
            },
        )
        .map_err(err)?;
        let OutputDataEncoding::Encrypted(mut blob) = OutputDataEncoding::try_from_slice(&message.data)? else {
            bail!("the confidential scheme did not encrypt output {slot_index}");
        };
        *blob.first_mut().ok_or_else(|| anyhow!("empty ciphertext"))? = EncryptedScheme::RingConfidential.as_byte();
        message.data = borsh::to_vec(&OutputDataEncoding::Encrypted(blob))?;
        published.push(TransactOutput {
            utxo_hash: note.hash(output_tree_id).map_err(err)?,
            owner_tag: OwnerTag::Inline(output.tag),
            data: Some(message.data),
        });
        tags.push(output.tag);
    }
    Ok(EncryptedRingOutputs {
        salt,
        outputs: published,
        resolved_owner_tags: tags,
    })
}

/// A note a member owns, as an input: in the perps ring, or (`in_ring` false) in the pool's
/// default ring.
#[allow(clippy::too_many_arguments)]
pub fn member_input(
    owner: &ShieldedAddress,
    nullifier_key: &NullifierKey,
    asset: Mint,
    amount: u64,
    blinding: [u8; 32],
    in_ring: bool,
    tree_id: u16,
    leaf_index: u64,
) -> Result<SppProofInputUtxo> {
    let utxo = Utxo {
        owner: owner.signing_pubkey,
        asset,
        amount,
        blinding,
        ring_program_id: in_ring.then(ring),
        data: Data::default(),
    };
    let nullifier_pubkey = nullifier_key.pubkey().map_err(err)?;
    let utxo_hash = utxo
        .hash(&nullifier_pubkey, &[0u8; 32], &[0u8; 32], tree_id)
        .map_err(err)?;
    let nullifier = nullifier_key.nullifier(&utxo_hash, &utxo.blinding).map_err(err)?;
    Ok(WalletUtxo {
        utxo,
        nullifier_pubkey,
        utxo_hash,
        nullifier,
        tx_viewing_key: None,
        data_hash: None,
        ring_data_hash: None,
        tree_id,
        leaf_index,
        latest_tree_id: None,
        slot: 0,
        tx_signature: Default::default(),
        slot_index: 0,
    }
    .into())
}

/// A tag no wallet derives, laid out as zolana lays out a dummy's: for the authority's notes,
/// whose openings the venue and the member keep.
pub fn untraced_tag() -> [u8; 32] {
    let mut tag = random_blinding();
    tag[0] = 0;
    tag
}

/// A padding output slot.
pub fn compact() -> SppProofOutputUtxo {
    SppProofOutputUtxo {
        compact: true,
        ..Default::default()
    }
}

/// Gives every output slot its blinding, from the transaction's private seed and its first
/// input. The same seed and inputs always give the same blindings, so whoever is handed the seed
/// can build the same outputs.
pub fn assign_blindings(
    inputs: &[SppProofInputUtxo],
    outputs: &mut [SppProofOutputUtxo],
    blinding_seed: &[u8; 32],
) -> Result<()> {
    let first_nullifier = inputs
        .first()
        .ok_or_else(|| anyhow!("a ring transaction spends at least one note"))?
        .nullifier;
    let seed = derive_output_blinding_seed(&first_nullifier, blinding_seed).map_err(err)?;
    for (index, output) in outputs.iter_mut().enumerate() {
        output.blinding =
            derive_transact_output_blinding(&first_nullifier, &seed, u32::try_from(index)?).map_err(err)?;
    }
    Ok(())
}

/// What a ring transaction publishes beside its proof: the key its outputs are encrypted under,
/// the salt, and each encrypted output under its tag, in order. Compact padding is left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    pub tx_viewing_pk: [u8; 33],
    pub salt: [u8; SALT_LEN],
    /// Each published output: its tag and its ciphertext.
    pub outputs: Vec<([u8; 32], Vec<u8>)>,
}

/// A ring transaction from its parts, as the pool's proof takes it: the outputs already carry
/// their blindings ([`assign_blindings`]), and the envelope is the one made for them. A member's
/// wallet and the venue both build through here, so they agree on every byte the member signs.
#[allow(clippy::too_many_arguments)]
pub fn ring_transaction_of(
    tree_id: u16,
    inputs: Vec<SppProofInputUtxo>,
    outputs: Vec<SppProofOutputUtxo>,
    blinding_seed: [u8; 32],
    envelope: &Envelope,
    payer: &Pubkey,
    expiry: u64,
    withdrawal: Option<SettlementTransfer>,
) -> Result<SppProofInputs> {
    ensure!(
        envelope.outputs.len() <= outputs.len(),
        "the envelope publishes more outputs than the transaction has"
    );
    let published = envelope
        .outputs
        .iter()
        .zip(&outputs)
        .map(|((tag, data), note)| {
            Ok(TransactOutput {
                utxo_hash: note.hash(tree_id).map_err(err)?,
                owner_tag: OwnerTag::Inline(*tag),
                data: Some(data.clone()),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut external_data = ExternalData::new(
        envelope.tx_viewing_pk,
        envelope.salt,
        published,
        envelope.outputs.iter().map(|(tag, _)| *tag).collect(),
        vec![],
    );
    external_data.instruction_discriminator = spr_interface::instruction::tag::RING_TRANSACT;
    external_data.expiry_unix_ts = expiry;
    if let Some(withdrawal) = withdrawal {
        external_data = external_data.with_interface_transfer(withdrawal).map_err(err)?;
    }
    Ok(SppProofInputs {
        input_utxos: inputs,
        output_utxos: outputs,
        external_data,
        payer: Address::new_from_array(payer.to_bytes()),
        blinding_seed,
        output_tree_id: tree_id,
        cache_accounts: Default::default(),
    })
}

/// A ring transaction to prove, and the envelope it publishes: the outputs' blindings assigned
/// from a fresh seed, the first `tagged.len()` outputs encrypted to their recipients under their
/// tags (the rest compact padding), and an optional withdrawal. `viewer` is whoever builds it:
/// the transaction's viewing key is derived from theirs.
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
) -> Result<(SppProofInputs, Envelope)> {
    let blinding_seed = random_blinding();
    assign_blindings(&inputs, outputs, &blinding_seed)?;
    let first_nullifier = inputs
        .first()
        .ok_or_else(|| anyhow!("a ring transaction spends at least one note"))?
        .nullifier;
    let viewing_key = viewer.get_transaction_viewing_key(&first_nullifier).map_err(err)?;
    let ring_outputs: Vec<RingOutput> = outputs
        .iter()
        .zip(tagged)
        .map(|(note, (tag, recipient))| RingOutput {
            note,
            tag: *tag,
            recipient: *recipient,
        })
        .collect();
    let encrypted = encrypt_ring_outputs(&ring_outputs, &viewing_key, tree_id)?;
    let envelope = Envelope {
        tx_viewing_pk: *viewing_key.pubkey().as_bytes(),
        salt: encrypted.salt,
        outputs: encrypted
            .outputs
            .into_iter()
            .zip(encrypted.resolved_owner_tags)
            .map(|(output, tag)| {
                let data = output
                    .data
                    .ok_or_else(|| anyhow!("an encrypted output carries no ciphertext"))?;
                Ok((tag, data))
            })
            .collect::<Result<Vec<_>>>()?,
    };
    let transaction = ring_transaction_of(
        tree_id,
        inputs,
        outputs.to_vec(),
        blinding_seed,
        &envelope,
        payer,
        expiry,
        withdrawal,
    )?;
    Ok((transaction, envelope))
}
