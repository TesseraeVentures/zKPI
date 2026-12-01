//! Why the vault program refuses an instruction. The codes start at 800, apart from the perps
//! program's, which a vault calls into: a refusal of a fill, such as a price more than a
//! hundredth from the index, comes back as that program's own code.

use pinocchio::error::ProgramError;
use whether_program_core::collateral::Error as Refused;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum VaultError {
    /// The instruction's data is not one this program reads.
    BadInstruction = 800,
    /// An account is not the one the instruction needs at that place.
    BadAccount = 801,
    /// Only the program's upgrade authority may initialize it.
    NotUpgradeAuthority = 802,
    /// Only the platform makes a vault.
    NotPlatform = 803,
    /// A rule, its markets, a cap, a period or a least deposit no vault could have.
    BadTerms = 804,
    /// An amount or a number of shares that is zero, negative or more than there is.
    BadAmount = 805,
    /// The vault has already settled in this epoch.
    AlreadySettled = 806,
    /// A request the last settlement dealt has not been paid: Pay comes first.
    Unsettled = 807,
    /// Nothing of this holding waits on the last settlement.
    NothingDue = 808,
    /// No deposit of this holding waits to be taken back.
    NothingWaiting = 809,
    /// The rule does not give a trade of this side and size.
    NotTheRule = 810,
    /// The instruction would move nothing: the position and its margin are where the rule
    /// puts them, or the account holds nothing to collect.
    NothingToDo = 811,
    /// The vault's cash does not hold what this needs: a rebalance frees margin first.
    CashShort = 812,
    /// A market's terms have not been published, so it has no index yet.
    NoIndex = 813,
    /// A market's terms were published too long ago for the vault to be valued from them.
    StaleIndex = 814,
    /// The vault has no market at that place.
    BadMarket = 815,
    /// The deposit is below the least the vault takes.
    TooSmall = 816,
    /// A number left the range the program works in.
    Overflow = 817,
}

impl From<VaultError> for ProgramError {
    fn from(e: VaultError) -> Self {
        ProgramError::Custom(e as u32)
    }
}

/// A refusal of the rules, as this program says it.
pub fn rule(error: Refused) -> ProgramError {
    match error {
        Refused::BadTerms => VaultError::BadTerms,
        Refused::Overflow => VaultError::Overflow,
        Refused::TooSmall => VaultError::TooSmall,
        _ => VaultError::BadAmount,
    }
    .into()
}
