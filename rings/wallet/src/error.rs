//! A wallet's errors, each with a code the page can act on and a message it can show.

use std::fmt;

/// Why a wallet refused. The page shows the message and, for some codes, offers the way out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    /// The saved wallet does not parse, or is for another seed or ring.
    Wallet,
    /// The venue's instance is not one this wallet was built for.
    Instance,
    /// The quote is not one a trade can be made on.
    Quote,
    /// The member's account does not cover what the request moves.
    Funds,
    /// The quote's deadline has passed.
    Expired,
    /// There is no such position, or it is not open.
    Position,
    /// The wallet has no account yet, or its account note has not been seen in the tree.
    Account,
    /// A request made from the account has not been answered: one is made at a time.
    Busy,
    /// A request does not hold together: what the venue is sent, or sends back.
    Request,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::Wallet => "wallet",
            Code::Instance => "instance",
            Code::Quote => "quote",
            Code::Funds => "funds",
            Code::Expired => "expired",
            Code::Position => "position",
            Code::Account => "account",
            Code::Busy => "busy",
            Code::Request => "proof",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: Code,
    pub message: String,
}

impl Error {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Error {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for Error {}

/// Anything the pool's own code refuses means the request does not hold together.
impl From<anyhow::Error> for Error {
    fn from(error: anyhow::Error) -> Self {
        Error::new(Code::Request, format!("{error:#}"))
    }
}

pub type Result<T> = std::result::Result<T, Error>;
