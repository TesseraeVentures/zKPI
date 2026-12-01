//! The program's accounts, as bytes. Every account is at an address derived from the program:
//!
//! - Config, seeds ["config"]: the platform, the mint, the attestors and how many must agree,
//!   the challenge window in slots, the fee on an entry, and whether new entries are paused.
//! - Index, seeds ["index", id (2)]: the card's hash, the collar, the weight of a step, where
//!   the average and the index stand, what each attestor has posted, the agreed observation
//!   inside its window, and the last sixteen final observations.
//! - Contract, seeds ["contract", index id (2), last epoch (8), levels (1)], and then its
//!   kind (1) and its number (1) unless it is a contract by levels with number 0: its kind,
//!   its number, its window, its one or two levels, the slot entries stop at and the slot it
//!   times out at, what it has counted, its value and outcome once settled, and how many
//!   units are open.
//! - Maker, seeds ["maker", key (32)]: whether it is admitted, and its quoting key.
//! - Stake, seeds ["stake", contract (32), taker (32), maker key (32), side (1)]: units, what
//!   the taker paid and what the maker locked, and who paid the account's rent.
//! - Used, seeds ["used", maker key (32), quote id (8)]: that a quote was taken, until its
//!   last slot has passed.
//!
//! and three kinds of token account of the mint, whose tokens the config holds: a contract's
//! escrow, seeds ["escrow", contract (32)], a maker's pool, seeds ["pool", maker key (32)],
//! and the treasury of fees, seeds ["treasury"].
//!
//! Integers are little-endian. The first three bytes of every account are its kind, the
//! layout's version and the bump of its address.

use whether_program_core::kpi::{
    self, Agreed, Contract, Index, Kept, Kind, Stake, Vote, KEPT, MAX_ATTESTORS, MAX_LEVELS,
};

pub const CONFIG_SEED: &[u8] = b"config";
pub const INDEX_SEED: &[u8] = b"index";
pub const CONTRACT_SEED: &[u8] = b"contract";
pub const ESCROW_SEED: &[u8] = b"escrow";
pub const MAKER_SEED: &[u8] = b"maker";
pub const POOL_SEED: &[u8] = b"pool";
pub const STAKE_SEED: &[u8] = b"stake";
pub const USED_SEED: &[u8] = b"used";
pub const TREASURY_SEED: &[u8] = b"treasury";
pub const RING_SEED: &[u8] = b"ring";

pub const KIND_CONFIG: u8 = 1;
pub const KIND_INDEX: u8 = 2;
pub const KIND_CONTRACT: u8 = 3;
pub const KIND_MAKER: u8 = 4;
pub const KIND_STAKE: u8 = 5;
pub const KIND_USED: u8 = 6;
pub const KIND_RING: u8 = 7;
pub const LAYOUT_VERSION: u8 = 1;
/// Where every account keeps the bump of its address.
pub const BUMP: usize = 2;

pub fn is_kind(d: &[u8], kind: u8, len: usize) -> bool {
    d.len() == len && d[0] == kind && d[1] == LAYOUT_VERSION
}

fn u16_at(d: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(d[at..at + 2].try_into().expect("2 bytes"))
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

/// The config account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub bump: u8,
    /// While set, no entry is taken. Nothing else stops.
    pub paused: bool,
    pub treasury_bump: u8,
    /// How many of `attestors` count, and how many of them must post the same value.
    pub attestor_count: u8,
    pub needed: u8,
    /// The fee on an entry, in hundredths of a percent of the payout.
    pub fee_bps: u16,
    /// How many slots an agreed observation may be replaced for.
    pub window: u64,
    pub platform: [u8; 32],
    pub mint: [u8; 32],
    pub token_program: [u8; 32],
    pub attestors: [[u8; 32]; MAX_ATTESTORS],
}

impl Config {
    pub const LEN: usize = 216;

