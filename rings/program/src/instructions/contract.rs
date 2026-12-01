//! EnterContract (tag 16) and ClaimContract (tag 17): a shielded member enters any `program/kpi`
//! contract (binary over/under, 3-bucket range, or capped slope option) from their account note,
//! and claims settled payouts or refunds timed-out contracts back into their account note.

use pinocchio::{error::ProgramError, AccountView, ProgramResult};
use spr_interface::instruction::{instruction_data::transact::TransactIxData, tag::RING_TRANSACT};
use wincode::{SchemaRead, SchemaWrite};

use crate::{
    error::RingError,
    instructions::{
        kpi::{check_contract, enter_ring, pay_ring, read_maker, EnterAccounts, EnterRequest, PayAccounts},
        perps::held_by,
        ring::{invoke_spp, ring_field, Signs, TRANSACT_SPP_INDEX},
        shared::{asset_field, check_deadline, public_input, right_align, verify, Proof, Stated},
    },
    state::{read_config, read_kpi_config},
    verifying_keys, AUTHORITY_OWNER,
};

#[derive(Clone, Debug, PartialEq, Eq, SchemaRead, SchemaWrite)]
pub struct EnterContractIxData {
    pub proof: Proof,
    /// Contract side (0 or 1 for binary/slope; 0, 1 or 2 for 3-bucket range).
    pub side: u8,
    /// Number of contract units entered.
    pub units: u64,
    /// Taker cost paid into escrow in raw USDC (must match `program/kpi` EnterRing return data).
    pub cost: u64,
    /// Maker quote's max units, price (millionths of 1.00), last_slot and quote_id.
    pub quote_units: u64,
    pub price: i64,
    pub last_slot: u64,
    pub quote_id: u64,
    /// The contract note's commitment and blinding, stated in the clear.
    pub note: Stated,
    pub transact: TransactIxData,
}

/// Accounts (17 + SPP):
/// 0: ring config, 1: ring kpi_config, 2: kpi program, 3: payer (s, w), 4: kpi config,
/// 5: kpi ring pda, 6: contract (w), 7: escrow (w), 8: maker, 9: pool (w), 10: used (w),
/// 11: till (w), 12: treasury (w), 13: instructions sysvar, 14: token program, 15: system program,
/// 16: authority, 17..: SPP transact accounts.
pub fn enter(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    if accounts.len() < 17 {
        return Err(ProgramError::NotEnoughAccountKeys);
    }
    let (ours, spp_accounts) = accounts.split_at_mut(17);
    let [cfg, ring_kpi_cfg, kpi_program, payer, kpi_config, kpi_ring, contract, escrow, maker, pool, used, till, treasury, instructions_sysvar, token_program, system_program, authority] =
        ours
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let EnterContractIxData {
        proof,
        side,
        units,
        cost,
        quote_units,
        price,
        last_slot,
        quote_id,
        note,
        transact,
    } = wincode::deserialize_exact(data).map_err(|_| RingError::InvalidInstructionData)?;

    let config = read_config(cfg)?;
    let kpi_id = read_kpi_config(ring_kpi_cfg)?;
    if kpi_program.address() != &kpi_id {
        return Err(RingError::WrongAccount.into());
    }
    check_contract(&kpi_id, contract)?;
    let maker_key = read_maker(&kpi_id, maker)?;
    check_deadline(transact.expiry_unix_ts)?;
    if side >= 3 || units == 0 || cost == 0 {
        return Err(RingError::BadSize.into());
    }
    let units_i64 = i64::try_from(units).map_err(|_| RingError::BadSize)?;
    let quote_units_i64 = i64::try_from(quote_units).map_err(|_| RingError::BadSize)?;
    let cost_i64 = i64::try_from(cost).map_err(|_| RingError::RuleFailed)?;

    let terms = public_input(&[
        &asset_field(contract.address().as_array())?,
        &asset_field(&maker_key)?,
        &right_align(u128::from(side)),
        &right_align(u128::from(units)),
        &right_align(u128::from(cost)),
    ])?;
    let input = public_input(&[
        &transact.private_tx_hash,
        &ring_field()?,
        &config.usdc_asset,
        &AUTHORITY_OWNER,
        &terms,
        &right_align(u128::from(transact.expiry_unix_ts)),
        &note.field()?,
    ])?;
    verify(&proof, input, &verifying_keys::enter_contract::VERIFYINGKEY)?;

    let held = held_by(till)?;
    let transact_bytes = transact.serialize().map_err(|_| RingError::InvalidInstructionData)?;
    invoke_spp(
        spp_accounts,
        TRANSACT_SPP_INDEX,
        RING_TRANSACT,
        &transact_bytes,
        Signs::RingAndAuthority,
    )?;

    let entered = enter_ring(
        &EnterAccounts {
            program: kpi_program,
            payer,
            config: kpi_config,
            ring_pda: kpi_ring,
            contract,
            escrow,
            maker,
            pool,
            used,
            till,
            treasury,
            instructions_sysvar,
            token_program,
            system_program,
        },
        authority,
        &EnterRequest {
            units: units_i64,
            side,
            quote_units: quote_units_i64,
            price,
            last_slot,
            quote_id,
        },
    )?;
    if entered.taker != cost_i64 || entered.units != units_i64 || entered.price != price {
        return Err(RingError::UnexpectedFill.into());
    }
    if held_by(till)? != held {
        return Err(RingError::TillNotSettled.into());
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, SchemaRead, SchemaWrite)]
pub struct ClaimContractIxData {
    pub proof: Proof,
    pub side: u8,
    pub units: u64,
    pub cost: u64,
    /// False for settled ClaimRing, true for timed-out RefundRing.
    pub refund: bool,
    pub transact: TransactIxData,
}

