//! The weather perps ring: the perps program's markets, traded from inside Helius's shielded pool
//! (the Solana Privacy Program, SPP) by members the chain is never told about.
//!
//! The perps program with collateral (`program/collateral`) runs the approved rules
//! (`docs/collateral_and_makers_spec.md`): margin, the mark, funding, liquidation, fees and a
//! maker's pool. Its ring entry points run them for a position it does not hold itself: one
//! registered address signs, the program opens no account for the member, and what it did comes
//! back as return data. This program is that address. It is a custom ring of the pool: every note
//! it governs carries this program's id as its ring, and the pool moves such a note only when
//! this program signs as the ring's `ring_auth`. So this program's rules are the ring's rules,
//! and its notes sit among every other note of the pool.
//!
//! The authority is a program-derived address, `["authority"]`. It signs the perps program's
//! ring entry points and holds the till, a token account that is empty between instructions and
//! that everything crossing between the ring's notes and the perps program passes through
//! (section 16 of the specification). It owns two kinds of note in the ring (its nullifier secret
//! is zero, as in Helius's timelock escrow, so anyone who knows a note's opening can prove its
//! spend, and only this program's rules decide what a spend may do):
//! - **positions**: a position's margin in USDC, with data naming the maker, the market, the
//!   tenor, the side, the size, the entry price, the funding index it was last settled at, and
//!   a commitment to its member and its close key;
//! - **settlement notes**: what a keeper's ending of a position left its member, which only that
//!   member can claim.
//!
//! A member owns one note the ring's rules name: their **account note**. Its amount is their free
//! balance and its ring data is the hash of the list of positions they have open. It is the only
//! note of the ring with ring data, and only the ring's own proofs write one (section 14).
//!
//! - **Initialize** (the upgrade authority): the perps program this ring trades on and the USDC
//!   mint; and the ring, registered with the pool.
//! - **Shield** (anyone): a public deposit into the ring, its owner hidden. A deposit that names
//!   ring data is refused.
//! - **Open**, **Fund** and **Withdraw** (anyone sends them; the member's key signs inside the
//!   pool's proof): a member's account note, made once, added to and taken from. Withdraw pays
//!   a plain note or a token account outside the pool, which is how a member leaves.
//! - **OpenPosition** (the same): a position opened from the member's account note. The account
//!   note pays the margin and the taker fee, and its list takes the position
//!   (`instructions/position.rs`).
//! - **ClosePosition** (anyone sends it; only the member can prove it, and their key signs
//!   inside the pool's proof): the whole of a position closed back into the member's account
//!   note, which takes what the rules pay and drops the position from its list.
//! - **AdjustMargin** (the same): margin added to a position from the account note, or taken
//!   out of it down to the initial margin.
//! - **Liquidate** (any keeper): a position below its maintenance margin closed in part, or
//!   whole, at the mark. The member has no part in it and the keeper learns nothing of them.
//!   What a whole liquidation leaves the member goes into a settlement note.
//! - **Reduce** (any keeper): a winning position closed whole at the mark against a maker whose
//!   pool is below its floor. What the rule pays the member goes into a settlement note with
//!   their margin.
//! - **Claim** (only the member can prove it): a settlement note taken into the member's
//!   account note, and its position off their list.
//!
//! OpenPosition, AdjustMargin, Liquidate and Reduce each write a note of the authority's, and
//! each states that note whole in its data: its terms, its amount, the position's commitment and
//! the note's blinding (`docs/collateral_and_makers_spec.md`, section 17). The proof holds the
//! statement to the note. So anyone can open any position's note and any settlement note from
//! what the chain shows: any keeper can liquidate, and a member needs no keeper's word.
//!
//! Every instruction that moves a note checks a proof of the ring's own. The program forwards no
//! transaction of the pool's without one, because the pool writes into a ring's note whatever
//! ring data the transaction's maker gives.
//!
//! An opening's and a close's proof is made before the perps program fills, so a member trades at
//! the limit price they signed, for the whole size or not at all. When the maker's curve fills
//! better than the limit, the maker keeps the difference. Ben decided this on 10 November 2026,
//! on condition that a member is told so before they sign.
//!
//! A position is a note with data. No one can write one by hand: the pool's own circuits let a
//! note carry data only if a signer of the transaction owns it, the authority owns every
//! position, and the program signs as the authority only after one of its own proofs.
//!
//! The first ring, which ran a minimal rule of its own on plain notes against the first perps
//! program, is gone: its SetTerms, Transfer, Trade and Close were tags 1, 3, 4 and 5, which are
//! refused and never used again.