    pub fn load(d: &[u8]) -> Self {
        Config {
            bump: d[BUMP],
            paused: d[3] == 1,
            attestor_count: d[4],
            needed: d[5],
            fee_bps: u16_at(d, 6),
            window: u64_at(d, 8),
            treasury_bump: d[16],
            platform: key_at(d, 24),
            mint: key_at(d, 56),
            token_program: key_at(d, 88),
            attestors: [key_at(d, 120), key_at(d, 152), key_at(d, 184)],
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_CONFIG, self.bump);
        d[3] = u8::from(self.paused);
        d[4] = self.attestor_count;
        d[5] = self.needed;
        put(d, 6, &self.fee_bps.to_le_bytes());
        put(d, 8, &self.window.to_le_bytes());
        d[16] = self.treasury_bump;
        put(d, 24, &self.platform);
        put(d, 56, &self.mint);
        put(d, 88, &self.token_program);
        for (at, attestor) in self.attestors.iter().enumerate() {
            put(d, 120 + 32 * at, attestor);
        }
    }

    /// The attestors that count.
    pub fn attesting(&self) -> &[[u8; 32]] {
        &self.attestors[..(self.attestor_count as usize).min(MAX_ATTESTORS)]
    }

    /// Which attestor a key is, if it is one.
    pub fn attestor(&self, key: &[u8; 32]) -> Option<usize> {
        self.attesting().iter().position(|held| held == key)
    }
}

/// An index: its card, the rules' state, and its last final observations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexAccount {
    pub bump: u8,
    pub id: u16,
    /// The hash of the methodology card the index is made under.
    pub card: [u8; 32],
    pub state: Index,
    pub kept: Kept,
}

const VOTES_AT: usize = 80;
const VOTE_LEN: usize = 56;
const AGREED_AT: usize = VOTES_AT + MAX_ATTESTORS * VOTE_LEN;
const KEPT_AT: usize = AGREED_AT + 72;

impl IndexAccount {
    pub const LEN: usize = KEPT_AT + 8 + 16 * KEPT;

    pub fn load(d: &[u8]) -> Self {
        let mut votes = [None; MAX_ATTESTORS];
        for (number, vote) in votes.iter_mut().enumerate() {
            let at = VOTES_AT + number * VOTE_LEN;
            *vote = (d[at] == 1).then(|| Vote {
                epoch: u64_at(d, at + 8),
                value: i64_at(d, at + 16),
                inputs: key_at(d, at + 24),
            });
        }
        let agreed = (d[AGREED_AT] == 1).then(|| Agreed {
            epoch: u64_at(d, AGREED_AT + 8),
            value: i64_at(d, AGREED_AT + 16),
            before: (d[AGREED_AT + 1] == 1).then(|| i64_at(d, AGREED_AT + 24)),
            slot: u64_at(d, AGREED_AT + 32),
            inputs: key_at(d, AGREED_AT + 40),
        });
        let mut kept = Kept::EMPTY;
        kept.count = d[KEPT_AT].min(KEPT as u8);
        kept.next = d[KEPT_AT + 1] % KEPT as u8;
        for at in 0..KEPT {
            kept.epochs[at] = u64_at(d, KEPT_AT + 8 + 8 * at);
            kept.values[at] = i64_at(d, KEPT_AT + 8 + 8 * (KEPT + at));
        }
        IndexAccount {
            bump: d[BUMP],
            id: u16_at(d, 4),
            card: key_at(d, 48),
            state: Index {
                floor: i64_at(d, 8),
                cap: i64_at(d, 16),
                steps: u16_at(d, 6),
                average: (d[3] == 1).then(|| i64_at(d, 24)),
                index: i64_at(d, 32),
                epoch: u64_at(d, 40),
                votes,
                agreed,
            },
            kept,
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_INDEX, self.bump);
        let state = &self.state;
        d[3] = u8::from(state.average.is_some());
        put(d, 4, &self.id.to_le_bytes());
        put(d, 6, &state.steps.to_le_bytes());
        put(d, 8, &state.floor.to_le_bytes());
        put(d, 16, &state.cap.to_le_bytes());
        put(d, 24, &state.average.unwrap_or(0).to_le_bytes());
        put(d, 32, &state.index.to_le_bytes());
        put(d, 40, &state.epoch.to_le_bytes());
        put(d, 48, &self.card);
        for (number, vote) in state.votes.iter().enumerate() {
            let at = VOTES_AT + number * VOTE_LEN;
            if let Some(vote) = vote {
                d[at] = 1;
                put(d, at + 8, &vote.epoch.to_le_bytes());
                put(d, at + 16, &vote.value.to_le_bytes());
                put(d, at + 24, &vote.inputs);
            }
        }
        if let Some(agreed) = &state.agreed {
            d[AGREED_AT] = 1;
            d[AGREED_AT + 1] = u8::from(agreed.before.is_some());
            put(d, AGREED_AT + 8, &agreed.epoch.to_le_bytes());
            put(d, AGREED_AT + 16, &agreed.value.to_le_bytes());
            put(d, AGREED_AT + 24, &agreed.before.unwrap_or(0).to_le_bytes());
            put(d, AGREED_AT + 32, &agreed.slot.to_le_bytes());
            put(d, AGREED_AT + 40, &agreed.inputs);
        }
        d[KEPT_AT] = self.kept.count;
        d[KEPT_AT + 1] = self.kept.next;
        for at in 0..KEPT {
            put(d, KEPT_AT + 8 + 8 * at, &self.kept.epochs[at].to_le_bytes());
            put(
                d,
                KEPT_AT + 8 + 8 * (KEPT + at),
                &self.kept.values[at].to_le_bytes(),
            );
        }
    }
}

