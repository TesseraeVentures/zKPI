//! Where an instance of the venue is on chain: the addresses, which the set-up writes once the
//! chain holds them. What an instance lists and on what terms is its listing
//! ([`crate::accounts::listing`]). Every value in both is public.

use std::path::Path;
use std::str::FromStr;

use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use solana_pubkey::Pubkey;

/// The one public network an instance may be on. Anything else is a localnet.
pub const DEVNET: &str = "solana-devnet";
pub const LOCALNET: &str = "localnet";

/// The faucet's terms, as a listing names them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Faucet {
    /// Test USDC a member is given at a time.
    pub amount: String,
    pub per_address_hours: u64,
}

/// Where an instance is on chain. The set-up writes this once the chain holds everything it
/// names, and the services read it. Nothing in it is secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Addresses {
    pub network: String,
    /// The cluster's genesis hash, so a service never mistakes one cluster for another.
    pub genesis: String,
    /// The perps program with collateral.
    pub perps_program: String,
    pub ring_program: String,
    /// The maker whose curve the ring trades on: the house's own.
    pub house: String,
    pub relayer: String,
    pub usdc_mint: String,
    pub usdc_asset_id: u64,
    pub tree: String,
    pub tree_id: u16,
}

pub fn key(text: &str, what: &str) -> Result<Pubkey> {
    Pubkey::from_str(text).map_err(|_| anyhow!("{what} `{text}` is not an address"))
}

impl Addresses {
    pub fn read(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| {
            format!(
                "{}: the set-up writes this file once the instance is on chain",
                path.display()
            )
        })?;
        let addresses: Addresses = serde_json::from_str(&text).with_context(|| format!("{}", path.display()))?;
        addresses.check()?;
        Ok(addresses)
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        self.check()?;
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        std::fs::write(path, text).with_context(|| format!("{}", path.display()))
    }

    /// Every address parses, and the ring program is the one this build is for.
    pub fn check(&self) -> Result<()> {
        for (text, what) in [
            (&self.perps_program, "the perps program"),
            (&self.house, "the house"),
            (&self.relayer, "the relayer"),
            (&self.usdc_mint, "the USDC mint"),
            (&self.tree, "the tree"),
        ] {
            key(text, what)?;
        }
        let built_for = whether_perps_ring_sdk::program_id();
        if key(&self.ring_program, "the ring program")? != built_for {
            bail!(
                "this build is for the ring program at {built_for}, and the instance names {}",
                self.ring_program
            );
        }
        ensure!(!self.genesis.is_empty(), "the instance names no genesis hash");
        Ok(())
    }

    pub fn perps_program(&self) -> Pubkey {
        key(&self.perps_program, "the perps program").expect("checked when read")
    }

    pub fn house(&self) -> Pubkey {
        key(&self.house, "the house").expect("checked when read")
    }

    pub fn relayer(&self) -> Pubkey {
        key(&self.relayer, "the relayer").expect("checked when read")
    }

    pub fn usdc_mint(&self) -> Pubkey {
        key(&self.usdc_mint, "the USDC mint").expect("checked when read")
    }

    pub fn tree(&self) -> Pubkey {
        key(&self.tree, "the tree").expect("checked when read")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_for_the_ring_this_build_is_for() {
        let other = Pubkey::new_from_array([3u8; 32]).to_string();
        let good = Addresses {
            network: LOCALNET.into(),
            genesis: "genesis".into(),
            perps_program: other.clone(),
            ring_program: whether_perps_ring_sdk::program_id().to_string(),
            house: other.clone(),
            relayer: other.clone(),
            usdc_mint: other.clone(),
            usdc_asset_id: 1,
            tree: other.clone(),
            tree_id: 1,
        };
        good.check().unwrap();
        assert!(Addresses {
            ring_program: other.clone(),
            ..good.clone()
        }
        .check()
        .is_err());
        assert!(Addresses {
            house: "not an address".into(),
            ..good.clone()
        }
        .check()
        .is_err());
        assert!(Addresses {
            genesis: String::new(),
            ..good.clone()
        }
        .check()
        .is_err());
    }
}
