//! Positions opened from a member's account note and closed back into it, under the collateral
//! rules, on a localnet with Helius's pool and the perps program with collateral
//! (`docs/collateral_and_makers_spec.md`, sections 14 and 16):
//!
//!  1. The perps program is initialized with one market, its terms and a taker fee, a maker
//!     with a pool and a curve, and the ring's authority registered as the ring. The ring
//!     program registers its ring with the pool, and the authority's till is made.
//!  2. The member opens their account.
//!  3. The member goes long three lots at a limit a hundredth past the quote. One transaction:
//!     the account note in; the position and the account note out, with the position on the
//!     list; the fee out of the pool to the till. The perps program fills the trade on the
//!     maker's curve, takes the fee from the till and counts the member in the maker's cover.
//!  4. The member opens a second position, short, from the account note the first one left.
//!     Then they add margin to the long and take part of it out again.
//!  5. The maker's price rises. The member closes the long at a profit: the account note and the
//!     position in, the account note out, and the profit less the fee into the pool from the
//!     till, which the perps program has paid from the maker's pool.
//!  6. The member closes the short at a loss: the loss and the fee leave the pool for the till,
//!     and the perps program takes them from it.
//!  7. The member opens a long, and the mark falls step by step. A keeper liquidates it at each
//!     step, part of it and then the rest, by the rules. The member has no part in it. When
//!     the whole position has closed, what is left for the member is in a settlement note.
//!  8. The member claims the settlement note into their account note, which lets go of the
//!     position.
//!  9. A position lost beyond its margin in one fall is liquidated whole. Its settlement note
//!     holds nothing, and the member claims it all the same, to clear their list.
//! 10. The member opens a long and the maker takes out of its pool all but what it must hold.
//!     The mark rises, and the pool is below its floor. A keeper closes the member's position
//!     against it at the mark: the pool pays the profit into the till, the pool's transaction
//!     takes it in, and a settlement note holds the member's margin and their profit. The
//!     member claims it.
//! 11. The same with a rise the pool cannot pay: the pool pays what it holds and the insurance
//!     fund what it holds, part of the profit stays unpaid, and the member's margin is whole.
//!
//! Along the way the ring refuses a trade sent with another limit than the member signed, one
//! that pays the till more than the fee, one that pays it less, margin taken out below the
//! initial margin, a close sent with another limit, the liquidation of a position that is
//! at its maintenance margin, a winner closed against a pool that covers it, and a settlement
//! note written for more than the rule pays. The compute and sizes are written to
//! `build/position.json`.

use std::path::PathBuf;

use anyhow::{anyhow, ensure, Result};
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use solana_signer::Signer;
use spr_client::Rpc;
use spr_interface::{instruction::tag::RING_TRANSACT, pda, SHIELDED_POOL_PROGRAM_ID};
use spr_keypair::{random_blinding, ShieldedKeypair};
use spr_program::instruction::{
    CreateSplInterface, TransactInterfaceTransferAccounts, TransactSplDepositAccounts, TransactSplWithdrawalAccounts,
};
use spr_program_test::fixture;
use spr_test_utils::utxo::ProofKeys;
use spr_transaction::{
    instructions::transact::{SettlementTransfer, SppProofOutputUtxo},
    utxo::SppProofInputUtxo,
    Mint,
};
use whether_perps_collateral::{instruction::MakerSettings, state::Published};
use whether_perps_ring::{
    error::RingError,
    instructions::{keeper::LiquidateIxData, position::OpenPositionIxData},
};
use whether_perps_ring_sdk::{self as sdk, collateral};
use whether_perps_ring_test::{
    address, ata, compact, create_ata, create_usdc, mint_usdc, ring_transaction, shielded,
    steps::{
        account_of, another, asset_id, cost, expect_refused, leaf_of, open_account, restated_keeper, restated_margin,
        restated_open, Keeper, KeeperMade,
    },
    token_balance, untraced_tag, Localnet, Rail, TOKEN_PROGRAM,
};
use whether_program_core::{Entry, CURVE_ONE, LOT_ONE, PRICE_ONE, RATIO_ONE};

/// The perps program's id on the localnet. Any will do: the program takes its id from the
/// runtime.
const PERPS_PROGRAM: Pubkey = Pubkey::from_str_const("7kMKedjYdAfB4JtX8zfj1sdP39mW66RefnngX6oQX7of");
/// Market 7 at 30 days.
const MARKET: (u16, u16) = (7, 30);
/// How many accounts of a Liquidate are the ring program's own, before the pool's.
const KEEPER_ACCOUNTS: usize = 13;
const USDC: i64 = 1_000_000;
/// The initial margin and the taker fee a lot.
const INITIAL_PER_LOT: i64 = 8 * USDC;
const FEE_PER_LOT: i64 = USDC / 10;
const FAIR: i64 = 100 * PRICE_ONE;
const MEMBER_USDC: u64 = 500_000_000;
/// How far past the quote the member's limit sits: a hundredth of the market's unit.
const ALLOWANCE: u32 = 10_000;

fn here(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path)
}

/// What the test's trades share.
struct Venue<'a> {
    net: &'a Localnet,
    payer: &'a Keypair,
    member: &'a ShieldedKeypair,
    /// Whose viewing key the authority's notes are encrypted to.
    viewer: &'a ShieldedKeypair,
    usdc: Pubkey,
    asset: Mint,
    perps: sdk::CollateralAccounts,
}

/// A trade the member has signed and both proofs are made for.
struct Signed {
    instruction: Instruction,
    position: SppProofOutputUtxo,
    after: SppProofOutputUtxo,
    listed: sdk::List,
    held: sdk::Held,
    /// The position's closing secret, which the member keeps.
    secret: [u8; 32],
    limit: i64,
    margin: u64,
    fee: u64,
}

/// A change of margin the member has signed and both proofs are made for.
struct SignedMargin {
    instruction: Instruction,
    position: SppProofOutputUtxo,
    after: SppProofOutputUtxo,
}

/// A winner's closing against a short pool that a keeper has made both proofs for: what the rule
/// pays, and the member's settlement note.
struct KeeperReduced {
    instruction: Instruction,
    worked_out: collateral::Reduction,
    written: SppProofOutputUtxo,
}

/// A close the member has signed and both proofs are made for.
struct SignedClose {
    instruction: Instruction,
    after: SppProofOutputUtxo,
    cleared: sdk::List,
    settled: collateral::Settled,
}