/// The seeds of a contract's address. A contract by levels with number 0 has the four every
/// contract had before there were kinds and numbers, so its address is what it was. Any other
/// has those four and then its kind and its number. An address is made from its seeds one
/// after another, and the two shapes differ in length, so no contract of one shape is at the
/// address of a contract of the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContractSeeds {
    index: [u8; 2],
    last_epoch: [u8; 8],
    levels: [u8; 1],
    kind: [u8; 1],
    number: [u8; 1],
}

impl ContractSeeds {
    /// The most seeds a contract's address has, before its bump.
    pub const MOST: usize = 6;

    pub fn of(index: u16, last_epoch: u64, level_count: u8, kind: Kind, number: u8) -> Self {
        ContractSeeds {
            index: index.to_le_bytes(),
            last_epoch: last_epoch.to_le_bytes(),
            levels: [level_count],
            kind: [kind.byte()],
            number: [number],
        }
    }

    /// Whether these are the four seeds of a contract by levels with number 0.
    pub fn plain(&self) -> bool {
        self.kind == [Kind::Levels.byte()] && self.number == [0]
    }

    /// The seeds in order: the first `count` of the six are the address's.
    pub fn seeds(&self) -> ([&[u8]; Self::MOST], usize) {
        let all: [&[u8]; Self::MOST] = [
            CONTRACT_SEED,
            &self.index,
            &self.last_epoch,
            &self.levels,
            &self.kind,
            &self.number,
        ];
        (all, if self.plain() { 4 } else { Self::MOST })
    }
}

/// A contract on an index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContractAccount {
    pub bump: u8,
    pub escrow_bump: u8,
    /// The index it settles on.
    pub index: u16,
    /// Its number among the contracts of its index, its last epoch, its count of levels and
    /// its kind: an index and a last epoch hold a chain of strikes, one number each.
    pub number: u8,
    pub state: Contract,
}

impl ContractAccount {
    pub const LEN: usize = 72;
    /// Where the kind and the number are kept. Both bytes were unused and zero before there
    /// were kinds and numbers, so a contract written then reads as one by levels, number 0.
    pub const KIND_AT: usize = 11;
    pub const NUMBER_AT: usize = 12;

