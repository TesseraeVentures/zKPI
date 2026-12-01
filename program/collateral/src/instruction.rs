//! The program's instructions, as their data. The first byte says which. Integers are
//! little-endian, prices in millionths of the market's unit, sizes in thousandths of a lot,
//! a half spread and a slope in billionths of the unit, money in the mint's smallest unit.
//!
//!  0 Initialize        platform (32), the insurance fund's target (8), its share of revenue in
//!                      thousandths (8)
//!  1 ListMarket        market (2), days (2), point value (8), has floor (1), floor (8), the
//!                      most inventory a maker may set (8), the most new exposure in a slot (8).
//!                      For a market with a cap, nine bytes more: has cap (1), cap (8). The
//!                      data without them lists a market with no cap, as it always has
//!  2 PublishTerms      initial margin per lot (8), maintenance per lot (8), penalty per lot (8),
//!                      least share closed in thousandths (8), least size left (8), the mark's
//!                      largest move (8), roll per day (8), skew scale (8), skew cap (8),
//!                      reference fair (8), the taker fee per lot (8), the issue day these
//!                      terms price from, in days since 1970 UTC (8)
//!  3 AdmitMaker        maker (32), admitted (1)
//!  4 SetAdmissionOpen  open (1)
//!  5 SetRing           has ring (1), ring (32)
//!  6 FundPool          amount (8)
//!  7 WithdrawPool      amount (8)
//!  8 OpenMarket        convex inventory (8), slot cap (8), surge (8), max inventory (8)
//!  9 PublishUpdate     sequence (8), count (1), then per entry: fair (8), half spread (8),
//!                      slope (8), release slot (8), release window slots (8), stale after
//!                      slots (8)
//! 10 SetPaused         paused (1)
//! 11 Trade             side (1: 0 buy, 1 sell), lots (8), has limit (1), limit price (8),
//!                      has expected sequence (1), expected sequence (8)
//! 12 AddMargin         amount (8)
//! 13 RemoveMargin      amount (8)
//! 14 UpdateMark
//! 15 was ApplyFunding. Funding goes with PublishTerms, when the issue day moves on.
//! 16 Liquidate
//! 17 ReduceMaker
//! 18 FundInsurance     amount (8)
//! 19 TradeRing         as Trade, with a limit: a member of the ring opens a position
//! 20 WithdrawTreasury  amount (8)
//! 21 CloseRing         the member's position: lots, signed (8), entry (8), margin (8), funding
//!                      index at entry (8); the member's limit (8); has expected (1), expected
//!                      sequence (8)
//! 22 LiquidateRing     the member's position: lots, signed (8), entry (8), margin (8), funding
//!                      index at entry (8)
//! 23 ReduceRing        the member's position, as for LiquidateRing
//! 24 SetFund           the insurance fund's target (8), its share of revenue below the target
//!                      in thousandths (8), its share at the target and above it (8)
//! 25 SetVaultBounds    the least wait between a request and its claim, in seconds (8), the
//!                      most of a gain a tier may leave its depositor, in thousandths (8), the
//!                      longest lockup, in seconds (8), whether every vault keeps a list (1)
//! 26 OpenVault
//! 27 SetTiers          deposits open (1), keeps a list (1), the wait, in seconds (8), count (1),
//!                      then per tier: the most it takes (8), the depositor's share of a gain in
//!                      thousandths (8), the lockup in seconds (8)
//! 28 AdmitDepositor    depositor (32), admitted (1)
//! 29 Deposit           tier (1), amount (8): asks to buy shares
//! 30 Withdraw          shares (8): asks to sell shares back
//! 31 Claim
//! 32 CountMarkets      start again (1), count (1), then per market how many positions follow
//!                      it (1)
//! 33 SetQuoter         quoter (32): the key that may publish the maker's curves and pause its
//!                      markets, and nothing else. All zeros takes it away
//! 34 PublishQuoted     as PublishUpdate, signed by the maker's quoting key
//! 35 SetPausedQuoted   as SetPaused, signed by the maker's quoting key
//! 36 SetAttestation    caps (3 x 8), most epoch slots (8), required (1), builds root (32),
//!                      attester x (32), attester y (32): what an attested quoting key is held to
//!                      (docs/zk_tee.md)
//! 37 RegisterAttestedQuoter  quoter (32), bounds (3 x 8), expires slot (8), proof a (32), b (64),
//!                      c (32): names a quoting key with its epoch proof
//! 38 SetTagged         trader (32), tagged (1): the maker's tag on a trader, who may then only
//!                      reduce what they hold against it (`limits.rs`)
//! 39 SetLimits         the most one trader may hold, in thousandths of a lot (8), the most the
//!                      maker may lose in the market in a UTC day (8); zero is none

