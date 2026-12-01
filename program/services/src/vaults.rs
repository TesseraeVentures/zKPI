//! What runs beside `program/vaults` (`docs/zkpi_vaults.md`): the strategy vaults on the
//! perps program with collateral.
//!
//! - [`Vaults`]: the program's addresses and instructions, and [`read`], what it holds with
//!   what each vault holds in the perps program, in two requests.
//! - [`Seen`]: one vault as it stands, valued as the program values it: its cash and each
//!   position at its market's index, never at the mark.
//! - [`pass`]: the crank. It settles a vault whose settlement epoch has come, pays each
//!   holding the settlement dealt, gathers what was paid into another account of the vault's,
//!   and trades the vault toward its rule's target in steps the maker's curve fills within a
//!   hundredth of the index. Every instruction it sends is one anyone may send: its key pays
//!   the fees and signs for nothing else.
//! - [`Api`]: what a depositor's browser talks to. It reads the vaults for the page and
//!   prepares a deposit, a cancel or a withdrawal as a transaction the depositor's own key
//!   has still to sign, with the service's key as the payer of its fee.
//!
//! Like the rest of this crate it sends to Solana devnet or to a local validator and to
//! nothing else, and the keys it signs with are files its operator names. Every token is a
//! test token worth nothing, and every position here is public.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

use base64::Engine;
use maker_log::sha256_hex;
use maker_run::http::{Request, Response};
use serde_json::{json, Value};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_message::Message;
use solana_signature::Signature;
use solana_signer::Signer;
use solana_transaction::Transaction;
use whether_perps_collateral::state::{
    self as perps_state, Maker, MakerMarket, PositionAccount, TermsAccount, KIND_MARKET,
    KIND_POSITION,
};
use whether_program_core::collateral::{self, Cover, Position};
use whether_program_core::vault::{self as rules, Rule, MAX_MARKETS};
use whether_program_core::{Market, Order, Side};
use whether_vaults::instruction::{Instruction as Step, Made};
use whether_vaults::processor::{BPF_LOADER_UPGRADEABLE_ID, SYSTEM_PROGRAM_ID};
use whether_vaults::state::{
    is_kind, Config, Holding, Vault, AUTHORITY_SEED, CASH_SEED, CONFIG_SEED, HOLDING_SEED,
    KIND_CONFIG, KIND_HOLDING, KIND_VAULT, VAULT_SEED, WAITING_SEED,
};

use crate::chain::Chain;
use crate::client::{token_balance, Id, Program, Snapshot};
use crate::registry::Registry;
use crate::relayer::{
    create_token_account, lamports_transfer, rent_for, token_account, RENT_SYSVAR,
};
use crate::Res;

/// Where the cluster keeps its clock: the slot, and the time a settlement epoch is counted in.
const CLOCK_SYSVAR: &str = "SysvarC1ock11111111111111111111111111111111";

fn ro(address: Address) -> AccountMeta {
    AccountMeta::new_readonly(address, false)
}
fn rw(address: Address) -> AccountMeta {
    AccountMeta::new(address, false)
}
fn signer(address: Address) -> AccountMeta {
    AccountMeta::new_readonly(address, true)
}
fn payer(address: Address) -> AccountMeta {
    AccountMeta::new(address, true)
}

// ─── the program's addresses and instructions ────────────────────────────────

/// One deployment of the vault program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vaults {
    pub id: Address,
}

impl Vaults {
    fn pda(&self, seeds: &[&[u8]]) -> Address {
        Address::find_program_address(seeds, &self.id).0
    }

    pub fn program_data(&self) -> Address {
        Address::find_program_address(&[self.id.as_ref()], &BPF_LOADER_UPGRADEABLE_ID).0
    }
    pub fn config(&self) -> Address {
        self.pda(&[CONFIG_SEED])
    }
    pub fn vault(&self, number: u16) -> Address {
        self.pda(&[VAULT_SEED, &number.to_le_bytes()])
    }
    pub fn authority(&self, vault: &Address) -> Address {
        self.pda(&[AUTHORITY_SEED, vault.as_ref()])
    }
    pub fn cash(&self, vault: &Address) -> Address {
        self.pda(&[CASH_SEED, vault.as_ref()])
    }
    pub fn waiting(&self, vault: &Address) -> Address {
        self.pda(&[WAITING_SEED, vault.as_ref()])
    }
    pub fn holding(&self, vault: &Address, owner: &Address) -> Address {
        self.pda(&[HOLDING_SEED, vault.as_ref(), owner.as_ref()])
    }

    fn instruction(&self, accounts: Vec<AccountMeta>, step: &Step) -> Instruction {
        Instruction {
            program_id: self.id,
            accounts,
            data: step.encode(),
        }
    }

    /// Signed by the program's upgrade authority, once: the platform, and the perps program
    /// vaults trade on.
    pub fn initialize(
        &self,
        authority: &Address,
        platform: &Address,
        perps: &Address,
    ) -> Instruction {
        self.instruction(
            vec![
                payer(*authority),
                rw(self.config()),
                ro(self.program_data()),
                ro(SYSTEM_PROGRAM_ID),
            ],
            &Step::Initialize {
                platform: platform.to_bytes(),
                perps: perps.to_bytes(),
            },
        )
    }

    /// Signed by the platform: a vault with its rule, its markets and its numbers. `perps` is
    /// the perps program the vault program was initialized with, and `mint` and
    /// `token_program` are that program's own.
    pub fn create(
        &self,
        platform: &Address,
        perps: &Program,
        mint: &Address,
        token_program: &Address,
        made: &Made,
    ) -> Instruction {
        let vault = self.vault(made.number);
        let mut accounts = vec![
            payer(*platform),
            ro(self.config()),
            rw(vault),
            rw(self.authority(&vault)),
            rw(self.cash(&vault)),
            rw(self.waiting(&vault)),
            ro(*mint),
            ro(*token_program),
            ro(SYSTEM_PROGRAM_ID),
            ro(perps.config()),
            ro(perps.maker(&Address::new_from_array(made.maker))),
        ];
        let count = usize::from(made.count).min(MAX_MARKETS);
        accounts.extend(made.markets[..count].iter().map(|id| ro(perps.terms(*id))));
        self.instruction(accounts, &Step::Create(*made))
    }

    /// Signed by the depositor: `amount` of their test USDC into the vault's waiting account.
    /// A first deposit makes the holding, at the depositor's cost.
    pub fn ask_deposit(
        &self,
        depositor: &Address,
        vault: &Address,
        source: &Address,
        token_program: &Address,
        amount: i64,
    ) -> Instruction {
        self.instruction(
            vec![
                payer(*depositor),
                rw(*vault),
                rw(self.holding(vault, depositor)),
                rw(*source),
                rw(self.waiting(vault)),
                ro(*token_program),
                ro(SYSTEM_PROGRAM_ID),
            ],
            &Step::AskDeposit { amount },
        )
    }

    /// Signed by the depositor: the whole deposit that waits, back to their own tokens.
    pub fn cancel_deposit(
        &self,
        depositor: &Address,
        vault: &Address,
        destination: &Address,
        token_program: &Address,
    ) -> Instruction {
        self.instruction(
            vec![
                signer(*depositor),
                rw(*vault),
                rw(self.holding(vault, depositor)),
                ro(self.authority(vault)),
                rw(self.waiting(vault)),
                rw(*destination),
                ro(*token_program),
            ],
            &Step::CancelDeposit,
        )
    }

    /// Signed by the depositor: the shares marked to be paid out at the next settlement, in
    /// place of any marked before.
    pub fn ask_withdraw(&self, depositor: &Address, vault: &Address, shares: i64) -> Instruction {
        self.instruction(
            vec![
                signer(*depositor),
                rw(*vault),
                rw(self.holding(vault, depositor)),
            ],
            &Step::AskWithdraw { shares },
        )
    }

    /// Anyone's: the vault's settlement, with its cash and each market's terms and position.
    pub fn settle(&self, vault: &Address, state: &Vault) -> Instruction {
        let mut accounts = vec![rw(*vault), ro(self.cash(vault))];
        for slot in state.markets() {
            accounts.push(ro(Address::new_from_array(slot.terms)));
            accounts.push(ro(Address::new_from_array(slot.position)));
        }
        self.instruction(accounts, &Step::Settle)
    }

    /// Anyone's: a trade of `lots` on `side` in the market at `place`, toward the rule's
    /// target, and the position's margin brought to 1x. With no lots, the margin alone.
    pub fn rebalance(
        &self,
        vault: &Address,
        state: &Vault,
        place: u8,
        side: Side,
        lots: i64,
    ) -> Res<Instruction> {
        let slot = state
            .markets()
            .get(usize::from(place))
            .ok_or(format!("the vault has no market at place {place}"))?;
        let perps = Program {
            id: Address::new_from_array(state.perps),
        };
        let (maker, authority) = (Address::new_from_array(state.maker), self.authority(vault));
        let id: Id = (slot.market, slot.days);
        Ok(self.instruction(
            vec![
                rw(*vault),
                rw(authority),
                rw(self.cash(vault)),
                ro(perps.id),
                ro(perps.config()),
                rw(Address::new_from_array(slot.terms)),
                rw(perps.maker(&maker)),
                rw(perps.market(&maker, id)),
                rw(Address::new_from_array(slot.position)),
                rw(perps.pool(&maker)),
                rw(perps.margin(&maker)),
                rw(perps.insurance()),
                rw(perps.treasury()),
                ro(Address::new_from_array(state.token_program)),
                ro(SYSTEM_PROGRAM_ID),
                ro(perps.tag(&maker, &authority)),
                rw(perps.limits(&maker, id)),
            ],
            &Step::Rebalance { place, side, lots },
        ))
    }