impl Venue<'_> {
    fn account_data(&self, key: &Pubkey) -> Result<Vec<u8>> {
        Ok(self
            .net
            .client
            .rpc()
            .get_account(address(key))?
            .ok_or_else(|| anyhow!("no account {key}"))?
            .data)
    }

    /// The member opens `lots` on the maker's curve from `account`, whose list is `list`, into
    /// `place`. `to_till` is what the transaction pays the till, which is the fee unless a test
    /// says otherwise, and `sent_limit` the limit the instruction names, which is the one the
    /// member signed unless a test says otherwise.
    #[allow(clippy::too_many_arguments)]
    fn sign(
        &self,
        account: &SppProofInputUtxo,
        list: &sdk::List,
        place: usize,
        sell: bool,
        lots: u64,
        tag: u64,
        to_till: impl Fn(u64) -> u64,
        sent_limit: impl Fn(i64) -> i64,
    ) -> Result<Signed> {
        let net = self.net;
        let house = self.payer.pubkey();
        let terms = collateral::terms_of(&self.account_data(&self.perps.terms)?)?;
        let curve = collateral::market_of(&self.account_data(&self.perps.market)?)?.state;
        let quote = sdk::quote(&curve, net.slot()?, sell, lots, 0)?;
        let limit = sdk::limit_for(&quote, sell, ALLOWANCE);
        let (margin, _) = sdk::margin_of(u64::try_from(terms.published.initial_per_lot)?, lots)?;
        let (fee, _) = sdk::margin_of(u64::try_from(terms.published.fee_per_lot)?, lots)?;
        let owner = self.member.shielded_address()?;
        let secret = random_blinding();
        let close_key = sdk::close_key(&secret)?;
        let held = sdk::Held {
            maker: house.to_bytes(),
            market: MARKET.0,
            days: MARKET.1,
            sell,
            lots,
            entry: limit,
            funding_entry: terms.funding_index,
            commitment: sdk::commitment(&owner.owner_hash()?, &close_key)?,
        };
        let listed = sdk::list_with(list, place, &held.commitment)?;
        let paid = to_till(fee);
        let mut outputs = vec![
            sdk::authority_output(
                self.viewer.viewing_pubkey(),
                self.asset,
                margin,
                random_blinding(),
                Some(held.data_hash()?),
            )?,
            sdk::account_output(
                self.asset,
                account.utxo.amount - margin - paid,
                owner,
                sdk::list_hash(&listed)?,
            )?,
        ];
        let tags = [
            (untraced_tag(), self.viewer.viewing_pubkey()),
            (
                self.member.get_recipient_request_view_tag(tag)?,
                self.member.viewing_pubkey(),
            ),
        ];
        let deadline = u64::try_from(net.now()? + 600)?;
        let inputs = ring_transaction(
            net.tree_id,
            self.member,
            vec![account.clone()],
            &mut outputs,
            &tags,
            &house,
            deadline,
            Some(SettlementTransfer::Spl {
                mint: address(&self.usdc),
                is_deposit: false,
                amount: paid,
                user_spl_token: address(&self.perps.till),
            }),
        )?;
        let spp = net.prove_ring(
            &inputs,
            &ProofKeys(&[&self.member.nullifier_key]),
            Rail::Anonymous(self.member),
        )?;
        let [position, after]: [SppProofOutputUtxo; 2] = outputs.try_into().map_err(|_| anyhow!("two outputs"))?;
        let witness = sdk::open_position_witness(
            &sdk::OpenPositionFacts {
                usdc_mint: address(&self.usdc),
                position: held,
                margin_per_lot: u64::try_from(terms.published.initial_per_lot)?,
                deadline,
            },
            account,
            &position,
            &after,
            list,
            place,
            close_key,
            inputs.private_tx_blinding()?,
            net.tree_id,
            &spp.private_tx_hash,
        )?;
        let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("position proof: {e:?}"))?);
        let fee_accounts = TransactInterfaceTransferAccounts::SplWithdrawal(TransactSplWithdrawalAccounts {
            mint: self.usdc,
            spl_interface: pda::spl_interface(&self.usdc),
            user_token_account: self.perps.till,
            token_program: TOKEN_PROGRAM,
        });
        let instruction = sdk::open_position(
            house,
            &self.perps,
            net.tree,
            proof,
            &sdk::Held {
                entry: sent_limit(limit),
                ..held
            },
            margin,
            position.blinding,
            quote.sequence,
            spp,
            fee_accounts,
        )?;
        Ok(Signed {
            instruction,
            position,
            after,
            listed,
            held,
            secret,
            limit,
            margin,
            fee,
        })
    }

    /// The member moves the margin of the position `opened` made to `margin_after`, from or
    /// into `account`, whose list is `list`.
    fn adjust(
        &self,
        account: &SppProofInputUtxo,
        list: &sdk::List,
        opened: &Signed,
        margin_after: u64,
        tag: u64,
    ) -> Result<SignedMargin> {
        let net = self.net;
        let house = self.payer.pubkey();
        let held = opened.held;
        let data = held.data_hash()?;
        let position_in = sdk::authority_input(
            self.asset,
            opened.margin,
            opened.position.blinding,
            Some(data),
            net.tree_id,
            leaf_of(net, opened.position.hash(net.tree_id)?)?,
        )?;
        let mut outputs = vec![
            sdk::authority_output(
                self.viewer.viewing_pubkey(),
                self.asset,
                margin_after,
                random_blinding(),
                Some(data),
            )?,
            sdk::account_output(
                self.asset,
                account.utxo.amount + opened.margin - margin_after,
                self.member.shielded_address()?,
                sdk::list_hash(list)?,
            )?,
        ];
        let tags = [
            (untraced_tag(), self.viewer.viewing_pubkey()),
            (
                self.member.get_recipient_request_view_tag(tag)?,
                self.member.viewing_pubkey(),
            ),
        ];
        let deadline = u64::try_from(net.now()? + 600)?;
        let inputs = ring_transaction(
            net.tree_id,
            self.member,
            vec![account.clone(), position_in.clone()],
            &mut outputs,
            &tags,
            &house,
            deadline,
            None,
        )?;
        let authority_key = sdk::authority_nullifier_key();
        let spp = net.prove_ring(
            &inputs,
            &ProofKeys(&[&self.member.nullifier_key, &authority_key]),
            Rail::Anonymous(self.member),
        )?;
        let [position, after]: [SppProofOutputUtxo; 2] = outputs.try_into().map_err(|_| anyhow!("two outputs"))?;
        let witness = sdk::margin_witness(
            &sdk::MarginFacts {
                usdc_mint: address(&self.usdc),
                position: held,
                margin_before: opened.margin,
                margin_after,
                deadline,
            },
            account,
            &position_in,
            &position,
            &after,
            opened.secret,
            inputs.private_tx_blinding()?,
            net.tree_id,
            &spp.private_tx_hash,
        )?;
        let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("margin proof: {e:?}"))?);
        let instruction = sdk::adjust_margin(
            house,
            &self.perps,
            net.tree,
            proof,
            &held,
            opened.margin,
            margin_after,
            position.blinding,
            spp,
        )?;
        Ok(SignedMargin {
            instruction,
            position,
            after,
        })
    }

    /// A keeper liquidates the position `held`, whose note is `note` and holds `margin`. The
    /// keeper's half of the penalty goes to `keeper_tokens`.
    fn liquidate(
        &self,
        note: &SppProofOutputUtxo,
        held: &sdk::Held,
        margin: u64,
        keeper_tokens: Pubkey,
    ) -> Result<KeeperMade> {
        Keeper {
            net: self.net,
            payer: self.payer,
            viewer: self.viewer,
            usdc: self.usdc,
            asset: self.asset,
            perps: &self.perps,
        }
        .liquidate(note.blinding, held, margin, keeper_tokens)
    }

    /// A keeper closes the winning position in `note` against its maker's short pool. The
    /// settlement note holds `written_owed` of what the rule leaves the member, which is that
    /// amount unless a test says otherwise, and the till pays in what it holds above the margin.
    fn reduce(
        &self,
        note: &SppProofOutputUtxo,
        held: &sdk::Held,
        margin: u64,
        written_owed: impl Fn(u64) -> u64,
    ) -> Result<KeeperReduced> {
        let net = self.net;
        let house = self.payer.pubkey();
        let worked_out = collateral::reduction(
            held,
            margin,
            &self.account_data(&self.perps.terms)?,
            &self.account_data(&self.perps.maker)?,
            token_balance(net, &self.perps.pool)?,
            token_balance(net, &self.perps.insurance)?,
        )?;
        let position_in = sdk::authority_input(
            self.asset,
            margin,
            note.blinding,
            Some(held.data_hash()?),
            net.tree_id,
            leaf_of(net, note.hash(net.tree_id)?)?,
        )?;
        let owed = written_owed(u64::try_from(worked_out.flows.to_trader)?);
        let mut outputs = vec![
            sdk::authority_output(
                self.viewer.viewing_pubkey(),
                self.asset,
                owed,
                random_blinding(),
                Some(sdk::end_hash(&held.commitment)?),
            )?,
            compact(),
        ];
        // the margin is in the position's note: the till pays in the rest
        let crossing = owed - margin;
        let settlement = (crossing > 0).then_some(SettlementTransfer::Spl {
            mint: address(&self.usdc),
            is_deposit: true,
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
        let proof = sdk::end_witness(
            &sdk::KeeperFacts {
                usdc_mint: address(&self.usdc),
                position: *held,
                margin,
                deadline,
            },
            &position_in,
            &written,
            owed,
            inputs.private_tx_blinding()?,
            net.tree_id,
            &spp.private_tx_hash,
        )?
        .prove()
        .map_err(|e| anyhow!("keeper's proof: {e:?}"))?;
        let crossing_accounts = (crossing > 0).then_some(TransactInterfaceTransferAccounts::SplDeposit(
            TransactSplDepositAccounts {
                mint: self.usdc,
                spl_interface: pda::spl_interface(&self.usdc),
                token_authority: sdk::authority_pda(),
                user_token_account: self.perps.till,
                token_program: TOKEN_PROGRAM,
            },
        ));
        let instruction = sdk::reduce(
            house,
            &self.perps,
            net.tree,
            sdk::proof_of(&proof),
            held,
            margin,
            &sdk::Left {
                lots: 0,
                funding: worked_out.funding,
                amount: owed,
                blinding: written.blinding,
            },
            spp,
            crossing_accounts,
        )?;
        Ok(KeeperReduced {
            instruction,
            worked_out,
            written,
        })
    }

    /// The member claims the settlement note a keeper left for the position `opened` made, which
    /// sits in `place` of `list`, into `account`.
    fn claim(
        &self,
        account: &SppProofInputUtxo,
        list: &sdk::List,
        place: usize,
        opened: &Signed,
        settlement: &SppProofOutputUtxo,
        tag: u64,
    ) -> Result<(Instruction, SppProofOutputUtxo, sdk::List)> {
        let net = self.net;
        let house = self.payer.pubkey();
        let commitment = opened.held.commitment;
        let cleared = sdk::list_without(list, place, &commitment)?;
        let settlement_in = sdk::authority_input(
            self.asset,
            settlement.amount,
            settlement.blinding,
            Some(sdk::end_hash(&commitment)?),
            net.tree_id,
            leaf_of(net, settlement.hash(net.tree_id)?)?,
        )?;
        let mut outputs = vec![
            sdk::account_output(
                self.asset,
                account.utxo.amount + settlement.amount,
                self.member.shielded_address()?,
                sdk::list_hash(&cleared)?,
            )?,
            compact(),
        ];
        let deadline = u64::try_from(net.now()? + 600)?;
        let inputs = ring_transaction(
            net.tree_id,
            self.member,
            vec![account.clone(), settlement_in.clone()],
            &mut outputs,
            &[(
                self.member.get_recipient_request_view_tag(tag)?,
                self.member.viewing_pubkey(),
            )],
            &house,
            deadline,
            None,
        )?;
        let authority_key = sdk::authority_nullifier_key();
        let spp = net.prove_ring(
            &inputs,
            &ProofKeys(&[&self.member.nullifier_key, &authority_key]),
            Rail::Anonymous(self.member),
        )?;
        let witness = sdk::claim_witness(
            &address(&self.usdc),
            account,
            &settlement_in,
            &outputs[0],
            list,
            place,
            opened.secret,
            deadline,
            inputs.private_tx_blinding()?,
            net.tree_id,
            &spp.private_tx_hash,
        )?;
        let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("claim proof: {e:?}"))?);
        let instruction = sdk::claim(house, net.tree, proof, spp)?;
        Ok((instruction, outputs.swap_remove(0), cleared))
    }

    /// The member closes the whole of the position `opened` made, which sits in `place` of
    /// `list`, into `account`. `sent_limit` is the limit the instruction names, which is the one
    /// the transaction was made for unless a test says otherwise.
    #[allow(clippy::too_many_arguments)]
    fn close(
        &self,
        account: &SppProofInputUtxo,
        list: &sdk::List,
        place: usize,
        opened: &Signed,
        tag: u64,
        sent_limit: impl Fn(i64) -> i64,
    ) -> Result<SignedClose> {
        let net = self.net;
        let house = self.payer.pubkey();
        let held = opened.held;
        let size = i64::try_from(held.lots)?;
        let curve = collateral::market_of(&self.account_data(&self.perps.market)?)?.state;
        // closing a long is a sale by a member who holds the size, and the other way round
        let position = if held.sell { -size } else { size };
        let quote = sdk::quote(&curve, net.slot()?, !held.sell, held.lots, position)?;
        let limit = sdk::limit_for(&quote, !held.sell, ALLOWANCE);
        let settled = collateral::settle(
            &held,
            opened.margin,
            limit,
            &self.account_data(&self.perps.terms)?,
            token_balance(net, &self.perps.insurance)?,
        )?;
        let cleared = sdk::list_without(list, place, &held.commitment)?;
        // the account takes the margin back, less what leaves the notes, or plus what comes in
        let after_amount = u64::try_from(
            i128::from(account.utxo.amount) + i128::from(opened.margin) - i128::from(settled.out_of_the_notes),
        )?;
        let position_in = sdk::authority_input(
            self.asset,
            opened.margin,
            opened.position.blinding,
            Some(held.data_hash()?),
            net.tree_id,
            leaf_of(net, opened.position.hash(net.tree_id)?)?,
        )?;
        let mut outputs = vec![
            sdk::account_output(
                self.asset,
                after_amount,
                self.member.shielded_address()?,
                sdk::list_hash(&cleared)?,
            )?,
            compact(),
        ];
        let crossing = settled.out_of_the_notes.unsigned_abs();
        let settlement = (crossing > 0).then_some(SettlementTransfer::Spl {
            mint: address(&self.usdc),
            is_deposit: settled.out_of_the_notes < 0,
            amount: crossing,
            user_spl_token: address(&self.perps.till),
        });
        let deadline = u64::try_from(net.now()? + 600)?;
        let inputs = ring_transaction(
            net.tree_id,
            self.member,
            vec![account.clone(), position_in.clone()],
            &mut outputs,
            &[(
                self.member.get_recipient_request_view_tag(tag)?,
                self.member.viewing_pubkey(),
            )],
            &house,
            deadline,
            settlement,
        )?;
        // the member's key signs inside the proof, and the authority's note needs no secret
        let authority_key = sdk::authority_nullifier_key();
        let spp = net.prove_ring(
            &inputs,
            &ProofKeys(&[&self.member.nullifier_key, &authority_key]),
            Rail::Anonymous(self.member),
        )?;
        let witness = sdk::close_position_witness(
            &sdk::ClosePositionFacts {
                usdc_mint: address(&self.usdc),
                position: held,
                margin: opened.margin,
                deadline,
            },
            account,
            &position_in,
            &outputs[0],
            list,
            place,
            opened.secret,
            inputs.private_tx_blinding()?,
            net.tree_id,
            &spp.private_tx_hash,
        )?;
        let proof = sdk::proof_of(&witness.prove().map_err(|e| anyhow!("close proof: {e:?}"))?);
        let crossing_accounts = if settled.out_of_the_notes > 0 {
            Some(TransactInterfaceTransferAccounts::SplWithdrawal(
                TransactSplWithdrawalAccounts {
                    mint: self.usdc,
                    spl_interface: pda::spl_interface(&self.usdc),
                    user_token_account: self.perps.till,
                    token_program: TOKEN_PROGRAM,
                },
            ))
        } else if settled.out_of_the_notes < 0 {
            Some(TransactInterfaceTransferAccounts::SplDeposit(
                TransactSplDepositAccounts {
                    mint: self.usdc,
                    spl_interface: pda::spl_interface(&self.usdc),
                    token_authority: sdk::authority_pda(),
                    user_token_account: self.perps.till,
                    token_program: TOKEN_PROGRAM,
                },
            ))
        } else {
            None
        };
        let instruction = sdk::close_position(
            house,
            &self.perps,
            net.tree,
            proof,
            &held,
            opened.margin,
            sent_limit(limit),
            quote.sequence,
            spp,
            crossing_accounts,
        )?;
        Ok(SignedClose {
            instruction,
            after: outputs.swap_remove(0),
            cleared,
            settled,
        })
    }
}

