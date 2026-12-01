//! What a keeper does to a member's position
//! (`docs/collateral_and_makers_spec.md`, sections 4.5, 4.7, 14 and 16).
//!
//! # Liquidate: a position below its maintenance margin, part of it or all
//!
//! Accounts: config, the perps program, its config, the market's terms (writable), the maker
//! (writable), the maker market (writable), the maker's pool (writable), the till (writable), the
//! insurance fund (writable), the treasury (writable), the token program, the authority, the
//! keeper's tokens (writable), then the ring transaction's accounts as the pool takes them, with
//! those of its one public amount when it has one.
//! Data: the proof, the position as its note says it (its side, its size, its entry, its funding
//! index and its margin), the note the transaction writes (the size left open, the funding index
//! it is settled to, its amount, the position's commitment and the note's blinding), then the
//! pool's transaction.
//!
//! Any keeper may send it, and the member has no part in it. A position is the authority's note,
//! so whoever can open it can prove its spend: the keeper reads its terms and its commitment,
//! which names no one. The program works out what the rules do to the position at the market's
//! mark, and refuses one that is not below its maintenance margin.
//!
//! - **Part of it closes.** The position goes in and comes out smaller, with the same
//!   commitment and entry, its funding settled, and what is left of its margin
//!   (`circuits/account`, `Liquidate`). The member still closes it with the same secret.
//! - **All of it closes.** The position goes in and a settlement note comes out, for the same
//!   commitment, holding what the member is left, which may be nothing (`End`). The member
//!   claims it into their account note later, and that takes the position off their list.
//!
//! The loss on the part closed and the penalty leave the pool for the till, and the perps
//! program takes them from there: the loss into the maker's pool, half the penalty to the
//! keeper's tokens and half to the insurance fund. The maker takes the part closed at the mark.
//! What the two programs worked out must agree, and the till must end as it began.
//!
//! The instruction states the note it writes whole (section 17). The keeper works out what the
//! rules leave before it sends, because it writes the note. The program runs the rules itself and
//! refuses a statement that is not what they give, and the proof holds the commitment and the
//! blinding to the note. So the member reads what a keeper left them from the chain.
//!
//! # Reduce: a winner closed against a maker whose pool has fallen short
//!
//! Accounts: as Liquidate, without the keeper's tokens. Data: as Liquidate.
//!
//! Any keeper may send it, while the maker's pool is below its floor (section 4.7). The position
//! closes whole at the mark and its maker takes the other side. The position goes in and a
//! settlement note comes out for the same commitment (`End`, the circuit of a whole
//! liquidation), holding the member's margin and what the rule pays them: their profit in full
//! while the pool and the insurance fund hold what the maker owes, and the same share as every
//! winner when they do not. The perps program pays that into the till, from the pool and then
//! from the insurance fund, and the pool's transaction takes it in. The keeper is paid nothing,
//! and no fee is charged. The member claims the settlement note as after a liquidation.

use pinocchio::{error::ProgramError, AccountView, ProgramResult};
use spr_interface::instruction::{instruction_data::transact::TransactIxData, tag::RING_TRANSACT};
use wincode::{SchemaRead, SchemaWrite};

use crate::{
    error::RingError,
    instructions::{
        perps::{
            held_by, liquidate_ring, liquidation, read_maker, read_terms, read_totals, reduce_ring, reduction, Listed,
            PerpsAccounts,
        },
        ring::{invoke_spp, ring_field, Signs, TRANSACT_SPP_INDEX},
        shared::{
            asset_field, check_deadline, checked_lots, market_field, price_field, public_input, right_align,
            side_field, verify, Proof, Stated,
        },
    },
    state::{read_config, Config},
    verifying_keys, AUTHORITY_OWNER,
};

/// What Liquidate and Reduce take: the proof, the position as its note says it, the note the
/// transaction writes, and the pool's transaction.
#[derive(Clone, Debug, PartialEq, Eq, SchemaRead, SchemaWrite)]
pub struct LiquidateIxData {
    pub proof: Proof,
    /// The position's own side: false for a long, true for a short.
    pub sell: bool,
    /// Thousandths of a lot.
    pub lots: u64,
    pub entry: i64,
    pub funding_entry: i64,
    /// The position's margin, raw USDC: its note's amount.
    pub margin: u64,
    /// The size the transaction leaves open, in thousandths of a lot. Nothing when the whole
    /// position ends, and the note written is then a settlement note.
    pub lots_left: u64,
    /// The market's funding index the position is settled to.
    pub funding_now: i64,
    /// The amount of the note written, raw USDC: the margin of what is left open, or what the
    /// member is owed when the whole position ends.
    pub amount: u64,
    /// The position's commitment and the blinding of the note written.
    pub note: Stated,
    pub transact: TransactIxData,
}