    /// Anyone's: what the last settlement dealt one holding, into its owner's own tokens.
    pub fn pay(
        &self,
        vault: &Address,
        owner: &Address,
        destination: &Address,
        token_program: &Address,
    ) -> Instruction {
        self.instruction(
            vec![
                rw(*vault),
                rw(self.holding(vault, owner)),
                ro(self.authority(vault)),
                rw(self.cash(vault)),
                rw(self.waiting(vault)),
                rw(*destination),
                ro(*token_program),
            ],
            &Step::Pay,
        )
    }

    /// Anyone's: what another token account of the vault's authority holds, into its cash.
    pub fn collect(
        &self,
        vault: &Address,
        source: &Address,
        token_program: &Address,
    ) -> Instruction {
        self.instruction(
            vec![
                ro(*vault),
                ro(self.authority(vault)),
                rw(self.cash(vault)),
                rw(*source),
                ro(*token_program),
            ],
            &Step::Collect,
        )
    }
}

/// A rule by the name a person writes it with.
pub fn rule_named(name: &str) -> Res<Rule> {
    match name {
        "yield-lock" => Ok(Rule::YieldLock),
        "basket" => Ok(Rule::Basket),
        other => Err(format!(
            "`{other}` is not a rule: it is yield-lock or basket"
        )),
    }
}

/// A rule's name, as [`rule_named`] reads it.
pub fn rule_name(rule: Rule) -> &'static str {
    match rule {
        Rule::YieldLock => "yield-lock",
        Rule::Basket => "basket",
    }
}

/// What the vault program's refusal means, from the chain's own words for it. The perps
/// program's refusal of a fill past the limit comes back under its own code.
pub fn refusal_words(error: &str) -> String {
    let code = error
        .split("Custom")
        .nth(1)
        .map(|rest| {
            rest.chars()
                .skip_while(|letter| !letter.is_ascii_digit())
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        })
        .and_then(|digits| digits.parse::<u32>().ok());
    let words = match code {
        Some(801) => "an account is not the one the vault names",
        Some(805) => "the amount or the number of shares is not one the holding has",
        Some(806) => "the vault has already settled in this epoch",
        Some(807) => "a request the last settlement dealt has not been paid yet",
        Some(808) => "nothing of this holding waits on the last settlement",
        Some(809) => "no deposit of this holding waits",
        Some(810) => "the rule does not give a trade of this side and size",
        Some(811) => "there is nothing to move",
        Some(812) => "the vault's cash is short: a rebalance frees margin first",
        Some(813) => "a market's terms are not published, so it has no index",
        Some(814) => "a market's terms are older than the vault takes",
        Some(816) => "the deposit is below the least the vault takes",
        Some(code) if code == whether_perps_collateral::PerpsError::LimitPrice as u32 => {
            "the maker's curve fills it more than a hundredth from the index"
        }
        _ => return error.to_string(),
    };
    words.to_string()
}

// ─── what the program holds ──────────────────────────────────────────────────

/// One market of a vault, as the perps program holds it.
#[derive(Debug, Clone, Copy)]
pub struct Leg {
    pub market: u16,
    pub days: u16,
    /// The target the vault's account keeps: the last settlement's, or the last rebalance's
    /// for a rule that follows the value.
    pub kept_target: i64,
    /// The market's terms, once the perps program has them.
    pub terms: Option<TermsAccount>,
    /// The vault's position, if it holds one.
    pub held: Option<Position>,
    /// The maker's curve in the market, as a fill prices against it.
    pub curve: Option<Market>,
}

impl Leg {
    /// The market's index and what a lot pays for one unit of it, once its terms are
    /// published. The index is the platform's reference, never the mark.
    pub fn index(&self) -> Option<(i64, i64)> {
        self.terms
            .filter(|terms| terms.terms_slot != 0)
            .map(|terms| (terms.published.reference_fair, terms.point_value))
    }

    pub fn lots(&self) -> i64 {
        self.held.map_or(0, |held| held.lots)
    }

    /// What the position holds at the index: its margin and what it has made there, and
    /// never less than nothing. Nothing with no position. `None` with a position and no
    /// index to value it at.
    pub fn equity(&self) -> Option<i64> {
        let Some(held) = self.held else {
            return Some(0);
        };
        let terms = self.terms.filter(|terms| terms.terms_slot != 0)?;
        collateral::equity(
            &held,
            terms.published.reference_fair,
            terms.funding_index,
            &terms.terms(),
        )
        .ok()
        .map(|equity| equity.max(0))
    }

    /// What the position is worth at the index: its size at 1x.
    pub fn notional(&self) -> Option<i64> {
        let (index, point_value) = self.index()?;
        rules::notional(self.lots(), index, point_value).ok()
    }
}

/// One vault as it stands: its account, its two token accounts and its markets.
#[derive(Debug, Clone)]
pub struct Seen {
    pub address: Address,
    pub vault: Vault,
    /// What its cash and its waiting account hold.
    pub cash: i64,
    pub waiting: i64,
    /// The maker it trades, and what that maker's pool holds.
    pub maker: Option<Maker>,
    pub pool: i64,
    pub legs: Vec<Leg>,
}

impl Seen {
    pub fn rule(&self) -> Option<Rule> {
        Rule::from_code(self.vault.rule)
    }

    /// The cash that is not set aside for the shares the last settlement burned.
    pub fn free(&self) -> i64 {
        self.cash.saturating_sub(self.vault.owed_out)
    }

    /// What the vault is worth to its shares now: its free cash and each position at its
    /// index. `None` while a position has no index to be valued at.
    pub fn value(&self) -> Option<i64> {
        let mut value = self.free() as i128;
        for leg in &self.legs {
            value += leg.equity()? as i128;
        }
        i64::try_from(value).ok()
    }

    /// The position the rule gives the market at `place` now, as `Rebalance` works it out:
    /// for a rule that follows the value, from the vault's free cash and what the position
    /// holds. For a standing target, the settlement's, as far as the vault can pay.
    pub fn target(&self, place: usize) -> Option<i64> {
        let (rule, leg) = (self.rule()?, self.legs.get(place)?);
        let (index, point_value) = leg.index()?;
        let means = self.free().saturating_add(leg.equity()?);
        if rule.follows_value() {
            rules::target(rule, means, self.legs.len(), index, point_value).ok()
        } else {
            let affordable = rules::lots_at_1x(means, index, point_value).ok()?;
            Some(rules::within_means(leg.kept_target, leg.lots(), affordable))
        }
    }

    /// What a rebalance with no lots would move between the cash and the margin of the
    /// market at `place`: more than nothing into the margin, less out of it.
    pub fn margin_step(&self, place: usize) -> i64 {
        let Some(leg) = self.legs.get(place).filter(|leg| leg.held.is_some()) else {
            return 0;
        };
        match (leg.equity(), leg.notional()) {
            (Some(equity), Some(notional)) => rules::margin_move(self.free(), equity, notional),
            _ => 0,
        }
    }

    /// Why the vault cannot be valued at `slot`, if it cannot: a market with no terms
    /// published, or with terms older than the vault takes.
    pub fn stale(&self, slot: u64) -> Option<String> {
        for leg in &self.legs {
            let Some(terms) = leg.terms.filter(|terms| terms.terms_slot != 0) else {
                return Some(format!(
                    "market {} at {} days has no terms published",
                    leg.market, leg.days
                ));
            };
            let age = slot.saturating_sub(terms.terms_slot);
            if self.vault.max_age_slots != 0 && age > self.vault.max_age_slots {
                return Some(format!(
                    "the terms of market {} at {} days are {age} slots old, and the vault \
                     takes {} at most",
                    leg.market, leg.days, self.vault.max_age_slots
                ));
            }
        }
        None
    }

    /// When the vault may next settle, in seconds since 1970 on the cluster's clock: the
    /// start of the settlement epoch after the one it last settled in.
    pub fn next_settlement(&self) -> i64 {
        self.vault
            .settled_epoch
            .saturating_add(1)
            .saturating_mul(self.vault.period)
    }

    /// Whether a settlement epoch has begun since the vault last settled.
    pub fn due(&self, time: i64) -> bool {
        rules::epoch(time, self.vault.period).is_ok_and(|epoch| epoch > self.vault.settled_epoch)
    }

    /// Whether the maker's pool lets a trade add to its exposure: the perps program's own
    /// test before a fill.
    fn reduce_only(&self) -> bool {
        self.maker.is_none_or(|maker| {
            let cover = Cover {
                required: maker.required_total,
                floor: maker.floor_total,
            };
            !maker.admitted || !cover.may_add_exposure(self.pool)
        })
    }
}

/// What the vault program holds, and what each vault holds in the perps program, as of one
/// reading.
#[derive(Debug, Clone, Default)]
pub struct Reading {
    pub config: Option<Config>,
    /// The vaults, by number.
    pub vaults: Vec<Seen>,
    /// Every holding, by vault and owner.
    pub holdings: Vec<(Address, Holding)>,
    /// The cluster's slot and time.
    pub slot: u64,
    pub time: i64,
}

impl Reading {
    pub fn vault(&self, number: u16) -> Option<&Seen> {
        self.vaults.iter().find(|seen| seen.vault.number == number)
    }

    /// The holdings of one vault.
    pub fn holdings_of<'a>(&'a self, vault: &'a Address) -> impl Iterator<Item = &'a Holding> {
        self.holdings
            .iter()
            .map(|(_, holding)| holding)
            .filter(|holding| holding.vault == vault.to_bytes())
    }
}