    /// Whether the account's kind is one there is. `load` reads any other as by levels, so
    /// the program refuses such an account before it loads it.
    pub fn kind_known(d: &[u8]) -> bool {
        Kind::of(d[Self::KIND_AT]).is_some()
    }

    /// The seeds of this contract's address.
    pub fn seeds(&self) -> ContractSeeds {
        ContractSeeds::of(
            self.index,
            self.state.last_epoch(),
            self.state.level_count,
            self.state.kind,
            self.number,
        )
    }

    pub fn load(d: &[u8]) -> Self {
        let mut levels = [0; MAX_LEVELS];
        for (at, level) in levels.iter_mut().enumerate() {
            *level = i64_at(d, 24 + 8 * at);
        }
        ContractAccount {
            bump: d[BUMP],
            escrow_bump: d[3],
            index: u16_at(d, 4),
            number: d[Self::NUMBER_AT],
            state: Contract {
                kind: Kind::of(d[Self::KIND_AT]).unwrap_or(Kind::Levels),
                epochs: d[6],
                level_count: d[7],
                counted: d[8],
                settled: d[9] == 1,
                outcome: d[10],
                first_epoch: u64_at(d, 16),
                levels,
                close_slot: u64_at(d, 40),
                timeout_slot: u64_at(d, 48),
                sum: i64_at(d, 56),
                open_units: i64_at(d, 64),
            },
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_CONTRACT, self.bump);
        let state = &self.state;
        d[3] = self.escrow_bump;
        put(d, 4, &self.index.to_le_bytes());
        d[6] = state.epochs;
        d[7] = state.level_count;
        d[8] = state.counted;
        d[9] = u8::from(state.settled);
        d[10] = state.outcome;
        d[Self::KIND_AT] = state.kind.byte();
        d[Self::NUMBER_AT] = self.number;
        put(d, 16, &state.first_epoch.to_le_bytes());
        for (at, level) in state.levels.iter().enumerate() {
            put(d, 24 + 8 * at, &level.to_le_bytes());
        }
        put(d, 40, &state.close_slot.to_le_bytes());
        put(d, 48, &state.timeout_slot.to_le_bytes());
        put(d, 56, &state.sum.to_le_bytes());
        put(d, 64, &state.open_units.to_le_bytes());
    }
}

/// A maker: its own key, and the key its quotes are signed with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Maker {
    pub bump: u8,
    pub pool_bump: u8,
    pub admitted: bool,
    pub key: [u8; 32],
    pub quoter: [u8; 32],
}

impl Maker {
    pub const LEN: usize = 72;

    pub fn load(d: &[u8]) -> Self {
        Maker {
            bump: d[BUMP],
            pool_bump: d[3],
            admitted: d[4] == 1,
            key: key_at(d, 8),
            quoter: key_at(d, 40),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_MAKER, self.bump);
        d[3] = self.pool_bump;
        d[4] = u8::from(self.admitted);
        put(d, 8, &self.key);
        put(d, 40, &self.quoter);
    }
}

/// What one taker holds on one side of a contract against one maker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StakeAccount {
    pub bump: u8,
    pub contract: [u8; 32],
    pub taker: [u8; 32],
    pub maker: [u8; 32],
    /// Who paid the account's rent, and is given it back when the stake is closed: the taker,
    /// or a relayer that pays for them.
    pub payer: [u8; 32],
    pub state: Stake,
}

impl StakeAccount {
    pub const LEN: usize = 160;

    pub fn load(d: &[u8]) -> Self {
        StakeAccount {
            bump: d[BUMP],
            contract: key_at(d, 8),
            taker: key_at(d, 40),
            maker: key_at(d, 72),
            payer: key_at(d, 128),
            state: Stake {
                side: d[3],
                units: i64_at(d, 104),
                taker_paid: i64_at(d, 112),
                maker_locked: i64_at(d, 120),
            },
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_STAKE, self.bump);
        d[3] = self.state.side;
        put(d, 8, &self.contract);
        put(d, 40, &self.taker);
        put(d, 72, &self.maker);
        put(d, 104, &self.state.units.to_le_bytes());
        put(d, 112, &self.state.taker_paid.to_le_bytes());
        put(d, 120, &self.state.maker_locked.to_le_bytes());
        put(d, 128, &self.payer);
    }
}

