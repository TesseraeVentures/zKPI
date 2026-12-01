//! The perps program with collateral (`program/collateral`) from a client's side: its addresses,
//! the instructions that set a market up as `instruction.rs` lays out their data and
//! `processor.rs` their accounts, and its accounts decoded. The ring's own instructions that call
//! it are in [`crate::client`].

use anyhow::{ensure, Result};
use solana_instruction::{AccountMeta, Instruction};
use solana_pubkey::Pubkey;
use whether_perps_collateral::{
    instruction::MakerSettings,
    state::{self, Config, Maker, MakerMarket, Published, TermsAccount},
};
use whether_perps_ring::instructions::perps::{listed_of, totals_of};
pub use whether_perps_ring::instructions::perps::{Liquidation, Reduction, Settled};
use whether_program_core::{collateral::Position, Entry};

use crate::client::CollateralAccounts;

pub const SYSTEM_PROGRAM: Pubkey = Pubkey::from_str_const("11111111111111111111111111111111");
pub const UPGRADEABLE_LOADER: Pubkey = Pubkey::from_str_const("BPFLoaderUpgradeab1e11111111111111111111111");

/// A market at a tenor, as the program names it: the market's number and the tenor's days.
pub type MarketId = (u16, u16);

fn pda(program: &Pubkey, seeds: &[&[u8]]) -> Pubkey {
    Pubkey::find_program_address(seeds, program).0
}

pub fn config(program: &Pubkey) -> Pubkey {
    pda(program, &[state::CONFIG_SEED])
}

pub fn insurance(program: &Pubkey) -> Pubkey {
    pda(program, &[state::INSURANCE_SEED])
}

pub fn treasury(program: &Pubkey) -> Pubkey {
    pda(program, &[state::TREASURY_SEED])
}

pub fn terms(program: &Pubkey, id: MarketId) -> Pubkey {
    pda(program, &[state::TERMS_SEED, &id.0.to_le_bytes(), &id.1.to_le_bytes()])
}

pub fn maker(program: &Pubkey, key: &Pubkey) -> Pubkey {
    pda(program, &[state::MAKER_SEED, key.as_ref()])
}

pub fn pool(program: &Pubkey, key: &Pubkey) -> Pubkey {
    pda(program, &[state::POOL_SEED, key.as_ref()])
}

pub fn margin(program: &Pubkey, key: &Pubkey) -> Pubkey {
    pda(program, &[state::MARGIN_SEED, key.as_ref()])
}

pub fn market(program: &Pubkey, key: &Pubkey, id: MarketId) -> Pubkey {
    pda(
        program,
        &[
            state::MARKET_SEED,
            key.as_ref(),
            &id.0.to_le_bytes(),
            &id.1.to_le_bytes(),
        ],
    )
}

fn program_data(program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[program.as_ref()], &UPGRADEABLE_LOADER).0
}

/// The accounts a member's trade against `key`'s curve in `id` touches. `till` is the ring's:
/// the authority's token account of the program's mint.
pub fn accounts(
    program: &Pubkey,
    key: &Pubkey,
    id: MarketId,
    till: Pubkey,
    token_program: Pubkey,
) -> CollateralAccounts {
    CollateralAccounts {
        program: *program,
        config: config(program),
        terms: terms(program, id),
        maker: maker(program, key),
        market: market(program, key, id),
        pool: pool(program, key),
        till,
        insurance: insurance(program),
        treasury: treasury(program),
        token_program,
    }
}

fn ro(key: Pubkey) -> AccountMeta {
    AccountMeta::new_readonly(key, false)
}

fn rw(key: Pubkey) -> AccountMeta {
    AccountMeta::new(key, false)
}

fn instruction(program: &Pubkey, accounts: Vec<AccountMeta>, data: Vec<u8>) -> Instruction {
    Instruction {
        program_id: *program,
        accounts,
        data,
    }
}

