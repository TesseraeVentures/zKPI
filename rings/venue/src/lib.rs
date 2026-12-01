//! What the house runs for the perps ring, beside the perps program with collateral
//! (`docs/collateral_and_makers_spec.md`, sections 14 to 16).
//!
//! - [`instance`]: where an instance is on chain. All public.
//! - [`keys`]: reading the keys Ben made. Nothing here makes one.
//! - [`chain`]: the RPC, the indexer and the prover, and the check that the cluster is devnet or
//!   a localnet.
//! - [`prove`]: the pool's own proof of a ring transaction, from the pool's prover server.
//! - [`token`]: the token accounts the services name.
//! - [`http`]: what a request asks for and what it is answered with.
//! - [`accounts`]: the ring's listing, its set-up beside the perps program (`whether-ring-setup`),
//!   the calls a member's wallet makes, the journal they are written in, and the keeper of the
//!   ring's positions (`whether-ring-venue`).
//!
//! The perps program is set up, and its prices published, by `program/services`. So nothing here
//! lists a market or sends a price.
//!
//! The default build is for a localnet. A host's binaries are built for devnet with
//! `--no-default-features --features devnet`. Nothing here is for mainnet, and [`chain`] refuses
//! it.

pub mod accounts;
pub mod args;
pub mod chain;
pub mod http;
pub mod instance;
pub mod keys;
pub mod prove;
pub mod token;
