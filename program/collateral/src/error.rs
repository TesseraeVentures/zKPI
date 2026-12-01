//! Why an instruction is refused, as its custom error code. The program's own rules start at
//! 500. The fill rule's refusals (`whether_program_core::Error`) start at 520 and the collateral
//! rules' (`whether_program_core::collateral::Error`) at 540, each in its own order. What a
//! vault refuses starts at 560, and what the zk-TEE's attested quoting keys refuse at 580.

use pinocchio::error::ProgramError;
use whether_program_core::{collateral, Error};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum PerpsError {
    /// The instruction needs the platform's signature.
    NotPlatform = 500,
    /// An account is not the one the instruction needs: its address, owner, kind or size.
    BadAccount = 501,
    /// The instruction's data is not one of the program's instructions.
    BadInstruction = 502,
    /// Only the program's upgrade authority may initialize it.
    NotUpgradeAuthority = 503,
    /// The platform must be a key someone can sign for: never zero.
    ZeroPlatform = 504,
    /// An update names more entries than it brings market accounts, or none.
    BadEntries = 505,
    /// The instruction needs the signature of the ring the platform registered.
    NotRing = 506,
    /// The instruction needs the maker's own signature.
    NotMaker = 507,
    /// The maker is not admitted, and admission is not open.
    NotAdmitted = 508,
    /// The mint is not a plain token mint: one with no extension, under a token program.
    BadMint = 509,
    /// A token account is not of the program's mint, or not its owner's.
    BadTokenAccount = 510,
    /// A maker's settings are outside the bounds the platform set for the market.
    OutOfBounds = 511,
    /// The market's terms have not been published, so it has no mark yet.
    NoMark = 512,
    /// The accounts of every maker in the market must be given, each once, in order.
    BadMakers = 513,
    /// The maker's pool does not hold what the rule needs it to.
    PoolShort = 514,
    /// The maker's pool is at or above its floor: its traders are not closed against it.
    PoolCovered = 515,
    /// There is no position to act on.
    NoPosition = 516,
    /// The platform took this maker's admission away, and only the platform gives it back.
    Barred = 517,

    /// The maker has not opened its pool to depositors, or has opened it already.
    NoVault = 560,
    /// The vault takes no deposits now: they are closed, or its pool is not yet shares.
    VaultClosed = 561,
    /// The vault keeps a list of depositors, and this one is not on it.
    NotListed = 562,
    /// The shares are still locked.
    Locked = 563,
    /// A request already waits on this receipt.
    Waiting = 564,
    /// Nothing waits on this receipt to be claimed.
    NothingWaiting = 565,
    /// The request has not waited as long as the vault makes it wait.
    NotReady = 566,
    /// Not every market the maker had is in its running total yet.
    NotCounted = 567,
    /// The pool has shares in issue: the maker takes money out by selling its own.
    PoolShared = 568,
    /// A market is counted while nothing is open in it, or with every position open in it.
    NotFlat = 569,
    /// A tier that holds deposits, or waits for one, keeps its share and its lockup.
    TierHeld = 570,

    BadSettings = 520,
    BadEntry = 521,
    BadSequence = 522,
    BadSize = 523,
    NotPublished = 524,
    WrongSequence = 525,
    Refused = 526,
    LimitPrice = 527,
    Overflow = 528,

    BadTerms = 540,
    BadAmount = 541,
    Healthy = 542,
    Undercollateralised = 543,
    NotDue = 544,
    NotWinner = 545,
    MoneyOverflow = 546,
    VaultEmpty = 547,
    TooSmall = 548,
    TierFull = 549,

    /// The zk-TEE (docs/zk_tee.md): the platform requires an attested quoting key, and this
    /// instruction names one without a proof.
    NotAttested = 580,
    /// The epoch proof does not verify against what the program puts together.
    ProofFailed = 581,
    /// The attested quoting key is past its expiry, or the expiry asked for is outside the epoch.
    QuoterExpired = 582,
    /// An update by an attested quoting key leaves the bounds it was registered with.
    OutsideAttestedBounds = 583,
    /// The platform's attestation settings are out of range.
    BadAttestation = 584,

    /// A maker's guards on its book (`limits.rs`): the maker has tagged this trader, and the
    /// trade would add to what they hold.
    TraderTagged = 590,
    /// The trade would take the trader past the most one trader may hold against the maker
    /// in this market.
    PositionCap = 591,
    /// The maker has lost its day's limit in this market: only what reduces its exposure fills
    /// until the UTC day turns.
    DailyLossLimit = 592,
}

impl From<PerpsError> for ProgramError {
    fn from(e: PerpsError) -> Self {
        ProgramError::Custom(e as u32)
    }
}

/// A refusal by the fill rule, as the program reports it.
pub fn rule(e: Error) -> ProgramError {
    let code = match e {
        Error::BadSettings => PerpsError::BadSettings,
        Error::BadEntry => PerpsError::BadEntry,
        Error::BadSequence => PerpsError::BadSequence,
        Error::BadSize => PerpsError::BadSize,
        Error::NotPublished => PerpsError::NotPublished,
        Error::WrongSequence => PerpsError::WrongSequence,
        Error::Refused => PerpsError::Refused,
        Error::LimitPrice => PerpsError::LimitPrice,
        Error::Overflow => PerpsError::Overflow,
    };
    code.into()
}

/// A refusal by the collateral rules, as the program reports it.
pub fn money(e: collateral::Error) -> ProgramError {
    let code = match e {
        collateral::Error::BadTerms => PerpsError::BadTerms,
        collateral::Error::BadSize => PerpsError::BadAmount,
        collateral::Error::Healthy => PerpsError::Healthy,
        collateral::Error::Undercollateralised => PerpsError::Undercollateralised,
        collateral::Error::NotDue => PerpsError::NotDue,
        collateral::Error::NotWinner => PerpsError::NotWinner,
        collateral::Error::Overflow => PerpsError::MoneyOverflow,
        collateral::Error::VaultEmpty => PerpsError::VaultEmpty,
        collateral::Error::TooSmall => PerpsError::TooSmall,
        collateral::Error::TierFull => PerpsError::TierFull,
        collateral::Error::PoolShort => PerpsError::PoolShort,
    };
    code.into()
}