/// Initialize, by the program's upgrade authority: the platform, the mint, the insurance fund's
/// target and its share of revenue in thousandths.
pub fn initialize(
    program: &Pubkey,
    authority: &Pubkey,
    platform: &Pubkey,
    mint: &Pubkey,
    token_program: &Pubkey,
    fund_target: i64,
    fund_share: i64,
) -> Instruction {
    let mut data = vec![0u8];
    data.extend(platform.to_bytes());
    data.extend(fund_target.to_le_bytes());
    data.extend(fund_share.to_le_bytes());
    instruction(
        program,
        vec![
            AccountMeta::new(*authority, true),
            rw(config(program)),
            ro(program_data(program)),
            ro(*mint),
            rw(insurance(program)),
            rw(treasury(program)),
            ro(*token_program),
            ro(SYSTEM_PROGRAM),
        ],
        data,
    )
}

/// ListMarket, by the platform: a market at a tenor, its point value, its floor if it has one,
/// and the most a maker's curve may hold and fill in a slot.
pub fn list_market(
    program: &Pubkey,
    platform: &Pubkey,
    id: MarketId,
    point_value: i64,
    floor: Option<i64>,
    bounds: (i64, i64),
) -> Instruction {
    let mut data = vec![1u8];
    data.extend(id.0.to_le_bytes());
    data.extend(id.1.to_le_bytes());
    data.extend(point_value.to_le_bytes());
    data.push(u8::from(floor.is_some()));
    data.extend(floor.unwrap_or(0).to_le_bytes());
    data.extend(bounds.0.to_le_bytes());
    data.extend(bounds.1.to_le_bytes());
    instruction(
        program,
        vec![
            AccountMeta::new(*platform, true),
            ro(config(program)),
            rw(terms(program, id)),
            ro(SYSTEM_PROGRAM),
        ],
        data,
    )
}

/// PublishTerms, by the platform. `makers` is every maker in the market, each with its maker
/// market and its maker account, in the order of the maker markets' addresses.
pub fn publish_terms(
    program: &Pubkey,
    platform: &Pubkey,
    id: MarketId,
    published: &Published,
    makers: &[Pubkey],
) -> Instruction {
    let mut data = vec![2u8; 1 + Published::LEN];
    published.write(&mut data[1..]);
    let mut accounts = vec![
        AccountMeta::new_readonly(*platform, true),
        ro(config(program)),
        rw(terms(program, id)),
    ];
    let mut pairs: Vec<(Pubkey, Pubkey)> = makers
        .iter()
        .map(|key| (market(program, key, id), maker(program, key)))
        .collect();
    pairs.sort();
    for (market, maker) in pairs {
        accounts.push(rw(market));
        accounts.push(rw(maker));
    }
    instruction(program, accounts, data)
}

/// AdmitMaker, by the platform: a maker, with its pool and its margin vault.
pub fn admit_maker(
    program: &Pubkey,
    by: &Pubkey,
    key: &Pubkey,
    admitted: bool,
    mint: &Pubkey,
    token_program: &Pubkey,
) -> Instruction {
    let mut data = vec![3u8];
    data.extend(key.to_bytes());
    data.push(u8::from(admitted));
    instruction(
        program,
        vec![
            AccountMeta::new(*by, true),
            ro(config(program)),
            rw(maker(program, key)),
            rw(pool(program, key)),
            rw(margin(program, key)),
            ro(*mint),
            ro(*token_program),
            ro(SYSTEM_PROGRAM),
        ],
        data,
    )
}

/// SetRing, by the platform: the one address that may trade for members of a ring, or none. For
/// this ring it is the authority.
pub fn set_ring(program: &Pubkey, platform: &Pubkey, ring: Option<&Pubkey>) -> Instruction {
    let mut data = vec![5u8, u8::from(ring.is_some())];
    data.extend(ring.map_or([0u8; 32], |ring| ring.to_bytes()));
    instruction(
        program,
        vec![AccountMeta::new_readonly(*platform, true), rw(config(program))],
        data,
    )
}

