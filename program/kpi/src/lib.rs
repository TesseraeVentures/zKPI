//! An index on chain and the contracts that settle on it (`docs/zkpi_program.md`, parts B
//! and C).
//!
//! Five roles:
//!
//! - the **platform** lists an index and a contract, names the attestors, admits a maker and
//!   may pause new entries. A pause stops nothing else;
//! - an **attestor** posts an epoch's observation. When enough attestors have posted the same
//!   value the average takes its step, and the index is the average held inside its collar.
//!   For a window of slots the attestors may replace the value;
//! - a **maker** funds a pool and names a quoting key;
//! - a maker's **quoting key** signs quotes. It moves no money by itself: a quote names one
//!   taker, and only that taker's own transaction can take it;
//! - **anyone** makes an observation final once its window has passed, counts a contract's
//!   epochs, pays a settled stake to whoever was right, and pays a stake back once a contract's
//!   time has run out unsettled.
//!
//! A contract is by levels, an over and under or a range, whose unit goes whole to the side
//! that was right, or a slope, which is what an option is made of: two levels and two sides,
//! and a unit split between them by where the value falls from the low level to the high.
//!
//! Every rule is in `whether_program_core::kpi`, in whole numbers. This crate is the accounts,
//! the signatures and the token transfers around them, and adds no arithmetic of its own.
//!
//! Money is one token, the mint named when the program is initialized. It sits in three kinds
//! of token account, each at an address only this program can sign for: a contract's escrow,
//! which holds exactly one payout for every open unit, a maker's pool, and the treasury of
//! fees.
//!
//! It is a new program beside the perps programs. It does not call them and they do not call
//! it. It is for a test on Solana devnet with test tokens that are worth nothing, is tested on
//! a local SVM only, and is deployed nowhere.

pub mod error;
pub mod instruction;
pub mod processor;
pub mod state;

pub use error::KpiError;

#[cfg(not(feature = "no-entrypoint"))]
mod entrypoint {
    use pinocchio::{AccountView, Address, ProgramResult};

    pinocchio::entrypoint!(process_instruction);

    pub fn process_instruction(
        program_id: &Address,
        accounts: &[AccountView],
        data: &[u8],
    ) -> ProgramResult {
        crate::processor::process(program_id, accounts, data)
    }
}