fn i64_at(data: &[u8], at: usize) -> Option<i64> {
    data.get(at..at + 8)
        .and_then(|bytes| bytes.try_into().ok())
        .map(i64::from_le_bytes)
}

/// Everything the vault program owns, in one request, and then every account of the perps
/// program and the token program its vaults name, with the cluster's clock, in a second.
pub fn read(chain: &mut dyn Chain, vaults: &Vaults) -> Res<Reading> {
    let mut reading = Reading::default();
    let mut found: Vec<(Address, Vault)> = Vec::new();
    for (address, data) in chain.owned(&vaults.id)? {
        if is_kind(&data, KIND_CONFIG, Config::LEN) {
            if address == vaults.config() {
                reading.config = Some(Config::load(&data));
            }
        } else if is_kind(&data, KIND_VAULT, Vault::LEN) {
            let vault = Vault::load(&data);
            if address == vaults.vault(vault.number) {
                found.push((address, vault));
            }
        } else if is_kind(&data, KIND_HOLDING, Holding::LEN) {
            reading.holdings.push((address, Holding::load(&data)));
        }
    }
    found.sort_by_key(|(_, vault)| vault.number);
    reading
        .holdings
        .sort_by_key(|(_, holding)| (holding.vault, holding.owner));

    // the clock, and for each vault: its cash, its waiting account, its maker and the
    // maker's pool, and for each market its terms, the vault's position and the maker's curve
    let mut asked = vec![crate::cli::address(CLOCK_SYSVAR)?];
    for (address, vault) in &found {
        let perps = Program {
            id: Address::new_from_array(vault.perps),
        };
        let maker = Address::new_from_array(vault.maker);
        asked.extend([
            vaults.cash(address),
            vaults.waiting(address),
            perps.maker(&maker),
            perps.pool(&maker),
        ]);
        for slot in vault.markets() {
            asked.extend([
                Address::new_from_array(slot.terms),
                Address::new_from_array(slot.position),
                perps.market(&maker, (slot.market, slot.days)),
            ]);
        }
    }
    let mut answered = chain.accounts(&asked)?.into_iter();
    let mut next = || answered.next().flatten();
    let clock = next().ok_or("the chain has no clock")?;
    reading.slot = i64_at(&clock.data, 0).ok_or("the chain's clock is not one")? as u64;
    reading.time = i64_at(&clock.data, 32).ok_or("the chain's clock is not one")?;
    for (address, vault) in found {
        let perps = Address::new_from_array(vault.perps);
        let authority = vaults.authority(&address);
        let balance = |account: Option<crate::chain::Account>| -> i64 {
            account
                .and_then(|account| token_balance(&account.data).ok())
                .unwrap_or(0)
        };
        let (cash, waiting) = (balance(next()), balance(next()));
        let maker = next()
            .filter(|account| account.owner == perps && perps_state::is_maker(&account.data))
            .map(|account| Maker::load(&account.data));
        let pool = balance(next());
        let mut legs = Vec::new();
        for slot in vault.markets() {
            let terms = next()
                .filter(|account| account.owner == perps && perps_state::is_terms(&account.data))
                .map(|account| TermsAccount::load(&account.data));
            // the position is read at the address the vault keeps for it, and counts only
            // if it is the authority's own: nothing else is the vault's
            let held = next()
                .filter(|account| {
                    account.owner == perps
                        && perps_state::is_kind(&account.data, KIND_POSITION, PositionAccount::LEN)
                })
                .map(|account| PositionAccount::load(&account.data))
                .filter(|position| position.trader == authority.to_bytes())
                .and_then(|position| position.held());
            let curve = next()
                .filter(|account| {
                    account.owner == perps
                        && perps_state::is_kind(&account.data, KIND_MARKET, MakerMarket::LEN)
                })
                .map(|account| MakerMarket::load(&account.data))
                .zip(terms)
                .map(|(market, terms)| market.priced(&terms));
            legs.push(Leg {
                market: slot.market,
                days: slot.days,
                kept_target: slot.target,
                terms,
                held,
                curve,
            });
        }
        reading.vaults.push(Seen {
            address,
            vault,
            cash,
            waiting,
            maker,
            pool,
            legs,
        });
    }
    Ok(reading)
}

/// The token account a holder is paid into: the one the associated token program gives them
/// where it is there, and otherwise any they hold of the mint. `None` if they hold none.
pub fn tokens_of(
    chain: &mut dyn Chain,
    owner: &Address,
    mint: &Address,
    token_program: &Address,
) -> Res<Option<Address>> {
    let usual = token_account(owner, mint, token_program);
    if chain.account(&usual)?.is_some() {
        return Ok(Some(usual));
    }
    Ok(chain.token_accounts(owner, mint)?.into_iter().next())
}

// ─── what the set-up tool says ───────────────────────────────────────────────

/// Money in whole units with two places, from raw.
pub fn money(raw: i64) -> String {
    format!(
        "{}{}.{:02}",
        if raw < 0 { "-" } else { "" },
        raw.unsigned_abs() / 1_000_000,
        raw.unsigned_abs() % 1_000_000 / 10_000
    )
}

/// A size in lots with three places, from thousandths.
pub fn lots_text(thousandths: i64) -> String {
    format!(
        "{}{}.{:03}",
        if thousandths < 0 { "-" } else { "" },
        thousandths.unsigned_abs() / 1_000,
        thousandths.unsigned_abs() % 1_000
    )
}

/// A price with six places, from millionths.
pub fn price_text(millionths: i64) -> String {
    format!(
        "{}{}.{:06}",
        if millionths < 0 { "-" } else { "" },
        millionths.unsigned_abs() / 1_000_000,
        millionths.unsigned_abs() % 1_000_000
    )
}

/// What a cap buys at each market's index now, and whether the maker takes that much: the
/// lines to say, or why the vault is not made.
pub fn cap_fits(
    snapshot: &Snapshot,
    perps: &Program,
    maker: &Address,
    rule: Rule,
    cap: i64,
    ids: &[Id],
) -> Res<Vec<String>> {
    let mut lines = Vec::new();
    let part = match rule {
        Rule::YieldLock => cap,
        Rule::Basket => cap / ids.len() as i64,
    };
    for id in ids {
        let name = format!("market {} at {} days", id.0, id.1);
        let terms = snapshot
            .terms_of(*id)
            .filter(|terms| terms.terms_slot != 0)
            .ok_or(format!("{name} has no terms published: it has no index"))?;
        let market = snapshot
            .markets
            .iter()
            .find(|(address, _)| *address == perps.market(maker, *id))
            .map(|(_, market)| market)
            .ok_or(format!("the maker has not opened {name}"))?;
        let (index, point_value) = (terms.published.reference_fair, terms.point_value);
        let buys = rules::lots_at_1x(part, index, point_value)
            .map_err(|error| format!("{name}: {error:?}"))?;
        let a_lot = (index as i128 * point_value as i128 / 1_000_000) as i64;
        let most = market.state.settings.max_inventory;
        lines.push(format!(
            "{name}: the index is {}, so a lot is worth {} and {} buys {} lots at 1x. The \
             maker takes {} lots net there.",
            price_text(index),
            money(a_lot),
            money(part),
            lots_text(buys),
            lots_text(most)
        ));
        if buys > most {
            return Err(format!(
                "{}\nthe cap is too large for {name}: lower it, or have the maker take more",
                lines.join("\n")
            ));
        }
    }
    Ok(lines)
}

fn shown_vault(reading: &Reading, seen: &Seen) -> Vec<String> {
    let vault = &seen.vault;
    let mut lines = vec![format!(
        "vault {} at {}: {}, a cap of {}, a least deposit of {}, a period of {} seconds, \
         terms no older than {} slots, against the maker {}",
        vault.number,
        seen.address,
        seen.rule()
            .map_or("a rule this tool does not know", rule_name),
        money(vault.cap),
        money(vault.min_deposit),
        vault.period,
        vault.max_age_slots,
        Address::new_from_array(vault.maker)
    )];
    lines.push(format!(
        "  {} shares in issue, worth {} millionths of a raw unit each at settlement {}; it \
         may settle again from {} on the cluster's clock, which reads {}",
        vault.shares,
        vault.value_per_share,
        vault.settlements,
        seen.next_settlement(),
        reading.time
    ));
    lines.push(format!(
        "  cash {}, of which {} is set aside; {} waits to come in and {} shares are marked \
         to go out, in {} request(s), {} of them dealt and not paid",
        money(seen.cash),
        money(vault.owed_out),
        money(vault.waiting_in),
        vault.asked_out,
        vault.requests,
        vault.unsettled
    ));
    for (place, leg) in seen.legs.iter().enumerate() {
        let index = leg
            .index()
            .map_or("no index yet".to_string(), |(index, _)| {
                format!("index {}", price_text(index))
            });
        lines.push(format!(
            "  market {} at {} days: {index}, holds {} lots with {} at the index, target {}",
            leg.market,
            leg.days,
            lots_text(leg.lots()),
            leg.equity().map_or("nothing known".to_string(), money),
            seen.target(place)
                .map_or("not known".to_string(), |target| lots_text(target)
                    + " lots")
        ));
    }
    lines.push(match seen.value() {
        Some(value) => format!(
            "  worth {} at the index now, held by {} holding(s)",
            money(value),
            reading
                .holdings_of(&seen.address)
                .filter(|holding| holding.shares > 0)
                .count()
        ),
        None => "  it cannot be valued: a position has no index".to_string(),
    });
    lines
}

