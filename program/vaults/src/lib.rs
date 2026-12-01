//! Strategy vaults on the perps program with collateral (`docs/zkpi_vaults.md`).
//!
//! A vault holds test USDC for its depositors and runs one published rule. It has no manager
//! and no key over its money: the platform fixes its rule, its markets and its cap when it
//! makes the vault, and after that every instruction that moves the vault's money is open to
//! anyone and does only what the rule gives. Its depositors hold shares.
//!
//! Money comes in and goes out once a settlement epoch. A depositor asks to come in or to
//! leave, and waits. `Settle` values the vault from its cash and its positions at each
//! market's index, never at the mark, and fixes one set of numbers for every request: the
//! shares burned through the gate, the deposits taken under the cap, and the value and the
//! shares they are dealt at. `Pay` then deals one holding from those numbers, and the next
//! settlement waits until every holding with a request has been dealt. The rules are
//! `whether_program_core::vault`.
//!
//! `Rebalance` trades the vault toward its rule's target on the perps program, with the
//! vault's authority signing through a call, at a limit of the index and a hundredth of it.
//! It then keeps the position's margin at 1x: what the position holds at the index is brought
//! up to what it is worth there, from the vault's free cash.
//!
//! `Collect` moves into the vault's cash anything the perps program paid into another token
//! account of the authority's, which whoever liquidates a position may name.
//!
//! Positions here are public. Every token is a test token worth nothing, and the program is
//! built and tested on a local SVM only.
//!
//! Its accounts, each a program-derived address:
//!
//! - Config, seeds ["config"]: the platform's key and the perps program vaults trade on.
//! - Vault, seeds ["vault", number (2)]: the rule, its markets and their targets, the cap, the
//!   period, the shares in issue, the last settlement, and what waits to come in and go out.
//! - Authority, seeds ["authority", vault (32)]: an address with no data that holds the
//!   vault's tokens and is its trader in the perps program, where it pays a position's rent.
//! - Cash, seeds ["cash", vault (32)]: the vault's token account of the mint.
//! - Waiting, seeds ["waiting", vault (32)]: a token account, deposits asked for and not yet
//!   dealt.
//! - Holding, seeds ["holding", vault (32), owner (32)]: one depositor's shares, the deposit
//!   they wait with and the shares they have asked back.

pub mod error;
pub mod instruction;
pub mod processor;
pub mod state;

pub use error::VaultError;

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