/// FundPool, by anyone: `amount` from `source` into `key`'s pool.
pub fn fund_pool(
    program: &Pubkey,
    payer: &Pubkey,
    key: &Pubkey,
    source: &Pubkey,
    token_program: &Pubkey,
    amount: i64,
) -> Instruction {
    let mut data = vec![6u8];
    data.extend(amount.to_le_bytes());
    instruction(
        program,
        vec![
            AccountMeta::new_readonly(*payer, true),
            ro(config(program)),
            ro(maker(program, key)),
            rw(pool(program, key)),
            rw(*source),
            ro(*token_program),
        ],
        data,
    )
}

/// WithdrawPool, by the maker: `amount` from its pool to `destination`, a token account its key
/// holds, while what stays is at least what the pool must hold.
pub fn withdraw_pool(
    program: &Pubkey,
    key: &Pubkey,
    destination: &Pubkey,
    token_program: &Pubkey,
    amount: i64,
) -> Instruction {
    let mut data = vec![7u8];
    data.extend(amount.to_le_bytes());
    instruction(
        program,
        vec![
            AccountMeta::new_readonly(*key, true),
            ro(config(program)),
            ro(maker(program, key)),
            rw(pool(program, key)),
            rw(*destination),
            ro(*token_program),
        ],
        data,
    )
}

/// OpenMarket, by an admitted maker: its curve in a listed market, with its own fill settings.
pub fn open_market(program: &Pubkey, key: &Pubkey, id: MarketId, settings: &MakerSettings) -> Instruction {
    let mut data = vec![8u8];
    for value in [
        settings.convex_inventory,
        settings.slot_cap,
        settings.surge,
        settings.max_inventory,
    ] {
        data.extend(value.to_le_bytes());
    }
    instruction(
        program,
        vec![
            AccountMeta::new(*key, true),
            ro(config(program)),
            rw(terms(program, id)),
            rw(maker(program, key)),
            rw(market(program, key, id)),
            ro(SYSTEM_PROGRAM),
        ],
        data,
    )
}

/// PublishUpdate, by a maker: its next sequence, and an entry for each market named.
pub fn publish_update(
    program: &Pubkey,
    key: &Pubkey,
    sequence: u64,
    entries: &[(MarketId, Entry)],
) -> Result<Instruction> {
    ensure!(
        entries.len() <= usize::from(u8::MAX),
        "an update counts its entries in one byte"
    );
    let mut data = vec![9u8];
    data.extend(sequence.to_le_bytes());
    data.push(entries.len() as u8);
    let mut accounts = vec![AccountMeta::new_readonly(*key, true), rw(maker(program, key))];
    for (id, entry) in entries {
        data.extend(entry.fair.to_le_bytes());
        data.extend(entry.half_spread.to_le_bytes());
        data.extend(entry.slope.to_le_bytes());
        data.extend(entry.release_slot.to_le_bytes());
        data.extend(entry.release_window_slots.to_le_bytes());
        data.extend(entry.stale_after_slots.to_le_bytes());
        accounts.push(rw(market(program, key, *id)));
    }
    Ok(instruction(program, accounts, data))
}

/// What closing the whole of a position at `limit` moves, by the rules' own function: what the
/// member is paid, what goes to the maker's pool, the fee, and what that leaves to cross between
/// the ring's notes and the till. `terms` is the market's terms account as it stands and `fund`
/// what the insurance fund holds. The ring program works out the same before it calls the perps
/// program.
pub fn settle(held: &crate::Held, margin: u64, limit: i64, terms: &[u8], fund: u64) -> Result<Settled> {
    let listed = listed_of(terms).ok_or_else(|| anyhow::anyhow!("the account is not a market's terms"))?;
    let lots = i64::try_from(held.lots)?;
    let position = Position {
        lots: if held.sell { -lots } else { lots },
        entry: held.entry,
        margin: i64::try_from(margin)?,
        funding_entry: held.funding_entry,
    };
    whether_perps_ring::instructions::perps::settle(&position, limit, &listed, fund)
        .map_err(|error| anyhow::anyhow!("the rules do not close this position: {error}"))
}

