//! The vault program's accounts, byte for byte. Each opens with its kind and layout version,
//! so no account can stand in for another. Integers are little-endian.
//!
//! A vault's account keeps room it does not use yet, all zero: eight numbers for a rule that
//! needs some, and four addresses for the two rules on contracts (`docs/zkpi_vaults.md`,
//! section 7). A rule added later reads them where they are, and no account moves.

use whether_program_core::vault::MAX_MARKETS;

pub const CONFIG_SEED: &[u8] = b"config";
pub const VAULT_SEED: &[u8] = b"vault";
pub const AUTHORITY_SEED: &[u8] = b"authority";
pub const CASH_SEED: &[u8] = b"cash";
pub const WAITING_SEED: &[u8] = b"waiting";
pub const HOLDING_SEED: &[u8] = b"holding";

pub const KIND_CONFIG: u8 = 1;
pub const KIND_VAULT: u8 = 2;
pub const KIND_HOLDING: u8 = 3;
pub const LAYOUT_VERSION: u8 = 1;
pub const BUMP: usize = 2;

pub fn is_kind(d: &[u8], kind: u8, len: usize) -> bool {
    d.len() == len && d[0] == kind && d[1] == LAYOUT_VERSION
}

fn u16_at(d: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([d[at], d[at + 1]])
}
fn u32_at(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(d[at..at + 4].try_into().expect("4 bytes"))
}
fn u64_at(d: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(d[at..at + 8].try_into().expect("8 bytes"))
}
fn i64_at(d: &[u8], at: usize) -> i64 {
    i64::from_le_bytes(d[at..at + 8].try_into().expect("8 bytes"))
}
fn key_at(d: &[u8], at: usize) -> [u8; 32] {
    d[at..at + 32].try_into().expect("32 bytes")
}
fn put(d: &mut [u8], at: usize, bytes: &[u8]) {
    d[at..at + bytes.len()].copy_from_slice(bytes);
}
fn head(d: &mut [u8], kind: u8, bump: u8) {
    d.fill(0);
    d[0] = kind;
    d[1] = LAYOUT_VERSION;
    d[BUMP] = bump;
}

/// The program's one config: who makes a vault, and the perps program vaults trade on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub bump: u8,
    pub platform: [u8; 32],
    pub perps: [u8; 32],
}

impl Config {
    pub const LEN: usize = 72;

    pub fn load(d: &[u8]) -> Self {
        Config {
            bump: d[BUMP],
            platform: key_at(d, 8),
            perps: key_at(d, 40),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_CONFIG, self.bump);
        put(d, 8, &self.platform);
        put(d, 40, &self.perps);
    }
}

/// One market a vault's rule trades: where its index and the vault's position are read, and
/// the position the rule gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Slot {
    pub market: u16,
    pub days: u16,
    /// The market's terms in the perps program: its index is read from them.
    pub terms: [u8; 32],
    /// The vault's position there, against the vault's maker. It is made by the first trade.
    pub position: [u8; 32],
    /// The position the rule gives, in thousandths of a lot, signed from the vault's side: as
    /// the last settlement set it, or the last rebalance for a rule that follows the value.
    pub target: i64,
}

impl Slot {
    pub const LEN: usize = 88;

    fn load(d: &[u8]) -> Self {
        Slot {
            market: u16_at(d, 0),
            days: u16_at(d, 2),
            terms: key_at(d, 8),
            position: key_at(d, 40),
            target: i64_at(d, 72),
        }
    }

    fn store(&self, d: &mut [u8]) {
        put(d, 0, &self.market.to_le_bytes());
        put(d, 2, &self.days.to_le_bytes());
        put(d, 8, &self.terms);
        put(d, 40, &self.position);
        put(d, 72, &self.target.to_le_bytes());
    }
}

/// The numbers of a vault's last settlement, which every request it dealt is paid from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Record {
    /// What the vault was worth, before anything came in or went out.
    pub value: i64,
    /// The shares in issue then.
    pub shares: i64,
    /// The deposits waiting then, and how much of them it took.
    pub waiting: i64,
    pub take: i64,
    /// The shares asked back then, and how many of them it burned.
    pub asked: i64,
    pub burn: i64,
}

/// One vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vault {
    pub bump: u8,
    pub authority_bump: u8,
    pub cash_bump: u8,
    pub waiting_bump: u8,
    /// The rule's code (`whether_program_core::vault::Rule`).
    pub rule: u8,
    /// How many of `slots` the rule trades.
    pub count: u8,
    pub number: u16,
    /// The perps program it trades on, the mint and its token program.
    pub perps: [u8; 32],
    pub mint: [u8; 32],
    pub token_program: [u8; 32],
    /// The maker whose curve it trades.
    pub maker: [u8; 32],
    /// Deposits are taken only while the vault is worth less than this.
    pub cap: i64,
    /// The length of a settlement epoch, in seconds.
    pub period: i64,
    /// A market whose terms were published more slots ago than this is not valued or traded.
    /// Zero is no bound.
    pub max_age_slots: u64,
    /// The least a holding may wait with.
    pub min_deposit: i64,
    /// The shares in issue.
    pub shares: i64,
    /// What a share was worth at the last settlement, in millionths of a raw unit of money.
    pub value_per_share: i64,
    /// The epoch of the last settlement, and how many there have been.
    pub settled_epoch: i64,
    pub settlements: u64,
    /// The deposits that wait, in all, and the shares asked back, in all.
    pub waiting_in: i64,
    pub asked_out: i64,
    /// What the last settlement set aside for the shares it burned and has not paid yet.
    pub owed_out: i64,
    /// How many holdings have a request, and how many of those the last settlement dealt and
    /// `Pay` has not.
    pub requests: u32,
    pub unsettled: u32,
    pub record: Record,
    /// What the vault was worth once the last settlement's requests were counted.
    pub value_after: i64,
    pub slots: [Slot; MAX_MARKETS],
}

