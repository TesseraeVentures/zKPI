//! The wallet as a page's script calls it (`wasm-bindgen`). Everything crosses as text: JSON
//! in, JSON out, amounts as decimal strings. The page's script never reads inside a request, so
//! a number too large for a browser's own numbers is never passed through one.
//!
//! An error is a JavaScript `Error` with a `code` the page can act on and a `message` it can
//! show.

use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

use crate::{
    account::AccountWallet,
    error::{Code, Error},
    parse_fixed,
    requests::{Answer, Request, Told},
    terms::Instance,
    view, USDC_PLACES,
};

fn thrown(error: Error) -> JsValue {
    let raised = js_sys::Error::new(&error.message);
    // Setting a plain property on a fresh Error cannot fail.
    let _ = js_sys::Reflect::set(
        &raised,
        &JsValue::from_str("code"),
        &JsValue::from_str(error.code.as_str()),
    );
    raised.into()
}

fn parsed(text: &str, what: &str, code: Code) -> Result<Value, JsValue> {
    serde_json::from_str(text).map_err(|error| thrown(Error::new(code, format!("{what} does not parse: {error}"))))
}

/// A whole number of seconds from a JavaScript number.
fn seconds(value: f64) -> Result<u64, JsValue> {
    if value.is_finite() && (0.0..1e15).contains(&value) {
        Ok(value as u64)
    } else {
        Err(thrown(Error::new(
            Code::Request,
            "a time is a whole number of seconds since 1970",
        )))
    }
}

/// A request as the venue's `ring/request` call takes it.
fn to_send(request: Request) -> String {
    json!({"request": request}).to_string()
}

#[wasm_bindgen]
pub struct RingWallet {
    inner: AccountWallet,
}

#[wasm_bindgen]
impl RingWallet {
    /// Opens the wallet `saved` holds, or, with no `saved`, makes a new one on `seed`: 32 bytes
    /// from the device's own randomness. `instance` is the `wallet` object of the venue's info,
    /// as text.
    pub fn open(instance: &str, saved: Option<String>, seed: &[u8]) -> Result<RingWallet, JsValue> {
        let instance =
            Instance::from_json(&parsed(instance, "the venue's instance", Code::Instance)?).map_err(thrown)?;
        let inner = match saved {
            Some(saved) => AccountWallet::restore(instance, &saved),
            None => {
                let seed: [u8; 32] = seed
                    .try_into()
                    .map_err(|_| thrown(Error::new(Code::Wallet, "a new wallet needs 32 bytes of randomness")))?;
                AccountWallet::create(instance, seed)
            }
        }
        .map_err(thrown)?;
        Ok(RingWallet { inner })
    }

    /// The whole wallet as text, to keep on the device. It holds the seed.
    pub fn save(&self) -> String {
        self.inner.save()
    }

    /// The seed alone, for the member to write down.
    pub fn seed(&self) -> String {
        self.inner.seed()
    }

    pub fn address(&self) -> String {
        self.inner.address()
    }

    /// The wallet's money, as JSON: `has_account`, `account_ready`, and `balance`, `waiting`
    /// and `arriving` as decimal strings of test USDC.
    pub fn funds(&self) -> String {
        view::funds(&self.inner).to_string()
    }

    /// The positions, as JSON: each with its id, market, tenor, side, lots, entry, margin and
    /// state, what the member can do with it now, and what a close paid or a keeper left.
    pub fn positions(&self) -> String {
        view::positions(&self.inner).to_string()
    }

    /// The member's shielded KPI contracts (binaries, 3-bucket ranges, and collared options), as JSON.
    pub fn contracts(&self) -> String {
        view::contracts(&self.inner).to_string()
    }

    /// The request in flight, as JSON: null, or its id, kind and deadline.
    pub fn in_flight(&self) -> String {
        view::in_flight(&self.inner).to_string()
    }

    /// The note hashes the wallet does not know the place of, as a JSON list: the body of the
    /// venue's `leaves` call is `{"hashes": this}`.
    pub fn missing(&self) -> String {
        json!(self.inner.missing()).to_string()
    }

