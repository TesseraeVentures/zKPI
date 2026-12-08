//! The wallet as a page shows it: amounts as decimal strings, and nothing a member must not be
//! shown by accident. A position's closing secret and its note's blinding are not here.
//!
//! This is the same code in the native build and in the browser's, so what the browser's
//! bindings hand a page is tested without a browser.

use serde_json::{json, Value};

use crate::{
    account::{AccountWallet, Contract, ContractState, Position, PositionState},
    error::Result,
    terms::{format_fixed, LOT_PLACES, PRICE_PLACES, USDC_PLACES},
};

/// Raw USDC as a decimal string.
pub fn usdc(raw: u64) -> String {
    format_fixed(i128::from(raw), USDC_PLACES)
}

fn signed_usdc(raw: i64) -> String {
    format_fixed(i128::from(raw), USDC_PLACES)
}

/// What a position's state lets a member do with it now: `close` and `margin` for an open
/// position whose note the tree has shown, `claim` for one a keeper ended, and nothing while a
/// request is in flight for it.
fn can(position: &Position, busy: bool) -> Vec<&'static str> {
    if busy {
        return Vec::new();
    }
    match position.state {
        PositionState::Open if position.leaf.is_some() => vec!["close", "margin"],
        PositionState::Ended if position.settlement.is_some() => vec!["claim"],
        _ => Vec::new(),
    }
}

fn position(position: &Position, busy: bool) -> Value {
    json!({
        "id": position.id,
        "market": position.market, "tenor": position.tenor,
        "side": position.side,
        "lots": format_fixed(i128::from(position.lots), LOT_PLACES),
        "entry": format_fixed(i128::from(position.entry), PRICE_PLACES),
        "margin": usdc(position.margin),
        "state": position.state,
        "can": can(position, busy),
        "opened": position.opened, "closed": position.closed,
        // the limit it was closed at, and what the close moved into the account
        "exit": position.exit.map(|exit| format_fixed(i128::from(exit), PRICE_PLACES)),
        "paid": position.paid.map(signed_usdc),
        // what a keeper's ending left to claim, which may be nothing
        "left": position.settlement.as_ref().map(|settlement| usdc(settlement.amount)),
    })
}

/// The member's positions, in the order they were opened.
pub fn positions(wallet: &AccountWallet) -> Value {
    let busy = wallet.in_flight().is_some();
    Value::Array(wallet.positions().iter().map(|held| position(held, busy)).collect())
}

fn contract_can(contract: &Contract, busy: bool) -> Vec<&'static str> {
    if busy {
        return Vec::new();
    }
    match contract.state {
        ContractState::Open if contract.leaf.is_some() => vec!["claim"],
        _ => Vec::new(),
    }
}

fn contract_view(contract: &Contract, busy: bool) -> Value {
    json!({
        "id": contract.id,
        "contract": contract.contract,
        "maker": contract.maker,
        "card": contract.card,
        "label": contract.label,
        "kind": contract.kind,
        "side": contract.side,
        "side_name": contract.side_name,
        "units": contract.units,
        "cost": usdc(contract.cost),
        "fee": usdc(contract.fee),
        "price": format_fixed(i128::from(contract.price), PRICE_PLACES),
        "state": contract.state,
        "can": contract_can(contract, busy),
        "entered": contract.entered,
        "claimed": contract.claimed,
        "payout": contract.payout.map(usdc),
    })
}

/// The member's shielded KPI contracts (binaries, 3-bucket ranges, and collared options).
pub fn contracts(wallet: &AccountWallet) -> Value {
    let busy = wallet.in_flight().is_some();
    Value::Array(wallet.contracts().iter().map(|held| contract_view(held, busy)).collect())
}

/// The request in flight, or null: its id, its kind and when it runs out.
pub fn in_flight(wallet: &AccountWallet) -> Value {
    match wallet.in_flight() {
        Some(flying) => json!({"id": flying.id, "kind": flying.kind, "deadline": flying.deadline}),
        None => Value::Null,
    }
}

/// The wallet's money: the account's free balance, what waits in plain notes to go into it, and
/// what is on its way in, with whether the wallet has an account yet.
pub fn funds(wallet: &AccountWallet) -> Value {
    json!({
        "has_account": wallet.account().is_some(),
        // the account note can be spent from once the tree has shown it
        "account_ready": wallet.account().is_some_and(|account| account.leaf.is_some()),
        "balance": usdc(wallet.balance()),
        "waiting": usdc(wallet.waiting()),
        "arriving": usdc(wallet.arriving()),
    })
}

/// What closing the open position `id` on `quote` would move into the account, and the profit
/// or loss in that against its margin, fee included, by the rules' own function.
pub fn value(wallet: &AccountWallet, id: &str, quote: &Value) -> Result<Value> {
    let (into_account, profit) = wallet.value(id, quote)?;
    Ok(json!({"into_account": signed_usdc(into_account), "profit": signed_usdc(profit)}))
}