/// What liquidating a position does, by the rules' own function at the market's mark: the size
/// closed, what stays open, the money, and what that leaves to cross between the ring's notes
/// and the till. `terms` is the market's terms account as it stands and `fund` what the
/// insurance fund holds. A position that is not below its maintenance margin is refused.
pub fn liquidation(held: &crate::Held, margin: u64, terms: &[u8], fund: u64) -> Result<Liquidation> {
    let listed = listed_of(terms).ok_or_else(|| anyhow::anyhow!("the account is not a market's terms"))?;
    let lots = i64::try_from(held.lots)?;
    let position = Position {
        lots: if held.sell { -lots } else { lots },
        entry: held.entry,
        margin: i64::try_from(margin)?,
        funding_entry: held.funding_entry,
    };
    whether_perps_ring::instructions::perps::liquidation(&position, &listed, fund)
        .map_err(|error| anyhow::anyhow!("the rules do not liquidate this position: {error}"))
}

/// What closing a winning position against its maker's short pool does, by the rules' own
/// function at the market's mark: the money, and what the till pays the ring's notes. `terms`
/// and `maker` are the market's terms account and the maker's account as they stand, `pool` what
/// the maker's pool holds and `fund` what the insurance fund holds. It is refused while the pool
/// is at or above the maker's floor, and for a position that is not winning.
pub fn reduction(
    held: &crate::Held,
    margin: u64,
    terms: &[u8],
    maker: &[u8],
    pool: u64,
    fund: u64,
) -> Result<Reduction> {
    let listed = listed_of(terms).ok_or_else(|| anyhow::anyhow!("the account is not a market's terms"))?;
    let totals = totals_of(maker).ok_or_else(|| anyhow::anyhow!("the account is not a maker"))?;
    let lots = i64::try_from(held.lots)?;
    let position = Position {
        lots: if held.sell { -lots } else { lots },
        entry: held.entry,
        margin: i64::try_from(margin)?,
        funding_entry: held.funding_entry,
    };
    whether_perps_ring::instructions::perps::reduction(&position, &listed, &totals, pool, fund)
        .map_err(|error| anyhow::anyhow!("the rules do not close this position against its maker's pool: {error}"))
}

/// The program's config account, decoded.
pub fn config_of(data: &[u8]) -> Result<Config> {
    ensure!(
        state::is_kind(data, state::KIND_CONFIG, Config::LEN),
        "the account is not the perps program's config"
    );
    Ok(Config::load(data))
}

/// A market's terms account, decoded.
pub fn terms_of(data: &[u8]) -> Result<TermsAccount> {
    ensure!(state::is_terms(data), "the account is not a market's terms");
    Ok(TermsAccount::load(data))
}

/// A maker's account, decoded.
pub fn maker_of(data: &[u8]) -> Result<Maker> {
    ensure!(state::is_maker(data), "the account is not a maker");
    Ok(Maker::load(data))
}

/// A maker market's account, decoded: one maker's curve in one market and tenor.
pub fn market_of(data: &[u8]) -> Result<MakerMarket> {
    ensure!(
        state::is_kind(data, state::KIND_MARKET, MakerMarket::LEN),
        "the account is not a maker market"
    );
    Ok(MakerMarket::load(data))
}

#[cfg(test)]
mod tests {
    use whether_perps_collateral::instruction::Instruction as Parsed;
    use whether_program_core::Side;

    use super::*;

