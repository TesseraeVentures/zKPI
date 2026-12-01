//! The ring's own accounts. What it reads of the perps program's accounts is in
//! `instructions::perps`.

use pinocchio::{AccountView, Address};

use crate::error::RingError;

/// The config, seeds `["config"]`: the perps program this ring trades on, and USDC as the pool's
/// notes name it and as a mint.
pub mod config {
    pub const KIND: u8 = 1;
    pub const VERSION: u8 = 1;
    pub const BUMP: usize = 2;
    pub const PERPS: usize = 8;
    pub const USDC_ASSET: usize = 40;
    pub const USDC_MINT: usize = 72;
    pub const LEN: usize = 104;

    pub fn init(d: &mut [u8], bump: u8, perps: &[u8; 32], usdc_asset: &[u8; 32], usdc_mint: &[u8; 32]) {
        d.fill(0);
        d[0] = KIND;
        d[1] = VERSION;
        d[BUMP] = bump;
        d[PERPS..PERPS + 32].copy_from_slice(perps);
        d[USDC_ASSET..USDC_ASSET + 32].copy_from_slice(usdc_asset);
        d[USDC_MINT..USDC_MINT + 32].copy_from_slice(usdc_mint);
    }
}

/// A member's place in the register, seeds `["member", tag]`. It holds nothing: that it exists
/// says the member whose tag this is has an account note, so a second cannot be made. Kind 2 was
/// the first ring's and is not used again.
pub mod member {
    pub const KIND: u8 = 3;
    pub const VERSION: u8 = 1;
    pub const BUMP: usize = 2;
    pub const LEN: usize = 8;

    pub fn init(d: &mut [u8], bump: u8) {
        d.fill(0);
        d[0] = KIND;
        d[1] = VERSION;
        d[BUMP] = bump;
    }
}

/// The `program/kpi` program id this ring enters and claims contracts on, stored in its own
/// PDA (`["kpi_config"]`) so existing ring `Config` accounts keep their 104-byte layout.
pub mod kpi_config {
    pub const KIND: u8 = 4;
    pub const VERSION: u8 = 1;
    pub const BUMP: usize = 2;
    pub const KPI: usize = 8;
    pub const LEN: usize = 40;

    pub fn init(d: &mut [u8], bump: u8, kpi: &[u8; 32]) {
        d.fill(0);
        d[0] = KIND;
        d[1] = VERSION;
        d[BUMP] = bump;
        d[KPI..KPI + 32].copy_from_slice(kpi);
    }
}

/// What this program's config holds.
pub struct Config {
    pub perps: Address,
    pub usdc_asset: [u8; 32],
}

fn bytes32(d: &[u8], at: usize) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&d[at..at + 32]);
    out
}

/// This program's config, from the account at `["config"]`.
pub fn read_config(account: &AccountView) -> Result<Config, RingError> {
    if !account.owned_by(&crate::ID) {
        return Err(RingError::WrongAccount);
    }
    let d = account.try_borrow().map_err(|_| RingError::WrongAccount)?;
    if d.len() != config::LEN || d[0] != config::KIND || d[1] != config::VERSION {
        return Err(RingError::WrongAccount);
    }
    let address = Address::create_program_address(&[crate::CONFIG_SEED, &[d[config::BUMP]]], &crate::ID)
        .map_err(|_| RingError::WrongAccount)?;
    if account.address() != &address {
        return Err(RingError::WrongAccount);
    }
    Ok(Config {
        perps: Address::new_from_array(bytes32(&d, config::PERPS)),
        usdc_asset: bytes32(&d, config::USDC_ASSET),
    })
}

/// The registered `program/kpi` program id, from the account at `["kpi_config"]`.
pub fn read_kpi_config(account: &AccountView) -> Result<Address, RingError> {
    if !account.owned_by(&crate::ID) {
        return Err(RingError::WrongAccount);
    }
    let d = account.try_borrow().map_err(|_| RingError::WrongAccount)?;
    if d.len() != kpi_config::LEN || d[0] != kpi_config::KIND || d[1] != kpi_config::VERSION {
        return Err(RingError::WrongAccount);
    }
    let address = Address::create_program_address(&[crate::KPI_CONFIG_SEED, &[d[kpi_config::BUMP]]], &crate::ID)
        .map_err(|_| RingError::WrongAccount)?;
    if account.address() != &address {
        return Err(RingError::WrongAccount);
    }
    Ok(Address::new_from_array(bytes32(&d, kpi_config::KPI)))
}