pub fn shown(reading: &Reading) -> String {
    let Some(config) = &reading.config else {
        return "the program is not initialized".into();
    };
    let mut lines = vec![format!(
        "platform {}, trading on the perps program {}",
        Address::new_from_array(config.platform),
        Address::new_from_array(config.perps)
    )];
    for seen in &reading.vaults {
        lines.extend(shown_vault(reading, seen));
    }
    lines.push(format!(
        "{} vault(s), {} holding(s)",
        reading.vaults.len(),
        reading.holdings.len()
    ));
    lines.join("\n")
}

// ─── the crank ───────────────────────────────────────────────────────────────

/// A vault trades toward its rule's target at a moment chosen at random within this long
/// after a settlement, or after its index has moved: two hours, in seconds.
pub const WINDOW_SECS: u64 = 7_200;
/// The chain is read whole at least this often, whatever it says of itself.
pub const READ_AT_LEAST_MS: u64 = 3_600_000;
/// What the chain refused is tried again after this long.
pub const TRY_AGAIN_MS: u64 = 300_000;
/// The most transactions one pass sends for one vault. The next pass goes on.
pub const MOST_STEPS: usize = 12;
/// A gap between a position and its target smaller than this is left: a hundredth of a
/// lot, in thousandths. A position whose target is nothing is closed whole.
pub const DUST: i64 = 10;

/// What a vault's trade was last planned for, and when it is due.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Plan {
    /// The vault's count of settlements, and for a rule that follows the value the slot each
    /// market's terms were published in: a new one of either is a new plan.
    seen: (u64, [u64; MAX_MARKETS]),
    /// When the vault trades, on the pass's clock. `None` once it has.
    trade_at: Option<u64>,
}

/// What a keeper carries from one pass to the next.
#[derive(Debug, Default)]
pub struct Watch {
    /// The newest transaction that named the vault program when the chain was last read and
    /// left with nothing to do. `None` until there is such a reading.
    settled: Option<Option<String>>,
    /// When the chain is read whatever it says, on the clock `pass` is given.
    read_by: u64,
    /// What was refused, and when each may be tried again.
    refused: BTreeMap<String, u64>,
    plans: BTreeMap<[u8; 32], Plan>,
}

impl Watch {
    /// Whether the last reading of the chain left nothing to do.
    pub fn settled(&self) -> bool {
        self.settled.is_some()
    }

    /// When the vault at `address` is next to trade, on the pass's clock, if it is.
    pub fn trade_at(&self, address: &Address) -> Option<u64> {
        self.plans
            .get(&address.to_bytes())
            .and_then(|plan| plan.trade_at)
    }
}

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Did {
    /// Whether the pass read the chain. A pass that did not found it unchanged.
    pub read: bool,
    pub settled: usize,
    pub paid: usize,
    pub collected: usize,
    pub trades: usize,
    /// Margins put right with no trade: brought to 1x, or freed for what a settlement owes.
    pub margins: usize,
    /// What the chain refused or could not be asked for, and why.
    pub failed: Vec<String>,
}

impl Did {
    /// Whether the pass sent nothing and was refused nothing.
    pub fn idle(&self) -> bool {
        self.settled + self.paid + self.collected + self.trades + self.margins == 0
            && self.failed.is_empty()
    }

    pub fn line(&self) -> String {
        format!(
            "settled {}, holdings paid {}, collected {}, trades {}, margins put right {}, refused {}",
            self.settled,
            self.paid,
            self.collected,
            self.trades,
            self.margins,
            self.failed.len()
        )
    }
}

/// A number below `below`, from the operating system's own randomness: the standard
/// library seeds each hasher's keys from it. Nothing if `below` is nothing.
pub fn random_below(below: u64) -> u64 {
    use std::hash::{BuildHasher, Hasher};
    if below == 0 {
        return 0;
    }
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(below);
    hasher.finish() % below
}

/// The most of `gap` lots the maker's curve would fill on `side` now at an average price
/// inside `limit`, by the perps program's own fill rule. Nothing if no size fills.
pub fn largest_fill(
    curve: &Market,
    slot: u64,
    side: Side,
    gap: i64,
    limit: i64,
    position: i64,
    reduce_only: bool,
) -> i64 {
    let fills = |lots: i64| -> Option<i64> {
        let order = Order {
            side,
            lots,
            limit_price: Some(limit),
            expected_sequence: None,
            position,
        };
        let mut moved = *curve;
        collateral::fill(&mut moved, slot, &order, reduce_only)
            .ok()
            .map(|filled| filled.lots.min(lots))
    };
    if gap <= 0 {
        return 0;
    }
    if let Some(filled) = fills(gap) {
        return filled;
    }
    // the average price worsens with the size: the largest size that fills is found by
    // halving. `low` fills, or is nothing, and `high` does not.
    let (mut low, mut high) = (0i64, gap);
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if fills(middle).is_some() {
            low = middle;
        } else {
            high = middle;
        }
    }
    if low == 0 {
        0
    } else {
        fills(low).unwrap_or(0)
    }
}

/// One thing the crank may send for a vault.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Settle,
    /// The margin of the market at this place gives up what the cash is short of.
    Free(u8),
    Pay(Address),
    Collect(Address),
    Trade(u8, Side, i64),
    /// The margin of the market at this place is brought to 1x.
    Margin(u8),
}

fn market_words(leg: &Leg) -> String {
    format!("market {} at {} days", leg.market, leg.days)
}

/// The vault's markets in the order they are traded: one to be sold down before one to be
/// bought with what the sale frees.
fn trade_order(seen: &Seen) -> Vec<(usize, i64, i64)> {
    let mut order: Vec<(usize, i64, i64)> = seen
        .legs
        .iter()
        .enumerate()
        .filter_map(|(place, leg)| Some((place, leg.lots(), seen.target(place)?)))
        .collect();
    order.sort_by_key(|(place, current, target)| {
        (target.unsigned_abs() >= current.unsigned_abs(), *place)
    });
    order
}

/// What the crank does next for one vault, if anything, and what it was that was passed
/// over. `strays` are the authority's token accounts that hold something to collect.
fn decide(
    reading: &Reading,
    seen: &Seen,
    strays: &[Address],
    watch: &mut Watch,
    now_ms: u64,
    said: &mut Vec<String>,
) -> Option<(String, Action)> {
    let name = format!("vault {}", seen.vault.number);
    let allowed = |watch: &Watch, what: &str| !watch.refused.contains_key(what);
    let again = now_ms.saturating_add(TRY_AGAIN_MS);

    // 1. every holding the last settlement dealt is paid, the cash freed for it first
    let due: Vec<&Holding> = reading
        .holdings_of(&seen.address)
        .filter(|holding| holding.due(seen.vault.settlements))
        .collect();
    if !due.is_empty() {
        if seen.free() < 0 {
            let fullest = seen
                .legs
                .iter()
                .enumerate()
                .filter_map(|(place, leg)| Some((leg.held?.margin, place)))
                .max();
            if let Some((_, place)) = fullest {
                let what = format!("{name}: the margin freed for what the settlement owes");
                if allowed(watch, &what) {
                    return Some((what, Action::Free(place as u8)));
                }
            }
        }
        for holding in due {
            let owner = Address::new_from_array(holding.owner);
            let what = format!("{name}: the payment of {owner}");
            if allowed(watch, &what) {
                return Some((what, Action::Pay(owner)));
            }
        }
    }

    // 2. the settlement, once its epoch has come and the one before is paid
    let anyone = seen.vault.shares > 0 || seen.vault.requests > 0;
    if anyone && seen.due(reading.time) && seen.vault.unsettled == 0 {
        let what = format!("{name}: the settlement");
        if allowed(watch, &what) {
            match seen.stale(reading.slot) {
                None => return Some((what, Action::Settle)),
                Some(why) => {
                    said.push(format!("{what} waits: {why}"));
                    watch.refused.insert(what, again);
                }
            }
        }
    }

    // 3. what was paid into another account of the vault's
    for stray in strays {
        let what = format!("{name}: the collection of {stray}");
        if allowed(watch, &what) {
            return Some((what, Action::Collect(*stray)));
        }
    }

    // 4. the trade toward the rule's target, at the moment chosen for it, and then the margin
    let planned = watch.plans.get(&seen.address.to_bytes())?;
    if planned.seen != plan_key(seen) || planned.trade_at.is_none_or(|at| at > now_ms) {
        return None;
    }
    let mut waiting = false;
    for (place, current, target) in trade_order(seen) {
        let gap = target - current;
        if gap == 0 || (gap.abs() < DUST && target != 0) {
            continue;
        }
        let leg = &seen.legs[place];
        let what = format!("{name}: the trade in {}", market_words(leg));
        if !allowed(watch, &what) {
            waiting = true;
            continue;
        }
        let side = if gap > 0 { Side::Buy } else { Side::Sell };
        let lots = leg.curve.zip(leg.index()).map_or(0, |(curve, (index, _))| {
            largest_fill(
                &curve,
                reading.slot.saturating_add(1),
                side,
                gap.abs(),
                rules::limit(index, gap > 0),
                current,
                seen.reduce_only(),
            )
        });
        if lots == 0 {
            // the curve may fill it later, as others trade: it is looked at again in an hour
            said.push(format!(
                "{what} waits: the maker's curve fills nothing of it within a hundredth of \
                 the index"
            ));
            watch
                .refused
                .insert(what, now_ms.saturating_add(READ_AT_LEAST_MS));
            waiting = true;
            continue;
        }
        return Some((what, Action::Trade(place as u8, side, lots)));
    }
    for place in 0..seen.legs.len() {
        if seen.margin_step(place) != 0 {
            let what = format!("{name}: the margin of {}", market_words(&seen.legs[place]));
            if allowed(watch, &what) {
                return Some((what, Action::Margin(place as u8)));
            }
            waiting = true;
        }
    }
    if !waiting {
        // at its target with its margin at 1x: nothing more until the next plan
        if let Some(plan) = watch.plans.get_mut(&seen.address.to_bytes()) {
            plan.trade_at = None;
        }
    }
    None
}

