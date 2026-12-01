//! The vault program's instructions, as their data. The first byte says which. Integers are
//! little-endian, money in the mint's smallest unit, a size in thousandths of a lot.
//!
//!  0 Initialize     platform (32), the perps program vaults trade on (32)
//!  1 Create         the vault's number (2), rule (1: 1 the yield lock, 2 the basket), cap (8),
//!                   the settlement period in seconds (8), the oldest terms a market is valued
//!                   from, in slots, or zero for any (8), the least deposit (8), the maker
//!                   whose curve it trades (32), how many markets (1), then per market: its
//!                   number (2) and its tenor in days (2)
//!  2 AskDeposit     amount (8)
//!  3 CancelDeposit
//!  4 AskWithdraw    the shares marked to be paid out, in place of any marked before (8)
//!  5 Settle
//!  6 Rebalance      the market's place in the vault, from 0 (1), side (1: 0 buy, 1 sell),
//!                   lots (8). With no lots it trades nothing and only puts the margin right
//!  7 Pay
//!  8 Collect

use crate::error::VaultError;
use pinocchio::error::ProgramError;
use whether_program_core::vault::MAX_MARKETS;
use whether_program_core::Side;

/// What `Create` says of a vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Made {
    pub number: u16,
    pub rule: u8,
    pub cap: i64,
    pub period: i64,
    pub max_age_slots: u64,
    pub min_deposit: i64,
    pub maker: [u8; 32],
    pub count: u8,
    /// Each market's number and tenor. Those past `count` are zero.
    pub markets: [(u16, u16); MAX_MARKETS],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instruction {
    Initialize { platform: [u8; 32], perps: [u8; 32] },
    Create(Made),
    AskDeposit { amount: i64 },
    CancelDeposit,
    AskWithdraw { shares: i64 },
    Settle,
    Rebalance { place: u8, side: Side, lots: i64 },
    Pay,
    Collect,
}

fn bad() -> ProgramError {
    VaultError::BadInstruction.into()
}

fn i64_at(d: &[u8], at: usize) -> i64 {
    i64::from_le_bytes(d[at..at + 8].try_into().expect("8 bytes"))
}
fn u64_at(d: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(d[at..at + 8].try_into().expect("8 bytes"))
}
fn u16_at(d: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([d[at], d[at + 1]])
}
fn key_at(d: &[u8], at: usize) -> [u8; 32] {
    d[at..at + 32].try_into().expect("32 bytes")
}

/// The bytes of `Create` before its markets.
const MADE_HEAD: usize = 68;

impl Instruction {
    pub fn parse(data: &[u8]) -> Result<Self, ProgramError> {
        let (tag, d) = data.split_first().ok_or_else(bad)?;
        match (*tag, d.len()) {
            (0, 64) => Ok(Instruction::Initialize {
                platform: key_at(d, 0),
                perps: key_at(d, 32),
            }),
            (1, n) if n >= MADE_HEAD => {
                let count = d[67];
                if count as usize > MAX_MARKETS || n != MADE_HEAD + 4 * count as usize {
                    return Err(bad());
                }
                let mut markets = [(0u16, 0u16); MAX_MARKETS];
                for (index, market) in markets.iter_mut().take(count as usize).enumerate() {
                    let at = MADE_HEAD + 4 * index;
                    *market = (u16_at(d, at), u16_at(d, at + 2));
                }
                Ok(Instruction::Create(Made {
                    number: u16_at(d, 0),
                    rule: d[2],
                    cap: i64_at(d, 3),
                    period: i64_at(d, 11),
                    max_age_slots: u64_at(d, 19),
                    min_deposit: i64_at(d, 27),
                    maker: key_at(d, 35),
                    count,
                    markets,
                }))
            }
            (2, 8) => Ok(Instruction::AskDeposit {
                amount: i64_at(d, 0),
            }),
            (3, 0) => Ok(Instruction::CancelDeposit),
            (4, 8) => Ok(Instruction::AskWithdraw {
                shares: i64_at(d, 0),
            }),
            (5, 0) => Ok(Instruction::Settle),
            (6, 10) => Ok(Instruction::Rebalance {
                place: d[0],
                side: match d[1] {
                    0 => Side::Buy,
                    1 => Side::Sell,
                    _ => return Err(bad()),
                },
                lots: i64_at(d, 2),
            }),
            (7, 0) => Ok(Instruction::Pay),
            (8, 0) => Ok(Instruction::Collect),
            _ => Err(bad()),
        }
    }