#[test]
fn positions_are_opened_from_the_account_note_and_closed_back_into_it() -> Result<()> {
    let perps_so = here("../../program/target/deploy/whether_perps_collateral.so");
    let ring_so = here("../target/deploy/whether_perps_ring.so");
    let net = Localnet::start(
        "perps-ring-position",
        4,
        &[(PERPS_PROGRAM, &perps_so), (sdk::program_id(), &ring_so)],
    )?;
    let payer = fixture::payer();
    let house = payer.pubkey();
    let venue_keys = shielded(&fixture::actor(1))?;
    let member_key = fixture::actor(2);
    let member = shielded(&member_key)?;
    let member_named = member_key.pubkey().to_bytes();
    let mut report = serde_json::Map::new();

    // 1. USDC. The perps program: the house is its platform and its one maker, with a pool, one
    //    market with terms and a taker fee, a curve, and the ring's authority as its ring.
    let usdc = create_usdc(&net, &payer)?;
    let house_usdc = mint_usdc(&net, &payer, &usdc, &house, 100_000 * USDC as u64)?;
    mint_usdc(&net, &payer, &usdc, &member_key.pubkey(), MEMBER_USDC)?;
    let published = Published {
        initial_per_lot: INITIAL_PER_LOT,
        maintenance_per_lot: INITIAL_PER_LOT / 2,
        penalty_per_lot: USDC,
        min_close_share: 200,
        min_left: 100,
        mark_max_move: 6 * PRICE_ONE,
        roll_per_day: 0,
        skew_scale: 100 * LOT_ONE,
        skew_cap: 0,
        reference_fair: FAIR,
        fee_per_lot: FEE_PER_LOT,
        issue_day: 20_000,
    };
    let settings = MakerSettings {
        convex_inventory: 10 * LOT_ONE,
        slot_cap: 8 * LOT_ONE,
        surge: 3 * RATIO_ONE,
        max_inventory: 20 * LOT_ONE,
    };
    // no release and no staleness, so a quote holds from one slot to the next
    let entry = Entry {
        fair: FAIR,
        half_spread: CURVE_ONE / 4,
        slope: CURVE_ONE / 20,
        release_slot: 0,
        release_window_slots: 0,
        stale_after_slots: 0,
    };
    net.send(
        &[
            collateral::initialize(&PERPS_PROGRAM, &house, &house, &usdc, &TOKEN_PROGRAM, 1_000 * USDC, 200),
            collateral::list_market(
                &PERPS_PROGRAM,
                &house,
                MARKET,
                USDC,
                None,
                (1_000 * LOT_ONE, 500 * LOT_ONE),
            ),
            collateral::publish_terms(&PERPS_PROGRAM, &house, MARKET, &published, &[]),
        ],
        &payer,
        &[&payer],
    )?;
    net.send(
        &[
            collateral::admit_maker(&PERPS_PROGRAM, &house, &house, true, &usdc, &TOKEN_PROGRAM),
            collateral::fund_pool(
                &PERPS_PROGRAM,
                &house,
                &house,
                &house_usdc,
                &TOKEN_PROGRAM,
                10_000 * USDC,
            ),
            collateral::open_market(&PERPS_PROGRAM, &house, MARKET, &settings),
            collateral::publish_update(&PERPS_PROGRAM, &house, 1, &[(MARKET, entry)])?,
            collateral::set_ring(&PERPS_PROGRAM, &house, Some(&sdk::authority_pda())),
        ],
        &payer,
        &[&payer],
    )?;
    // The ring: its config, its ring in the pool, and the authority's till.
    net.send(&[sdk::initialize(house, PERPS_PROGRAM, usdc)], &payer, &[&payer])?;
    net.send(
        &[
            CreateSplInterface {
                authority: address(&house),
                mint: address(&usdc),
                token_program: address(&TOKEN_PROGRAM),
            }
            .instruction(),
            create_ata(&house, &sdk::authority_pda(), &usdc, &TOKEN_PROGRAM),
        ],
        &payer,
        &[&payer],
    )?;
    let till = ata(&sdk::authority_pda(), &usdc, &TOKEN_PROGRAM);
    let asset = Mint::new(address(&usdc), asset_id(&net, &usdc)?);
    let venue = Venue {
        net: &net,
        payer: &payer,
        member: &member,
        viewer: &venue_keys,
        usdc,
        asset,
        perps: collateral::accounts(&PERPS_PROGRAM, &house, MARKET, till, TOKEN_PROGRAM),
    };
    let (fund, treasury, pool) = (venue.perps.insurance, venue.perps.treasury, venue.perps.pool);

    // 2. The member's account.
    let account = open_account(
        &net,
        &payer,
        &member_key,
        &member,
        asset,
        ata(&member_key.pubkey(), &usdc, &TOKEN_PROGRAM),
        MEMBER_USDC,
    )?;
    let empty = sdk::empty_list();

    // 3. Long three lots, at a limit a hundredth past the quote.
    let lots = 3 * LOT_ONE as u64;
    // refused: the same trade sent with a limit a millionth past the one the member signed. The
    // curve fills inside it, and the proof is for another limit.
    let other_limit = venue.sign(&account, &empty, 0, false, lots, 1, |fee| fee, |limit| limit + 1)?;
    expect_refused(
        net.send(&[other_limit.instruction], &payer, &[&payer]),
        RingError::ProofVerificationFailed,
        "a trade sent with another limit",
    )?;
    // refused: a transaction that pays the till one unit more than the fee. The perps program
    // takes the fee and the unit is left in the till.
    let over = venue.sign(&account, &empty, 0, false, lots, 1, |fee| fee + 1, |limit| limit)?;
    expect_refused(
        net.send(&[over.instruction], &payer, &[&payer]),
        RingError::TillNotSettled,
        "a trade that pays the till more than the fee",
    )?;
    // refused: one that pays it one unit less. The perps program cannot take the fee.
    let under = venue.sign(&account, &empty, 0, false, lots, 1, |fee| fee - 1, |limit| limit)?;
    ensure!(
        net.send(&[under.instruction], &payer, &[&payer]).is_err(),
        "a trade that pays the till less than the fee landed"
    );

    let before = (
        token_balance(&net, &fund)?,
        token_balance(&net, &treasury)?,
        token_balance(&net, &pool)?,
    );
    let mut trade = venue.sign(&account, &empty, 0, false, lots, 1, |fee| fee, |limit| limit)?;
    ensure!(
        (trade.margin, trade.fee) == (24_000_000, 300_000),
        "three lots post 24 USDC and pay 0.3: {} and {}",
        trade.margin,
        trade.fee
    );
    // The instruction states the position's note whole, so that anyone can open it (section 17).
    // refused: the same trade stating another commitment or another blinding than the note's.
    // The proof is of the note, and a keeper who read this could not open it.
    for (what, misstated) in [
        (
            "a trade that states another commitment",
            restated_open(&trade.instruction, |data| {
                data.note.commitment = another(&data.note.commitment)
            })?,
        ),
        (
            "a trade that states another blinding",
            restated_open(&trade.instruction, |data| {
                data.note.blinding = another(&data.note.blinding)
            })?,
        ),
        (
            "a trade that states the account note's blinding",
            restated_open(&trade.instruction, |data| data.note.blinding = trade.after.blinding)?,
        ),
    ] {
        expect_refused(
            net.send(&[misstated], &payer, &[&payer]),
            RingError::ProofVerificationFailed,
            what,
        )?;
    }
    // refused: one that states another margin or another funding index than the market's terms
    // give the position
    for (what, misstated) in [
        (
            "a trade that states another margin",
            restated_open(&trade.instruction, |data| data.margin += 1)?,
        ),
        (
            "a trade that states another funding index",
            restated_open(&trade.instruction, |data| data.funding_entry += 1)?,
        ),
    ] {
        expect_refused(
            net.send(&[misstated], &payer, &[&payer]),
            RingError::NoteMisstated,
            what,
        )?;
    }
    let signature = net.send(std::slice::from_ref(&trade.instruction), &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the trade indexed: {e:?}"))?;
    report.insert("open_position".into(), cost(&net, &signature)?);
    // What the instruction stated is the note the pool holds: its hash follows from the
    // instruction's own words and the pool's tree, with no key.
    let stated: OpenPositionIxData =
        wincode::deserialize(&trade.instruction.data[1..]).map_err(|e| anyhow!("the trade's data: {e:?}"))?;
    let read_back = sdk::authority_input(
        asset,
        stated.margin,
        stated.note.blinding,
        Some(
            sdk::Held {
                maker: trade.held.maker,
                market: MARKET.0,
                days: MARKET.1,
                sell: stated.sell,
                lots: stated.lots,
                entry: stated.limit,
                funding_entry: stated.funding_entry,
                commitment: stated.note.commitment,
            }
            .data_hash()?,
        ),
        net.tree_id,
        0,
    )?;
    ensure!(
        read_back.utxo_hash == trade.position.hash(net.tree_id)?,
        "the trade's own words do not open the position's note"
    );
    ensure!(!net.names(&signature, &member_named)?, "the trade names the member");

    // The fee left the pool for the insurance fund and the treasury, and the till is empty
    // again. The maker's pool did not move: the margin is the ring's to hold.
    let after = (
        token_balance(&net, &fund)?,
        token_balance(&net, &treasury)?,
        token_balance(&net, &pool)?,
    );
    ensure!(
        after.0 + after.1 == before.0 + before.1 + trade.fee && after.0 > before.0 && after.1 > before.1,
        "the fee is shared between the fund and the treasury: {before:?} then {after:?}"
    );
    ensure!(after.2 == before.2, "the maker's pool moved");
    ensure!(token_balance(&net, &till)? == 0, "the till is not empty");
    // The member is in the maker's inventory and among its traders, at the limit they entered at.
    let curve = collateral::market_of(&venue.account_data(&venue.perps.market)?)?;
    ensure!(
        (curve.state.inventory, curve.net_lots) == (-3 * LOT_ONE, 3 * LOT_ONE)
            && curve.basis == 3 * i128::from(LOT_ONE) * i128::from(trade.limit),
        "the maker's market counts the member: {} {} {}",
        curve.state.inventory,
        curve.net_lots,
        curve.basis
    );
    let maker = collateral::maker_of(&venue.account_data(&venue.perps.maker)?)?;
    ensure!(
        maker.required_total == 24 * USDC,
        "the maker's pool must hold the initial margin of its inventory: {}",
        maker.required_total
    );
    // The pool holds the position, with the margin, and the account note with the position on
    // its list.
    ensure!(
        trade.position.amount == trade.margin && leaf_of(&net, trade.position.hash(net.tree_id)?)? > 0,
        "the pool does not hold the position"
    );
    let account = account_of(&net, &member, asset, &trade.after, sdk::list_hash(&trade.listed)?)?;
    ensure!(
        account.utxo.amount == MEMBER_USDC - trade.margin - trade.fee,
        "the account paid the margin and the fee: {}",
        account.utxo.amount
    );

    // 4. A second position, short one lot, from the account note the first one left: the list
    //    takes it in its next place.
    let again = venue.sign(
        &account,
        &trade.listed,
        1,
        true,
        LOT_ONE as u64,
        2,
        |fee| fee,
        |limit| limit,
    )?;
    let signature = net.send(std::slice::from_ref(&again.instruction), &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the second trade indexed: {e:?}"))?;
    report.insert("open_second_position".into(), cost(&net, &signature)?);
    ensure!(
        again.listed[0] == trade.listed[0] && again.listed[1] != [0u8; 32] && again.listed[2] == [0u8; 32],
        "the list holds both positions"
    );
    let mut account = account_of(&net, &member, asset, &again.after, sdk::list_hash(&again.listed)?)?;
    ensure!(
        account.utxo.amount == MEMBER_USDC - trade.margin - trade.fee - again.margin - again.fee,
        "the account paid for both: {}",
        account.utxo.amount
    );
    let curve = collateral::market_of(&venue.account_data(&venue.perps.market)?)?;
    ensure!(
        (curve.state.inventory, curve.net_lots) == (-2 * LOT_ONE, 2 * LOT_ONE)
            && curve.basis
                == 3 * i128::from(LOT_ONE) * i128::from(trade.limit) - i128::from(LOT_ONE) * i128::from(again.limit),
        "the maker's market counts both"
    );
    ensure!(token_balance(&net, &till)? == 0, "the till is not empty");

    // The member adds 5 USDC of margin to the long, and takes 3 of it out again.
    let list = sdk::list_hash(&again.listed)?;
    for (margin_after, name) in [(29_000_000u64, "add_margin"), (26_000_000, "remove_margin")] {
        let change = venue.adjust(&account, &again.listed, &trade, margin_after, 5)?;
        // refused: the change stating another commitment, or the blinding of the note it spends
        // in place of the one it writes
        let spent = trade.position.blinding;
        for (what, misstated) in [
            (
                "a change of margin that states another commitment",
                restated_margin(&change.instruction, |data| {
                    data.note.commitment = another(&data.note.commitment)
                })?,
            ),
            (
                "a change of margin that states the blinding of the note it spends",
                restated_margin(&change.instruction, |data| data.note.blinding = spent)?,
            ),
        ] {
            expect_refused(
                net.send(&[misstated], &payer, &[&payer]),
                RingError::ProofVerificationFailed,
                what,
            )?;
        }
        let signature = net.send(&[change.instruction], &payer, &[&payer])?;
        net.client
            .confirm_private_transaction_sync(signature)
            .map_err(|e| anyhow!("confirm the change of margin indexed: {e:?}"))?;
        report.insert(name.into(), cost(&net, &signature)?);
        ensure!(
            !net.names(&signature, &member_named)?,
            "a change of margin names the member"
        );
        let held_before = account.utxo.amount;
        account = account_of(&net, &member, asset, &change.after, list)?;
        ensure!(
            account.utxo.amount + margin_after == held_before + trade.margin,
            "what the position gained the account lost"
        );
        ensure!(
            leaf_of(&net, change.position.hash(net.tree_id)?)? > 0 && change.position.amount == margin_after,
            "the pool holds the position with its new margin"
        );
        trade.position = change.position;
        trade.margin = margin_after;
    }
    // refused: margin taken out to one unit below the initial margin of three lots
    let below = venue.adjust(&account, &again.listed, &trade, 23_999_999, 5)?;
    expect_refused(
        net.send(&[below.instruction], &payer, &[&payer]),
        RingError::MarginTooLow,
        "margin taken out below the initial margin",
    )?;
    ensure!(token_balance(&net, &till)? == 0, "the till is not empty");

    // 5. The maker's price rises by four, and the member closes the long at a profit.
    let raised = Entry {
        fair: FAIR + 4 * PRICE_ONE,
        ..entry
    };
    net.send(
        &[collateral::publish_update(
            &PERPS_PROGRAM,
            &house,
            2,
            &[(MARKET, raised)],
        )?],
        &payer,
        &[&payer],
    )?;
    // refused: the close sent with a limit a hundredth below the one its transaction was made
    // for. The rules pay less at that limit than the transaction takes in.
    let other_limit = venue.close(&account, &again.listed, 0, &trade, 3, |limit| limit - 10_000)?;
    ensure!(
        net.send(&[other_limit.instruction], &payer, &[&payer]).is_err(),
        "a close sent with another limit landed"
    );
    let before = (
        token_balance(&net, &fund)?,
        token_balance(&net, &treasury)?,
        token_balance(&net, &pool)?,
    );
    let close = venue.close(&account, &again.listed, 0, &trade, 3, |limit| limit)?;
    let paid = close.settled.flows;
    ensure!(
        paid.to_pool < 0 && paid.to_trader > i64::try_from(trade.margin)? && close.settled.out_of_the_notes < 0,
        "the long closes at a profit, which the notes are owed: {:?}",
        close.settled
    );
    let signature = net.send(&[close.instruction], &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the close indexed: {e:?}"))?;
    report.insert("close_at_a_profit".into(), cost(&net, &signature)?);
    ensure!(!net.names(&signature, &member_named)?, "the close names the member");
    let after = (
        token_balance(&net, &fund)?,
        token_balance(&net, &treasury)?,
        token_balance(&net, &pool)?,
    );
    // The maker's pool paid the profit, the fee went to the fund and the treasury, and the till
    // is empty again.
    ensure!(
        i128::from(after.2) == i128::from(before.2) + i128::from(paid.to_pool),
        "the maker's pool paid the profit: {} then {}",
        before.2,
        after.2
    );
    ensure!(
        after.0 + after.1 == before.0 + before.1 + close.settled.fee,
        "the fee went to the fund and the treasury"
    );
    ensure!(token_balance(&net, &till)? == 0, "the till is not empty");
    // The account took the margin back with the profit, less the fee, and let go of the position.
    let held_before = account.utxo.amount;
    let account = account_of(&net, &member, asset, &close.after, sdk::list_hash(&close.cleared)?)?;
    ensure!(
        i128::from(account.utxo.amount)
            == i128::from(held_before) + i128::from(paid.to_trader) - i128::from(close.settled.fee),
        "the account holds what the rules paid: {}",
        account.utxo.amount
    );
    ensure!(
        close.cleared[0] == [0u8; 32] && close.cleared[1] == again.listed[1],
        "the list let go of the long and kept the short"
    );
    let curve = collateral::market_of(&venue.account_data(&venue.perps.market)?)?;
    ensure!(
        (curve.state.inventory, curve.net_lots) == (LOT_ONE, -LOT_ONE)
            && curve.basis == -i128::from(LOT_ONE) * i128::from(again.limit),
        "the maker's market counts the short alone"
    );

    // 6. The member closes the short, which the rise has put at a loss.
    let before = (
        token_balance(&net, &fund)?,
        token_balance(&net, &treasury)?,
        token_balance(&net, &pool)?,
    );
    let close = venue.close(&account, &close.cleared, 1, &again, 4, |limit| limit)?;
    let paid = close.settled.flows;
    ensure!(
        paid.to_pool > 0 && paid.to_trader < i64::try_from(again.margin)? && close.settled.out_of_the_notes > 0,
        "the short closes at a loss, which the notes owe: {:?}",
        close.settled
    );
    let signature = net.send(&[close.instruction], &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the second close indexed: {e:?}"))?;
    report.insert("close_at_a_loss".into(), cost(&net, &signature)?);
    let after = (
        token_balance(&net, &fund)?,
        token_balance(&net, &treasury)?,
        token_balance(&net, &pool)?,
    );
    ensure!(
        i128::from(after.2) == i128::from(before.2) + i128::from(paid.to_pool),
        "the maker's pool took the loss"
    );
    ensure!(
        after.0 + after.1 == before.0 + before.1 + close.settled.fee,
        "the fee went to the fund and the treasury"
    );
    ensure!(token_balance(&net, &till)? == 0, "the till is not empty");
    let held_before = account.utxo.amount;
    let account = account_of(&net, &member, asset, &close.after, sdk::list_hash(&close.cleared)?)?;
    ensure!(
        i128::from(account.utxo.amount)
            == i128::from(held_before) + i128::from(paid.to_trader) - i128::from(close.settled.fee),
        "the account holds what the rules left: {}",
        account.utxo.amount
    );
    ensure!(close.cleared == sdk::empty_list(), "the list is empty again");
    let curve = collateral::market_of(&venue.account_data(&venue.perps.market)?)?;
    ensure!(
        (curve.state.inventory, curve.net_lots, curve.basis) == (0, 0, 0),
        "the maker's market is flat"
    );
    let maker = collateral::maker_of(&venue.account_data(&venue.perps.maker)?)?;
    ensure!(maker.required_total == 0, "the maker's pool owes nothing");

    // 7. The mark is brought to the maker's price, the member goes long three lots, and the
    //    mark falls by five at a time. A keeper liquidates at each step.
    let mut update = 2u64;
    let mut reprice = |fair: i64| -> Result<()> {
        update += 1;
        net.send(
            &[
                collateral::publish_update(&PERPS_PROGRAM, &house, update, &[(MARKET, Entry { fair, ..entry })])?,
                collateral::publish_terms(
                    &PERPS_PROGRAM,
                    &house,
                    MARKET,
                    &Published {
                        reference_fair: fair,
                        ..published
                    },
                    &[house],
                ),
            ],
            &payer,
            &[&payer],
        )?;
        Ok(())
    };
    let mut mark = FAIR + 4 * PRICE_ONE;
    reprice(mark)?;
    let keeper_tokens = house_usdc;
    let opened = venue.sign(&account, &close.cleared, 0, false, lots, 6, |fee| fee, |limit| limit)?;
    let signature = net.send(std::slice::from_ref(&opened.instruction), &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the third trade indexed: {e:?}"))?;
    let mut account = account_of(&net, &member, asset, &opened.after, sdk::list_hash(&opened.listed)?)?;

    // refused: a liquidation while the position is at its initial margin
    ensure!(
        venue
            .liquidate(&opened.position, &opened.held, opened.margin, keeper_tokens)
            .is_err(),
        "the rules liquidate a healthy position"
    );

    let (mut note, mut held, mut margin) = (opened.position.clone(), opened.held, opened.margin);
    let mut steps = 0;
    let settlement = loop {
        ensure!(steps < 6, "the position is still open after six falls of the mark");
        steps += 1;
        mark -= 5 * PRICE_ONE;
        reprice(mark)?;
        let before = (
            token_balance(&net, &fund)?,
            token_balance(&net, &pool)?,
            token_balance(&net, &keeper_tokens)?,
        );
        let made = venue.liquidate(&note, &held, margin, keeper_tokens)?;
        let flows = made.worked_out.flows;
        // The keeper states the note it writes, whole, so the member can read it from the chain.
        // refused: a liquidation that states another size, funding index or amount than the
        // rules leave, and one that states another commitment or blinding than the note's.
        for (what, misstated) in [
            (
                "a liquidation that states another size left",
                restated_keeper(&made.instruction, |data| data.lots_left += 1)?,
            ),
            (
                "a liquidation that states another funding index",
                restated_keeper(&made.instruction, |data| data.funding_now += 1)?,
            ),
            (
                "a liquidation that states another amount",
                restated_keeper(&made.instruction, |data| data.amount += 1)?,
            ),
        ] {
            expect_refused(
                net.send(&[misstated], &payer, &[&payer]),
                RingError::NoteMisstated,
                what,
            )?;
        }
        for (what, misstated) in [
            (
                "a liquidation that states another commitment",
                restated_keeper(&made.instruction, |data| {
                    data.note.commitment = another(&data.note.commitment)
                })?,
            ),
            (
                "a liquidation that states another blinding",
                restated_keeper(&made.instruction, |data| {
                    data.note.blinding = another(&data.note.blinding)
                })?,
            ),
        ] {
            expect_refused(
                net.send(&[misstated], &payer, &[&payer]),
                RingError::ProofVerificationFailed,
                what,
            )?;
        }
        // What the keeper's instruction states is the note it writes. The member reads it from
        // the chain and needs no keeper's word: the terms left, the amount and the blinding give
        // the hash of the note the pool will hold.
        let keys: Vec<Pubkey> = made.instruction.accounts.iter().map(|meta| meta.pubkey).collect();
        let stated = sdk::read::written_by(&made.instruction.data, &keys)
            .ok_or_else(|| anyhow!("a liquidation states the note it writes"))?;
        let opening = stated.opening(held.maker, held.market, held.days);
        let from_the_chain = sdk::authority_input(
            asset,
            stated.amount,
            stated.blinding,
            Some(opening.data_hash()?),
            net.tree_id,
            0,
        )?;
        ensure!(
            from_the_chain.utxo_hash == made.written.hash(net.tree_id)?
                && stated.amount == made.written.amount
                && stated.commitment == held.commitment
                && (stated.terms, stated.maker) == (venue.perps.terms, venue.perps.maker),
            "the liquidation's own words do not open the note it writes"
        );
        // refused: the same spend sent straight to the pool, as anyone who read the position's
        // opening from the chain could make it. The pool moves a ring's note only when the
        // ring program signs for it, and no one else can.
        if steps == 1 {
            let through: LiquidateIxData = wincode::deserialize(&made.instruction.data[1..])
                .map_err(|e| anyhow!("the liquidation's data: {e:?}"))?;
            let mut data = vec![RING_TRANSACT];
            data.extend(
                through
                    .transact
                    .serialize()
                    .map_err(|e| anyhow!("the pool's transaction: {e:?}"))?,
            );
            let straight = Instruction {
                program_id: SHIELDED_POOL_PROGRAM_ID.into(),
                accounts: made.instruction.accounts[KEEPER_ACCOUNTS..].to_vec(),
                data,
            };
            ensure!(
                net.send(&[straight], &payer, &[&payer]).is_err(),
                "a position's note was spent at the pool without the ring program"
            );
        }
        let signature = net.send(&[made.instruction], &payer, &[&payer])?;
        net.client
            .confirm_private_transaction_sync(signature)
            .map_err(|e| anyhow!("confirm the liquidation indexed: {e:?}"))?;
        ensure!(!net.names(&signature, &member_named)?, "a liquidation names the member");
        // the loss went to the maker's pool, and the penalty to the keeper and the insurance fund
        let after = (
            token_balance(&net, &fund)?,
            token_balance(&net, &pool)?,
            token_balance(&net, &keeper_tokens)?,
        );
        ensure!(
            i128::from(after.0) == i128::from(before.0) + i128::from(flows.to_insurance - flows.from_insurance)
                && i128::from(after.1) == i128::from(before.1) + i128::from(flows.to_pool)
                && i128::from(after.2) == i128::from(before.2) + i128::from(flows.to_keeper),
            "the liquidation's money is where the rules put it: {before:?} then {after:?} for {flows:?}"
        );
        ensure!(token_balance(&net, &till)? == 0, "the till is not empty");
        ensure!(
            leaf_of(&net, made.written.hash(net.tree_id)?)? > 0,
            "the pool does not hold what the keeper wrote"
        );
        match made.worked_out.left {
            Some(left) => {
                if !report.contains_key("liquidate_part") {
                    report.insert("liquidate_part".into(), cost(&net, &signature)?);
                }
                ensure!(
                    flows.to_keeper > 0 && flows.to_trader == 0,
                    "a part liquidated pays its penalty and leaves the rest its margin"
                );
                held = sdk::Held {
                    lots: left.lots.unsigned_abs(),
                    funding_entry: left.funding_entry,
                    ..held
                };
                margin = u64::try_from(left.margin)?;
                note = made.written;
            }
            None => {
                report.insert("liquidate_whole".into(), cost(&net, &signature)?);
                ensure!(
                    made.written.amount == u64::try_from(flows.to_trader)?,
                    "the settlement note holds what the member is left"
                );
                break made.written;
            }
        }
    };
    ensure!(steps > 1, "the position was liquidated in part before it was closed");
    let curve = collateral::market_of(&venue.account_data(&venue.perps.market)?)?;
    ensure!(
        (curve.state.inventory, curve.net_lots, curve.basis) == (0, 0, 0),
        "the maker's market is flat after the liquidations"
    );

    // 8. The member claims what was left. Their account takes it and lets go of the position.
    let (claim, after, cleared) = venue.claim(&account, &opened.listed, 0, &opened, &settlement, 7)?;
    let signature = net.send(&[claim], &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the claim indexed: {e:?}"))?;
    report.insert("claim".into(), cost(&net, &signature)?);
    ensure!(!net.names(&signature, &member_named)?, "the claim names the member");
    let held_before = account.utxo.amount;
    account = account_of(&net, &member, asset, &after, sdk::list_hash(&cleared)?)?;
    ensure!(
        account.utxo.amount == held_before + settlement.amount && cleared == sdk::empty_list(),
        "the account took what the settlement note held and its list is empty"
    );

    // 9. A position of one lot, and the mark falls by twelve in two steps with no keeper in
    //    between: more than its margin of eight. It is liquidated whole and nothing is left.
    let lost = venue.sign(
        &account,
        &cleared,
        0,
        false,
        LOT_ONE as u64,
        8,
        |fee| fee,
        |limit| limit,
    )?;
    let signature = net.send(std::slice::from_ref(&lost.instruction), &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the fourth trade indexed: {e:?}"))?;
    account = account_of(&net, &member, asset, &lost.after, sdk::list_hash(&lost.listed)?)?;
    for _ in 0..2 {
        mark -= 6 * PRICE_ONE;
        reprice(mark)?;
    }
    let made = venue.liquidate(&lost.position, &lost.held, lost.margin, keeper_tokens)?;
    ensure!(
        made.worked_out.left.is_none() && made.worked_out.flows.to_trader == 0 && made.written.amount == 0,
        "the position is lost whole and nothing is left: {:?}",
        made.worked_out
    );
    let signature = net.send(&[made.instruction], &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the whole liquidation indexed: {e:?}"))?;
    ensure!(token_balance(&net, &till)? == 0, "the till is not empty");
    // the settlement note holds nothing, and the member claims it to clear their list
    let (claim, after, cleared) = venue.claim(&account, &lost.listed, 0, &lost, &made.written, 9)?;
    let signature = net.send(&[claim], &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the second claim indexed: {e:?}"))?;
    let held_before = account.utxo.amount;
    account = account_of(&net, &member, asset, &after, sdk::list_hash(&cleared)?)?;
    ensure!(
        account.utxo.amount == held_before && cleared == sdk::empty_list(),
        "the account holds what it held and its list is empty"
    );

    // 10. A winner closed against a short pool. The member goes long three lots, and the house
    //     takes out of its pool all but what it must hold.
    let money = || -> Result<(u64, u64)> { Ok((token_balance(&net, &pool)?, token_balance(&net, &fund)?)) };
    let keep_what_it_must = || -> Result<()> {
        let required = collateral::maker_of(&venue.account_data(&venue.perps.maker)?)?.required_total;
        let spare = i64::try_from(token_balance(&net, &pool)?)? - required;
        ensure!(spare > 0, "the pool holds more than it must");
        net.send(
            &[collateral::withdraw_pool(
                &PERPS_PROGRAM,
                &house,
                &house_usdc,
                &TOKEN_PROGRAM,
                spare,
            )],
            &payer,
            &[&payer],
        )?;
        Ok(())
    };
    let won = venue.sign(&account, &cleared, 0, false, lots, 10, |fee| fee, |limit| limit)?;
    let signature = net.send(std::slice::from_ref(&won.instruction), &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the fifth trade indexed: {e:?}"))?;
    account = account_of(&net, &member, asset, &won.after, sdk::list_hash(&won.listed)?)?;
    keep_what_it_must()?;
    // refused: the pool holds what it must, so no one is closed against it
    ensure!(
        venue.reduce(&won.position, &won.held, won.margin, |owed| owed).is_err(),
        "the rules close a winner against a pool that covers it"
    );
    // the mark rises by five: the pool is below its floor, and still holds what the member won
    mark += 5 * PRICE_ONE;
    reprice(mark)?;
    // refused: a settlement note for one unit more than the rule pays. The program works out
    // what is owed itself. Stated as it is written, the statement is not what the rule gives.
    // Stated as the rule gives it, the proof is for another amount.
    let more = venue.reduce(&won.position, &won.held, won.margin, |owed| owed + 1)?;
    expect_refused(
        net.send(std::slice::from_ref(&more.instruction), &payer, &[&payer]),
        RingError::NoteMisstated,
        "a settlement note for more than the rule pays",
    )?;
    expect_refused(
        net.send(
            &[restated_keeper(&more.instruction, |data| data.amount -= 1)?],
            &payer,
            &[&payer],
        ),
        RingError::ProofVerificationFailed,
        "a settlement note for more than the rule pays, stated as the rule's amount",
    )?;
    let before = money()?;
    let made = venue.reduce(&won.position, &won.held, won.margin, |owed| owed)?;
    // refused: the same, stating a size left open, or another commitment or blinding
    expect_refused(
        net.send(
            &[restated_keeper(&made.instruction, |data| data.lots_left = 1)?],
            &payer,
            &[&payer],
        ),
        RingError::NoteMisstated,
        "a winner closed whole that states a size left open",
    )?;
    for (what, misstated) in [
        (
            "a winner closed that states another commitment",
            restated_keeper(&made.instruction, |data| {
                data.note.commitment = another(&data.note.commitment)
            })?,
        ),
        (
            "a winner closed that states another blinding",
            restated_keeper(&made.instruction, |data| {
                data.note.blinding = another(&data.note.blinding)
            })?,
        ),
    ] {
        expect_refused(
            net.send(&[misstated], &payer, &[&payer]),
            RingError::ProofVerificationFailed,
            what,
        )?;
    }
    let flows = made.worked_out.flows;
    let profit = u64::try_from(made.worked_out.into_the_notes)?;
    ensure!(
        profit > 0 && flows.unpaid == 0 && flows.from_insurance == 0 && flows.to_pool == -i64::try_from(profit)?,
        "the pool pays the winner in full: {:?}",
        made.worked_out
    );
    let signature = net.send(&[made.instruction], &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the reduction indexed: {e:?}"))?;
    report.insert("reduce".into(), cost(&net, &signature)?);
    ensure!(!net.names(&signature, &member_named)?, "a reduction names the member");
    // the profit left the maker's pool for the ring's notes, through the till, and nothing else
    // moved: no fee and no penalty
    ensure!(
        money()? == (before.0 - profit, before.1),
        "the reduction's money is where the rule put it: {before:?} then {:?} for {flows:?}",
        money()?
    );
    ensure!(token_balance(&net, &till)? == 0, "the till is not empty");
    ensure!(
        made.written.amount == won.margin + profit && leaf_of(&net, made.written.hash(net.tree_id)?)? > 0,
        "the settlement note holds the member's margin and their profit"
    );
    let curve = collateral::market_of(&venue.account_data(&venue.perps.market)?)?;
    ensure!(
        (curve.state.inventory, curve.net_lots, curve.basis) == (0, 0, 0),
        "the maker's market is flat after the reduction"
    );
    // the member claims it, as after a liquidation
    let (claim, after, cleared) = venue.claim(&account, &won.listed, 0, &won, &made.written, 11)?;
    let signature = net.send(&[claim], &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the third claim indexed: {e:?}"))?;
    let held_before = account.utxo.amount;
    account = account_of(&net, &member, asset, &after, sdk::list_hash(&cleared)?)?;
    ensure!(
        account.utxo.amount == held_before + won.margin + profit && cleared == sdk::empty_list(),
        "the account took its margin and its profit and its list is empty"
    );

    // 11. The same against a pool that cannot pay. The pool is funded for the trade and then
    //     holds only what it must, and the mark rises by twelve in two steps.
    net.send(
        &[collateral::fund_pool(
            &PERPS_PROGRAM,
            &house,
            &house,
            &house_usdc,
            &TOKEN_PROGRAM,
            100 * USDC,
        )],
        &payer,
        &[&payer],
    )?;
    let short = venue.sign(&account, &cleared, 0, false, lots, 12, |fee| fee, |limit| limit)?;
    let signature = net.send(std::slice::from_ref(&short.instruction), &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the sixth trade indexed: {e:?}"))?;
    account = account_of(&net, &member, asset, &short.after, sdk::list_hash(&short.listed)?)?;
    keep_what_it_must()?;
    for _ in 0..2 {
        mark += 6 * PRICE_ONE;
        reprice(mark)?;
    }
    let before = money()?;
    ensure!(before.1 > 0, "the insurance fund holds its share of the fees");
    let made = venue.reduce(&short.position, &short.held, short.margin, |owed| owed)?;
    let flows = made.worked_out.flows;
    let paid = u64::try_from(made.worked_out.into_the_notes)?;
    // the pool and the fund pay all they hold, and that is less than the member won
    ensure!(
        flows.unpaid > 0
            && flows.to_pool == -i64::try_from(before.0)?
            && flows.from_insurance == i64::try_from(before.1)?
            && paid == before.0 + before.1,
        "the pool and the fund pay what they hold: {before:?} for {:?}",
        made.worked_out
    );
    let signature = net.send(&[made.instruction], &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the second reduction indexed: {e:?}"))?;
    report.insert("reduce_short".into(), cost(&net, &signature)?);
    ensure!(
        money()? == (0, 0) && token_balance(&net, &till)? == 0,
        "the pool and the fund are paid out and the till is empty"
    );
    ensure!(
        made.written.amount == short.margin + paid,
        "the settlement note holds the member's margin whole and what there was to pay"
    );
    let (claim, after, cleared) = venue.claim(&account, &short.listed, 0, &short, &made.written, 13)?;
    let signature = net.send(&[claim], &payer, &[&payer])?;
    net.client
        .confirm_private_transaction_sync(signature)
        .map_err(|e| anyhow!("confirm the fourth claim indexed: {e:?}"))?;
    let held_before = account.utxo.amount;
    let account = account_of(&net, &member, asset, &after, sdk::list_hash(&cleared)?)?;
    ensure!(
        account.utxo.amount == held_before + short.margin + paid && cleared == sdk::empty_list(),
        "the account took its margin and what was paid and its list is empty"
    );

    std::fs::create_dir_all(here("../build"))?;
    std::fs::write(here("../build/position.json"), serde_json::to_vec_pretty(&report)?)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
