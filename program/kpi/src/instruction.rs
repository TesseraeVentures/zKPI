//! The program's instructions, as their data. The first byte says which. Integers are
//! little-endian, a value in millionths of the index's unit, a price in millionths of the
//! payout, money in the mint's smallest unit.
//!
//!  0 Initialize           platform (32), how many attestors (1), how many must agree (1),
//!                         three attestors (96, the unused ones zero), the challenge window in
//!                         slots (8), the fee on an entry in hundredths of a percent (2)
//!  1 SetAttestors         how many (1), how many must agree (1), three attestors (96)
//!  2 SetPaused            paused (1)
//!  3 ListIndex            id (2), the card's hash (32), floor (8), cap (8), steps (2), has an
//!                         average so far (1), that average (8), its last epoch (8)
//!  4 PostObservation      epoch (8), value (8), the hash of its inputs (32)
//!  5 ReplaceObservation   the same
//!  6 FinalizeObservation  nothing
//!  7 ListContract         first epoch (8), epochs (1), how many levels (1), two levels (16,
//!                         the second zero for one level), the slot entries stop at (8), the
//!                         slot it times out at (8). Those 42 bytes list a contract by levels
//!                         with number 0, as they always did. Two more list any contract: its
//!                         kind (1: 0 by levels, 1 a slope) and its number (1)
//!  8 AdmitMaker           the maker's key (32), admitted (1)
//!  9 SetQuoter            the quoting key (32)
//! 10 FundPool             amount (8)
//! 11 WithdrawPool         amount (8)
//! 12 Enter                units (8), then the quote's own numbers: side (1), units (8),
//!                         price (8), last slot (8), quote id (8)
//! 13 Settle               nothing
//! 14 Claim                nothing
//! 15 Refund               nothing
//! 16 WithdrawTreasury     amount (8)
//! 17 CloseUsed            nothing
//! 18 SetRing              has ring (1), ring authority (32)
//! 19 EnterRing            units (8), then the quote's own numbers: side (1), units (8),
//!                         price (8), last slot (8), quote id (8)
//! 20 ClaimRing            side (1), units (8), taker paid (8)
//! 21 RefundRing           side (1), units (8), taker paid (8)
//!
//! `processor.rs` lists the accounts each one takes.

use crate::error::KpiError;
use pinocchio::error::ProgramError;
use whether_program_core::kpi::{Vote, MAX_ATTESTORS, MAX_LEVELS};

/// What a quote says, beside who it is from, who it is for and which contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quote {
    pub side: u8,
    /// The most units it may be taken for.
    pub units: i64,
    pub price: i64,
    /// The last slot it may be taken in.
    pub last_slot: u64,
    /// The maker's own number for it. A quote is taken once.
    pub id: u64,
}

/// What every quote's bytes begin with, so that a signature on a quote is a signature on
/// nothing else the quoting key could be asked to sign.
pub const QUOTE_TAG: &[u8; 8] = b"KPIQUOTE";
/// The length of a quote's bytes.
pub const QUOTE_LEN: usize = 8 + 4 * 32 + 1 + 4 * 8;

impl Quote {
    /// The bytes the quoting key signs: the tag, the program, the maker, the taker and the
    /// contract, then the side, the units, the price, the last slot and the quote's id. A
    /// quote is for one program, one taker and one contract, and no other can take it.
    pub fn bytes(
        &self,
        program: &[u8; 32],
        maker: &[u8; 32],
        taker: &[u8; 32],
        contract: &[u8; 32],
    ) -> [u8; QUOTE_LEN] {
        let mut out = [0u8; QUOTE_LEN];
        out[..8].copy_from_slice(QUOTE_TAG);
        out[8..40].copy_from_slice(program);
        out[40..72].copy_from_slice(maker);
        out[72..104].copy_from_slice(taker);
        out[104..136].copy_from_slice(contract);
        out[136] = self.side;
        out[137..145].copy_from_slice(&self.units.to_le_bytes());
        out[145..153].copy_from_slice(&self.price.to_le_bytes());
        out[153..161].copy_from_slice(&self.last_slot.to_le_bytes());
        out[161..169].copy_from_slice(&self.id.to_le_bytes());
        out
    }
}

