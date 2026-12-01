//! Setting the ring up beside the perps program with collateral
//! (`docs/collateral_and_makers_spec.md`, sections 15.10 and 16.2).
//!
//! The perps program is not set up here. `program/services` does that: `perps-setup` names the
//! platform and the mint and admits the maker, and the platform's publisher lists the markets.
//! This set-up comes after it and does what only the ring needs:
//!
//! 1. the pool takes the program's mint;
//! 2. the ring is registered with the pool, for this perps program and this mint;
//! 3. the ring's till is made: the authority's token account of the mint;
//! 4. the platform lets the ring's authority trade for members;
//! 5. the relayer has a token account, and test USDC in it where the deployer may mint.
//!
//! Every step first reads the chain to see whether it is already done, so the set-up can be run
//! again at any time and sends only what is missing. Nothing is sent that the person running it
//! has not been shown and said yes to. The keys are theirs: this code is handed them to sign with
//! and keeps nothing.

use std::time::Duration;

use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::Value;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use solana_signer::Signer;
use spr_interface::{
    pda,
    state::{tree::read_tree_id, SplAssetRegistry},
};
use spr_program::instruction::CreateSplInterface;
use whether_perps_ring_sdk::{self as sdk, collateral};
use whether_perps_ring_wallet::USDC_PLACES;

use super::listing::Listing;
use crate::chain::{address, pubkey, Chain};
use crate::instance::Addresses;
use crate::token::{create_token_account, token_account, TOKEN_PROGRAM};

/// Who signs a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The ring program's upgrade authority. It also pays for the accounts the set-up makes.
    Deployer,
    /// The perps program's platform.
    Platform,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::Deployer => "the deployer",
            Role::Platform => "the platform",
        }
    }
}

/// One step of the set-up: done already, or the transactions that do it.
#[derive(Clone, Debug)]
pub struct Step {
    pub title: String,
    pub role: Role,
    /// What the chain holds now, or what will be sent, in plain words.
    pub detail: Vec<String>,
    /// Empty when the step is done.
    pub transactions: Vec<Vec<Instruction>>,
}

impl Step {
    pub fn done(&self) -> bool {
        self.transactions.is_empty()
    }
}

fn step(title: &str, role: Role) -> Step {
    Step {
        title: title.to_string(),
        role,
        detail: Vec::new(),
        transactions: Vec::new(),
    }
}

/// What the set-up is told: the listing, the perps program, and who holds which role. All of it
/// is public.
pub struct Setup<'a> {
    pub chain: &'a Chain,
    pub listing: &'a Listing,
    pub perps_program: Pubkey,
    pub deployer: Pubkey,
    pub platform: Pubkey,
    /// The maker whose curve the ring trades on.
    pub maker: Pubkey,
    pub relayer: Pubkey,
}

/// What this set-up reads of the perps program's config.
struct PerpsConfig {
    mint: Pubkey,
    /// The one address that may trade for members, if one is registered.
    ring: Option<Pubkey>,
}

/// What a token mint's account says: who may mint from it, and its decimals.
fn mint_of(data: &[u8]) -> Result<(Option<Pubkey>, u8)> {
    // The token program's mint: an optional authority, the supply, the decimals, and whether
    // it is initialized.
    ensure!(data.len() >= 82 && data[45] == 1, "the account is not a token mint");
    let authority =
        (data[..4] == [1, 0, 0, 0]).then(|| Pubkey::new_from_array(data[4..36].try_into().expect("32 bytes")));
    Ok((authority, data[44]))
}

