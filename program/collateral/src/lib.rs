//! The weather perps program with collateral (`docs/collateral_and_makers_spec.md`, package 3).
//!
//! Four roles, as the specification has them:
//!
//! - the **platform** lists markets, publishes each market's terms (the margin per lot, the
//!   roll, a reference fair value), admits makers and holds the insurance fund;
//! - a **maker**, once admitted, funds a pool and publishes its own curve for the markets it
//!   opens. The house is the first maker and has no privilege over the others;
//! - a **trader** trades against one maker's curve and posts margin for the position;
//! - a **keeper** is anyone: it updates the mark, applies funding, liquidates a position below
//!   its maintenance margin, and closes winners against a maker whose pool has fallen short.
//!
//! Every rule is in `whether-program-core`, in whole numbers: the fill rule as before, and the
//! collateral rules in its `collateral` module. This crate is the accounts, the instructions
//! and the token transfers around them. It adds no arithmetic of its own, and every number the
//! specification calls proposed is passed in by the platform, never a constant here.
//!
//! Money is one token, the mint the platform names when it initializes the program. It sits in
//! three kinds of token account, each at an address only this program can sign for: a maker's
//! pool, a maker's margin vault (the sum of the margins of the positions against that maker),
//! and the insurance fund.
//!
//! It is a new program beside `whether-weather-perps`, which the ring still runs on. It is
//! built and tested on a local SVM only and is deployed nowhere.

pub mod attest;
pub mod error;
pub mod instruction;
pub mod limits;
pub mod processor;
pub mod state;
pub mod token;
pub mod vault;
pub mod verifying_keys;

pub use error::PerpsError;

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
