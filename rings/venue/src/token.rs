//! The SPL token accounts the ring's services name: the till, the relayer's, a maker's.

use solana_instruction::{AccountMeta, Instruction};
use solana_pubkey::Pubkey;
use whether_perps_ring_sdk::collateral::SYSTEM_PROGRAM;
/// An associated token account's address, as a member's wallet works it out too.
pub use whether_perps_ring_sdk::{token_account, ATA_PROGRAM, TOKEN_PROGRAM};

/// Creates `owner`'s associated token account if it is not there yet.
pub fn create_token_account(payer: &Pubkey, owner: &Pubkey, mint: &Pubkey) -> Instruction {
    Instruction {
        program_id: ATA_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(token_account(owner, mint), false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
        ],
        data: vec![1],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_account_is_the_associated_one_and_is_made_only_if_missing() {
        let (owner, mint, payer) = (
            Pubkey::new_from_array([1u8; 32]),
            Pubkey::new_from_array([2u8; 32]),
            Pubkey::new_from_array([3u8; 32]),
        );
        let account = token_account(&owner, &mint);
        assert_ne!(account, token_account(&mint, &owner));
        assert!(!account.is_on_curve());
        let create = create_token_account(&payer, &owner, &mint);
        // the associated token program's "create idempotent"
        assert_eq!((create.program_id, create.data.as_slice()), (ATA_PROGRAM, &[1u8][..]));
        assert_eq!(create.accounts[0].pubkey, payer);
        assert!(create.accounts[0].is_signer && create.accounts[0].is_writable);
        assert_eq!(create.accounts[1].pubkey, account);
        assert!(create.accounts[1].is_writable && !create.accounts[1].is_signer);
        assert_eq!(create.accounts[2].pubkey, owner);
        assert_eq!(create.accounts[3].pubkey, mint);
    }
}