/// That a quote was taken: kept until the quote's last slot has passed, so that it cannot be
/// taken twice, and then closed by anyone, with its rent back to whoever paid it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Used {
    pub bump: u8,
    pub maker: [u8; 32],
    pub quote_id: u64,
    pub last_slot: u64,
    pub payer: [u8; 32],
}

impl Used {
    pub const LEN: usize = 88;

    pub fn load(d: &[u8]) -> Self {
        Used {
            bump: d[BUMP],
            quote_id: u64_at(d, 8),
            last_slot: u64_at(d, 16),
            maker: key_at(d, 24),
            payer: key_at(d, 56),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_USED, self.bump);
        put(d, 8, &self.quote_id.to_le_bytes());
        put(d, 16, &self.last_slot.to_le_bytes());
        put(d, 24, &self.maker);
        put(d, 56, &self.payer);
    }
}

/// The privacy ring authorized to enter, claim and refund contracts via CPI, stored in its own
/// PDA (`["ring"]`) so existing devnet Config accounts keep their 216-byte layout unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ring {
    pub bump: u8,
    /// The ring program's authority PDA (`["authority"]`), or None when disabled.
    pub authority: Option<[u8; 32]>,
}

impl Ring {
    pub const LEN: usize = 40;

    pub fn load(d: &[u8]) -> Self {
        Ring {
            bump: d[BUMP],
            authority: (d[3] == 1).then(|| key_at(d, 8)),
        }
    }

    pub fn store(&self, d: &mut [u8]) {
        head(d, KIND_RING, self.bump);
        d[3] = u8::from(self.authority.is_some());
        put(d, 8, &self.authority.unwrap_or([0u8; 32]));
    }
}

/// The attestors as an instruction names them: one to three keys someone can sign for, each
/// once, and a count that must agree of at least one and no more than there are.
pub fn check_attestors(attestors: &[[u8; 32]], needed: u8) -> bool {
    let count = attestors.len();
    (1..=MAX_ATTESTORS).contains(&count)
        && (1..=count).contains(&(needed as usize))
        && attestors.iter().all(|key| *key != [0u8; 32])
        && (0..count).all(|at| !attestors[..at].contains(&attestors[at]))
}

/// How many sides a contract by levels has: one more than its `levels`. A slope has two.
pub fn sides(levels: u8) -> u8 {
    levels + 1
}

/// The rules' limits this crate's layouts rest on.
const _: () = assert!(kpi::KEPT == 16 && kpi::MAX_ATTESTORS == 3 && kpi::MAX_LEVELS == 2);

#[cfg(test)]
mod tests {
    use super::*;

    fn vote(epoch: u64) -> Vote {
        Vote {
            epoch,
            value: 1_000 + epoch as i64,
            inputs: [epoch as u8; 32],
        }
    }

