//! The client side of `whether-perps-ring`: the ring in Helius's pool, the authority's identity
//! in it, the notes the program's rules name and the tags they are published under, the rules'
//! amounts as the program works them out, the quote a trade must match, the program's
//! instructions, the circuits' witnesses, built from the same ring transaction the pool's own
//! proof covers, and the perps program with collateral from a client's side.

pub mod audit;
pub mod notes;
pub use notes::*;
pub mod read;

/// The collateral rules as the ring program works them out before it calls the perps program
/// (`docs/collateral_and_makers_spec.md`, sections 4 and 16). A member's wallet uses the same
/// functions, so the amounts a member signs are the ones the program holds the transaction to.
pub mod rules {
    pub use whether_perps_ring::instructions::perps::{check_margin, listed_of, requirement, settle, Listed, Settled};
    pub use whether_program_core::collateral::{Position, Terms};
}

#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "client")]
pub use client::*;
#[cfg(feature = "client")]
pub mod collateral;

#[cfg(all(test, feature = "client"))]
mod tests {
    use solana_pubkey::Pubkey;
    use spr_interface::pda;
    use whether_perps_ring::AUTHORITY_OWNER;

    use super::*;

    #[test]
    fn a_deployment_file_carries_the_address_and_the_owner_hash_that_follows_from_it() {
        // The localnet's own address gives the constant the program carries.
        let source = deployment_source(&program_id()).unwrap();
        assert!(source.contains(&format!("declare_id!(\"{}\");", program_id())));
        let bytes: Vec<u8> = source
            .split("0x")
            .skip(1)
            .map(|hex| u8::from_str_radix(&hex[..2], 16).unwrap())
            .collect();
        assert_eq!(bytes, AUTHORITY_OWNER);
        // Another address gives another owner.
        let other = Pubkey::new_from_array([7u8; 32]);
        assert_ne!(authority_owner_of(&other).unwrap(), AUTHORITY_OWNER);
        assert!(deployment_source(&other).unwrap().contains(&other.to_string()));
    }

    #[test]
    fn the_ring_is_the_programs_id_as_the_pool_hashes_it() {
        assert_eq!(
            ring_field().unwrap(),
            spr_transaction::utxo::program_id_proof_input_hash(&Some(ring())).unwrap()
        );
        assert_eq!(ring_auth_pda(), pda::ring_auth(&program_id()).0);
    }

    #[test]
    fn the_programs_authority_owner_is_the_derived_one() {
        assert_eq!(
            authority_owner().unwrap(),
            AUTHORITY_OWNER,
            "{:02x?}",
            authority_owner().unwrap()
        );
    }

    #[test]
    fn a_margin_is_rounded_up_to_a_whole_raw_usdc_as_the_rules_round_it() {
        // 5 USDC a lot: three lots post 15 USDC
        assert_eq!(margin_of(5_000_000, 3_000).unwrap(), (15_000_000, 0));
        // a thousandth of a lot at 0.000001 USDC a lot still posts one raw USDC
        assert_eq!(margin_of(1, 1).unwrap(), (1, 999));
        assert_eq!(margin_of(1_999, 1_500).unwrap(), (2_999, 500));
        assert!(margin_of(u64::MAX, 10_000_000).is_err());
        for (per_lot, lots) in [(5_000_000, 3_000), (1, 1), (1_999, 1_500), (250_000, 7)] {
            assert_eq!(
                margin_of(per_lot, lots).unwrap().0,
                rules::requirement(per_lot as i64, lots as i64).unwrap()
            );
        }
    }

    #[test]
    fn a_limit_is_the_quote_moved_against_the_member() {
        let quote = Quote {
            price: 18_681_622,
            sequence: 1,
        };
        // a buyer pays up to the allowance more, a seller takes up to it less
        assert_eq!(limit_for(&quote, false, 10_000), 18_691_622);
        assert_eq!(limit_for(&quote, true, 10_000), 18_671_622);
        assert_eq!(limit_for(&quote, false, 0), quote.price);
        // below zero, as a temperature can be
        let cold = Quote {
            price: -2_000_000,
            sequence: 1,
        };
        assert_eq!(limit_for(&cold, true, 10_000), -2_010_000);
    }
}