impl Vault {
    pub const LEN: usize = 776;
    /// Eight numbers kept for a rule that needs some. Zero.
    pub const NUMBERS: usize = 296;
    const SLOTS: usize = 360;
    /// Four addresses kept for the rules on contracts: the contract program, an index, the
    /// contract held and the vault's stake in it. Zero.
    pub const CONTRACT: usize = 624;

    pub fn load(d: &[u8]) -> Self {
        let mut slots = [Slot::default(); MAX_MARKETS];
        for (index, slot) in slots.iter_mut().enumerate() {
            let at = Self::SLOTS + index * Slot::LEN;
            *slot = Slot::load(&d[at..at + Slot::LEN]);
        }
        Vault {
            bump: d[BUMP],
            authority_bump: d[3],
            cash_bump: d[4],
            waiting_bump: d[5],
            rule: d[6],
            count: d[7],
            number: u16_at(d, 8),
            perps: key_at(d, 16),
            mint: key_at(d, 48),
            token_program: key_at(d, 80),
            maker: key_at(d, 112),
            cap: i64_at(d, 144),
            period: i64_at(d, 152),
            max_age_slots: u64_at(d, 160),
            min_deposit: i64_at(d, 168),
            shares: i64_at(d, 176),
            value_per_share: i64_at(d, 184),
            settled_epoch: i64_at(d, 192),
            settlements: u64_at(d, 200),
            waiting_in: i64_at(d, 208),
            asked_out: i64_at(d, 216),
            owed_out: i64_at(d, 224),
            requests: u32_at(d, 232),
            unsettled: u32_at(d, 236),
            record: Record {
                value: i64_at(d, 240),
                shares: i64_at(d, 248),
                waiting: i64_at(d, 256),
                take: i64_at(d, 264),
                asked: i64_at(d, 272),
                burn: i64_at(d, 280),
            },
            value_after: i64_at(d, 288),
            slots,
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_VAULT, self.bump);
        d[3] = self.authority_bump;
        d[4] = self.cash_bump;
        d[5] = self.waiting_bump;
        d[6] = self.rule;
        d[7] = self.count;
        put(d, 8, &self.number.to_le_bytes());
        put(d, 16, &self.perps);
        put(d, 48, &self.mint);
        put(d, 80, &self.token_program);
        put(d, 112, &self.maker);
        put(d, 144, &self.cap.to_le_bytes());
        put(d, 152, &self.period.to_le_bytes());
        put(d, 160, &self.max_age_slots.to_le_bytes());
        put(d, 168, &self.min_deposit.to_le_bytes());
        put(d, 176, &self.shares.to_le_bytes());
        put(d, 184, &self.value_per_share.to_le_bytes());
        put(d, 192, &self.settled_epoch.to_le_bytes());
        put(d, 200, &self.settlements.to_le_bytes());
        put(d, 208, &self.waiting_in.to_le_bytes());
        put(d, 216, &self.asked_out.to_le_bytes());
        put(d, 224, &self.owed_out.to_le_bytes());
        put(d, 232, &self.requests.to_le_bytes());
        put(d, 236, &self.unsettled.to_le_bytes());
        put(d, 240, &self.record.value.to_le_bytes());
        put(d, 248, &self.record.shares.to_le_bytes());
        put(d, 256, &self.record.waiting.to_le_bytes());
        put(d, 264, &self.record.take.to_le_bytes());
        put(d, 272, &self.record.asked.to_le_bytes());
        put(d, 280, &self.record.burn.to_le_bytes());
        put(d, 288, &self.value_after.to_le_bytes());
        for (index, slot) in self.slots.iter().enumerate() {
            let at = Self::SLOTS + index * Slot::LEN;
            slot.store(&mut d[at..at + Slot::LEN]);
        }
    }

    /// The markets the rule trades.
    pub fn markets(&self) -> &[Slot] {
        &self.slots[..(self.count as usize).min(MAX_MARKETS)]
    }
}

/// One depositor's holding in one vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holding {
    pub bump: u8,
    pub vault: [u8; 32],
    pub owner: [u8; 32],
    pub shares: i64,
    /// The deposit that waits to be taken in.
    pub waiting: i64,
    /// The shares marked to be paid out. Never more than `shares`.
    pub asked: i64,
    /// The settlement that deals what waits here, counted from one. Zero with no request.
    pub round: u64,
}