    #[test]
    fn every_account_comes_back_as_it_was_stored() {
        let config = Config {
            bump: 254,
            paused: true,
            treasury_bump: 253,
            attestor_count: 3,
            needed: 2,
            fee_bps: 15,
            window: 34_000,
            platform: [1; 32],
            mint: [2; 32],
            token_program: [3; 32],
            attestors: [[4; 32], [5; 32], [6; 32]],
        };
        let mut d = [0xAAu8; Config::LEN];
        config.store(&mut d);
        assert!(is_kind(&d, KIND_CONFIG, Config::LEN));
        assert_eq!(Config::load(&d), config);
        assert_eq!(config.attestor(&[5; 32]), Some(1));
        assert_eq!(config.attestor(&[7; 32]), None);
        let fewer = Config {
            attestor_count: 1,
            ..config
        };
        assert_eq!(
            (fewer.attesting().len(), fewer.attestor(&[5; 32])),
            (1, None)
        );

        let mut state = Index::new(4_100_000, 7_200_000, 7, Some(5_044_975), 1_098).unwrap();
        state.votes = [Some(vote(1_100)), None, Some(vote(1_101))];
        state.agreed = Some(Agreed {
            epoch: 1_099,
            value: 5_100_000,
            inputs: [9; 32],
            before: Some(5_044_975),
            slot: 77,
        });
        let mut kept = Kept::EMPTY;
        for epoch in 0..20 {
            kept.push(kpi::Final {
                epoch: 1_080 + epoch,
                value: 5_000_000 + epoch as i64,
            });
        }
        let index = IndexAccount {
            bump: 250,
            id: 3,
            card: [8; 32],
            state,
            kept,
        };
        let mut d = [0xAAu8; IndexAccount::LEN];
        index.store(&mut d);
        assert!(is_kind(&d, KIND_INDEX, IndexAccount::LEN));
        assert_eq!(IndexAccount::load(&d), index);
        assert_eq!(IndexAccount::LEN, 584);
        // with nothing yet: no average, no vote, nothing agreed, nothing kept
        let bare = IndexAccount {
            state: Index::new(0, 2_400_000_000, 7, None, 0).unwrap(),
            kept: Kept::EMPTY,
            ..index
        };
        bare.store(&mut d);
        assert_eq!(IndexAccount::load(&d), bare);

        let mut contract = Contract::new(1_100, 7, &[2_900_000_000], 500, 900).unwrap();
        contract.counted = 3;
        contract.sum = 1_250_000_000;
        contract.open_units = 190;
        let held = ContractAccount {
            bump: 249,
            escrow_bump: 248,
            index: 3,
            number: 0,
            state: contract,
        };
        let mut d = [0xAAu8; ContractAccount::LEN];
        held.store(&mut d);
        assert!(is_kind(&d, KIND_CONTRACT, ContractAccount::LEN));
        assert_eq!(ContractAccount::load(&d), held);
        // by levels with number 0, it is byte for byte what it was before there were kinds
        // and numbers: the five bytes that were unused are still zero
        assert_eq!(d[11..16], [0; 5]);
        let mut range = Contract::new(1_100, 32, &[5, 9], 500, 900).unwrap();
        (range.settled, range.outcome, range.counted) = (true, 2, 32);
        let held = ContractAccount {
            state: range,
            ..held
        };
        held.store(&mut d);
        assert_eq!(ContractAccount::load(&d), held);
        // a slope with a number: the kind at byte 11 and the number at byte 12
        let mut slope = Contract::of(Kind::Slope, 1_100, 28, &[5, 9], 500, 900).unwrap();
        (slope.counted, slope.sum, slope.open_units) = (12, 7, 40);
        let held = ContractAccount {
            number: 201,
            state: slope,
            ..held
        };
        held.store(&mut d);
        assert_eq!((d[11], d[12], d[13..16] == [0; 3]), (1, 201, true));
        assert_eq!(ContractAccount::load(&d), held);
        assert!(ContractAccount::kind_known(&d));
        // a kind there is not is known not to be one
        d[11] = 2;
        assert!(!ContractAccount::kind_known(&d));

        let maker = Maker {
            bump: 247,
            pool_bump: 246,
            admitted: true,
            key: [10; 32],
            quoter: [11; 32],
        };
        let mut d = [0xAAu8; Maker::LEN];
        maker.store(&mut d);
        assert!(is_kind(&d, KIND_MAKER, Maker::LEN));
        assert_eq!(Maker::load(&d), maker);

        let stake = StakeAccount {
            bump: 245,
            contract: [12; 32],
            taker: [13; 32],
            maker: [10; 32],
            payer: [14; 32],
            state: Stake {
                side: 1,
                units: 150,
                taker_paid: 97_000_000,
                maker_locked: 53_000_000,
            },
        };
        let mut d = [0xAAu8; StakeAccount::LEN];
        stake.store(&mut d);
        assert!(is_kind(&d, KIND_STAKE, StakeAccount::LEN));
        assert_eq!(StakeAccount::load(&d), stake);

        let used = Used {
            bump: 244,
            maker: [10; 32],
            quote_id: 77,
            last_slot: 12_345,
            payer: [13; 32],
        };
        let mut d = [0xAAu8; Used::LEN];
        used.store(&mut d);
        assert!(is_kind(&d, KIND_USED, Used::LEN));
        assert_eq!(Used::load(&d), used);
        // an account of another kind, version or size is not taken for this one
        assert!(!is_kind(&d, KIND_STAKE, Used::LEN));
        assert!(!is_kind(&d[..Used::LEN - 1], KIND_USED, Used::LEN));
        d[1] = 2;
        assert!(!is_kind(&d, KIND_USED, Used::LEN));

        let ring = Ring {
            bump: 243,
            authority: Some([15; 32]),
        };
        let mut r = [0xAAu8; Ring::LEN];
        ring.store(&mut r);
        assert!(is_kind(&r, KIND_RING, Ring::LEN));
        assert_eq!(Ring::load(&r), ring);
        let cleared = Ring {
            bump: 243,
            authority: None,
        };
        cleared.store(&mut r);
        assert_eq!(Ring::load(&r), cleared);
    }