impl LiquidateIxData {
    /// The position as the rules take it: its size signed by its side.
    fn held(&self) -> Result<whether_program_core::collateral::Position, RingError> {
        let size = checked_lots(self.lots)?;
        Ok(whether_program_core::collateral::Position {
            lots: if self.sell { -size } else { size },
            entry: self.entry,
            margin: i64::try_from(self.margin).map_err(|_| RingError::RuleFailed)?,
            funding_entry: self.funding_entry,
        })
    }

    /// The public input a keeper's proof is checked against: the pool's transaction, the
    /// position as the instruction names it, and `written`, what the transaction writes.
    fn public(
        &self,
        config: &Config,
        maker_key: &[u8; 32],
        listed: &Listed,
        written: &[u8; 32],
    ) -> Result<[u8; 32], RingError> {
        // the position's terms are hashed on their own first, as the circuits do
        let named = public_input(&[
            &asset_field(maker_key)?,
            &market_field(listed.market, listed.days),
            &side_field(self.sell),
            &right_align(u128::from(self.lots)),
            &price_field(self.entry),
            &price_field(self.funding_entry),
        ])?;
        public_input(&[
            &self.transact.private_tx_hash,
            &ring_field()?,
            &config.usdc_asset,
            &AUTHORITY_OWNER,
            &named,
            &right_align(u128::from(self.margin)),
            written,
            &right_align(u128::from(self.transact.expiry_unix_ts)),
            &self.note.field()?,
        ])
    }

    /// Holds what the instruction states of the note it writes to what the rules give: `lots`
    /// left open (nothing for a whole ending), settled to the market's funding index, holding
    /// `amount`.
    fn check_stated(&self, lots: i64, funding: i64, amount: i64) -> Result<(), RingError> {
        as_the_rules_give((self.lots_left, self.funding_now, self.amount), lots, funding, amount)
    }
}

/// Holds `stated`, the size left open, the funding index and the amount an instruction states of
/// the note it writes, to what the rules give: `lots`, signed by the position's side, settled to
/// `funding`, holding `amount`.
fn as_the_rules_give(stated: (u64, i64, u64), lots: i64, funding: i64, amount: i64) -> Result<(), RingError> {
    let size = u64::try_from(lots.checked_abs().ok_or(RingError::RuleFailed)?).map_err(|_| RingError::RuleFailed)?;
    if stated.0 == size && stated.1 == funding && u64::try_from(amount) == Ok(stated.2) {
        Ok(())
    } else {
        Err(RingError::NoteMisstated)
    }
}

/// An amount of the rules as a field of a public input. A negative one is refused.
fn amount_field(amount: i64) -> Result<[u8; 32], RingError> {
    Ok(right_align(u128::from(
        u64::try_from(amount).map_err(|_| RingError::RuleFailed)?,
    )))
}

pub fn liquidate(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    if accounts.len() < 13 {
        return Err(ProgramError::NotEnoughAccountKeys);
    }
    let (ours, spp_accounts) = accounts.split_at_mut(13);
    let [cfg, perps_program, perps_config, terms, maker, market, pool, till, insurance, treasury, token_program, authority, keeper_tokens] =
        ours
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let ix: LiquidateIxData = wincode::deserialize_exact(data).map_err(|_| RingError::InvalidInstructionData)?;

    let config = read_config(cfg)?;
    if perps_program.address() != &config.perps {
        return Err(RingError::WrongAccount.into());
    }
    let listed = read_terms(&config.perps, terms)?;
    let maker_key = read_maker(&config.perps, maker)?;
    check_deadline(ix.transact.expiry_unix_ts)?;
    let held = ix.held()?;
    let worked_out = liquidation(&held, &listed, held_by(insurance)?)?;

    // what the transaction writes: the rest of the position, or what its member is left
    let (written, key) = match worked_out.left {
        Some(left) => {
            ix.check_stated(left.lots, left.funding_entry, left.margin)?;
            (
                public_input(&[
                    &amount_field(left.lots.checked_abs().ok_or(RingError::RuleFailed)?)?,
                    &price_field(left.funding_entry),
                    &amount_field(left.margin)?,
                ])?,
                &verifying_keys::liquidate::VERIFYINGKEY,
            )
        }
        None => {
            ix.check_stated(0, worked_out.funding, worked_out.flows.to_trader)?;
            (
                amount_field(worked_out.flows.to_trader)?,
                &verifying_keys::end::VERIFYINGKEY,
            )
        }
    };
    verify(&ix.proof, ix.public(&config, &maker_key, &listed, &written)?, key)?;

    let perps = PerpsAccounts {
        program: perps_program,
        config: perps_config,
        terms,
        maker,
        market,
        pool,
        till,
        insurance,
        treasury,
        token_program,
    };
    let in_the_till = held_by(till)?;
    let transact_bytes = ix.transact.serialize().map_err(|_| RingError::InvalidInstructionData)?;
    let done = if worked_out.out_of_the_notes > 0 {
        // the notes owe: they pay the till, and the perps program takes it from there
        invoke_spp(
            spp_accounts,
            TRANSACT_SPP_INDEX,
            RING_TRANSACT,
            &transact_bytes,
            Signs::RingAndAuthority,
        )?;
        liquidate_ring(&perps, authority, keeper_tokens, &held)?
    } else {
        let done = liquidate_ring(&perps, authority, keeper_tokens, &held)?;
        invoke_spp(
            spp_accounts,
            TRANSACT_SPP_INDEX,
            RING_TRANSACT,
            &transact_bytes,
            Signs::RingAndAuthority,
        )?;
        done
    };
    done.check(&worked_out)?;
    if held_by(till)? != in_the_till {
        return Err(RingError::TillNotSettled.into());
    }
    Ok(())
}

