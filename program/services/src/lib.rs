//! What runs beside the weather perps program with collateral
//! (`docs/collateral_and_makers_spec.md`): the three services without which no one can trade
//! on it.
//!
//! - [`publisher`]: the platform's. It lists each market and tenor of the price file, and with
//!   every new price file publishes each one's terms.
//! - [`link`]: the house maker's. The maker decides each update and leaves it in a folder. The
//!   link sends it, signed as the house, and writes what the chain answers, and every fill,
//!   back for the maker to read. So the maker holds no key.
//! - [`keeper`]: anyone's. It updates the mark, liquidates positions below maintenance, and
//!   closes winners against a maker whose pool is below its floor.
//!
//! - [`relayer`]: a visitor's way in. It reads the chain for the page, gives test tokens, and
//!   pays the fee of a transaction the visitor's own browser signs. A partner or a desk asks
//!   it with an API key ([`partners`]), over HTTP ([`net`]) or its stream ([`ws`]), and signs
//!   for itself as a visitor does.
//!
//! - [`ledger`]: the books. It reads what the program has traded and earned and writes it as
//!   files, with the fee schedule applied as accounting. It signs nothing and holds no key.
//! - [`vault`]: a maker's pool opened to depositors, as the set-up tool, the keeper and the
//!   relayer read it (section 20 of the specification).
//!
//! - [`kpi`]: what runs beside `program/kpi`, the index on chain and the contracts that
//!   settle on it: its attestor, the platform's listing and the house's quotes.
//!
//! - [`vaults`]: what runs beside `program/vaults`, the strategy vaults on the perps program:
//!   the crank that settles, pays and rebalances them, and what a depositor's browser talks to.
//!
//! Each talks to the chain through [`chain::Chain`], which is Solana's RPC ([`rpc`]) in a
//! running service and an SVM in process in the tests. Before anything is sent the cluster is
//! checked by its genesis hash: Solana devnet or a local validator, and never mainnet.
//!
//! Each signs with one key, read from a file its operator names. No key is made here, and
//! none is ever printed.

pub mod chain;
pub mod cli;
pub mod client;
pub mod desk;
pub mod keeper;
pub mod keys;
pub mod kpi;
pub mod layoff;
pub mod ledger;
pub mod link;
pub mod net;
pub mod numbers;
pub mod partner_admin;
pub mod partners;
pub mod publisher;
pub mod registry;
pub mod relayer;
pub mod rpc;
pub mod vault;
pub mod vaults;
pub mod ws;

/// What every function here returns when it cannot go on: words for the operator's log.
pub type Res<T> = Result<T, String>;