use crate::error::PerpsError;
use crate::state::Published;
use pinocchio::error::ProgramError;
use whether_program_core::{Entry, Side};

pub const ENTRY_LEN: usize = 48;

/// What a maker chooses for its own curve. The floor is the market's and not the maker's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MakerSettings {
    pub convex_inventory: i64,
    pub slot_cap: i64,
    pub surge: i64,
    pub max_inventory: i64,
}

pub enum Instruction<'a> {
    Initialize {
        platform: [u8; 32],
        fund_target: i64,
        fund_share: i64,
    },
    ListMarket {
        market: u16,
        days: u16,
        point_value: i64,
        floor: Option<i64>,
        cap: Option<i64>,
        bound_max_inventory: i64,
        bound_slot_cap: i64,
    },
    PublishTerms {
        published: Published,
    },
    AdmitMaker {
        maker: [u8; 32],
        admitted: bool,
    },
    SetAdmissionOpen {
        open: bool,
    },
    SetRing {
        ring: Option<[u8; 32]>,
    },
    FundPool {
        amount: i64,
    },
    WithdrawPool {
        amount: i64,
    },
    OpenMarket {
        settings: MakerSettings,
    },
    PublishUpdate {
        sequence: u64,
        entries: &'a [u8],
    },
    SetPaused {
        paused: bool,
    },
    Trade {
        side: Side,
        lots: i64,
        limit_price: Option<i64>,
        expected_sequence: Option<u64>,
    },
    AddMargin {
        amount: i64,
    },
    RemoveMargin {
        amount: i64,
    },
    UpdateMark,
    Liquidate,
    ReduceMaker,
    FundInsurance {
        amount: i64,
    },
    TradeRing {
        side: Side,
        lots: i64,
        limit_price: Option<i64>,
        expected_sequence: Option<u64>,
    },
    CloseRing {
        lots: i64,
        entry: i64,
        margin: i64,
        funding_entry: i64,
        limit_price: i64,
        expected_sequence: Option<u64>,
    },
    LiquidateRing {
        lots: i64,
        entry: i64,
        margin: i64,
        funding_entry: i64,
    },
    ReduceRing {
        lots: i64,
        entry: i64,
        margin: i64,
        funding_entry: i64,
    },
    WithdrawTreasury {
        amount: i64,
    },
    SetFund {
        fund_target: i64,
        fund_share: i64,
        fund_share_above: i64,
    },
    SetVaultBounds {
        min_wait: i64,
        max_share: i64,
        max_lockup: i64,
        list_required: bool,
    },
    OpenVault,
    SetTiers {
        open: bool,
        listed: bool,
        wait: i64,
        /// Each tier's cap, share and lockup, 24 bytes a tier.
        tiers: &'a [u8],
    },
    AdmitDepositor {
        depositor: [u8; 32],
        admitted: bool,
    },
    Deposit {
        tier: u8,
        amount: i64,
    },
    Withdraw {
        shares: i64,
    },
    Claim,
    CountMarkets {
        restart: bool,
        /// For each market, how many of its positions follow it.
        positions: &'a [u8],
    },
    SetQuoter {
        quoter: [u8; 32],
    },
    PublishQuoted {
        sequence: u64,
        entries: &'a [u8],
    },
    SetPausedQuoted {
        paused: bool,
    },
    SetAttestation {
        settings: crate::state::AttestSettings,
    },
    RegisterAttestedQuoter {
        quoter: [u8; 32],
        bounds: crate::state::AttestBounds,
        expires_slot: u64,
        proof: crate::attest::Proof,
    },
    SetTagged {
        trader: [u8; 32],
        tagged: bool,
    },
    SetLimits {
        max_position: i64,
        daily_loss_limit: i64,
    },
}

/// One tier as SetTiers carries it: the most it takes, the depositor's share and the lockup.
pub const TIER_LEN: usize = 24;

/// One tier of SetTiers, from its 24 bytes: the most it takes, the depositor's share of a gain
/// and the lockup.
pub fn tier(d: &[u8]) -> (i64, i64, i64) {
    (i64_at(d, 0), i64_at(d, 8), i64_at(d, 16))
}

fn bad() -> ProgramError {
    PerpsError::BadInstruction.into()
}

fn i64_at(d: &[u8], at: usize) -> i64 {
    i64::from_le_bytes(d[at..at + 8].try_into().expect("8 bytes"))
}
fn u64_at(d: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(d[at..at + 8].try_into().expect("8 bytes"))
}
fn flag(byte: u8) -> Result<bool, ProgramError> {
    match byte {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(bad()),
    }
}