    #[test]
    fn a_contract_by_levels_with_number_0_keeps_the_seeds_it_had() {
        let plain = ContractSeeds::of(3, 1_106, 1, Kind::Levels, 0);
        let (seeds, count) = plain.seeds();
        assert!(plain.plain());
        assert_eq!(
            seeds[..count],
            [
                &b"contract"[..],
                &3u16.to_le_bytes(),
                &1_106u64.to_le_bytes(),
                &[1]
            ]
        );
        // any other has those four, then its kind and its number
        let mut seen = vec![seeds[..count].concat()];
        for (levels, kind, number) in [
            (2, Kind::Levels, 0),
            (1, Kind::Levels, 1),
            (2, Kind::Levels, 1),
            (2, Kind::Slope, 0),
            (2, Kind::Slope, 1),
            (2, Kind::Slope, 255),
        ] {
            let held = ContractSeeds::of(3, 1_106, levels, kind, number);
            let (seeds, count) = held.seeds();
            let plain = kind == Kind::Levels && number == 0;
            assert_eq!((held.plain(), count), (plain, if plain { 4 } else { 6 }));
            assert_eq!(seeds[3], &[levels]);
            if !plain {
                assert_eq!((seeds[4], seeds[5]), (&[kind.byte()][..], &[number][..]));
            }
            // No two are the same bytes. An address is made from the seeds one after another
            // and then one byte of bump, so the two shapes, of 19 and of 21 bytes, never make
            // the same address either.
            let bytes = seeds[..count].concat();
            assert_eq!(bytes.len(), if plain { 19 } else { 21 });
            assert!(!seen.contains(&bytes));
            seen.push(bytes);
        }
    }

    #[test]
    fn attestors_are_one_to_three_keys_each_once() {
        let (a, b, c) = ([1u8; 32], [2u8; 32], [3u8; 32]);
        assert!(check_attestors(&[a], 1));
        assert!(check_attestors(&[a, b, c], 2));
        assert!(check_attestors(&[a, b, c], 3));
        assert!(!check_attestors(&[], 1));
        assert!(!check_attestors(&[a, b, c, [4; 32]], 2));
        assert!(!check_attestors(&[a, b], 0));
        assert!(!check_attestors(&[a, b], 3));
        assert!(!check_attestors(&[a, a], 1));
        assert!(!check_attestors(&[a, [0; 32]], 1));
        assert_eq!((sides(1), sides(2)), (2, 3));
    }
}