pub fn reduce(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    if accounts.len() < 12 {
        return Err(ProgramError::NotEnoughAccountKeys);
    }
    let (ours, spp_accounts) = accounts.split_at_mut(12);
    let [cfg, perps_program, perps_config, terms, maker, market, pool, till, insurance, treasury, token_program, authority] =
        ours
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let ix: LiquidateIxData = wincode::deserialize_exact(data).map_err(|_| RingError::InvalidInstructionData)?;

    let config = read_config(cfg)?;
    if perps_program.address() != &config.perps {
        return Err(RingError::WrongAccount.into());
    }
    let listed = read_terms(&config.perps, terms)?;
    let maker_key = read_maker(&config.perps, maker)?;
    let totals = read_totals(&config.perps, maker)?;
    check_deadline(ix.transact.expiry_unix_ts)?;
    let held = ix.held()?;
    let worked_out = reduction(&held, &listed, &totals, held_by(pool)?, held_by(insurance)?)?;

    // the settlement note holds the member's margin and what the rule pays them
    ix.check_stated(0, worked_out.funding, worked_out.flows.to_trader)?;
    let written = amount_field(worked_out.flows.to_trader)?;
    verify(
        &ix.proof,
        ix.public(&config, &maker_key, &listed, &written)?,
        &verifying_keys::end::VERIFYINGKEY,
    )?;

    let perps = PerpsAccounts {
        program: perps_program,
        config: perps_config,
        terms,
        maker,
        market,
        pool,
        till,
        insurance,
        treasury,
        token_program,
    };
    let in_the_till = held_by(till)?;
    // the notes are owed: the perps program pays the till, and the pool's transaction takes it in
    let done = reduce_ring(&perps, authority, &held)?;
    invoke_spp(
        spp_accounts,
        TRANSACT_SPP_INDEX,
        RING_TRANSACT,
        &ix.transact.serialize().map_err(|_| RingError::InvalidInstructionData)?,
        Signs::RingAndAuthority,
    )?;
    done.check(&held, &worked_out)?;
    if held_by(till)? != in_the_till {
        return Err(RingError::TillNotSettled.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keepers_statement_is_held_to_the_size_the_funding_index_and_the_amount_the_rules_give() {
        // a short of 857 thousandths left open, settled to an index of -40, with 11.142 USDC
        let stated = (857, -40, 11_142_000);
        assert_eq!(as_the_rules_give(stated, -857, -40, 11_142_000), Ok(()));
        assert_eq!(as_the_rules_give(stated, 857, -40, 11_142_000), Ok(()));
        for (lots, funding, amount) in [
            (-856, -40, 11_142_000),
            (-857, -39, 11_142_000),
            (-857, -40, 11_141_999),
            (0, -40, 11_142_000),
        ] {
            assert_eq!(
                as_the_rules_give(stated, lots, funding, amount),
                Err(RingError::NoteMisstated)
            );
        }
        // a whole ending leaves no size, and may leave nothing
        assert_eq!(as_the_rules_give((0, 7, 0), 0, 7, 0), Ok(()));
        assert_eq!(as_the_rules_give((1, 7, 0), 0, 7, 0), Err(RingError::NoteMisstated));
        // the rules never leave a negative amount, and one is not what any statement says
        assert_eq!(as_the_rules_give((0, 7, 0), 0, 7, -1), Err(RingError::NoteMisstated));
        assert_eq!(as_the_rules_give((0, 7, 0), i64::MIN, 7, 0), Err(RingError::RuleFailed));
    }
}