/// Accounts (12 + SPP):
/// 0: ring config, 1: ring kpi_config, 2: kpi program, 3: kpi config, 4: kpi ring pda,
/// 5: contract (w), 6: escrow (w), 7: till (w), 8: maker, 9: pool (w), 10: token program,
/// 11: authority, 12..: SPP transact accounts.
pub fn claim(accounts: &mut [AccountView], data: &[u8]) -> ProgramResult {
    if accounts.len() < 12 {
        return Err(ProgramError::NotEnoughAccountKeys);
    }
    let (ours, spp_accounts) = accounts.split_at_mut(12);
    let [cfg, ring_kpi_cfg, kpi_program, kpi_config, kpi_ring, contract, escrow, till, maker, pool, token_program, authority] =
        ours
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let ClaimContractIxData {
        proof,
        side,
        units,
        cost,
        refund,
        transact,
    } = wincode::deserialize_exact(data).map_err(|_| RingError::InvalidInstructionData)?;

    let config = read_config(cfg)?;
    let kpi_id = read_kpi_config(ring_kpi_cfg)?;
    if kpi_program.address() != &kpi_id {
        return Err(RingError::WrongAccount.into());
    }
    check_contract(&kpi_id, contract)?;
    let maker_key = read_maker(&kpi_id, maker)?;
    check_deadline(transact.expiry_unix_ts)?;
    if side >= 3 || units == 0 || cost == 0 {
        return Err(RingError::BadSize.into());
    }
    let units_i64 = i64::try_from(units).map_err(|_| RingError::BadSize)?;
    let cost_i64 = i64::try_from(cost).map_err(|_| RingError::RuleFailed)?;

    let terms = public_input(&[
        &asset_field(contract.address().as_array())?,
        &asset_field(&maker_key)?,
        &right_align(u128::from(side)),
        &right_align(u128::from(units)),
        &right_align(u128::from(cost)),
    ])?;
    let input = public_input(&[
        &transact.private_tx_hash,
        &ring_field()?,
        &config.usdc_asset,
        &AUTHORITY_OWNER,
        &terms,
        &right_align(u128::from(transact.expiry_unix_ts)),
    ])?;
    verify(&proof, input, &verifying_keys::claim_contract::VERIFYINGKEY)?;

    let held = held_by(till)?;
    let _paid = pay_ring(
        &PayAccounts {
            program: kpi_program,
            config: kpi_config,
            ring_pda: kpi_ring,
            contract,
            escrow,
            till,
            maker,
            pool,
            token_program,
        },
        authority,
        side,
        units_i64,
        cost_i64,
        refund,
    )?;

    let transact_bytes = transact.serialize().map_err(|_| RingError::InvalidInstructionData)?;
    invoke_spp(
        spp_accounts,
        TRANSACT_SPP_INDEX,
        RING_TRANSACT,
        &transact_bytes,
        Signs::RingAndAuthority,
    )?;
    if held_by(till)? != held {
        return Err(RingError::TillNotSettled.into());
    }
    Ok(())
}