    /// Takes the `leaves` object the venue answered: hash to place, or null. True if anything
    /// changed. The account note a request writes being in the tree means the request landed.
    pub fn located(&mut self, leaves: &str) -> Result<bool, JsValue> {
        let leaves = parsed(leaves, "the venue's leaves", Code::Request)?;
        let found: Vec<(String, u64)> = leaves
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(hash, leaf)| leaf.as_u64().map(|leaf| (hash.clone(), leaf)))
            .collect();
        Ok(self.inner.located(&found))
    }

    /// Gives up on the request in flight, once the venue has answered that it has no record of
    /// it and its deadline is well past. `now` is seconds since 1970. True if it was given up.
    pub fn forget(&mut self, id: &str, now: f64) -> Result<bool, JsValue> {
        Ok(self.inner.forget(id, seconds(now)?))
    }

    /// Puts the largest plain note that waits into the account, making the account if there is
    /// none, to run out at `deadline`: the request to send, as text. Save the wallet before
    /// sending it.
    pub fn deposit(&mut self, deadline: f64) -> Result<String, JsValue> {
        self.inner.deposit(seconds(deadline)?).map(to_send).map_err(thrown)
    }

    /// A position opened on a quote, as the venue answered it: the request to send, as text.
    pub fn trade(&mut self, quote: &str, now: f64) -> Result<String, JsValue> {
        let quote = parsed(quote, "the quote", Code::Quote)?;
        self.inner.trade(&quote, seconds(now)?).map(to_send).map_err(thrown)
    }

    /// A close of the position `id` on an exit quote: the request to send, as text.
    pub fn close(&mut self, id: &str, quote: &str, now: f64) -> Result<String, JsValue> {
        let quote = parsed(quote, "the quote", Code::Quote)?;
        self.inner.close(id, &quote, seconds(now)?).map(to_send).map_err(thrown)
    }

    /// Moves the margin of the position `id` to `margin_after`, a decimal string of test USDC,
    /// from the account or back into it: the request to send, as text.
    pub fn margin(&mut self, id: &str, margin_after: &str, deadline: f64) -> Result<String, JsValue> {
        let margin = parse_fixed(margin_after, USDC_PLACES)
            .filter(|margin| *margin > 0)
            .ok_or_else(|| {
                thrown(Error::new(
                    Code::Request,
                    "a margin is an amount of USDC above zero, as a decimal string",
                ))
            })?;
        self.inner
            .margin(id, margin as u64, seconds(deadline)?)
            .map(to_send)
            .map_err(thrown)
    }

    /// Takes what a keeper's ending of the position `id` left into the account: the request to
    /// send, as text.
    pub fn claim(&mut self, id: &str, deadline: f64) -> Result<String, JsValue> {
        self.inner.claim(id, seconds(deadline)?).map(to_send).map_err(thrown)
    }

    /// Enters a `program/kpi` contract (binary, 3-bucket range, or collared option) privately
    /// from the member's shielded account note: the request to send, as text.
    pub fn enter_contract(&mut self, quote: &str, deadline: f64) -> Result<String, JsValue> {
        let quote = parsed(quote, "the contract quote", Code::Quote)?;
        self.inner
            .enter_contract(&quote, seconds(deadline)?)
            .map(to_send)
            .map_err(thrown)
    }

    /// Claims or refunds a settled/timed-out `program/kpi` contract back into the shielded
    /// account note: `payout` is a decimal string of test USDC ("0.000000" for a losing ticket).
    pub fn claim_contract(&mut self, id: &str, payout: &str, refund: bool, deadline: f64) -> Result<String, JsValue> {
        let payout = parse_fixed(payout, USDC_PLACES)
            .filter(|amount| *amount >= 0)
            .ok_or_else(|| {
                thrown(Error::new(
                    Code::Request,
                    "a payout is an amount of USDC (zero or more), as a decimal string",
                ))
            })?;
        self.inner
            .claim_contract(id, payout as u64, refund, seconds(deadline)?)
            .map(to_send)
            .map_err(thrown)
    }

    /// Takes `amount`, a decimal string of test USDC, out of the account and out of the pool,
    /// to the token account of the address `to`: the request to send, as text.
    pub fn withdraw(&mut self, amount: &str, to: &str, deadline: f64) -> Result<String, JsValue> {
        let amount = parse_fixed(amount, USDC_PLACES)
            .filter(|amount| *amount > 0)
            .ok_or_else(|| {
                thrown(Error::new(
                    Code::Request,
                    "what is taken out is an amount of USDC above zero, as a decimal string",
                ))
            })?;
        self.inner
            .withdraw(amount as u64, to, seconds(deadline)?)
            .map(to_send)
            .map_err(thrown)
    }

    /// Shows the position `id` to the auditor who chose `challenge`, 32 bytes in hex: the
    /// position's close key, the member's address and their signature, as text to hand over.
    /// Nothing is sent to anyone.
    pub fn show_position(&self, id: &str, challenge: &str) -> Result<String, JsValue> {
        let shown = self.inner.show_position(id, challenge).map_err(thrown)?;
        Ok(json!(shown).to_string())
    }

    /// What to send the venue's `audit` call, to show this wallet's account note to the auditor
    /// who chose `challenge`, 32 bytes in hex. As text, to send as it is. It carries the
    /// member's signature for showing the account, and what a proof of it needs.
    pub fn ask_account(&self, challenge: &str) -> Result<String, JsValue> {
        let ask = self.inner.ask_account(challenge).map_err(thrown)?;
        Ok(json!({"ask": ask}).to_string())
    }

    /// The statement to hand the auditor, from what [`Self::ask_account`] returned and what the
    /// venue answered: every position on the account's list, and nothing of its balance.
    pub fn shown_account(&self, asked: &str, proved: &str) -> Result<String, JsValue> {
        let ask =
            serde_json::from_value(parsed(asked, "what was asked", Code::Request)?["ask"].take()).map_err(|error| {
                thrown(Error::new(
                    Code::Request,
                    format!("what was asked does not parse: {error}"),
                ))
            })?;
        let proved = serde_json::from_value(parsed(proved, "the venue's answer", Code::Request)?).map_err(|error| {
            thrown(Error::new(
                Code::Request,
                format!("the venue's answer does not parse: {error}"),
            ))
        })?;
        let shown = self.inner.shown_account(&ask, &proved).map_err(thrown)?;
        Ok(json!(shown).to_string())
    }

    /// What to ask the venue's `positions` call: the positions a keeper may have touched, each
    /// with the key that opens it. As text, to send as it is.
    pub fn watch(&self) -> Result<String, JsValue> {
        let watch = self.inner.watch().map_err(thrown)?;
        Ok(json!(watch).to_string())
    }

    /// Takes the venue's answer to `watch`, as text. True if anything changed.
    pub fn told(&mut self, told: &str) -> Result<bool, JsValue> {
        let told: Told = serde_json::from_str(told).map_err(|error| {
            thrown(Error::new(
                Code::Request,
                format!("the venue's word on the positions does not parse: {error}"),
            ))
        })?;
        self.inner.told(&told).map_err(thrown)
    }

    /// Takes an `answer` from the venue, as text: a grant of test USDC, or what became of a
    /// request.
    pub fn settle(&mut self, answer: &str) -> Result<(), JsValue> {
        let answer: Answer = serde_json::from_str(answer).map_err(|error| {
            thrown(Error::new(
                Code::Request,
                format!("the venue's answer does not parse: {error}"),
            ))
        })?;
        self.inner.settle(&answer).map_err(thrown)
    }

    /// What closing the position `id` on an exit quote would move into the account, and the
    /// profit or loss in that, by the rules' own function: JSON with `into_account` and
    /// `profit`, in test USDC.
    pub fn value(&self, id: &str, quote: &str) -> Result<String, JsValue> {
        let quote = parsed(quote, "the quote", Code::Quote)?;
        Ok(view::value(&self.inner, id, &quote).map_err(thrown)?.to_string())
    }
}
