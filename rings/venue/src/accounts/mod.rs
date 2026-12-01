//! The ring service for members who trade from an account note, under the collateral rules
//! (`docs/collateral_and_makers_spec.md`, sections 14 to 16).
//!
//! It runs against the perps program with collateral (`program/collateral`), which
//! `program/services` sets up and publishes prices to. So it needs no link of its own, and its
//! set-up does only what the ring needs beside that program: it reads a market's terms and the
//! maker's curve from the chain when it quotes.
//!
//! - [`listing`]: which markets and tenors the ring offers, and the faucet.
//! - [`setup`]: the ring registered for the perps program, its till made, and the file that
//!   says where the instance is (`whether-ring-setup`).
//! - [`quotes`]: the maker's price for a size, with the market's terms, under the venue's mark.
//! - [`journal`]: every request, written down before it is sent, and what became of it.
//! - [`service`]: the calls themselves.
//! - [`keeper`]: liquidating a position that is below its maintenance margin, and closing a
//!   winner against a maker whose pool is short. A member has no part in either.
//! - [`recover`]: the book of positions read back from the chain, from what the ring program's
//!   instructions state, for a service that starts with no journal.
//! - [`audit`]: what an auditor checks of a position a member shows them, against the chain.
//! - [`http`]: which call a request is.
//!
//! `whether-ring-venue` serves it, and runs the keeper beside the calls when it is told to.
//!
//! An instance's addresses are [`crate::instance::Addresses`]: its perps program is the one with
//! collateral, and its house is the maker whose curve the ring trades on. The till is the ring
//! authority's token account for the instance's mint.

pub mod audit;
pub mod http;
pub mod journal;
pub mod keeper;
pub mod listing;
pub mod quotes;
pub mod recover;
pub mod service;
pub mod setup;