pub mod error;
pub mod instructions;
pub mod state;
pub mod verifying_keys;

use pinocchio::{address::address_eq, error::ProgramError, AccountView, Address, ProgramResult};

pub mod tag {
    pub const INITIALIZE: u8 = 0;
    pub const SHIELD: u8 = 2;
    pub const OPEN: u8 = 6;
    pub const FUND: u8 = 7;
    pub const WITHDRAW: u8 = 8;
    pub const OPEN_POSITION: u8 = 9;
    pub const CLOSE_POSITION: u8 = 10;
    pub const ADJUST_MARGIN: u8 = 11;
    pub const LIQUIDATE: u8 = 12;
    pub const CLAIM: u8 = 13;
    pub const REDUCE: u8 = 14;
    pub const SET_KPI: u8 = 15;
    pub const ENTER_CONTRACT: u8 = 16;
    pub const CLAIM_CONTRACT: u8 = 17;
}

pub const AUTHORITY_SEED: &[u8] = b"authority";
pub const CONFIG_SEED: &[u8] = b"config";
pub const KPI_CONFIG_SEED: &[u8] = b"kpi_config";
pub const MEMBER_SEED: &[u8] = b"member";

/// An account note's ring data domain ("WACC"), as the circuits' `position.AccountDomain`.
pub const ACCOUNT_DOMAIN: u64 = 0x5741_4343;
/// A member's tag domain ("WMEM"), as the circuits' `position.MemberDomain`.
pub const MEMBER_DOMAIN: u64 = 0x574d_454d;
/// How many positions one account holds at once, as the circuits' `position.ListLen`.
pub const LIST_LEN: usize = 16;
/// The data domain of a position under the collateral rules ("WPO2"), as the circuits'
/// `position.HeldDomain`.
pub const HELD_DOMAIN: u64 = 0x5750_4f32;
/// A settlement note's data domain ("WEND"), as the circuits' `position.EndDomain`.
pub const END_DOMAIN: u64 = 0x5745_4e44;
/// A `program/kpi` contract note's data domain ("WKPI"), as the circuits' `position.KpiDomain`.
pub const KPI_DOMAIN: u64 = 0x574b_5049;
/// A position's commitment domain ("WCMT"), as the circuits' `position.CommitDomain`: a
/// position's data carries `Poseidon(COMMIT_DOMAIN, the member's owner hash, the close key)`.
pub const COMMIT_DOMAIN: u64 = 0x5743_4d54;

/// A close key's domain ("WCLS"), as the circuits' `position.CloseDomain`: a position's
/// commitment carries `Poseidon(CLOSE_DOMAIN, secret)`, and only who knows the secret can close
/// it or claim what it left.
pub const CLOSE_DOMAIN: u64 = 0x5743_4c53;

/// Where this build runs: the program's address, and the authority's owner hash in the pool that
/// follows from it (`owner_hash(PublicKey::from_ed25519(authority), the nullifier key of secret
/// zero)`). The SDK's tests derive the hash again from the address.
///
/// The default is a localnet: the address is the base58 of sha256("whether-perps-ring localnet"),
/// which no one holds a key for. The `devnet` feature takes both from
/// `../deployments/devnet/deployment.rs`, which `whether-ring-setup ids` writes from the address
/// of a key Ben holds (`../README.md`).
#[cfg(not(feature = "devnet"))]
mod deployment {
    pinocchio::address::declare_id!("5K2SGa2Kz4PiT2MaThnawZv4guVCsLPSes8LsZ9jRwK6");