/// What a vault's plan is made for: its count of settlements, and for a rule that follows the
/// value the slot each market's terms were published in.
fn plan_key(seen: &Seen) -> (u64, [u64; MAX_MARKETS]) {
    let follows = seen.rule().is_some_and(Rule::follows_value);
    (
        seen.vault.settlements,
        std::array::from_fn(|place| {
            seen.legs
                .get(place)
                .filter(|_| follows)
                .and_then(|leg| leg.terms)
                .map_or(0, |terms| terms.terms_slot)
        }),
    )
}

/// The plan for a vault's trade, made anew when the vault has settled again or, for a rule
/// that follows the value, when a market's terms have been published again: the trade is
/// due at a moment `pick` chooses within `window_ms`.
fn plan(
    seen: &Seen,
    watch: &mut Watch,
    now_ms: u64,
    window_ms: u64,
    pick: &mut dyn FnMut(u64) -> u64,
) {
    let key = plan_key(seen);
    let known = watch
        .plans
        .get(&seen.address.to_bytes())
        .is_some_and(|plan| plan.seen == key);
    if !known {
        let wait = if window_ms == 0 { 0 } else { pick(window_ms) };
        watch.plans.insert(
            seen.address.to_bytes(),
            Plan {
                seen: key,
                trade_at: Some(now_ms.saturating_add(wait.min(window_ms))),
            },
        );
    }
}

/// The token accounts of a vault's authority that hold something its cash should: any
/// other than the cash and the waiting account, and the waiting account while it holds more
/// than the deposits that wait.
fn strays_of(chain: &mut dyn Chain, vaults: &Vaults, seen: &Seen) -> Res<Vec<Address>> {
    let (cash, waiting) = (vaults.cash(&seen.address), vaults.waiting(&seen.address));
    let mut strays = Vec::new();
    if seen.waiting > seen.vault.waiting_in {
        strays.push(waiting);
    }
    let held = chain.token_accounts(
        &vaults.authority(&seen.address),
        &Address::new_from_array(seen.vault.mint),
    )?;
    for account in held {
        if account == cash || account == waiting {
            continue;
        }
        let holds = chain
            .account(&account)?
            .and_then(|found| token_balance(&found.data).ok())
            .unwrap_or(0);
        if holds > 0 {
            strays.push(account);
        }
    }
    Ok(strays)
}

/// One pass of the crank. `watch` is what the last pass left, `now_ms` a clock that only goes
/// forward, `window_ms` how long after a settlement a vault's trade may wait, and `pick` a
/// number below the one it is given, at random.
///
/// A pass first asks one thing: which transaction last named the vault program. Nothing the
/// program holds changes without one, so while the answer is the one the keeper last read
/// the chain under, and found nothing to do, and no moment it waits for has come, the pass
/// ends there. An index moves with a transaction that names the perps program and not this
/// one, so the chain is read whole once an hour whatever it says.
pub fn pass(
    chain: &mut dyn Chain,
    vaults: &Vaults,
    keeper: &Keypair,
    watch: &mut Watch,
    now_ms: u64,
    window_ms: u64,
    pick: &mut dyn FnMut(u64) -> u64,
) -> Res<Did> {
    let mut did = Did::default();
    let who = keeper.pubkey();
    let newest = chain.newest(&vaults.id)?;
    if watch.settled.as_ref() == Some(&newest) && now_ms < watch.read_by {
        return Ok(did);
    }
    watch.settled = None;
    watch.refused.retain(|_, again| *again > now_ms);
    did.read = true;
    let again = now_ms.saturating_add(TRY_AGAIN_MS);

    let mut reading = read(chain, vaults)?;
    if reading.config.is_none() {
        return Err("the vault program is not initialized".into());
    }
    let numbers: Vec<u16> = reading
        .vaults
        .iter()
        .map(|seen| seen.vault.number)
        .collect();
    let mut sent = 0usize;
    for number in numbers {
        let Some(seen) = reading.vault(number) else {
            continue;
        };
        let mut strays = strays_of(chain, vaults, seen)?;
        for _ in 0..MOST_STEPS {
            let Some(seen) = reading.vault(number) else {
                break;
            };
            plan(seen, watch, now_ms, window_ms, pick);
            let Some((what, action)) =
                decide(&reading, seen, &strays, watch, now_ms, &mut did.failed)
            else {
                break;
            };
            let (address, state) = (seen.address, seen.vault);
            let token_program = Address::new_from_array(state.token_program);
            let mint = Address::new_from_array(state.mint);
            let instructions = match &action {
                Action::Settle => vec![vaults.settle(&address, &state)],
                Action::Free(place) | Action::Margin(place) => {
                    vec![vaults.rebalance(&address, &state, *place, Side::Buy, 0)?]
                }
                Action::Trade(place, side, lots) => {
                    vec![vaults.rebalance(&address, &state, *place, *side, *lots)?]
                }
                Action::Collect(source) => vec![vaults.collect(&address, source, &token_program)],
                Action::Pay(owner) => match tokens_of(chain, owner, &mint, &token_program)? {
                    Some(tokens) => vec![vaults.pay(&address, owner, &tokens, &token_program)],
                    // An owner with no token account would stall every later settlement, so
                    // the keeper makes the usual one for them, at the cost of its rent.
                    None => vec![
                        create_token_account(&who, owner, &mint, &token_program),
                        vaults.pay(
                            &address,
                            owner,
                            &token_account(owner, &mint, &token_program),
                            &token_program,
                        ),
                    ],
                },
            };
            sent += 1;
            match chain.send(&instructions, keeper, &[])?.error {
                None => {
                    match action {
                        Action::Settle => did.settled += 1,
                        Action::Pay(_) => did.paid += 1,
                        Action::Collect(source) => {
                            did.collected += 1;
                            strays.retain(|stray| *stray != source);
                        }
                        Action::Trade(..) => did.trades += 1,
                        Action::Free(_) | Action::Margin(_) => did.margins += 1,
                    }
                    reading = read(chain, vaults)?;
                }
                Some(error) => {
                    did.failed
                        .push(format!("{what}: {}", refusal_words(&error)));
                    watch.refused.insert(what, again);
                }
            }
        }
    }

    // A pass that sent nothing read the chain as it stands: until a transaction names the
    // program, a settlement epoch begins, a trade's moment comes or a refusal is due again,
    // there is nothing to do. A pass that sent something reads again on the next.
    if sent == 0 {
        let mut waits = vec![READ_AT_LEAST_MS];
        for seen in &reading.vaults {
            if (seen.vault.shares > 0 || seen.vault.requests > 0) && !seen.due(reading.time) {
                let secs = seen.next_settlement().saturating_sub(reading.time).max(0) as u64;
                waits.push(secs.saturating_add(1).saturating_mul(1_000));
            }
            // A trade whose moment has passed and was not sent waits on a refusal, which
            // is counted below. One still to come is waited for.
            if let Some(at) = watch.trade_at(&seen.address).filter(|at| *at > now_ms) {
                waits.push(at - now_ms);
            }
        }
        if let Some(due) = watch.refused.values().min() {
            waits.push(due.saturating_sub(now_ms));
        }
        watch.read_by = now_ms.saturating_add(waits.into_iter().min().unwrap_or(0));
        watch.settled = Some(newest);
    }
    Ok(did)
}

// ─── what a depositor's browser talks to ─────────────────────────────────────

/// Why a request is refused: an HTTP status, a word for the page and a sentence for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

fn refuse(status: u16, code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal {
        status,
        code,
        message: message.into(),
    }
}

/// The chain could not be read or reached. Its words go to the log and not to the page.
fn down(error: String) -> Refusal {
    eprintln!("vaults-api: {error}");
    refuse(
        502,
        "chain",
        "The chain could not be reached. Try again in a moment.",
    )
}

type Answer = Result<Value, Refusal>;

/// How long a prepared transaction waits for its signature, in seconds.
pub const PREPARED_SECS: u64 = 60;
/// The most prepared transactions kept at once. The oldest is dropped for a new one.
const MOST_PREPARED: usize = 256;
/// How long one reading of the chain answers the pages at most, in seconds, when no
/// transaction has named the vault program. An index moves, and a position can be
/// liquidated, with no such transaction, and this is how long either can go unseen.
const VIEW_SECS: u64 = 300;
/// The most holdings a page is told of in one answer.
const MOST_HOLDERS: usize = 200;

/// What the service is run with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiSettings {
    /// What the API's addresses begin with, before `/api`.
    pub prefix: String,
    /// The cluster's name as the page shows it: `devnet` or `localnet`.
    pub network: String,
    /// The most requests to prepare a transaction taken in a minute, from everyone.
    pub requests_per_minute: usize,
    /// The most first holdings whose rent the service pays in an hour, for everyone.
    pub holdings_per_hour: usize,
    /// How long what was read of the chain answers the pages that ask, in seconds.
    pub hold_secs: u64,
    /// The platform's registry of listed markets, which names each market a vault trades.
    /// Without it a page is told the market's number alone.
    pub registry: Option<PathBuf>,
}

