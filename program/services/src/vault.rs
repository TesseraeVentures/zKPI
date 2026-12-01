//! A maker's pool opened to depositors (`docs/collateral_and_makers_spec.md`, section 20), as
//! the services see it: the settings file the platform's bounds and the house's tiers are read
//! from, what a vault is worth from a reading of the chain, and the CountMarkets a maker sends,
//! packed into transactions.
//!
//! Every figure comes from the rules in `program/core`, which are the program's own. Nothing in
//! the settings file is a constant of the program: the program is given each number.

use std::path::Path;

use serde_json::Value;
use solana_address::Address;
use solana_instruction::Instruction;
use whether_perps_collateral::state::{Receipt, VaultAccount, MAKER_TIER};
use whether_program_core::collateral as rules;
use whether_program_core::RATIO_ONE;

use crate::chain::{wire_len, PACKET_BYTES};
use crate::client::{Id, Program, Snapshot};
use crate::numbers::USDC;
use crate::Res;

const DAY_SECS: i64 = 86_400;

/// What the platform holds every vault to, as SetVaultBounds takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub min_wait: i64,
    /// In thousandths.
    pub max_share: i64,
    pub max_lockup: i64,
    pub list_required: bool,
}

/// One tier as SetTiers takes it: the most it takes in raw money, the depositor's share of a
/// gain in thousandths, the lockup in seconds.
pub type TierSetting = (i64, i64, i64);

/// A maker's vault as SetTiers takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultSettings {
    pub wait: i64,
    pub listed: bool,
    pub tiers: Vec<TierSetting>,
}

/// The settings file: `bounds` for the platform and `vault` for a maker
/// (`program/services/vault.example.json`). Money is in whole units of the mint, a share from
/// 0 to 1, a wait in seconds and a lockup in days.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub bounds: Bounds,
    pub vault: VaultSettings,
}

fn number(value: &Value, name: &str) -> Res<f64> {
    value[name]
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .ok_or(format!("`{name}` is not a number of zero or more"))
}

fn share(value: &Value, name: &str) -> Res<i64> {
    let share = number(value, name)?;
    if share > 1.0 {
        return Err(format!("`{name}` is a share from 0 to 1"));
    }
    Ok((share * RATIO_ONE as f64).round() as i64)
}

fn flag(value: &Value, name: &str) -> Res<bool> {
    value[name]
        .as_bool()
        .ok_or(format!("`{name}` is true or false"))
}

impl Settings {
    pub fn parse(text: &str) -> Res<Settings> {
        let file: Value =
            serde_json::from_str(text).map_err(|e| format!("the vault settings: {e}"))?;
        let (bounds, vault) = (&file["bounds"], &file["vault"]);
        if !bounds.is_object() || !vault.is_object() {
            return Err("the vault settings have a `bounds` and a `vault`".into());
        }
        let tiers = vault["tiers"]
            .as_array()
            .ok_or("`vault.tiers` is a list")?
            .iter()
            .map(|tier| -> Res<TierSetting> {
                Ok((
                    (number(tier, "cap")? * USDC as f64).round() as i64,
                    share(tier, "share")?,
                    (number(tier, "lockup_days")? * DAY_SECS as f64).round() as i64,
                ))
            })
            .collect::<Res<Vec<_>>>()?;
        if tiers.len() > whether_perps_collateral::state::MAX_TIERS {
            return Err(format!(
                "a vault has at most {} tiers",
                whether_perps_collateral::state::MAX_TIERS
            ));
        }
        let settings = Settings {
            bounds: Bounds {
                min_wait: number(bounds, "min_wait_secs")?.round() as i64,
                max_share: share(bounds, "max_share")?,
                max_lockup: (number(bounds, "max_lockup_days")? * DAY_SECS as f64).round() as i64,
                list_required: flag(bounds, "list_required")?,
            },
            vault: VaultSettings {
                wait: number(vault, "wait_secs")?.round() as i64,
                listed: flag(vault, "listed")?,
                tiers,
            },
        };
        settings.check()?;
        Ok(settings)
    }

    pub fn load(path: &Path) -> Res<Settings> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text)
    }

    /// What the program would refuse of the maker's settings, under the platform's bounds in
    /// the same file: refused here, before anything is sent.
    pub fn check(&self) -> Res<()> {
        let (b, v) = (&self.bounds, &self.vault);
        if v.wait < b.min_wait {
            return Err("the vault's wait is shorter than the platform's least".into());
        }
        if b.list_required && !v.listed {
            return Err("the platform requires every vault to keep a list".into());
        }
        for (cap, share, lockup) in &v.tiers {
            if *share > b.max_share || *lockup > b.max_lockup || *cap < 0 {
                return Err("a tier is outside the platform's bounds".into());
            }
        }
        Ok(())
    }
}

