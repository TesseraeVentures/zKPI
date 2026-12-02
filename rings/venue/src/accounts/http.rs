//! The ring service on account notes over HTTP: which call a request is.
//!
//! The paths are the page's, under whatever prefix the web server keeps in front of them:
//!
//! | Call | What it does |
//! | --- | --- |
//! | `GET api/health` | the chain's slot and clock, the relayer's balances, the till |
//! | `GET api/quote` | the maker's price for a size, and the terms a member signs |
//! | `GET api/ring/info` | everything fixed about the instance |
//! | `GET api/kpi/info` | the live bidirectional link between the ring and `program/kpi`, plus contract circuits |
//! | `GET api/kpi/accounts` | derived `KpiAccounts` PDAs and on-chain state for a KPI contract |
//! | `GET api/kpi/quote` | live `EnterContract` privacy-ring quote preview, escrow split, and PDA bundle |
//! | `GET api/escape-hatch` | direct-to-Solana self-close & withdrawal parameters when operator is offline |
//! | `GET api/ring/request` | the venue's answer to a request, again, or that it is pending, or was never sent |
//! | `POST api/ring/faucet` | test USDC for a wallet |
//! | `POST api/ring/leaves` | where notes sit in the pool's tree |
//! | `POST api/ring/request` | proves and sends a request a member signed |
//! | `POST api/ring/positions` | what has become of a wallet's positions that a keeper touched |
//! | `POST api/ring/audit` | the proof that shows a member's account note to their auditor |
//! | `GET wallet/…` | the wallet's script and its module, as files |

use std::path::Path;

use serde_json::Value;

use super::service::Worker;
use crate::http::{json_body, refused, wallet_file, Answer, Refusal, Reply, Target};

/// Answers one request.
pub fn route(worker: &Worker, wallet_dir: Option<&Path>, method: &str, target: &Target, body: &[u8]) -> Answer {
    let reply = |result: Result<Value, Refusal>| match result {
        Ok(body) => Answer::Json(Reply { status: 200, body }),
        Err(refusal) => refused(refusal),
    };
    let done = |result: Result<Reply, Refusal>| match result {
        Ok(reply) => Answer::Json(reply),
        Err(refusal) => refused(refusal),
    };
    match (method, target.path.as_str()) {
        ("GET", "/api/health") => reply(worker.health()),
        ("GET", "/api/quote") => reply(worker.quote(&target.query)),
        ("GET", "/api/ring/info") => reply(Ok(worker.shared.info())),
        ("GET", "/api/kpi/info") => reply(worker.kpi_info()),
        ("GET", "/api/kpi/accounts") => reply(worker.kpi_accounts(&target.query)),
        ("GET", "/api/kpi/quote") => reply(worker.kpi_quote(&target.query)),
        ("GET", "/api/escape-hatch") => reply(worker.escape_hatch()),
        ("GET", "/api/ring/request") => reply(worker.answer(&target.query)),
        ("POST", "/api/ring/leaves") => reply(json_body(body).and_then(|body| worker.leaves(&body))),
        ("POST", "/api/ring/positions") => reply(json_body(body).and_then(|body| worker.positions(&body))),
        ("POST", "/api/ring/audit") => reply(json_body(body).and_then(|body| worker.audit(&body))),
        ("POST", "/api/ring/faucet") => done(json_body(body).and_then(|body| worker.faucet(&body))),
        ("POST", "/api/ring/request") => done(json_body(body).and_then(|body| worker.request(&body))),
        ("GET", path) if path.starts_with("/wallet/") => {
            match wallet_dir.and_then(|folder| wallet_file(folder, &path["/wallet/".len()..])) {
                Some(file) => Answer::File(file),
                None => refused(Refusal::new(404, "not_found", "There is nothing at this address.")),
            }
        }
        (_, path) if path.starts_with("/api/") => refused(Refusal::new(405, "not_allowed", "There is no such call.")),
        _ => refused(Refusal::new(404, "not_found", "There is nothing at this address.")),
    }
}