impl Setup<'_> {
    /// A program is deployed, and who may upgrade it.
    fn upgrade_authority(&self, program: &Pubkey, what: &str) -> Result<Option<Pubkey>> {
        let owner = self.chain.owner(program)?;
        ensure!(
            owner == Some(collateral::UPGRADEABLE_LOADER),
            "{what} is not deployed at {program} on this cluster"
        );
        let program_data = Pubkey::find_program_address(&[program.as_ref()], &collateral::UPGRADEABLE_LOADER).0;
        let data = self
            .chain
            .account(&program_data)?
            .ok_or_else(|| anyhow!("{what} at {program} has no program data"))?;
        // The loader's program data: a tag, the slot it was deployed in, then the authority.
        Ok((data.len() >= 45 && data[12] == 1)
            .then(|| Pubkey::new_from_array(data[13..45].try_into().expect("32 bytes"))))
    }

    /// What the perps program holds that this set-up stands on: its config, as `perps-setup`
    /// left it. An error says which of its steps is missing.
    fn perps_config(&self) -> Result<PerpsConfig> {
        let program = self.perps_program;
        self.upgrade_authority(&program, "the perps program")?;
        let data = self.chain.account(&collateral::config(&program))?.ok_or_else(|| {
            anyhow!(
                "the perps program at {program} is not initialized. `perps-setup initialize` does that, \
                 and this set-up comes after it."
            )
        })?;
        let config = collateral::config_of(&data)?;
        let platform = Pubkey::new_from_array(config.platform);
        ensure!(
            platform == self.platform,
            "the perps program's platform is {platform}, not {}",
            self.platform
        );
        ensure!(
            Pubkey::new_from_array(config.token_program) == TOKEN_PROGRAM,
            "the perps program's mint is not of the token program the ring's till is made with"
        );
        Ok(PerpsConfig {
            mint: Pubkey::new_from_array(config.mint),
            ring: config.ring.map(Pubkey::new_from_array),
        })
    }

    /// The mint the perps program was initialized with: the instance's test USDC.
    pub fn mint(&self) -> Result<Pubkey> {
        Ok(self.perps_config()?.mint)
    }

    /// Every step, each read from the chain as it stands now.
    pub fn steps(&self) -> Result<Vec<Step>> {
        self.listing.check()?;
        let program = self.perps_program;
        let authority = sdk::authority_pda();
        let ring_authority = self.upgrade_authority(&sdk::program_id(), "the ring program")?;
        ensure!(
            ring_authority == Some(self.deployer),
            "the ring program's upgrade authority is {}, not the deployer {}",
            ring_authority.map_or("no one".to_string(), |key| key.to_string()),
            self.deployer
        );
        let config = self.perps_config()?;
        let mint = config.mint;
        let (mint_authority, decimals) = mint_of(
            &self
                .chain
                .account(&mint)?
                .ok_or_else(|| anyhow!("the perps program's mint {mint} is missing"))?,
        )
        .with_context(|| format!("the perps program's mint {mint}"))?;
        ensure!(
            u32::from(decimals) == USDC_PLACES,
            "the mint {mint} has {decimals} decimals, and the ring counts USDC in {USDC_PLACES}"
        );
        let maker = self
            .chain
            .account(&collateral::maker(&program, &self.maker))?
            .map(|data| collateral::maker_of(&data))
            .transpose()?;
        ensure!(
            maker.is_some_and(|maker| maker.admitted && !maker.barred),
            "the perps program has not admitted the maker {}. `perps-setup admit` does that, and \
             this set-up comes after it.",
            self.maker
        );
        let mut steps = Vec::new();

        // 1. the pool's interface for the mint
        let mut interface = step("The pool takes the test USDC", Role::Deployer);
        let registry = pubkey(&pda::spl_asset_registry(&address(&mint)));
        if self.chain.account(&registry)?.is_some() {
            interface
                .detail
                .push(format!("the pool has an interface for the mint {mint}"));
        } else {
            interface
                .detail
                .push(format!("creates the pool's interface for the mint {mint}"));
            interface.transactions.push(vec![CreateSplInterface {
                authority: address(&self.deployer),
                mint: address(&mint),
                token_program: address(&TOKEN_PROGRAM),
            }
            .instruction()]);
        }
        steps.push(interface);

        // 2. the ring
        let mut ring = step("The ring is registered with the pool", Role::Deployer);
        match self.chain.account(&sdk::config_pda())? {
            Some(data) => {
                let held = sdk::ring_config_of(&data)?;
                ensure!(
                    held.perps_program == program && held.usdc_mint == mint,
                    "the ring was initialized for the perps program {} and the mint {}, not for these",
                    held.perps_program,
                    held.usdc_mint
                );
                let active = self
                    .chain
                    .account(&sdk::ring_auth_pda())?
                    .is_some_and(|data| sdk::pool_ring_is_active(&data));
                ensure!(
                    active,
                    "the ring is registered and the pool has not activated it. The pool's operator must."
                );
                ring.detail
                    .push(format!("the ring {} is registered and active", sdk::program_id()));
            }
            None => {
                ring.detail.push(format!(
                    "registers the ring {} for the perps program {program} and its mint",
                    sdk::program_id()
                ));
                ring.transactions
                    .push(vec![sdk::initialize(self.deployer, program, mint)]);
            }
        }
        steps.push(ring);

        // 3. the till
        let mut till = step("The ring's till", Role::Deployer);
        let till_account = token_account(&authority, &mint);
        if self.chain.token_balance(&till_account)?.is_some() {
            till.detail.push(format!("the till is {till_account}"));
        } else {
            till.detail.push(format!(
                "makes the till {till_account}: the token account of the ring's authority {authority}"
            ));
            till.transactions
                .push(vec![create_token_account(&self.deployer, &authority, &mint)]);
        }
        steps.push(till);

        // 4. the ring may trade
        let mut allowed = step("The perps program takes the ring's trades", Role::Platform);
        match config.ring {
            Some(ring) if ring == authority => allowed
                .detail
                .push(format!("the perps program takes ring trades from {authority}")),
            other => {
                if let Some(other) = other {
                    allowed.detail.push(format!(
                        "{other} may trade for members now, and will no longer: the program takes one ring"
                    ));
                }
                allowed
                    .detail
                    .push(format!("registers {authority} with the perps program"));
                allowed
                    .transactions
                    .push(vec![collateral::set_ring(&program, &self.platform, Some(&authority))]);
            }
        }
        steps.push(allowed);

        // 5. the relayer's token account, and test USDC in it
        let mut float = step("Test USDC for the relayer", Role::Deployer);
        let wanted = self.listing.relayer_float()?;
        let account = token_account(&self.relayer, &mint);
        let held = self.chain.token_balance(&account)?;
        match held {
            Some(held) if held >= wanted / 2 => float
                .detail
                .push(format!("the relayer {} holds {held} raw test USDC", self.relayer)),
            _ if mint_authority == Some(self.deployer) => {
                let more = wanted - held.unwrap_or(0);
                float
                    .detail
                    .push(format!("mints {more} raw test USDC to the relayer {}", self.relayer));
                float.transactions.push(vec![
                    create_token_account(&self.deployer, &self.relayer, &mint),
                    spl_token_interface::instruction::mint_to(
                        &TOKEN_PROGRAM,
                        &mint,
                        &account,
                        &self.deployer,
                        &[],
                        more,
                    )?,
                ]);
            }
            _ => {
                // The deployer cannot mint. The token account is still this set-up's to make: the
                // faucet pays from it and a keeper's share of a penalty is paid into it.
                if held.is_none() {
                    float
                        .detail
                        .push(format!("makes the relayer's token account {account}"));
                    float
                        .transactions
                        .push(vec![create_token_account(&self.deployer, &self.relayer, &mint)]);
                }
                float.detail.push(format!(
                    "the relayer holds {} raw test USDC, under half its float of {wanted}. The deployer may \
                     not mint: whoever may ({}) mints to {account}.",
                    held.unwrap_or(0),
                    mint_authority.map_or("no one".to_string(), |key| key.to_string()),
                ));
            }
        }
        steps.push(float);
        Ok(steps)
    }

    /// Where the instance is, once every step is done.
    pub fn addresses(&self) -> Result<Addresses> {
        let mint = self.mint()?;
        let registry = self
            .chain
            .account(&pubkey(&pda::spl_asset_registry(&address(&mint))))?
            .ok_or_else(|| anyhow!("the pool has no interface for the mint yet"))?;
        let asset_id = SplAssetRegistry::from_account_bytes(&registry)
            .map_err(|error| anyhow!("the pool's registry for the mint: {error:?}"))?
            .asset_id;
        let tree = pubkey(&pda::tree(0));
        let tree_id = self
            .chain
            .account(&tree)?
            .and_then(|data| read_tree_id(&data))
            .ok_or_else(|| anyhow!("the pool's tree {tree} is missing"))?;
        Ok(Addresses {
            network: self.listing.network.clone(),
            genesis: self.chain.genesis.clone(),
            perps_program: self.perps_program.to_string(),
            ring_program: sdk::program_id().to_string(),
            house: self.maker.to_string(),
            relayer: self.relayer.to_string(),
            usdc_mint: mint.to_string(),
            usdc_asset_id: asset_id,
            tree: tree.to_string(),
            tree_id,
        })
    }
}