/// The attestors an instruction names, and how many of them must agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attestors {
    pub count: u8,
    pub needed: u8,
    pub keys: [[u8; 32]; MAX_ATTESTORS],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instruction {
    Initialize {
        platform: [u8; 32],
        attestors: Attestors,
        window: u64,
        fee_bps: u16,
    },
    SetAttestors {
        attestors: Attestors,
    },
    SetPaused {
        paused: bool,
    },
    ListIndex {
        id: u16,
        card: [u8; 32],
        floor: i64,
        cap: i64,
        steps: u16,
        average: Option<i64>,
        epoch: u64,
    },
    PostObservation {
        vote: Vote,
    },
    ReplaceObservation {
        vote: Vote,
    },
    FinalizeObservation,
    ListContract {
        first_epoch: u64,
        epochs: u8,
        level_count: u8,
        levels: [i64; MAX_LEVELS],
        close_slot: u64,
        timeout_slot: u64,
    },
    /// `ListContract` with the two bytes more: the contract's kind, and its number among the
    /// contracts of its index and last epoch. With kind 0 and number 0 it lists what
    /// `ListContract` lists.
    ListContractAs {
        first_epoch: u64,
        epochs: u8,
        level_count: u8,
        levels: [i64; MAX_LEVELS],
        close_slot: u64,
        timeout_slot: u64,
        kind: u8,
        number: u8,
    },
    AdmitMaker {
        maker: [u8; 32],
        admitted: bool,
    },
    SetQuoter {
        quoter: [u8; 32],
    },
    FundPool {
        amount: i64,
    },
    WithdrawPool {
        amount: i64,
    },
    Enter {
        units: i64,
        quote: Quote,
    },
    Settle,
    Claim,
    Refund,
    WithdrawTreasury {
        amount: i64,
    },
    CloseUsed,
    /// Platform registers or clears the privacy ring authority allowed to call EnterRing,
    /// ClaimRing and RefundRing.
    SetRing {
        ring: Option<[u8; 32]>,
    },
    /// The registered ring enters a contract for a shielded member against an admitted maker's
    /// signed quote naming the ring authority as taker.
    EnterRing {
        units: i64,
        quote: Quote,
    },
    /// The registered ring claims a settled contract stake held as a shielded note.
    ClaimRing {
        side: u8,
        units: i64,
        taker_paid: i64,
    },
    /// The registered ring refunds a timed-out contract stake held as a shielded note.
    RefundRing {
        side: u8,
        units: i64,
        taker_paid: i64,
    },
}