impl ApiSettings {
    pub fn new(network: &str) -> Self {
        ApiSettings {
            prefix: "/vaults".into(),
            network: network.to_string(),
            requests_per_minute: 120,
            holdings_per_hour: 60,
            hold_secs: 20,
            registry: None,
        }
    }
}

struct View {
    reading: Reading,
    registry: Registry,
    /// The newest transaction that named the program when the accounts were read.
    newest: Option<String>,
    /// When the accounts were read, and when the chain was last asked.
    read_at: u64,
    looked_at: u64,
}

/// A transaction that waits for its depositor's signature.
struct Prepared {
    message: Message,
    owner: Address,
    /// Whether it carries the rent of a first holding, which the service pays.
    first: bool,
    made: u64,
}

/// The depositors' way in: the vaults read for the page, and each request prepared for the
/// depositor's own key to sign. `key` pays each transaction's fee, and the rent of a first
/// holding, and signs for nothing else.
pub struct Api {
    vaults: Vaults,
    key: Keypair,
    settings: ApiSettings,
    view: Option<View>,
    prepared: BTreeMap<String, Prepared>,
    /// When each of the last minute's transactions was prepared, and each of the last hour's
    /// first holdings.
    asked: VecDeque<u64>,
    firsts: VecDeque<u64>,
    /// What a holding's account must hold to pay no rent, asked of the chain once.
    rent: Option<u64>,
}

fn within(times: &mut VecDeque<u64>, now: u64, window: u64, most: usize) -> bool {
    while times
        .front()
        .is_some_and(|at| now.saturating_sub(*at) >= window)
    {
        times.pop_front();
    }
    times.len() < most
}

fn field<'a>(body: &'a Value, name: &str) -> Result<&'a Value, Refusal> {
    body.get(name)
        .filter(|found| !found.is_null())
        .ok_or_else(|| refuse(400, "missing", format!("The request has no `{name}`.")))
}

fn address_of(text: Option<&str>, name: &str) -> Result<Address, Refusal> {
    text.and_then(|text| crate::cli::address(text).ok())
        .ok_or_else(|| refuse(400, "address", format!("`{name}` is not an address.")))
}

impl Api {
    pub fn new(vaults: Vaults, key: Keypair, settings: ApiSettings) -> Self {
        Api {
            vaults,
            key,
            settings,
            view: None,
            prepared: BTreeMap::new(),
            asked: VecDeque::new(),
            firsts: VecDeque::new(),
            rent: None,
        }
    }

    /// One request. `now` is the time in seconds since 1970.
    pub fn handle(&mut self, chain: &mut dyn Chain, now: u64, request: &Request) -> Response {
        let api = format!("{}/api/", self.settings.prefix);
        let Some(name) = request.path.strip_prefix(&api) else {
            return Response::error(404, "not_found", "There is nothing at this address.");
        };
        let query = |name: &str| request.query.get(name).map(String::as_str);
        let answer = match (request.method.as_str(), name) {
            ("GET", "health") => Ok(json!({"ok": true, "network": self.settings.network})),
            ("GET", "vaults") => self.vaults(chain, now),
            ("GET", "holdings") => address_of(query("owner"), "owner")
                .and_then(|owner| self.holdings(chain, now, &owner)),
            ("GET", "holders") => self.holders(chain, now, query("vault")),
            ("POST", "prepare") => self.prepare(chain, now, &request.body),
            ("POST", "submit") => self.submit(chain, now, &request.body),
            (_, "health" | "vaults" | "holdings" | "holders" | "prepare" | "submit") => Err(
                refuse(405, "method", "That address does not take this method."),
            ),
            _ => Err(refuse(
                404,
                "not_found",
                "There is nothing at this address.",
            )),
        };
        match answer {
            Ok(value) => Response::json(200, &value),
            Err(refusal) => Response::error(refusal.status, refusal.code, &refusal.message),
        }
    }

    /// Read the chain for the pages, if what is kept is too old to answer them. Inside
    /// `hold_secs` nothing is asked. After it the chain is asked for the newest transaction
    /// that names the program, and everything is read again only if that is another one, or
    /// after five minutes.
    fn look(&mut self, chain: &mut dyn Chain, now: u64) -> Result<&View, Refusal> {
        let held_still = self
            .view
            .as_ref()
            .is_some_and(|view| now.saturating_sub(view.looked_at) < self.settings.hold_secs);
        if !held_still {
            let newest = chain.newest(&self.vaults.id).map_err(down)?;
            match self.view.as_mut() {
                Some(view)
                    if view.newest == newest && now.saturating_sub(view.read_at) < VIEW_SECS =>
                {
                    view.looked_at = now;
                }
                _ => {
                    let reading = read(chain, &self.vaults).map_err(down)?;
                    if reading.config.is_none() {
                        return Err(down("the vault program is not initialized".into()));
                    }
                    // a registry that cannot be read leaves the markets without their names
                    let registry = match &self.settings.registry {
                        Some(path) => Registry::load(path).unwrap_or_else(|error| {
                            eprintln!("vaults-api: {error}");
                            Registry::default()
                        }),
                        None => Registry::default(),
                    };
                    self.view = Some(View {
                        reading,
                        registry,
                        newest,
                        read_at: now,
                        looked_at: now,
                    });
                }
            }
        }
        self.view
            .as_ref()
            .ok_or_else(|| down("the chain was read and nothing is kept of it".into()))
    }

    fn vault_json(view: &View, seen: &Seen) -> Value {
        let vault = &seen.vault;
        let markets: Vec<Value> = seen
            .legs
            .iter()
            .enumerate()
            .map(|(place, leg)| {
                let named = view.registry.key((leg.market, leg.days));
                let index = leg.index();
                json!({
                    "place": place,
                    "market": named.as_ref().map(|key| key.market.clone()),
                    "tenor": named.as_ref().map(|key| key.tenor.clone()),
                    "number": leg.market,
                    "days": leg.days,
                    // the platform's reference, in millionths of the market's unit: the
                    // number a vault is valued at. The mark is not read here.
                    "index": index.map(|(index, _)| index),
                    "point_value": index.map(|(_, point_value)| point_value),
                    "terms_slot": leg.terms.map(|terms| terms.terms_slot),
                    "target": seen.target(place),
                    "lots": leg.lots(),
                    "entry": leg.held.map(|held| held.entry),
                    "margin": leg.held.map_or(0, |held| held.margin),
                    "equity": leg.equity(),
                    "notional": leg.notional(),
                })
            })
            .collect();
        let holders = view
            .reading
            .holdings_of(&seen.address)
            .filter(|holding| holding.shares > 0)
            .count();
        let record = vault.record;
        json!({
            "vault": seen.address.to_string(),
            "number": vault.number,
            "rule": seen.rule().map(rule_name),
            "maker": Address::new_from_array(vault.maker).to_string(),
            "markets": markets,
            "cap": vault.cap,
            "period": vault.period,
            "min_deposit": vault.min_deposit,
            "max_age_slots": vault.max_age_slots,
            "shares": vault.shares,
            // what a share was worth at the last settlement, in millionths of a raw unit
            "value_per_share": vault.value_per_share,
            "settlements": vault.settlements,
            "next_settlement": seen.next_settlement(),
            "due": seen.due(view.reading.time),
            "waiting_in": vault.waiting_in,
            "asked_out": vault.asked_out,
            "owed_out": vault.owed_out,
            "requests": vault.requests,
            "unsettled": vault.unsettled,
            "cash": seen.cash,
            // at each market's index now, as a settlement would value it
            "value": seen.value(),
            "holders": holders,
            "last": (vault.settlements > 0).then(|| json!({
                "value": record.value,
                "shares": record.shares,
                "waiting": record.waiting,
                "take": record.take,
                "asked": record.asked,
                "burn": record.burn,
                "value_after": vault.value_after,
            })),
        })
    }

    /// Every vault: its rule, its numbers, what waits, when it next settles and what it holds.
    pub fn vaults(&mut self, chain: &mut dyn Chain, now: u64) -> Answer {
        let relayer = self.key.pubkey().to_string();
        let (program, settings) = (self.vaults.id.to_string(), self.settings.clone());
        let view = self.look(chain, now)?;
        let rows: Vec<Value> = view
            .reading
            .vaults
            .iter()
            .map(|seen| Self::vault_json(view, seen))
            .collect();
        Ok(json!({
            "network": settings.network,
            "test_tokens": true,
            // what a depositor's page checks a prepared transaction against before their
            // key signs it
            "program": program,
            "relayer": relayer,
            "perps": view.reading.config.map(|config| Address::new_from_array(config.perps).to_string()),
            "slot": view.reading.slot,
            "time": view.reading.time,
            "prepared_secs": PREPARED_SECS,
            "vaults": rows,
        }))
    }

    fn holding_json(seen: &Seen, holding: &Holding) -> Value {
        // what the shares are worth now, at each market's index, rounded down
        let worth = match (seen.value(), seen.vault.shares) {
            (Some(value), shares) if shares > 0 && holding.shares > 0 && value >= 0 => {
                rules::shares_paid(holding.shares.min(shares), value, shares).ok()
            }
            _ => None,
        };
        json!({
            "vault": seen.address.to_string(),
            "number": seen.vault.number,
            "owner": Address::new_from_array(holding.owner).to_string(),
            "shares": holding.shares,
            "waiting": holding.waiting,
            "asked": holding.asked,
            "round": holding.round,
            // dealt by the last settlement and not paid yet: the keeper pays it
            "due": holding.due(seen.vault.settlements),
            "worth": worth,
        })
    }