/// What a maker's vault is worth, read from the chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Worth {
    /// What the pool holds.
    pub pool: i64,
    /// What the maker's traders are up at the marks, before rounding, times `VALUE_ONE`.
    pub ahead: i128,
    /// The pool's value to someone selling shares back, rounded down.
    pub value: i64,
    pub total_shares: i64,
}

impl Worth {
    /// A share's value in millionths of a unit of money for one share, which a fresh vault
    /// starts at one: so a share is worth 1,000,000 when the pool has neither gained nor lost.
    pub fn per_share(&self) -> Option<i64> {
        (self.total_shares > 0).then(|| {
            ((self.value as i128 * 1_000_000) / self.total_shares as i128)
                .clamp(i64::MIN as i128, i64::MAX as i128) as i64
        })
    }

    /// What `shares` would pay now before the protocol's share of a gain, rounded down.
    pub fn of(&self, shares: i64) -> i64 {
        if self.total_shares <= 0 || self.value <= 0 {
            return 0;
        }
        (shares as i128 * self.value as i128 / self.total_shares as i128) as i64
    }
}

/// A maker's vault and what it is worth, from a reading of the chain and its pool's balance.
pub fn worth(snapshot: &Snapshot, maker: &Address, pool: i64) -> Option<(VaultAccount, Worth)> {
    let vault = *snapshot.vault_of(maker)?;
    let ahead = snapshot.maker_of(maker)?.tracking?.ahead;
    Some((
        vault,
        Worth {
            pool,
            ahead,
            value: rules::pool_value(pool, ahead, false).ok()?,
            total_shares: vault.total_shares,
        },
    ))
}

/// What selling a receipt's shares back would do now, by the program's rules: `Err` with the
/// rule's refusal when it would be refused.
pub fn sale(
    worth: &Worth,
    vault: &VaultAccount,
    receipt: &Receipt,
    shares: i64,
    required: i64,
) -> Result<rules::Withdrawal, rules::Error> {
    let share = if receipt.tier == MAKER_TIER {
        RATIO_ONE
    } else {
        vault
            .tier(receipt.tier)
            .map_or(RATIO_ONE, |tier| tier.share)
    };
    rules::vault_withdraw(
        shares,
        receipt.shares,
        receipt.cost,
        worth.pool,
        worth.ahead,
        worth.total_shares,
        share,
        required,
    )
}

/// The CountMarkets a maker sends, packed into as few instructions as fit a transaction each:
/// markets in order, none split. A market with too many positions for one transaction is an
/// error, since none can be passed over.
pub fn count_instructions(
    program: &Program,
    key: &Address,
    due: &[(Id, Vec<Address>)],
    restart: bool,
) -> Res<Vec<Instruction>> {
    let mut out: Vec<Instruction> = Vec::new();
    let mut batch: Vec<(Id, Vec<Address>)> = Vec::new();
    let fits = |batch: &[(Id, Vec<Address>)], first: bool| {
        wire_len(
            &[program.count_markets(key, restart && first, batch)],
            key,
            1,
        ) <= PACKET_BYTES
    };
    for market in due {
        batch.push(market.clone());
        if batch.len() <= u8::MAX as usize && fits(&batch, out.is_empty()) {
            continue;
        }
        let last = batch.pop().expect("just pushed");
        if batch.is_empty() {
            return Err(format!(
                "market {} at {} days has {} open positions, more than one transaction names",
                last.0 .0,
                last.0 .1,
                last.1.len()
            ));
        }
        out.push(program.count_markets(key, restart && out.is_empty(), &batch));
        batch = vec![last];
        if !fits(&batch, false) {
            return Err(format!(
                "market {} at {} days has {} open positions, more than one transaction names",
                batch[0].0 .0,
                batch[0].0 .1,
                batch[0].1.len()
            ));
        }
    }
    if !batch.is_empty() {
        out.push(program.count_markets(key, restart && out.is_empty(), &batch));
    }
    Ok(out)
}

/// The receipts whose request may be claimed at the cluster's time `now`, in seconds.
pub fn claims_due(snapshot: &Snapshot, now: i64) -> Vec<&Receipt> {
    snapshot
        .receipts
        .iter()
        .filter(|receipt| {
            receipt.pending != whether_perps_collateral::state::Pending::Nothing
                && receipt.ready_at <= now
        })
        .collect()
}

