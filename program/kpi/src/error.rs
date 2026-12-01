//! Why an instruction is refused, as its custom error code. The program's own refusals start
//! at 700, and those of the rules (`whether_program_core::kpi::Error`) at 730, in their order.
//! A token account or a mint that is not what it should be is refused with the codes of the
//! program with collateral, whose token calls this program uses.

use pinocchio::error::ProgramError;
use whether_program_core::kpi::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum KpiError {
    /// The instruction needs the platform's signature.
    NotPlatform = 700,
    /// An account is not the one the instruction needs: its address, owner, kind or size.
    BadAccount = 701,
    /// The instruction's data is not one of the program's instructions.
    BadInstruction = 702,
    /// Only the program's upgrade authority may initialize it.
    NotUpgradeAuthority = 703,
    /// A key must be one someone can sign for: never zero.
    ZeroKey = 704,
    /// The attestors are none, more than three, named twice, or fewer than must agree.
    BadAttestors = 705,
    /// The instruction needs an attestor's signature, or as many as must agree.
    NotAttestor = 706,
    /// New entries are paused.
    Paused = 707,
    /// The instruction needs the maker's own signature.
    NotMaker = 708,
    /// The maker is not admitted.
    NotAdmitted = 709,
    /// The transaction does not check the quoting key's signature on exactly this quote, in
    /// the instruction before this one.
    BadQuote = 710,
    /// The quote's last slot has passed.
    QuoteExpired = 711,
    /// The quote was taken before.
    QuoteUsed = 712,
    /// The entry asks for more units than the quote names.
    BeyondQuote = 713,
    /// The maker's pool does not hold what the quote would lock.
    PoolShort = 714,
    /// An amount is nothing, below nothing or more than is there.
    BadAmount = 715,
    /// No final observation is there for the contract's next epoch.
    NothingToCount = 716,
    /// A quote's last slot has not passed yet: its record stays.
    NotDue = 717,
    /// A maker cannot take its own quote.
    OwnQuote = 718,
    /// The kind a contract is listed as is not one there is: by levels is 0 and a slope 1.
    BadKind = 719,
    /// The instruction needs the signature of the ring the platform registered.
    NotRing = 720,

    BadIndex = 730,
    BadObservation = 731,
    BadEpoch = 732,
    Waiting = 733,
    NothingWaiting = 734,
    WindowOpen = 735,
    WindowClosed = 736,
    BadContract = 737,
    BadSide = 738,
    BadSize = 739,
    BadPrice = 740,
    BadFee = 741,
    Closed = 742,
    NotSettled = 743,
    NotRefundable = 744,
    Overflow = 745,
}

impl From<KpiError> for ProgramError {
    fn from(e: KpiError) -> Self {
        ProgramError::Custom(e as u32)
    }
}

/// A refusal by the rules, as the program reports it.
pub fn rule(e: Error) -> ProgramError {
    let code = match e {
        Error::BadIndex => KpiError::BadIndex,
        Error::BadObservation => KpiError::BadObservation,
        Error::BadEpoch => KpiError::BadEpoch,
        Error::Waiting => KpiError::Waiting,
        Error::NothingWaiting => KpiError::NothingWaiting,
        Error::WindowOpen => KpiError::WindowOpen,
        Error::WindowClosed => KpiError::WindowClosed,
        Error::BadContract => KpiError::BadContract,
        Error::BadSide => KpiError::BadSide,
        Error::BadSize => KpiError::BadSize,
        Error::BadPrice => KpiError::BadPrice,
        Error::BadFee => KpiError::BadFee,
        Error::Closed => KpiError::Closed,
        Error::NotSettled => KpiError::NotSettled,
        Error::NotRefundable => KpiError::NotRefundable,
        Error::Overflow => KpiError::Overflow,
    };
    code.into()
}