    /// The instruction as its data: what a client sends.
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Instruction::Initialize { platform, perps } => {
                let mut out = vec![0u8];
                out.extend(platform);
                out.extend(perps);
                out
            }
            Instruction::Create(made) => {
                let mut out = vec![1u8];
                out.extend(made.number.to_le_bytes());
                out.push(made.rule);
                out.extend(made.cap.to_le_bytes());
                out.extend(made.period.to_le_bytes());
                out.extend(made.max_age_slots.to_le_bytes());
                out.extend(made.min_deposit.to_le_bytes());
                out.extend(made.maker);
                out.push(made.count);
                for (market, days) in made.markets.iter().take(made.count as usize) {
                    out.extend(market.to_le_bytes());
                    out.extend(days.to_le_bytes());
                }
                out
            }
            Instruction::AskDeposit { amount } => {
                let mut out = vec![2u8];
                out.extend(amount.to_le_bytes());
                out
            }
            Instruction::CancelDeposit => vec![3u8],
            Instruction::AskWithdraw { shares } => {
                let mut out = vec![4u8];
                out.extend(shares.to_le_bytes());
                out
            }
            Instruction::Settle => vec![5u8],
            Instruction::Rebalance { place, side, lots } => {
                let mut out = vec![6u8, *place, u8::from(*side == Side::Sell)];
                out.extend(lots.to_le_bytes());
                out
            }
            Instruction::Pay => vec![7u8],
            Instruction::Collect => vec![8u8],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every() -> Vec<Instruction> {
        vec![
            Instruction::Initialize {
                platform: [1; 32],
                perps: [2; 32],
            },
            Instruction::Create(Made {
                number: 7,
                rule: 1,
                cap: 1_000_000,
                period: 604_800,
                max_age_slots: 450_000,
                min_deposit: 1_000_000,
                maker: [3; 32],
                count: 1,
                markets: [(3, 2), (0, 0), (0, 0)],
            }),
            Instruction::Create(Made {
                number: 8,
                rule: 2,
                cap: 5,
                period: 9,
                max_age_slots: 0,
                min_deposit: 1,
                maker: [4; 32],
                count: 3,
                markets: [(1, 2), (3, 4), (5, 6)],
            }),
            Instruction::AskDeposit { amount: 77 },
            Instruction::CancelDeposit,
            Instruction::AskWithdraw { shares: 5 },
            Instruction::Settle,
            Instruction::Rebalance {
                place: 2,
                side: Side::Sell,
                lots: 1_500,
            },
            Instruction::Rebalance {
                place: 0,
                side: Side::Buy,
                lots: 0,
            },
            Instruction::Pay,
            Instruction::Collect,
        ]
    }

    #[test]
    fn each_instruction_is_read_back_from_its_bytes() {
        for instruction in every() {
            assert_eq!(
                Instruction::parse(&instruction.encode()).unwrap(),
                instruction
            );
        }
    }

    #[test]
    fn a_wrong_length_a_wrong_tag_and_a_wrong_count_are_refused() {
        for instruction in every() {
            let mut data = instruction.encode();
            data.push(0);
            assert!(Instruction::parse(&data).is_err(), "{instruction:?}");
        }
        assert!(Instruction::parse(&[]).is_err());
        assert!(Instruction::parse(&[9u8]).is_err());
        assert!(Instruction::parse(&[2u8, 1]).is_err());
        // more markets than a rule trades
        let mut data = every()[2].encode();
        data[68] = 4;
        data.extend([0u8; 4]);
        assert!(Instruction::parse(&data).is_err());
        // a side that is neither
        let mut data = every()[7].encode();
        data[2] = 2;
        assert!(Instruction::parse(&data).is_err());
    }
}