/// One entry of an update, from its 48 bytes.
pub fn entry(d: &[u8]) -> Entry {
    Entry {
        fair: i64_at(d, 0),
        half_spread: i64_at(d, 8),
        slope: i64_at(d, 16),
        release_slot: u64_at(d, 24),
        release_window_slots: u64_at(d, 32),
        stale_after_slots: u64_at(d, 40),
    }
}

impl<'a> Instruction<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, ProgramError> {
        let (tag, d) = data.split_first().ok_or_else(bad)?;
        let side = |byte: u8| -> Result<Side, ProgramError> {
            Ok(if flag(byte)? { Side::Sell } else { Side::Buy })
        };
        match (*tag, d.len()) {
            (0, 48) => Ok(Instruction::Initialize {
                platform: d[..32].try_into().expect("32 bytes"),
                fund_target: i64_at(d, 32),
                fund_share: i64_at(d, 40),
            }),
            (1, 37 | 46) => Ok(Instruction::ListMarket {
                market: u16::from_le_bytes([d[0], d[1]]),
                days: u16::from_le_bytes([d[2], d[3]]),
                point_value: i64_at(d, 4),
                floor: flag(d[12])?.then(|| i64_at(d, 13)),
                // the nine bytes a market with a cap adds: they say a cap, or they are not sent
                cap: match d.get(37) {
                    None => None,
                    Some(1) => Some(i64_at(d, 38)),
                    Some(_) => return Err(bad()),
                },
                bound_max_inventory: i64_at(d, 21),
                bound_slot_cap: i64_at(d, 29),
            }),
            (2, Published::LEN) => Ok(Instruction::PublishTerms {
                published: Published::parse(d),
            }),
            (3, 33) => Ok(Instruction::AdmitMaker {
                maker: d[..32].try_into().expect("32 bytes"),
                admitted: flag(d[32])?,
            }),
            (4, 1) => Ok(Instruction::SetAdmissionOpen { open: flag(d[0])? }),
            (5, 33) => Ok(Instruction::SetRing {
                ring: flag(d[0])?.then(|| d[1..33].try_into().expect("32 bytes")),
            }),
            (6, 8) => Ok(Instruction::FundPool {
                amount: i64_at(d, 0),
            }),
            (7, 8) => Ok(Instruction::WithdrawPool {
                amount: i64_at(d, 0),
            }),
            (8, 32) => Ok(Instruction::OpenMarket {
                settings: MakerSettings {
                    convex_inventory: i64_at(d, 0),
                    slot_cap: i64_at(d, 8),
                    surge: i64_at(d, 16),
                    max_inventory: i64_at(d, 24),
                },
            }),
            (9, n) if n >= 9 => {
                let count = d[8] as usize;
                if count == 0 || n != 9 + count * ENTRY_LEN {
                    return Err(PerpsError::BadEntries.into());
                }
                Ok(Instruction::PublishUpdate {
                    sequence: u64_at(d, 0),
                    entries: &d[9..],
                })
            }
            (10, 1) => Ok(Instruction::SetPaused {
                paused: flag(d[0])?,
            }),
            (11, 27) => Ok(Instruction::Trade {
                side: side(d[0])?,
                lots: i64_at(d, 1),
                limit_price: flag(d[9])?.then(|| i64_at(d, 10)),
                expected_sequence: flag(d[18])?.then(|| u64_at(d, 19)),
            }),
            (12, 8) => Ok(Instruction::AddMargin {
                amount: i64_at(d, 0),
            }),
            (13, 8) => Ok(Instruction::RemoveMargin {
                amount: i64_at(d, 0),
            }),
            (14, 0) => Ok(Instruction::UpdateMark),
            (16, 0) => Ok(Instruction::Liquidate),
            (17, 0) => Ok(Instruction::ReduceMaker),
            (18, 8) => Ok(Instruction::FundInsurance {
                amount: i64_at(d, 0),
            }),
            (19, 27) => Ok(Instruction::TradeRing {
                side: side(d[0])?,
                lots: i64_at(d, 1),
                limit_price: flag(d[9])?.then(|| i64_at(d, 10)),
                expected_sequence: flag(d[18])?.then(|| u64_at(d, 19)),
            }),
            (22, 32) => Ok(Instruction::LiquidateRing {
                lots: i64_at(d, 0),
                entry: i64_at(d, 8),
                margin: i64_at(d, 16),
                funding_entry: i64_at(d, 24),
            }),
            (23, 32) => Ok(Instruction::ReduceRing {
                lots: i64_at(d, 0),
                entry: i64_at(d, 8),
                margin: i64_at(d, 16),
                funding_entry: i64_at(d, 24),
            }),
            (21, 49) => Ok(Instruction::CloseRing {
                lots: i64_at(d, 0),
                entry: i64_at(d, 8),
                margin: i64_at(d, 16),
                funding_entry: i64_at(d, 24),
                limit_price: i64_at(d, 32),
                expected_sequence: flag(d[40])?.then(|| u64_at(d, 41)),
            }),
            (20, 8) => Ok(Instruction::WithdrawTreasury {
                amount: i64_at(d, 0),
            }),
            (24, 24) => Ok(Instruction::SetFund {
                fund_target: i64_at(d, 0),
                fund_share: i64_at(d, 8),
                fund_share_above: i64_at(d, 16),
            }),
            (25, 25) => Ok(Instruction::SetVaultBounds {
                min_wait: i64_at(d, 0),
                max_share: i64_at(d, 8),
                max_lockup: i64_at(d, 16),
                list_required: flag(d[24])?,
            }),
            (26, 0) => Ok(Instruction::OpenVault),
            (27, n) if n >= 11 => {
                let count = d[10] as usize;
                if count > crate::state::MAX_TIERS || n != 11 + count * TIER_LEN {
                    return Err(bad());
                }
                Ok(Instruction::SetTiers {
                    open: flag(d[0])?,
                    listed: flag(d[1])?,
                    wait: i64_at(d, 2),
                    tiers: &d[11..],
                })
            }
            (28, 33) => Ok(Instruction::AdmitDepositor {
                depositor: d[..32].try_into().expect("32 bytes"),
                admitted: flag(d[32])?,
            }),
            (29, 9) => Ok(Instruction::Deposit {
                tier: d[0],
                amount: i64_at(d, 1),
            }),
            (30, 8) => Ok(Instruction::Withdraw {
                shares: i64_at(d, 0),
            }),
            (31, 0) => Ok(Instruction::Claim),
            (32, n) if n >= 2 => {
                if n != 2 + d[1] as usize {
                    return Err(bad());
                }
                Ok(Instruction::CountMarkets {
                    restart: flag(d[0])?,
                    positions: &d[2..],
                })
            }
            (33, 32) => Ok(Instruction::SetQuoter {
                quoter: d[..32].try_into().expect("32 bytes"),
            }),
            (34, n) if n >= 9 => {
                let count = d[8] as usize;
                if count == 0 || n != 9 + count * ENTRY_LEN {
                    return Err(PerpsError::BadEntries.into());
                }
                Ok(Instruction::PublishQuoted {
                    sequence: u64_at(d, 0),
                    entries: &d[9..],
                })
            }
            (35, 1) => Ok(Instruction::SetPausedQuoted {
                paused: flag(d[0])?,
            }),
            (36, 129) => Ok(Instruction::SetAttestation {
                settings: crate::state::AttestSettings {
                    bump: 0,
                    caps: crate::state::AttestBounds {
                        most_jump: u64_at(d, 0),
                        least_spread: u64_at(d, 8),
                        most_stale: u64_at(d, 16),
                    },
                    most_epoch_slots: u64_at(d, 24),
                    required: flag(d[32])?,
                    builds_root: d[33..65].try_into().expect("32 bytes"),
                    attester_x: d[65..97].try_into().expect("32 bytes"),
                    attester_y: d[97..129].try_into().expect("32 bytes"),
                },
            }),
            (37, 192) => Ok(Instruction::RegisterAttestedQuoter {
                quoter: d[..32].try_into().expect("32 bytes"),
                bounds: crate::state::AttestBounds {
                    most_jump: u64_at(d, 32),
                    least_spread: u64_at(d, 40),
                    most_stale: u64_at(d, 48),
                },
                expires_slot: u64_at(d, 56),
                proof: crate::attest::Proof {
                    a: d[64..96].try_into().expect("32 bytes"),
                    b: d[96..160].try_into().expect("64 bytes"),
                    c: d[160..192].try_into().expect("32 bytes"),
                },
            }),
            (38, 33) => Ok(Instruction::SetTagged {
                trader: d[..32].try_into().expect("32 bytes"),
                tagged: flag(d[32])?,
            }),
            (39, 16) => Ok(Instruction::SetLimits {
                max_position: i64_at(d, 0),
                daily_loss_limit: i64_at(d, 8),
            }),
            _ => Err(bad()),
        }
    }
}
