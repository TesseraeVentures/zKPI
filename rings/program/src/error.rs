use pinocchio::error::ProgramError;
use thiserror::Error;

/// The ring's errors, from 600 (the perps programs' own are below it, the pool's from 7000). A
/// number is never used again: 604 and 605 were the first ring's.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[repr(u32)]
pub enum RingError {
    #[error("instruction data does not parse")]
    InvalidInstructionData = 600,
    #[error("an account is not the one the instruction needs")]
    WrongAccount = 601,
    #[error("only the program's upgrade authority may initialize it")]
    NotUpgradeAuthority = 602,
    #[error("a key that cannot be zero is zero")]
    ZeroKey = 603,
    #[error("the quote's deadline has passed, or the transaction carries none")]
    QuoteExpired = 606,
    #[error("the perps program did not fill the whole size")]
    PartialFill = 607,
    #[error("the perps program filled at a price worse than the member's limit")]
    WorseThanLimit = 608,
    #[error("the perps program's fill is not the one this instruction asked for")]
    UnexpectedFill = 609,
    #[error("the proof does not verify")]
    ProofVerificationFailed = 610,
    #[error("hashing failed")]
    HashingFailed = 611,
    #[error("the shielded pool program account is not SPP")]
    InvalidShieldedPoolProgram = 612,
    #[error("the authority is not among the pool transaction's signers")]
    MissingAuthority = 613,
    #[error("another program can be invoked only on the Solana runtime")]
    OffChain = 614,
    #[error("the size is zero or beyond what the perps program takes")]
    BadSize = 615,
    #[error("this member already has an account")]
    AlreadyRegistered = 616,
    #[error("a deposit cannot write ring data: only the ring's own proofs make an account note")]
    RingDataInDeposit = 617,
    #[error("the till does not hold what it held before: what crossed is not what the rules moved")]
    TillNotSettled = 618,
    #[error("a number of the rules does not fit")]
    RuleFailed = 619,
    #[error("the position would hold less margin than the rules ask")]
    MarginTooLow = 620,
    #[error("a change of margin must move an amount")]
    NoChange = 621,
    #[error("the position is at or above its maintenance margin: it is no one's to liquidate")]
    NotLiquidatable = 622,
    #[error("the position is not a winner against a maker whose pool is below its floor")]
    NotReducible = 623,
    #[error("the instruction does not state the note it writes as the rules give it")]
    NoteMisstated = 624,
}

impl From<RingError> for ProgramError {
    fn from(e: RingError) -> Self {
        ProgramError::Custom(e as u32)
    }
}