/// How long until the next request can be claimed, in seconds from `now`, if one waits.
pub fn next_claim_in(snapshot: &Snapshot, now: i64) -> Option<i64> {
    snapshot
        .receipts
        .iter()
        .filter(|receipt| receipt.pending != whether_perps_collateral::state::Pending::Nothing)
        .map(|receipt| (receipt.ready_at - now).max(0))
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;
    use whether_perps_collateral::state::Pending;

    #[test]
    fn the_example_settings_are_the_approved_defaults() {
        let settings = Settings::load(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/vault.example.json"
        )))
        .unwrap();
        // one genesis tier: the first 25 million, 85% of a gain to the depositor, six months
        assert_eq!(
            settings.vault.tiers,
            vec![(25_000_000 * USDC, 850, 182 * DAY_SECS)]
        );
        assert_eq!(settings.vault.wait, 3_600);
        assert_eq!(settings.bounds.min_wait, 3_600);
    }

    #[test]
    fn settings_the_program_would_refuse_are_refused_here() {
        let base = r#"{"bounds": {"min_wait_secs": 600, "max_share": 0.9, "max_lockup_days": 30,
                       "list_required": true},
                       "vault": {"wait_secs": 600, "listed": true,
                                 "tiers": [{"cap": 10, "share": 0.85, "lockup_days": 7}]}}"#;
        assert!(Settings::parse(base).is_ok());
        for (from, to) in [
            (r#""wait_secs": 600"#, r#""wait_secs": 599"#),
            (r#""listed": true"#, r#""listed": false"#),
            (r#""share": 0.85"#, r#""share": 0.95"#),
            (r#""lockup_days": 7"#, r#""lockup_days": 31"#),
            (r#""share": 0.85"#, r#""share": 1.5"#),
            (r#""cap": 10"#, r#""cap": -1"#),
        ] {
            assert!(Settings::parse(&base.replace(from, to)).is_err(), "{to}");
        }
        assert!(Settings::parse("{}").is_err());
    }

    #[test]
    fn a_shares_value_starts_at_one_and_follows_the_pool() {
        let worth = Worth {
            pool: 1_100,
            ahead: 0,
            value: 1_100,
            total_shares: 1_000,
        };
        assert_eq!(worth.per_share(), Some(1_100_000));
        assert_eq!(worth.of(10), 11);
        let empty = Worth {
            total_shares: 0,
            ..worth
        };
        assert_eq!((empty.per_share(), empty.of(10)), (None, 0));
    }

    #[test]
    fn markets_are_counted_in_order_and_packed_into_transactions() {
        let program = Program {
            id: Address::new_from_array([7; 32]),
        };
        let key = Address::new_from_array([4; 32]);
        let due: Vec<(Id, Vec<Address>)> = (0..100u16)
            .map(|n| {
                let held = (0..(n % 4) as u8)
                    .map(|k| Address::new_from_array([k + 10; 32]))
                    .collect();
                ((n, 30), held)
            })
            .collect();
        let packed = count_instructions(&program, &key, &due, true).unwrap();
        assert!(packed.len() > 1);
        for ix in &packed {
            assert!(wire_len(std::slice::from_ref(ix), &key, 1) <= PACKET_BYTES);
            assert!(whether_perps_collateral::instruction::Instruction::parse(&ix.data).is_ok());
        }
        // the restart is on the first only, and every market is in, once, in order
        assert_eq!(packed[0].data[1], 1);
        assert!(packed[1..].iter().all(|ix| ix.data[1] == 0));
        let counted: usize = packed.iter().map(|ix| ix.data[2] as usize).sum();
        assert_eq!(counted, due.len());
        // a market whose positions do not fit one transaction cannot be counted this way
        let crowded = vec![(
            (1, 30),
            (0..60u8)
                .map(|k| Address::new_from_array([k; 32]))
                .collect(),
        )];
        assert!(count_instructions(&program, &key, &crowded, false).is_err());
    }

    #[test]
    fn a_request_is_due_once_its_wait_is_over() {
        let receipt = |pending, ready_at| Receipt {
            bump: 0,
            tier: 0,
            pending,
            maker: [1; 32],
            depositor: [2; 32],
            shares: 0,
            cost: 0,
            unlock: 0,
            pending_amount: 5,
            ready_at,
        };
        let snapshot = Snapshot {
            receipts: vec![
                receipt(Pending::Deposit, 100),
                receipt(Pending::Withdrawal, 160),
                receipt(Pending::Nothing, 0),
            ],
            ..Snapshot::default()
        };
        assert_eq!(claims_due(&snapshot, 99).len(), 0);
        assert_eq!(claims_due(&snapshot, 100).len(), 1);
        assert_eq!(next_claim_in(&snapshot, 99), Some(1));
        assert_eq!(next_claim_in(&snapshot, 120), Some(0));
        assert_eq!(next_claim_in(&Snapshot::default(), 0), None);
    }
}