    #[test]
    fn a_market_with_a_cap_is_read_and_its_curve_priced_with_the_cap() {
        // An index of a chain's own figures is listed with a floor and a cap, in terms eight
        // bytes longer than a weather market's. The maker's own account holds no cap: a quote
        // takes it from the terms, as every fill on chain does.
        let mut account = TermsAccount::load(&[0u8; TermsAccount::LEN]);
        (account.market, account.days) = (3, 7);
        (account.floor, account.cap) = (Some(4_100_000), Some(7_200_000));
        let mut capped = vec![0u8; TermsAccount::CAPPED];
        account.store(&mut capped);
        let read = terms_of(&capped).unwrap();
        assert_eq!((read.floor, read.cap), (Some(4_100_000), Some(7_200_000)));
        let mut plain = vec![0u8; TermsAccount::LEN];
        account.cap = None;
        account.store(&mut plain);
        assert_eq!(terms_of(&plain).unwrap().cap, None);
        assert!(terms_of(&capped[..204]).is_err());

        let market = MakerMarket::load(&[0u8; MakerMarket::LEN]);
        assert_eq!(market.state.settings.cap, None);
        assert_eq!(market.priced(&read).settings.cap, Some(7_200_000));
        assert_eq!(market.priced(&terms_of(&plain).unwrap()).settings.cap, None);
    }

    #[test]
    fn each_instruction_is_what_the_program_parses() {
        let program = Pubkey::new_from_array([3u8; 32]);
        let (platform, key) = (Pubkey::new_from_array([4u8; 32]), Pubkey::new_from_array([5u8; 32]));
        let id: MarketId = (7, 30);
        let listed = list_market(&program, &platform, id, 1_000_000, Some(-5), (9, 8));
        assert!(matches!(
            Parsed::parse(&listed.data),
            Ok(Parsed::ListMarket {
                market: 7,
                days: 30,
                point_value: 1_000_000,
                ..
            })
        ));
        assert_eq!(listed.accounts[2].pubkey, terms(&program, id));

        let ring = Pubkey::new_from_array([6u8; 32]);
        match Parsed::parse(&set_ring(&program, &platform, Some(&ring)).data) {
            Ok(Parsed::SetRing { ring: named }) => assert_eq!(named, Some(ring.to_bytes())),
            _ => panic!("SetRing does not parse"),
        }
        assert!(matches!(
            Parsed::parse(&set_ring(&program, &platform, None).data),
            Ok(Parsed::SetRing { ring: None })
        ));

        let update = publish_update(
            &program,
            &key,
            3,
            &[(
                id,
                Entry {
                    fair: 100,
                    half_spread: 2,
                    slope: 1,
                    release_slot: 0,
                    release_window_slots: 0,
                    stale_after_slots: 0,
                },
            )],
        )
        .unwrap();
        assert!(matches!(
            Parsed::parse(&update.data),
            Ok(Parsed::PublishUpdate { sequence: 3, .. })
        ));
        assert_eq!(update.accounts[2].pubkey, market(&program, &key, id));
        assert!(matches!(
            Parsed::parse(&fund_pool(&program, &platform, &key, &ring, &ring, 77).data),
            Ok(Parsed::FundPool { amount: 77 })
        ));
        let taken = withdraw_pool(&program, &key, &ring, &ring, 78);
        assert!(matches!(
            Parsed::parse(&taken.data),
            Ok(Parsed::WithdrawPool { amount: 78 })
        ));
        assert!(taken.accounts[0].is_signer && taken.accounts[0].pubkey == key);
        assert_eq!(taken.accounts[3].pubkey, pool(&program, &key));
        // the ring's own call is the program's TradeRing
        let asked = whether_perps_ring::instructions::perps::Opening {
            sell: false,
            lots: 3_000,
            limit: 100_010_000,
            sequence: 1,
        };
        assert!(matches!(
            Parsed::parse(&asked.data()),
            Ok(Parsed::TradeRing {
                side: Side::Buy,
                lots: 3_000,
                limit_price: Some(100_010_000),
                expected_sequence: Some(1),
            })
        ));
    }
}
