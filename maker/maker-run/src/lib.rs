//! The maker's adapters and run loop (`docs/maker_stack_spec.md`, package 4).
//!
//! One thread, no async. Everything that is not deterministic sits here, at
//! the edges, and holds no logic: it turns the outside world into events and
//! events into outside actions.
//!
//! | Adapter | Module | Reads | Writes |
//! | --- | --- | --- | --- |
//! | Timer | [`runner`] | the clock | `clock.tick` |
//! | Inbox | [`inbox`] | the pricing step's log | `price.file`, and the feed's events |
//! | Chain, stubbed | [`chain`] | the program's rules, in process | `chain.slot`, `chain.update_landed`, `chain.update_failed` |
//! | Demo | [`runner`], [`http`] | simulated trades over HTTP | `paper.fill` |
//! | Executor | [`runner`] | `action.*` | calls on the stubbed chain. Never runs in replay. |
//! | Chain, linked | [`link`] | the log of a process that holds the house's key | the same `chain.*` events, and `chain.fill` |
//!
//! Nothing is sent on any chain from here and there is no key here. With a
//! link the executor leaves its updates in an outbox for the process that
//! does hold one.

pub mod chain;
pub mod files;
pub mod http;
pub mod inbox;
pub mod link;
pub mod runner;

pub use link::Link;
pub use runner::{Config, Runner};