/// The keys the set-up signs with, handed over by whoever runs it.
pub struct Signers<'a> {
    pub deployer: &'a Keypair,
    pub platform: &'a Keypair,
}

/// Runs the set-up: for each step not yet done, shows it to `approve`, and if that says yes,
/// sends it and reads the chain again. Stops at the first step that is declined. Returns the
/// instance's addresses when everything is done, and none if a step was declined.
pub fn run(
    setup: &Setup,
    signers: &Signers,
    approve: &mut dyn FnMut(&Step) -> Result<bool>,
    report: &mut dyn FnMut(&str),
) -> Result<Option<Addresses>> {
    ensure!(
        signers.deployer.pubkey() == setup.deployer && signers.platform.pubkey() == setup.platform,
        "the keys handed over are not the deployer's and the platform's"
    );
    loop {
        let steps = setup.steps()?;
        let Some((index, next)) = steps.iter().enumerate().find(|(_, step)| !step.done()) else {
            return Ok(Some(setup.addresses()?));
        };
        if !approve(next)? {
            return Ok(None);
        }
        let signer = match next.role {
            Role::Deployer => signers.deployer,
            Role::Platform => signers.platform,
        };
        for instructions in &next.transactions {
            let signature = setup
                .chain
                .send(instructions, signer, &[signer])
                .with_context(|| next.title.clone())?;
            report(&format!("  sent {signature}"));
        }
        // The chain must now say the step is done, or sending it again would only repeat it.
        // A node can take a moment to show what it has just confirmed.
        let mut shown = false;
        for _ in 0..40 {
            if setup.steps()?[index].done() {
                shown = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        if !shown {
            bail!(
                "`{}` was sent and the chain does not show it done. Nothing more was sent.",
                next.title
            );
        }
    }
}

/// Whether the chain holds the instance as the set-up leaves it. A service checks this before
/// it takes a request, so that an instance half set up is refused at the start and by name, and
/// not at a member's first trade.
pub fn ready(chain: &Chain, addresses: &Addresses) -> Result<()> {
    ensure!(
        chain.genesis == addresses.genesis,
        "the instance was set up on another cluster than this RPC's"
    );
    let program = addresses.perps_program();
    let mint = addresses.usdc_mint();
    let authority = sdk::authority_pda();
    let config = chain
        .account(&collateral::config(&program))?
        .ok_or_else(|| anyhow!("the perps program {program} is not initialized"))?;
    let config = collateral::config_of(&config)?;
    ensure!(
        Pubkey::new_from_array(config.mint) == mint && Pubkey::new_from_array(config.token_program) == TOKEN_PROGRAM,
        "the instance names the mint {mint}, which is not the perps program's"
    );
    ensure!(
        config.ring.map(Pubkey::new_from_array) == Some(authority),
        "the perps program does not take this ring's trades: `whether-ring-setup setup` registers it"
    );
    let ring = chain
        .account(&sdk::config_pda())?
        .map(|data| sdk::ring_config_of(&data))
        .transpose()?;
    ensure!(
        ring.is_some_and(|held| held.perps_program == program && held.usdc_mint == mint),
        "the ring is not registered for this perps program and mint: `whether-ring-setup setup` does that"
    );
    ensure!(
        chain
            .account(&sdk::ring_auth_pda())?
            .is_some_and(|data| sdk::pool_ring_is_active(&data)),
        "the pool has not activated the ring. The pool's operator must."
    );
    ensure!(
        chain.token_balance(&token_account(&authority, &mint))?.is_some(),
        "the ring's till is not made: `whether-ring-setup setup` makes it"
    );
    ensure!(
        chain
            .token_balance(&token_account(&addresses.relayer(), &mint))?
            .is_some(),
        "the relayer has no token account for the mint: `whether-ring-setup setup` makes it"
    );
    let maker = chain
        .account(&collateral::maker(&program, &addresses.house()))?
        .map(|data| collateral::maker_of(&data))
        .transpose()?;
    ensure!(
        maker.is_some_and(|maker| maker.admitted && !maker.barred),
        "the perps program has not admitted the maker {}",
        addresses.house()
    );
    Ok(())
}

fn usdc_text(raw: u64) -> String {
    whether_perps_ring_wallet::format_fixed(i128::from(raw), USDC_PLACES)
}

/// What the chain holds for an instance, in lines for a person: the perps program and the ring
/// beside it, each listed market's terms and the maker's curve in it, the till and the relayer.
/// With the platform's registry, the listing is held to it first. Reads only.
pub fn status(
    chain: &Chain,
    listing: &Listing,
    addresses: &Addresses,
    registry: Option<&Value>,
) -> Result<Vec<String>> {
    listing.check()?;
    ensure!(
        addresses.network == listing.network,
        "the listing and the instance name different networks"
    );
    ensure!(
        chain.genesis == addresses.genesis,
        "the instance was set up on another cluster than this RPC's"
    );
    let mut lines = Vec::new();
    let program = addresses.perps_program();
    let maker = addresses.house();
    let mint = addresses.usdc_mint();
    let authority = sdk::authority_pda();
    let (slot, clock) = chain.clock()?;
    lines.push(format!("{} at slot {slot}, clock {clock}", listing.network));
    match registry {
        Some(registry) => {
            listing.check_registry(registry)?;
            lines.push("the listing's numbers are the registry's".to_string());
        }
        None => lines
            .push("no registry was given: the listing's numbers are not checked against the publisher's".to_string()),
    }

    let config = chain
        .account(&collateral::config(&program))?
        .ok_or_else(|| anyhow!("the perps program is not initialized"))?;
    let config = collateral::config_of(&config)?;
    lines.push(format!(
        "the perps program {program}: platform {}, mint {}",
        Pubkey::new_from_array(config.platform),
        Pubkey::new_from_array(config.mint)
    ));
    ensure!(
        Pubkey::new_from_array(config.mint) == mint,
        "the instance names the mint {mint}, which is not the perps program's"
    );
    lines.push(match config.ring.map(Pubkey::new_from_array) {
        Some(ring) if ring == authority => format!("the ring {} may trade for members", sdk::program_id()),
        Some(other) => format!("ANOTHER address may trade for members: {other}"),
        None => "NO RING may trade for members".to_string(),
    });
    let ring_is_for_these = chain
        .account(&sdk::config_pda())?
        .map(|data| sdk::ring_config_of(&data))
        .transpose()?
        .is_some_and(|held| held.perps_program == program && held.usdc_mint == mint);
    let ring_is_active = chain
        .account(&sdk::ring_auth_pda())?
        .is_some_and(|data| sdk::pool_ring_is_active(&data));
    lines.push(match (ring_is_for_these, ring_is_active) {
        (true, true) => "the ring is registered with the pool for this program and mint, and active".to_string(),
        (true, false) => "THE POOL HAS NOT ACTIVATED THE RING".to_string(),
        (false, _) => "THE RING IS NOT REGISTERED for this program and mint".to_string(),
    });

    let maker_account = chain
        .account(&collateral::maker(&program, &maker))?
        .map(|data| collateral::maker_of(&data))
        .transpose()?;
    let pool = chain.token_balance(&collateral::pool(&program, &maker))?.unwrap_or(0);
    lines.push(match maker_account {
        Some(held) if held.admitted && !held.barred => format!(
            "the maker {maker}: update {}, {} markets, its pool holds {} and must hold {} (floor {})",
            held.sequence,
            held.markets,
            usdc_text(pool),
            usdc_text(u64::try_from(held.required_total).unwrap_or(0)),
            usdc_text(u64::try_from(held.floor_total).unwrap_or(0)),
        ),
        _ => format!("THE MAKER {maker} IS NOT ADMITTED"),
    });

    let keys = listing.keys();
    let mut wanted = Vec::new();
    for (_, _, number, days) in &keys {
        wanted.push(collateral::terms(&program, (*number, *days)));
        wanted.push(collateral::market(&program, &maker, (*number, *days)));
    }
    let held = chain.accounts(&wanted)?;
    for ((name, tenor, _, _), pair) in keys.iter().zip(held.chunks(2)) {
        let terms = pair[0].as_deref().map(collateral::terms_of).transpose()?;
        let curve = pair[1].as_deref().map(collateral::market_of).transpose()?;
        let Some(terms) = terms else {
            lines.push(format!("  {name} {tenor}: NOT LISTED"));
            continue;
        };
        let money = |raw: i64| usdc_text(u64::try_from(raw).unwrap_or(0));
        let published = match terms.mark {
            Some(mark) => format!(
                "mark {} (slot {}), margin {} then {} a lot, fee {} a lot{}",
                maker_log::decimal::Price(mark),
                terms.mark_slot,
                money(terms.published.initial_per_lot),
                money(terms.published.maintenance_per_lot),
                money(terms.published.fee_per_lot),
                if terms.published.fee_per_lot > 0 {
                    ""
                } else {
                    ": NOT QUOTED, the ring needs a taker fee"
                },
            ),
            None => "TERMS NOT PUBLISHED".to_string(),
        };
        let curve = match curve {
            Some(curve) => format!(
                "the maker's fair {} at update {} (slot {}), {} lots",
                maker_log::decimal::Price(curve.state.fair),
                curve.state.sequence,
                curve.state.updated_slot,
                maker_log::decimal::Lots(curve.state.inventory),
            ),
            None => "THE MAKER HAS NOT OPENED IT".to_string(),
        };
        lines.push(format!("  {name} {tenor}: {published}; {curve}"));
    }

    let till = token_account(&authority, &mint);
    lines.push(match chain.token_balance(&till)? {
        Some(0) => format!("the till {till} is empty, as it is between instructions"),
        Some(left) => format!("THE TILL {till} HOLDS {}: a transaction left it there", usdc_text(left)),
        None => format!("THE TILL {till} IS NOT MADE"),
    });
    let relayer = addresses.relayer();
    lines.push(format!(
        "the relayer {relayer}: {} lamports, {} test USDC",
        chain.lamports(&relayer)?,
        chain
            .token_balance(&token_account(&relayer, &mint))?
            .map_or("NO TOKEN ACCOUNT".to_string(), usdc_text),
    ));
    // The service needs the pool's indexer as well as the RPC. Ask it for a note that cannot
    // exist: an indexer that serves this pool answers that it does not know it.
    lines.push(match chain.leaves(&addresses.tree(), &[[0u8; 32]]) {
        Ok(_) => format!("the pool's indexer answers for the tree {}", addresses.tree),
        Err(error) => format!("THE POOL'S INDEXER DOES NOT ANSWER: {error:#}"),
    });
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mint_says_who_may_mint_from_it_and_its_decimals() {
        let key = Pubkey::new_from_array([9u8; 32]);
        let mut mint = vec![0u8; 82];
        mint[..4].copy_from_slice(&[1, 0, 0, 0]);
        mint[4..36].copy_from_slice(key.as_ref());
        mint[44] = 6;
        mint[45] = 1;
        assert_eq!(mint_of(&mint).unwrap(), (Some(key), 6));
        // a mint no one may mint from any more
        mint[..4].copy_from_slice(&[0, 0, 0, 0]);
        assert_eq!(mint_of(&mint).unwrap(), (None, 6));
        // not initialized, and too short
        mint[45] = 0;
        assert!(mint_of(&mint).is_err());
        assert!(mint_of(&[1u8; 40]).is_err());
    }

    #[test]
    fn each_role_is_named_for_whoever_reads_the_step() {
        assert_eq!(Role::Deployer.name(), "the deployer");
        assert_eq!(Role::Platform.name(), "the platform");
        let mut waiting = step("The ring's till", Role::Deployer);
        assert!(waiting.done());
        waiting.transactions.push(Vec::new());
        assert!(!waiting.done());
    }
}