    /// What one address holds in each vault.
    pub fn holdings(&mut self, chain: &mut dyn Chain, now: u64, owner: &Address) -> Answer {
        let view = self.look(chain, now)?;
        let mut rows = Vec::new();
        for seen in &view.reading.vaults {
            for holding in view.reading.holdings_of(&seen.address) {
                if holding.owner == owner.to_bytes() {
                    rows.push(Self::holding_json(seen, holding));
                }
            }
        }
        Ok(json!({
            "owner": owner.to_string(),
            "slot": view.reading.slot,
            "holdings": rows,
        }))
    }

    /// Who holds what in one vault: every holding, the largest first. Positions here are
    /// public, and this is where a page shows it.
    pub fn holders(&mut self, chain: &mut dyn Chain, now: u64, vault: Option<&str>) -> Answer {
        let number: u16 = vault
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| refuse(400, "vault", "`vault` is a vault's number."))?;
        let view = self.look(chain, now)?;
        let seen = view
            .reading
            .vault(number)
            .ok_or_else(|| refuse(404, "vault", "There is no vault of that number."))?;
        let mut held: Vec<&Holding> = view.reading.holdings_of(&seen.address).collect();
        held.sort_by_key(|holding| (std::cmp::Reverse(holding.shares), holding.owner));
        let all = held.len();
        let rows: Vec<Value> = held
            .into_iter()
            .take(MOST_HOLDERS)
            .map(|holding| Self::holding_json(seen, holding))
            .collect();
        Ok(json!({
            "vault": seen.address.to_string(),
            "number": number,
            "holdings": all,
            "holders": rows,
        }))
    }

    fn holding_rent(&mut self, chain: &mut dyn Chain) -> Result<u64, Refusal> {
        if let Some(rent) = self.rent {
            return Ok(rent);
        }
        let sysvar = crate::cli::address(RENT_SYSVAR).map_err(down)?;
        let record = chain
            .account(&sysvar)
            .map_err(down)?
            .ok_or_else(|| down("the chain has no rent record".into()))?;
        let rent = rent_for(&record.data, Holding::LEN).map_err(down)?;
        self.rent = Some(rent);
        Ok(rent)
    }

    /// A depositor's request as a transaction for their own key to sign. The request is
    /// `{owner, vault, kind}`, where `vault` is the vault's number, with `amount` in raw test
    /// USDC for a `deposit`, `shares` for a `withdraw` and nothing more for a `cancel`. The
    /// service pays the fee, and the rent of a first holding, which the program takes from
    /// the depositor: it sends them that much in the same transaction.
    pub fn prepare(&mut self, chain: &mut dyn Chain, now: u64, body: &[u8]) -> Answer {
        let body: Value = serde_json::from_slice(body)
            .map_err(|_| refuse(400, "body", "The request's body is not JSON."))?;
        let me = self.key.pubkey();
        let owner = address_of(field(&body, "owner")?.as_str(), "owner")?;
        if owner == me {
            return Err(refuse(400, "owner", "That address is not a depositor's."));
        }
        let number = field(&body, "vault")?
            .as_u64()
            .and_then(|number| u16::try_from(number).ok())
            .ok_or_else(|| refuse(400, "vault", "`vault` is a vault's number."))?;
        let kind = field(&body, "kind")?.as_str().unwrap_or("").to_string();
        let whole = |name: &'static str| -> Result<i64, Refusal> {
            field(&body, name)?
                .as_i64()
                .ok_or_else(|| refuse(400, "number", format!("`{name}` is not a whole number.")))
        };
        if !within(&mut self.asked, now, 60, self.settings.requests_per_minute) {
            return Err(refuse(
                429,
                "busy",
                "The service is preparing as much as it prepares in a minute. Try again shortly.",
            ));
        }
        // every request that goes on to read the chain is counted, whether or not it is
        // prepared: the limit is on what the service asks of the RPC for visitors
        self.asked.push_back(now);
        let rent = self.holding_rent(chain)?;
        let vaults = self.vaults;
        let view = self.look(chain, now)?;
        let seen = view
            .reading
            .vault(number)
            .ok_or_else(|| refuse(404, "vault", "There is no vault of that number."))?;
        let (address, state) = (seen.address, seen.vault);
        let held = view
            .reading
            .holdings_of(&address)
            .find(|holding| holding.owner == owner.to_bytes())
            .copied();
        if owner == vaults.authority(&address) {
            return Err(refuse(400, "owner", "That address is not a depositor's."));
        }
        if held.is_some_and(|holding| holding.due(state.settlements)) {
            return Err(refuse(
                409,
                "unsettled",
                "The last settlement dealt this holding and it is not paid yet. Try again once it is.",
            ));
        }
        let (mint, token_program) = (
            Address::new_from_array(state.mint),
            Address::new_from_array(state.token_program),
        );
        let tokens = |chain: &mut dyn Chain| -> Result<(Address, i64), Refusal> {
            let account = tokens_of(chain, &owner, &mint, &token_program)
                .map_err(down)?
                .ok_or_else(|| {
                    refuse(
                        409,
                        "no_tokens",
                        "This address has no test USDC yet. Get some on the perps page first.",
                    )
                })?;
            let holds = chain
                .account(&account)
                .map_err(down)?
                .and_then(|found| token_balance(&found.data).ok())
                .unwrap_or(0);
            Ok((account, holds))
        };

        let mut instructions = Vec::new();
        let mut first = false;
        let mut told = json!({"kind": kind, "vault": address.to_string(), "number": number});
        match kind.as_str() {
            "deposit" => {
                let amount = whole("amount")?;
                if amount <= 0 {
                    return Err(refuse(400, "amount", "The amount is more than zero."));
                }
                let waits = held.map_or(0, |holding| holding.waiting);
                if waits.saturating_add(amount) < state.min_deposit {
                    return Err(refuse(
                        400,
                        "small",
                        "The deposit is below the least this vault takes.",
                    ));
                }
                let (source, holds) = tokens(chain)?;
                if holds < amount {
                    return Err(refuse(
                        409,
                        "balance",
                        "This address holds less test USDC than that.",
                    ));
                }
                if held.is_none() {
                    if !within(
                        &mut self.firsts,
                        now,
                        3_600,
                        self.settings.holdings_per_hour,
                    ) {
                        return Err(refuse(
                            429,
                            "busy",
                            "The service has opened as many holdings as it opens in an hour. Try again later.",
                        ));
                    }
                    // the program takes a first holding's rent from the depositor
                    instructions.push(lamports_transfer(&me, &owner, rent));
                    first = true;
                }
                instructions.push(vaults.ask_deposit(
                    &owner,
                    &address,
                    &source,
                    &token_program,
                    amount,
                ));
                told["amount"] = json!(amount);
                told["rent"] = json!(if first { rent } else { 0 });
            }
            "cancel" => {
                let waits = held.map_or(0, |holding| holding.waiting);
                if waits <= 0 {
                    return Err(refuse(
                        409,
                        "nothing_waiting",
                        "No deposit of this address waits in this vault.",
                    ));
                }
                let (destination, _) = tokens(chain)?;
                instructions.push(vaults.cancel_deposit(
                    &owner,
                    &address,
                    &destination,
                    &token_program,
                ));
                told["amount"] = json!(waits);
            }
            "withdraw" => {
                let shares = whole("shares")?;
                let has = held.map_or(0, |holding| holding.shares);
                if !(0..=has).contains(&shares) || held.is_none() {
                    return Err(refuse(
                        400,
                        "shares",
                        "`shares` is from nothing to the shares this address holds in the vault.",
                    ));
                }
                instructions.push(vaults.ask_withdraw(&owner, &address, shares));
                told["shares"] = json!(shares);
            }
            _ => {
                return Err(refuse(
                    400,
                    "kind",
                    "`kind` is `deposit`, `cancel` or `withdraw`.",
                ))
            }
        }

        let blockhash = chain.blockhash().map_err(down)?;
        let message = Message::new_with_blockhash(&instructions, Some(&me), &blockhash);
        let bytes = message.serialize();
        let id = sha256_hex(&bytes)[..32].to_string();
        self.prepared
            .retain(|_, waiting| now.saturating_sub(waiting.made) < PREPARED_SECS);
        while self.prepared.len() >= MOST_PREPARED {
            let Some(oldest) = self
                .prepared
                .iter()
                .min_by_key(|(_, waiting)| waiting.made)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            self.prepared.remove(&oldest);
        }
        self.prepared.insert(
            id.clone(),
            Prepared {
                message,
                owner,
                first,
                made: now,
            },
        );
        told["id"] = json!(id);
        told["message"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
        told["expires_in"] = json!(PREPARED_SECS);
        Ok(told)
    }

    /// Send a prepared transaction, now that its depositor has signed it: `{id, signature}`.
    /// The signature is checked against the depositor's key and the message kept here before
    /// anything is sent, and the chain's answer is waited for.
    pub fn submit(&mut self, chain: &mut dyn Chain, now: u64, body: &[u8]) -> Answer {
        let body: Value = serde_json::from_slice(body)
            .map_err(|_| refuse(400, "body", "The request's body is not JSON."))?;
        let id = field(&body, "id")?.as_str().unwrap_or("").to_string();
        let theirs: Signature = field(&body, "signature")?
            .as_str()
            .and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok())
            .and_then(|bytes| <[u8; 64]>::try_from(bytes).ok())
            .map(Signature::from)
            .ok_or_else(|| refuse(400, "signature", "`signature` is not a signature."))?;
        let gone = || {
            refuse(
                410,
                "gone",
                "That transaction is no longer waiting. Prepare it again.",
            )
        };
        let waiting = self
            .prepared
            .get(&id)
            .filter(|waiting| now.saturating_sub(waiting.made) < PREPARED_SECS)
            .ok_or_else(gone)?;
        let bytes = waiting.message.serialize();
        if !theirs.verify(waiting.owner.as_ref(), &bytes) {
            return Err(refuse(
                403,
                "signature",
                "The signature is not this address's signature of that transaction.",
            ));
        }
        // sent once: from here on the transaction is no longer waiting
        let waiting = self.prepared.remove(&id).ok_or_else(gone)?;
        let mut transaction = Transaction::new_unsigned(waiting.message);
        let signers = transaction.message.header.num_required_signatures as usize;
        let me = self.key.pubkey();
        for (at, key) in transaction.message.account_keys[..signers]
            .iter()
            .enumerate()
        {
            if *key == me {
                transaction.signatures[at] = self.key.sign_message(&bytes);
            } else if *key == waiting.owner {
                transaction.signatures[at] = theirs;
            } else {
                return Err(down(
                    "a prepared transaction names a signer that is neither party".into(),
                ));
            }
        }
        let landed = chain.submit(&transaction).map_err(down)?;
        // whatever it did, the pages are answered from a new reading
        self.view = None;
        match landed.error {
            None => {
                if waiting.first {
                    self.firsts.push_back(now);
                }
                Ok(json!({"signature": landed.signature, "slot": landed.slot}))
            }
            Some(error) => Err(refuse(
                409,
                "refused",
                format!(
                    "The chain refused it: {}. Nothing moved.",
                    refusal_words(&error)
                ),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whether_program_core::{Settings, LOT_ONE, PRICE_ONE};

    fn vaults() -> Vaults {
        Vaults {
            id: Address::new_from_array([7; 32]),
        }
    }

    fn key(byte: u8) -> Address {
        Address::new_from_array([byte; 32])
    }

    /// A curve at 100 with a half spread of 0.2 and a slope of 0.1 a lot of inventory.
    fn curve() -> Market {
        Market {
            settings: Settings {
                convex_inventory: 100 * LOT_ONE,
                slot_cap: 50 * LOT_ONE,
                surge: 0,
                max_inventory: 100 * LOT_ONE,
                floor: None,
                cap: None,
            },
            fair: 100 * PRICE_ONE,
            half_spread: 200_000_000,
            slope: 100_000_000,
            sequence: 1,
            updated_slot: 1,
            release_slot: 0,
            release_window_slots: 0,
            stale_after_slots: 0,
            inventory: 0,
            slot: 0,
            slot_flow: 0,
            slot_exposure: 0,
            open_long: 0,
            open_short: 0,
            paused: false,
        }
    }

    #[test]
    fn every_address_is_its_own_and_every_instruction_is_one_the_program_reads() {
        let v = vaults();
        let vault = v.vault(1);
        let all = [
            v.config(),
            vault,
            v.vault(2),
            v.authority(&vault),
            v.cash(&vault),
            v.waiting(&vault),
            v.holding(&vault, &key(1)),
            v.holding(&vault, &key(2)),
            v.holding(&v.vault(2), &key(1)),
        ];
        for (at, address) in all.iter().enumerate() {
            assert!(!all[..at].contains(address), "{at}");
        }
        let perps = Program { id: key(9) };
        let made = Made {
            number: 1,
            rule: Rule::BASKET,
            cap: 5,
            period: 9,
            max_age_slots: 0,
            min_deposit: 1,
            maker: [4; 32],
            count: 2,
            markets: [(1, 7), (3, 7), (0, 0)],
        };
        let create = v.create(&key(3), &perps, &key(5), &key(6), &made);
        // the platform, the vault's five accounts and the perps program's, then a market each
        assert_eq!(create.accounts.len(), 11 + 2);
        assert!(create.accounts[0].is_signer && create.accounts[0].is_writable);
        assert_eq!(create.accounts[11].pubkey, perps.terms((1, 7)));
        assert_eq!(Step::parse(&create.data).unwrap(), Step::Create(made));
        let deposit = v.ask_deposit(&key(1), &vault, &key(8), &key(6), 77);
        assert_eq!(deposit.accounts.len(), 7);
        assert_eq!(
            (deposit.accounts[0].pubkey, deposit.accounts[1].pubkey),
            (key(1), vault)
        );
        assert_eq!(deposit.accounts[2].pubkey, v.holding(&vault, &key(1)));
        assert_eq!(deposit.accounts[4].pubkey, v.waiting(&vault));
        assert_eq!(
            Step::parse(&deposit.data).unwrap(),
            Step::AskDeposit { amount: 77 }
        );
        let cancel = v.cancel_deposit(&key(1), &vault, &key(8), &key(6));
        assert_eq!(cancel.accounts.len(), 7);
        assert!(cancel.accounts[0].is_signer && !cancel.accounts[0].is_writable);
        assert_eq!(Step::parse(&cancel.data).unwrap(), Step::CancelDeposit);
        let withdraw = v.ask_withdraw(&key(1), &vault, 5);
        assert_eq!(withdraw.accounts.len(), 3);
        assert_eq!(
            Step::parse(&withdraw.data).unwrap(),
            Step::AskWithdraw { shares: 5 }
        );
        assert_eq!(v.pay(&vault, &key(1), &key(8), &key(6)).accounts.len(), 7);
        assert_eq!(v.collect(&vault, &key(8), &key(6)).accounts.len(), 5);
        assert_eq!(v.initialize(&key(1), &key(2), &key(9)).accounts.len(), 4);
    }

    #[test]
    fn figures_are_written_to_their_places() {
        assert_eq!(money(10_000_000_000), "10000.00");
        assert_eq!(money(1_239_999), "1.23");
        assert_eq!(money(-500_000), "-0.50");
        assert_eq!(lots_text(9_999), "9.999");
        assert_eq!(lots_text(-10), "-0.010");
        assert_eq!(price_text(5_044_975), "5.044975");
    }

    #[test]
    fn a_rule_is_named_as_a_person_writes_it() {
        for rule in [Rule::YieldLock, Rule::Basket] {
            assert_eq!(rule_named(rule_name(rule)), Ok(rule));
        }
        assert!(rule_named("covered-call").is_err());
    }

    #[test]
    fn a_refusal_is_put_in_words_and_any_other_is_left_as_it_was() {
        assert!(refusal_words("InstructionError(0, Custom(807))").contains("not been paid"));
        assert!(refusal_words("{\"InstructionError\":[1,{\"Custom\":816}]}").contains("least"));
        let limit = whether_perps_collateral::PerpsError::LimitPrice as u32;
        assert!(refusal_words(&format!("Custom({limit})")).contains("hundredth"));
        assert_eq!(refusal_words("BlockhashNotFound"), "BlockhashNotFound");
        assert_eq!(refusal_words("Custom(1)"), "Custom(1)");
    }

    #[test]
    fn the_largest_step_is_the_most_the_curve_fills_inside_the_limit() {
        let curve = curve();
        let limit = rules::limit(100 * PRICE_ONE, true);
        assert_eq!(limit, 101 * PRICE_ONE);
        // one lot is at 100.2 and the slope's half: inside the limit, and filled whole
        assert_eq!(
            largest_fill(&curve, 5, Side::Buy, LOT_ONE, limit, 0, false),
            LOT_ONE
        );
        // forty lots average past 101: the step is the most that does not, and one
        // thousandth more does not fill
        let step = largest_fill(&curve, 5, Side::Buy, 40 * LOT_ONE, limit, 0, false);
        assert!(step > LOT_ONE && step < 40 * LOT_ONE, "{step}");
        let order = |lots: i64| Order {
            side: Side::Buy,
            lots,
            limit_price: Some(limit),
            expected_sequence: None,
            position: 0,
        };
        assert!(collateral::fill(&mut curve.clone(), 5, &order(step), false).is_ok());
        assert!(collateral::fill(&mut curve.clone(), 5, &order(step + 1), false).is_err());
        // a curve whose half spread is past the limit fills nothing
        let wide = Market {
            half_spread: 2_000_000_000,
            ..curve
        };
        assert_eq!(
            largest_fill(&wide, 5, Side::Buy, LOT_ONE, limit, 0, false),
            0
        );
        assert_eq!(largest_fill(&curve, 5, Side::Buy, 0, limit, 0, false), 0);
        // and a maker that only reduces fills nothing that adds to its exposure
        assert_eq!(
            largest_fill(&curve, 5, Side::Buy, LOT_ONE, limit, 0, true),
            0
        );
    }

    #[test]
    fn a_number_at_random_is_below_the_one_given() {
        assert_eq!(random_below(0), 0);
        assert_eq!(random_below(1), 0);
        let picked: Vec<u64> = (0..64).map(|_| random_below(7_200_000)).collect();
        assert!(picked.iter().all(|pick| *pick < 7_200_000));
        // sixty-four picks from seven million are not all one number
        assert!(picked.iter().any(|pick| *pick != picked[0]));
    }

    #[test]
    fn a_pass_that_did_nothing_is_idle_and_one_that_was_refused_is_not() {
        assert!(Did::default().idle());
        assert!(Did {
            read: true,
            ..Did::default()
        }
        .idle());
        assert!(!Did {
            paid: 1,
            ..Did::default()
        }
        .idle());
        assert!(!Did {
            failed: vec!["vault 1: the settlement waits".into()],
            ..Did::default()
        }
        .idle());
    }
}