    pub const AUTHORITY_OWNER: [u8; 32] = [
        0x10, 0x96, 0x6d, 0x7c, 0x9b, 0xe4, 0x5b, 0xac, 0xb7, 0x8a, 0x28, 0x91, 0x48, 0xac, 0x05, 0x48, 0xc6, 0x36,
        0x0d, 0xad, 0x9a, 0xb5, 0x3c, 0x88, 0x92, 0x45, 0xb0, 0xf8, 0x7f, 0x0e, 0xdf, 0xfe,
    ];
}
#[cfg(feature = "devnet")]
mod deployment {
    include!("../../deployments/devnet/deployment.rs");
}
pub use deployment::{check_id, id, AUTHORITY_OWNER, ID};

// A devnet build verifies against keys from a setup Ben ran (`../deployments/devnet`), never
// against the public test keys.
#[cfg(all(feature = "devnet", feature = "insecure-test-setup"))]
compile_error!(
    "build for devnet with --no-default-features --features devnet: the insecure test keys are for a localnet only"
);

#[cfg(all(feature = "bpf-entrypoint", not(feature = "no-entrypoint")))]
mod entrypoint {
    pinocchio::entrypoint!(crate::process_instruction);
}

pub fn process_instruction(
    program_id: &Address,
    accounts: &mut [AccountView],
    instruction_data: &[u8],
) -> ProgramResult {
    if !address_eq(program_id, &crate::ID) {
        return Err(ProgramError::IncorrectProgramId);
    }
    let (tag, data) = instruction_data
        .split_first()
        .ok_or(ProgramError::InvalidInstructionData)?;
    match *tag {
        tag::INITIALIZE => instructions::initialize::process(accounts, data),
        tag::SHIELD => instructions::ring::shield(accounts, data),
        tag::OPEN => instructions::account::open(accounts, data),
        tag::FUND => instructions::account::fund(accounts, data),
        tag::WITHDRAW => instructions::account::withdraw(accounts, data),
        tag::OPEN_POSITION => instructions::position::open(accounts, data),
        tag::CLOSE_POSITION => instructions::position::close(accounts, data),
        tag::ADJUST_MARGIN => instructions::position::adjust_margin(accounts, data),
        tag::LIQUIDATE => instructions::keeper::liquidate(accounts, data),
        tag::CLAIM => instructions::account::claim(accounts, data),
        tag::REDUCE => instructions::keeper::reduce(accounts, data),
        tag::SET_KPI => instructions::kpi::set_kpi(accounts, data),
        tag::ENTER_CONTRACT => instructions::contract::enter(accounts, data),
        tag::CLAIM_CONTRACT => instructions::contract::claim(accounts, data),
        _ => Err(ProgramError::InvalidInstructionData),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_rings_instructions_are_refused_and_their_numbers_are_not_used_again() {
        // SetTerms, Transfer, Trade and Close: none is an instruction of this program now.
        for gone in [1u8, 3, 4, 5] {
            assert_eq!(
                process_instruction(&ID, &mut [], &[gone, 0, 0, 0]),
                Err(ProgramError::InvalidInstructionData),
                "tag {gone}"
            );
        }
        // An instruction the program does take gets as far as asking for its accounts.
        let taken = [
            tag::INITIALIZE,
            tag::OPEN,
            tag::FUND,
            tag::WITHDRAW,
            tag::OPEN_POSITION,
            tag::CLOSE_POSITION,
            tag::ADJUST_MARGIN,
            tag::LIQUIDATE,
            tag::CLAIM,
            tag::REDUCE,
            tag::SET_KPI,
            tag::ENTER_CONTRACT,
            tag::CLAIM_CONTRACT,
        ];
        for tag in taken {
            assert_eq!(
                process_instruction(&ID, &mut [], &[tag]),
                Err(ProgramError::NotEnoughAccountKeys),
                "tag {tag}"
            );
            assert!(![1u8, 3, 4, 5].contains(&tag));
        }
        // No data at all, a number never given out, and another program's id.
        assert_eq!(
            process_instruction(&ID, &mut [], &[]),
            Err(ProgramError::InvalidInstructionData)
        );
        assert_eq!(
            process_instruction(&ID, &mut [], &[18]),
            Err(ProgramError::InvalidInstructionData)
        );
        assert_eq!(
            process_instruction(&Address::new_from_array([9u8; 32]), &mut [], &[tag::OPEN]),
            Err(ProgramError::IncorrectProgramId)
        );
    }
}