impl Holding {
    pub const LEN: usize = 128;

    pub fn load(d: &[u8]) -> Self {
        Holding {
            bump: d[BUMP],
            vault: key_at(d, 8),
            owner: key_at(d, 40),
            shares: i64_at(d, 72),
            waiting: i64_at(d, 80),
            asked: i64_at(d, 88),
            round: u64_at(d, 96),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_HOLDING, self.bump);
        put(d, 8, &self.vault);
        put(d, 40, &self.owner);
        put(d, 72, &self.shares.to_le_bytes());
        put(d, 80, &self.waiting.to_le_bytes());
        put(d, 88, &self.asked.to_le_bytes());
        put(d, 96, &self.round.to_le_bytes());
    }

    /// Whether anything waits here: a deposit to come in, or shares to be paid out.
    pub fn has_request(&self) -> bool {
        self.waiting > 0 || self.asked > 0
    }

    /// Whether a settlement has dealt what waits here and `Pay` has not paid it yet.
    pub fn due(&self, settlements: u64) -> bool {
        self.has_request() && self.round <= settlements
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> Vault {
        Vault {
            bump: 1,
            authority_bump: 2,
            cash_bump: 3,
            waiting_bump: 4,
            rule: 2,
            count: 3,
            number: 9,
            perps: [5; 32],
            mint: [6; 32],
            token_program: [7; 32],
            maker: [8; 32],
            cap: 10,
            period: 11,
            max_age_slots: 12,
            min_deposit: 13,
            shares: 14,
            value_per_share: 15,
            settled_epoch: -16,
            settlements: 17,
            waiting_in: 18,
            asked_out: 19,
            owed_out: 20,
            requests: 21,
            unsettled: 22,
            record: Record {
                value: 23,
                shares: 24,
                waiting: 25,
                take: 26,
                asked: 27,
                burn: 28,
            },
            value_after: 29,
            slots: [
                Slot {
                    market: 30,
                    days: 31,
                    terms: [32; 32],
                    position: [33; 32],
                    target: -34,
                },
                Slot {
                    market: 35,
                    days: 36,
                    terms: [37; 32],
                    position: [38; 32],
                    target: 39,
                },
                Slot {
                    market: 40,
                    days: 41,
                    terms: [42; 32],
                    position: [43; 32],
                    target: 44,
                },
            ],
        }
    }

    #[test]
    fn every_account_reads_back_as_written() {
        let made = vault();
        let mut d = [0u8; Vault::LEN];
        made.store(&mut d);
        assert_eq!(Vault::load(&d), made);
        assert!(is_kind(&d, KIND_VAULT, Vault::LEN));
        assert_eq!(made.markets().len(), 3);

        let config = Config {
            bump: 1,
            platform: [2; 32],
            perps: [3; 32],
        };
        let mut d = [0u8; Config::LEN];
        config.store(&mut d);
        assert_eq!(Config::load(&d), config);

        let holding = Holding {
            bump: 1,
            vault: [2; 32],
            owner: [3; 32],
            shares: 4,
            waiting: 5,
            asked: 3,
            round: 6,
        };
        let mut d = [0u8; Holding::LEN];
        holding.store(&mut d);
        assert_eq!(Holding::load(&d), holding);
        assert!(!is_kind(&d, KIND_VAULT, Holding::LEN));
    }

    #[test]
    fn the_room_kept_for_later_rules_is_zero_and_no_field_lies_in_it() {
        let mut d = [0xffu8; Vault::LEN];
        vault().store(&mut d);
        assert!(d[Vault::NUMBERS..Vault::SLOTS]
            .iter()
            .all(|byte| *byte == 0));
        assert!(d[Vault::CONTRACT..].iter().all(|byte| *byte == 0));
        assert_eq!(Vault::SLOTS, Vault::NUMBERS + 8 * 8);
        assert_eq!(Vault::CONTRACT, Vault::SLOTS + MAX_MARKETS * Slot::LEN);
        assert_eq!(Vault::LEN, Vault::CONTRACT + 4 * 32 + 24);
        // every byte before the kept room is a field's: writing a vault of all ones leaves
        // no byte of its numbers at zero that a field should hold
        let mut ones = vault();
        ones.value_after = -1;
        ones.store(&mut d);
        assert_eq!(&d[288..296], &[0xff; 8]);
    }

    #[test]
    fn a_holding_is_due_once_its_settlement_has_happened() {
        let mut holding = Holding {
            bump: 0,
            vault: [0; 32],
            owner: [0; 32],
            shares: 10,
            waiting: 0,
            asked: 0,
            round: 0,
        };
        assert!(!holding.has_request() && !holding.due(5));
        holding.asked = 4;
        holding.round = 3;
        assert!(holding.has_request());
        assert!(!holding.due(2) && holding.due(3) && holding.due(4));
        holding.asked = 0;
        holding.waiting = 1;
        assert!(holding.due(3));
    }
}
