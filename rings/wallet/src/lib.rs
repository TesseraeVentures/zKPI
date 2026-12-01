//! A member's wallet for the weather perps ring.
//!
//! The member holds one thing: a seed. It gives their signing key, the key that reads their
//! notes, and a closing secret for each position. The wallet ([`AccountWallet`]) keeps the
//! member's account note with their list of positions, their positions, and the plain notes that
//! wait to go into the account, builds each request as a ring transaction, and signs it
//! (`docs/collateral_and_makers_spec.md`, sections 14 to 16). Every request carries the member's
//! signature, a close and a claim too. The venue makes the proofs and sends the transaction, so
//! it is sent the notes opened and the member's nullifier secret, and never the seed or the
//! signing key ([`wire`]).
//!
//! The wallet reads no chain and calls no one. It builds on the SDK's notes alone, with no
//! prover. It is the same code on a command line and, built for a browser with the `browser`
//! feature, in the page ([`view`] is what a page is shown, in both builds).

pub mod account;
pub mod audit;
pub mod error;
pub mod requests;
pub mod terms;
pub mod view;
pub mod wire;

#[cfg(feature = "browser")]
mod browser;

pub use account::{
    AccountNote, AccountWallet, InFlight, Note, NoteState, Position, PositionState, Settlement, GRACE_SECS,
};
pub use audit::{Ask, Proved, Shown, ShownAll};
pub use error::{Code, Error, Result};
pub use requests::{Answer, Body, Built, Parts, Request, Seen, Told, Watch, Watched};
pub use terms::{format_fixed, parse_fixed, Instance, Quoted, Side, LOT_PLACES, PRICE_PLACES, USDC_PLACES};
pub use wire::{EnvelopeWire, MemberWire, NoteWire, MAX_AMOUNT};