fn bad() -> ProgramError {
    KpiError::BadInstruction.into()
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

/// A flag is zero or one, and nothing else.
fn flag(byte: u8) -> Result<bool, ProgramError> {
    match byte {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(bad()),
    }
}

fn attestors_at(d: &[u8], at: usize) -> Attestors {
    Attestors {
        count: d[at],
        needed: d[at + 1],
        keys: [key_at(d, at + 2), key_at(d, at + 34), key_at(d, at + 66)],
    }
}

fn vote_at(d: &[u8]) -> Vote {
    Vote {
        epoch: u64_at(d, 0),
        value: i64_at(d, 8),
        inputs: key_at(d, 16),
    }
}

impl Instruction {
    pub fn parse(data: &[u8]) -> Result<Self, ProgramError> {
        let (tag, d) = data.split_first().ok_or_else(bad)?;
        match (*tag, d.len()) {
            (0, 140) => Ok(Instruction::Initialize {
                platform: key_at(d, 0),
                attestors: attestors_at(d, 32),
                window: u64_at(d, 130),
                fee_bps: u16_at(d, 138),
            }),
            (1, 98) => Ok(Instruction::SetAttestors {
                attestors: attestors_at(d, 0),
            }),
            (2, 1) => Ok(Instruction::SetPaused {
                paused: flag(d[0])?,
            }),
            (3, 69) => Ok(Instruction::ListIndex {
                id: u16_at(d, 0),
                card: key_at(d, 2),
                floor: i64_at(d, 34),
                cap: i64_at(d, 42),
                steps: u16_at(d, 50),
                average: flag(d[52])?.then(|| i64_at(d, 53)),
                epoch: u64_at(d, 61),
            }),
            (4, 48) => Ok(Instruction::PostObservation { vote: vote_at(d) }),
            (5, 48) => Ok(Instruction::ReplaceObservation { vote: vote_at(d) }),
            (6, 0) => Ok(Instruction::FinalizeObservation),
            (7, 42) => Ok(Instruction::ListContract {
                first_epoch: u64_at(d, 0),
                epochs: d[8],
                level_count: d[9],
                levels: [i64_at(d, 10), i64_at(d, 18)],
                close_slot: u64_at(d, 26),
                timeout_slot: u64_at(d, 34),
            }),
            (7, 44) => Ok(Instruction::ListContractAs {
                first_epoch: u64_at(d, 0),
                epochs: d[8],
                level_count: d[9],
                levels: [i64_at(d, 10), i64_at(d, 18)],
                close_slot: u64_at(d, 26),
                timeout_slot: u64_at(d, 34),
                kind: d[42],
                number: d[43],
            }),
            (8, 33) => Ok(Instruction::AdmitMaker {
                maker: key_at(d, 0),
                admitted: flag(d[32])?,
            }),
            (9, 32) => Ok(Instruction::SetQuoter {
                quoter: key_at(d, 0),
            }),
            (10, 8) => Ok(Instruction::FundPool {
                amount: i64_at(d, 0),
            }),
            (11, 8) => Ok(Instruction::WithdrawPool {
                amount: i64_at(d, 0),
            }),
            (12, 41) => Ok(Instruction::Enter {
                units: i64_at(d, 0),
                quote: Quote {
                    side: d[8],
                    units: i64_at(d, 9),
                    price: i64_at(d, 17),
                    last_slot: u64_at(d, 25),
                    id: u64_at(d, 33),
                },
            }),
            (13, 0) => Ok(Instruction::Settle),
            (14, 0) => Ok(Instruction::Claim),
            (15, 0) => Ok(Instruction::Refund),
            (16, 8) => Ok(Instruction::WithdrawTreasury {
                amount: i64_at(d, 0),
            }),
            (17, 0) => Ok(Instruction::CloseUsed),
            (18, 33) => Ok(Instruction::SetRing {
                ring: flag(d[0])?.then(|| key_at(d, 1)),
            }),
            (19, 41) => Ok(Instruction::EnterRing {
                units: i64_at(d, 0),
                quote: Quote {
                    side: d[8],
                    units: i64_at(d, 9),
                    price: i64_at(d, 17),
                    last_slot: u64_at(d, 25),
                    id: u64_at(d, 33),
                },
            }),
            (20, 17) => Ok(Instruction::ClaimRing {
                side: d[0],
                units: i64_at(d, 1),
                taker_paid: i64_at(d, 9),
            }),
            (21, 17) => Ok(Instruction::RefundRing {
                side: d[0],
                units: i64_at(d, 1),
                taker_paid: i64_at(d, 9),
            }),
            _ => Err(bad()),
        }
    }
}

/// An instruction's data, as a client writes it: what [`Instruction::parse`] reads back.
#[cfg(not(target_os = "solana"))]
pub mod encode {
    use super::*;

    fn with_attestors(out: &mut Vec<u8>, attestors: &Attestors) {
        out.push(attestors.count);
        out.push(attestors.needed);
        for key in &attestors.keys {
            out.extend_from_slice(key);
        }
    }

    fn with_vote(tag: u8, vote: &Vote) -> Vec<u8> {
        let mut out = vec![tag];
        out.extend_from_slice(&vote.epoch.to_le_bytes());
        out.extend_from_slice(&vote.value.to_le_bytes());
        out.extend_from_slice(&vote.inputs);
        out
    }

    fn with_amount(tag: u8, amount: i64) -> Vec<u8> {
        let mut out = vec![tag];
        out.extend_from_slice(&amount.to_le_bytes());
        out
    }

    fn with_contract(
        first_epoch: u64,
        (epochs, level_count): (u8, u8),
        levels: &[i64; MAX_LEVELS],
        (close_slot, timeout_slot): (u64, u64),
    ) -> Vec<u8> {
        let mut out = vec![7u8];
        out.extend_from_slice(&first_epoch.to_le_bytes());
        out.push(epochs);
        out.push(level_count);
        for level in levels {
            out.extend_from_slice(&level.to_le_bytes());
        }
        out.extend_from_slice(&close_slot.to_le_bytes());
        out.extend_from_slice(&timeout_slot.to_le_bytes());
        out
    }

    pub fn data(instruction: &Instruction) -> Vec<u8> {
        match instruction {
            Instruction::Initialize {
                platform,
                attestors,
                window,
                fee_bps,
            } => {
                let mut out = vec![0u8];
                out.extend_from_slice(platform);
                with_attestors(&mut out, attestors);
                out.extend_from_slice(&window.to_le_bytes());
                out.extend_from_slice(&fee_bps.to_le_bytes());
                out
            }
            Instruction::SetAttestors { attestors } => {
                let mut out = vec![1u8];
                with_attestors(&mut out, attestors);
                out
            }
            Instruction::SetPaused { paused } => vec![2, u8::from(*paused)],
            Instruction::ListIndex {
                id,
                card,
                floor,
                cap,
                steps,
                average,
                epoch,
            } => {
                let mut out = vec![3u8];
                out.extend_from_slice(&id.to_le_bytes());
                out.extend_from_slice(card);
                out.extend_from_slice(&floor.to_le_bytes());
                out.extend_from_slice(&cap.to_le_bytes());
                out.extend_from_slice(&steps.to_le_bytes());
                out.push(u8::from(average.is_some()));
                out.extend_from_slice(&average.unwrap_or(0).to_le_bytes());
                out.extend_from_slice(&epoch.to_le_bytes());
                out
            }
            Instruction::PostObservation { vote } => with_vote(4, vote),
            Instruction::ReplaceObservation { vote } => with_vote(5, vote),
            Instruction::FinalizeObservation => vec![6],
            Instruction::ListContract {
                first_epoch,
                epochs,
                level_count,
                levels,
                close_slot,
                timeout_slot,
            } => with_contract(
                *first_epoch,
                (*epochs, *level_count),
                levels,
                (*close_slot, *timeout_slot),
            ),
            Instruction::ListContractAs {
                first_epoch,
                epochs,
                level_count,
                levels,
                close_slot,
                timeout_slot,
                kind,
                number,
            } => {
                let mut out = with_contract(
                    *first_epoch,
                    (*epochs, *level_count),
                    levels,
                    (*close_slot, *timeout_slot),
                );
                out.push(*kind);
                out.push(*number);
                out
            }
            Instruction::AdmitMaker { maker, admitted } => {
                let mut out = vec![8u8];
                out.extend_from_slice(maker);
                out.push(u8::from(*admitted));
                out
            }
            Instruction::SetQuoter { quoter } => {
                let mut out = vec![9u8];
                out.extend_from_slice(quoter);
                out
            }
            Instruction::FundPool { amount } => with_amount(10, *amount),
            Instruction::WithdrawPool { amount } => with_amount(11, *amount),
            Instruction::Enter { units, quote } => {
                let mut out = with_amount(12, *units);
                out.push(quote.side);
                out.extend_from_slice(&quote.units.to_le_bytes());
                out.extend_from_slice(&quote.price.to_le_bytes());
                out.extend_from_slice(&quote.last_slot.to_le_bytes());
                out.extend_from_slice(&quote.id.to_le_bytes());
                out
            }
            Instruction::Settle => vec![13],
            Instruction::Claim => vec![14],
            Instruction::Refund => vec![15],
            Instruction::WithdrawTreasury { amount } => with_amount(16, *amount),
            Instruction::CloseUsed => vec![17],
            Instruction::SetRing { ring } => {
                let mut out = vec![18, u8::from(ring.is_some())];
                out.extend_from_slice(&ring.unwrap_or([0u8; 32]));
                out
            }
            Instruction::EnterRing { units, quote } => {
                let mut out = with_amount(19, *units);
                out.push(quote.side);
                out.extend_from_slice(&quote.units.to_le_bytes());
                out.extend_from_slice(&quote.price.to_le_bytes());
                out.extend_from_slice(&quote.last_slot.to_le_bytes());
                out.extend_from_slice(&quote.id.to_le_bytes());
                out
            }
            Instruction::ClaimRing {
                side,
                units,
                taker_paid,
            } => {
                let mut out = vec![20, *side];
                out.extend_from_slice(&units.to_le_bytes());
                out.extend_from_slice(&taker_paid.to_le_bytes());
                out
            }
            Instruction::RefundRing {
                side,
                units,
                taker_paid,
            } => {
                let mut out = vec![21, *side];
                out.extend_from_slice(&units.to_le_bytes());
                out.extend_from_slice(&taker_paid.to_le_bytes());
                out
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every() -> [Instruction; 22] {
        let attestors = Attestors {
            count: 2,
            needed: 2,
            keys: [[1; 32], [2; 32], [0; 32]],
        };
        let vote = Vote {
            epoch: 1_099,
            value: 5_100_000,
            inputs: [7; 32],
        };
        [
            Instruction::Initialize {
                platform: [9; 32],
                attestors,
                window: 34_000,
                fee_bps: 15,
            },
            Instruction::SetAttestors { attestors },
            Instruction::SetPaused { paused: true },
            Instruction::ListIndex {
                id: 3,
                card: [8; 32],
                floor: 4_100_000,
                cap: 7_200_000,
                steps: 7,
                average: Some(5_044_975),
                epoch: 1_098,
            },
            Instruction::PostObservation { vote },
            Instruction::ReplaceObservation { vote },
            Instruction::FinalizeObservation,
            Instruction::ListContract {
                first_epoch: 1_100,
                epochs: 7,
                level_count: 2,
                levels: [2_900_000_000, 3_100_000_000],
                close_slot: 500,
                timeout_slot: 900,
            },
            Instruction::AdmitMaker {
                maker: [10; 32],
                admitted: true,
            },
            Instruction::SetQuoter { quoter: [11; 32] },
            Instruction::FundPool { amount: 1_000_000 },
            Instruction::WithdrawPool { amount: 2_000_000 },
            Instruction::Enter {
                units: 100,
                quote: Quote {
                    side: 1,
                    units: 250,
                    price: 620_000,
                    last_slot: 12_345,
                    id: 77,
                },
            },
            Instruction::Settle,
            Instruction::Claim,
            Instruction::Refund,
            Instruction::WithdrawTreasury { amount: 3 },
            Instruction::CloseUsed,
            Instruction::SetRing {
                ring: Some([12; 32]),
            },
            Instruction::EnterRing {
                units: 100,
                quote: Quote {
                    side: 1,
                    units: 250,
                    price: 620_000,
                    last_slot: 12_345,
                    id: 77,
                },
            },
            Instruction::ClaimRing {
                side: 1,
                units: 100,
                taker_paid: 62_000_000,
            },
            Instruction::RefundRing {
                side: 1,
                units: 100,
                taker_paid: 62_000_000,
            },
        ]
    }

    #[test]
    fn every_instruction_is_read_back_as_it_was_written() {
        for (tag, instruction) in every().iter().enumerate() {
            let data = encode::data(instruction);
            assert_eq!(data[0] as usize, tag);
            assert_eq!(Instruction::parse(&data), Ok(*instruction), "tag {tag}");
            // one byte more, one byte fewer, and no bytes at all are not an instruction
            let mut longer = data.clone();
            longer.push(0);
            assert!(Instruction::parse(&longer).is_err(), "tag {tag}");
            assert!(Instruction::parse(&data[..data.len() - 1]).is_err() || data.len() == 1);
        }
        assert!(Instruction::parse(&[]).is_err());
        assert!(Instruction::parse(&[22]).is_err());
        // a flag is zero or one
        assert!(Instruction::parse(&[2, 2]).is_err());
        let mut listing = encode::data(&every()[3]);
        listing[53] = 7;
        assert!(Instruction::parse(&listing).is_err());
    }

    #[test]
    fn a_listing_with_a_kind_and_a_number_is_the_old_listing_and_two_bytes_more() {
        let Instruction::ListContract {
            first_epoch,
            epochs,
            level_count,
            levels,
            close_slot,
            timeout_slot,
        } = every()[7]
        else {
            panic!("the eighth instruction is ListContract");
        };
        let old = encode::data(&every()[7]);
        // the listing every client sends today: 42 bytes after the tag, read as it always was
        assert_eq!(old.len(), 43);
        assert_eq!(Instruction::parse(&old), Ok(every()[7]));
        let slope = Instruction::ListContractAs {
            first_epoch,
            epochs,
            level_count,
            levels,
            close_slot,
            timeout_slot,
            kind: 1,
            number: 9,
        };
        let data = encode::data(&slope);
        assert_eq!(data[..43], old[..]);
        assert_eq!(data[43..], [1, 9]);
        assert_eq!(Instruction::parse(&data), Ok(slope));
        // one byte more than the old listing, and one more than the new, are no instruction
        assert!(Instruction::parse(&data[..44]).is_err());
        let mut longer = data.clone();
        longer.push(0);
        assert!(Instruction::parse(&longer).is_err());
        // the kind is read as it is written: the program refuses one there is not
        let mut unknown = data;
        unknown[43] = 7;
        assert!(matches!(
            Instruction::parse(&unknown),
            Ok(Instruction::ListContractAs { kind: 7, .. })
        ));
    }

    #[test]
    fn a_quote_is_for_one_program_one_maker_one_taker_and_one_contract() {
        let quote = Quote {
            side: 1,
            units: 250,
            price: 620_000,
            last_slot: 12_345,
            id: 77,
        };
        let (program, maker, taker, contract) = ([1u8; 32], [2u8; 32], [3u8; 32], [4u8; 32]);
        let bytes = quote.bytes(&program, &maker, &taker, &contract);
        assert_eq!(bytes.len(), 169);
        assert_eq!(&bytes[..8], b"KPIQUOTE");
        // every part of a quote is in its bytes: change any and the bytes change
        let others = [
            quote.bytes(&[9; 32], &maker, &taker, &contract),
            quote.bytes(&program, &[9; 32], &taker, &contract),
            quote.bytes(&program, &maker, &[9; 32], &contract),
            quote.bytes(&program, &maker, &taker, &[9; 32]),
            Quote { side: 0, ..quote }.bytes(&program, &maker, &taker, &contract),
            Quote {
                units: 251,
                ..quote
            }
            .bytes(&program, &maker, &taker, &contract),
            Quote {
                price: 620_001,
                ..quote
            }
            .bytes(&program, &maker, &taker, &contract),
            Quote {
                last_slot: 12_346,
                ..quote
            }
            .bytes(&program, &maker, &taker, &contract),
            Quote { id: 78, ..quote }.bytes(&program, &maker, &taker, &contract),
        ];
        for (at, other) in others.iter().enumerate() {
            assert_ne!(other, &bytes, "part {at}");
            assert!(others[..at].iter().all(|before| before != other));
        }
    }
}
