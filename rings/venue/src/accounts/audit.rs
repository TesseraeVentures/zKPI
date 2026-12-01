//! The auditor's side of what a member shows them
//! (`docs/collateral_and_makers_spec.md`, sections 17.12 and 17.13).
//!
//! A member shows that one position is theirs: their address, the position's close key, and
//! their signature over a value the auditor chose. The auditor checks the signature, works out
//! the position's commitment, and reads from the chain what the ring program's own instructions
//! state of it: the trade that opened it, with its terms, and where it stands now. That reading
//! is the one a keeper makes ([`super::recover`]). It needs no key and no one's word.
//!
//! A member shows that a list is all of their positions by showing their account note: its
//! list, its nullifier and a proof. The auditor checks the signature and the proof, and then
//! the two things only the chain says: both roots the proof names are in the tree account's
//! histories, and no nullifier account exists for the note. Then each position on the list is
//! read from the chain as above. The account's balance is not shown.
//!
//! An auditor runs this themselves, against an RPC they choose. Nothing is sent to the chain.

use anyhow::{anyhow, bail, ensure, Result};
use serde_json::{json, Value};
use solana_pubkey::Pubkey;
use solana_signature::Signature;
use whether_perps_ring_sdk::{
    self as sdk,
    read::{History, Standing},
};
use whether_perps_ring_wallet::{
    audit::challenge_of, format_fixed, Shown, ShownAll, LOT_PLACES, PRICE_PLACES, USDC_PLACES,
};

use super::recover::{self, Examined};
use crate::chain::{address, Chain, TreeRoots};
use crate::instance::Addresses;

fn side(sell: bool) -> &'static str {
    if sell {
        "short"
    } else {
        "long"
    }
}

fn terms(held: &sdk::Held, margin: u64) -> Value {
    json!({
        "maker": Pubkey::new_from_array(held.maker).to_string(),
        "market": held.market,
        "days": held.days,
        "side": side(held.sell),
        "lots": format_fixed(i128::from(held.lots), LOT_PLACES),
        "entry": format_fixed(i128::from(held.entry), PRICE_PLACES),
        "funding_index": format_fixed(i128::from(held.funding_entry), PRICE_PLACES),
        "margin": format_fixed(i128::from(margin), USDC_PLACES),
    })
}

/// What the chain states of a position: the trade that opened it, and where it stands now.
fn told_of(history: &History) -> (Value, Value) {
    let now = match history.now {
        Standing::Open { held, margin } => {
            let mut now = terms(&held, margin);
            now["state"] = json!("open");
            now
        }
        Standing::Ended { amount } => json!({
            "state": "ended",
            "left_to_claim": format_fixed(i128::from(amount), USDC_PLACES),
        }),
        Standing::Gone => json!({"state": "gone"}),
    };
    let mut trade = terms(&history.opened, history.opened_margin);
    trade["signature"] = json!(Signature::from(history.opened_in).to_string());
    trade["slot"] = json!(history.opened_slot);
    (trade, now)
}

/// What the auditor is told of a position that was shown and holds: whose it is, the trade that
/// opened it, and where it stands. Every amount is a decimal string, as the chain's own numbers
/// give it. `network` is the cluster the instance is on, which is a test.
pub fn report(network: &str, address: &str, commitment: &str, history: &History) -> Value {
    let (trade, now) = told_of(history);
    json!({
        "network": network,
        "test_tokens": true,
        "member": address,
        "commitment": commitment,
        "trade": trade,
        "now": now,
    })
}

/// What the auditor is told of an account that was shown and holds: whose it is, how many
/// places its list has, and for each place that holds a position, the trade that opened it and
/// where it stands. These are all the member's positions. The account's balance is not among
/// what was shown.
pub fn account_report(network: &str, address: &str, nullifier: &str, held: &[(usize, [u8; 32], History)]) -> Value {
    let positions: Vec<Value> = held
        .iter()
        .map(|(place, commitment, history)| {
            let (trade, now) = told_of(history);
            json!({
                "place": place,
                "commitment": hex::encode(commitment),
                "trade": trade,
                "now": now,
            })
        })
        .collect();
    json!({
        "network": network,
        "test_tokens": true,
        "member": address,
        "places": sdk::empty_list().len(),
        "account_nullifier": nullifier,
        "positions": positions,
    })
}

/// Holds what a member showed of their account to what the chain says now: the two roots the
/// proof names are roots of the pool's tree account, which is the instance's own tree, and the
/// account note has not been spent. Without this a proof says only what was true at roots of
/// the prover's choosing.
pub fn check_standing(roots: &TreeRoots, tree_id: u16, shown: &sdk::audit::ShownAccount, spent: bool) -> Result<()> {
    ensure!(
        roots.tree_id == tree_id,
        "the tree account is tree {} of the pool, and the instance names tree {tree_id}",
        roots.tree_id
    );
    ensure!(
        roots.utxo.contains(&shown.utxo_root),
        "the root of the pool's tree this was proved at is not one the tree's account holds. It holds its last {}, \
         so a statement is checked soon after it is made: ask the member for a new one.",
        roots.utxo.len()
    );
    ensure!(
        roots.nullifier.contains(&shown.nullifier_root),
        "the root of the nullifier tree this was proved at is not one the tree's account holds. Ask the member for \
         a new statement."
    );
    ensure!(
        !spent,
        "the account note shown has been spent: the member has made a transaction since, and the list shown may \
         be from before it. Ask the member for a new statement."
    );
    Ok(())
}

/// Checks what a member shows of their account against the auditor's own value `challenge`, and
/// reads each position on its list from the chain. It is an error if the statement does not
/// hold, if the proof's roots are not the tree's, and if the account note has been spent.
pub fn account(chain: &Chain, addresses: &Addresses, shown: &ShownAll, challenge: &str) -> Result<Value> {
    let said = |error: whether_perps_ring_wallet::Error| anyhow!("{}", error.message);
    let value = challenge_of(challenge).map_err(said)?;
    let opened = shown.open().map_err(said)?;
    opened.check(&address(&addresses.usdc_mint()), addresses.tree_id, &value)?;
    let tree = addresses.tree();
    // The roots are read before the nullifier's account, so a spend that lands between the two
    // reads is seen.
    let roots = chain.tree_roots(&tree)?;
    let spent = chain.nullifier_spent(&tree, &opened.nullifier)?;
    check_standing(&roots, addresses.tree_id, &opened, spent)?;
    let notes: Vec<_> = recover::read_notes(chain, addresses, &mut Examined::new())?
        .into_iter()
        .filter(|note| note.tree_id == addresses.tree_id)
        .collect();
    let mut held = Vec::new();
    for (place, commitment) in opened.list.iter().enumerate() {
        if commitment == &[0u8; 32] {
            continue;
        }
        let Some(history) = sdk::read::history_of(&notes, commitment) else {
            bail!(
                "place {place} of the list holds the commitment {}, and the ring's record as read here holds no \
                 trade for it. The indexer this was pointed at may be behind the chain. Nothing is shown.",
                hex::encode(commitment)
            );
        };
        // A position leaves the chain only in a transaction that spends the account note.
        ensure!(
            history.now != Standing::Gone,
            "the position in place {place} was closed or claimed while this was being read, so the account note \
             shown is spent now. Ask the member for a new statement."
        );
        held.push((place, *commitment, history));
    }
    Ok(account_report(
        &addresses.network,
        &shown.address,
        &shown.nullifier,
        &held,
    ))
}

/// Checks what a member shows of one position against the auditor's own value `challenge`, and
/// reads the position from the chain. It is an error if the statement does not hold, and if the
/// chain holds no position for it: a close key that is another member's, or no position's, names
/// a commitment no trade ever stated.
pub fn position(chain: &Chain, addresses: &Addresses, shown: &Shown, challenge: &str) -> Result<Value> {
    let commitment = shown.check(challenge).map_err(|error| anyhow!("{}", error.message))?;
    let named: [u8; 32] = hex::decode(&commitment)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| anyhow!("a commitment is 32 bytes"))?;
    let notes: Vec<_> = recover::read_notes(chain, addresses, &mut Examined::new())?
        .into_iter()
        .filter(|note| note.tree_id == addresses.tree_id)
        .collect();
    let Some(history) = sdk::read::history_of(&notes, &named) else {
        bail!(
            "the chain holds no position with the commitment {commitment}, which is what this address and this \
             close key give. Nothing is shown."
        );
    };
    Ok(report(&addresses.network, &shown.address, &commitment, &history))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(lots: u64, funding: i64) -> sdk::Held {
        sdk::Held {
            maker: [6u8; 32],
            market: 7,
            days: 30,
            sell: true,
            lots,
            entry: -2_250_000,
            funding_entry: funding,
            commitment: [9u8; 32],
        }
    }

    #[test]
    fn an_auditor_is_told_the_trade_and_where_the_position_stands_in_the_chains_own_numbers() {
        let mut history = History {
            opened: held(3_000, -40_000),
            opened_margin: 24_000_000,
            opened_in: [3u8; 64],
            opened_slot: 812,
            now: Standing::Open {
                held: held(857, -12_000),
                margin: 11_142_000,
            },
        };
        let told = report("localnet", "an-address", "0909", &history);
        assert_eq!(told["network"], "localnet");
        assert_eq!(told["test_tokens"], true);
        assert_eq!(told["member"], "an-address");
        assert_eq!(told["commitment"], "0909");
        assert_eq!(
            told["trade"],
            json!({
                "maker": Pubkey::new_from_array([6u8; 32]).to_string(),
                "market": 7, "days": 30, "side": "short",
                "lots": "3.000", "entry": "-2.250000", "funding_index": "-0.040000", "margin": "24.000000",
                "signature": Signature::from([3u8; 64]).to_string(), "slot": 812,
            })
        );
        // what a keeper left open: smaller, settled to a later index, with less margin
        assert_eq!(told["now"]["state"], "open");
        assert_eq!(
            (
                &told["now"]["lots"],
                &told["now"]["funding_index"],
                &told["now"]["margin"]
            ),
            (&json!("0.857"), &json!("-0.012000"), &json!("11.142000"))
        );
        history.now = Standing::Ended { amount: 700_000 };
        assert_eq!(
            report("localnet", "an-address", "0909", &history)["now"],
            json!({"state": "ended", "left_to_claim": "0.700000"})
        );
        history.now = Standing::Gone;
        assert_eq!(
            report("localnet", "an-address", "0909", &history)["now"],
            json!({"state": "gone"})
        );
    }

    fn shown() -> sdk::audit::ShownAccount {
        use std::str::FromStr;
        let keys = spr_keypair::ShieldedKeypair::from_keypair(spr_keypair::SigningKey::from_ed25519_bytes(&[3u8; 32]))
            .unwrap();
        sdk::audit::ShownAccount {
            address: spr_keypair::ShieldedAddress::from_str(&keys.shielded_address().unwrap().to_string()).unwrap(),
            challenge: [1u8; 32],
            list: sdk::empty_list(),
            nullifier: [2u8; 32],
            utxo_root: [3u8; 32],
            nullifier_root: [4u8; 32],
            proof: sdk::audit::Proof {
                a: [0u8; 32],
                b: [0u8; 64],
                c: [0u8; 32],
            },
            signature: [0u8; 64],
        }
    }

    #[test]
    fn an_account_shown_stands_only_at_roots_the_tree_holds_and_while_its_note_is_unspent() {
        let shown = shown();
        let roots = TreeRoots {
            tree_id: 2,
            utxo: vec![[9u8; 32], [3u8; 32]],
            nullifier: vec![[4u8; 32]],
        };
        check_standing(&roots, 2, &shown, false).unwrap();
        // spent since: the list may be from before the member's last trade
        let said = check_standing(&roots, 2, &shown, true).unwrap_err().to_string();
        assert!(said.contains("has been spent"), "{said}");
        // a root the tree's account does not hold, of either tree
        let mut old = roots.clone();
        old.utxo = vec![[9u8; 32]];
        let said = check_standing(&old, 2, &shown, false).unwrap_err().to_string();
        assert!(said.contains("is not one the tree's account holds"), "{said}");
        let mut old = roots.clone();
        old.nullifier = vec![[5u8; 32]];
        assert!(check_standing(&old, 2, &shown, false).is_err());
        // another tree of the pool than the instance's
        assert!(check_standing(&roots, 3, &shown, false).is_err());
    }

    #[test]
    fn an_auditor_is_told_every_position_on_the_list_and_nothing_of_the_balance() {
        let open = History {
            opened: held(1_000, 0),
            opened_margin: 8_000_000,
            opened_in: [3u8; 64],
            opened_slot: 40,
            now: Standing::Open {
                held: held(1_000, 0),
                margin: 8_000_000,
            },
        };
        let ended = History {
            now: Standing::Ended { amount: 250_000 },
            opened_slot: 55,
            ..open
        };
        let told = account_report(
            "localnet",
            "an-address",
            "0202",
            &[(0, [9u8; 32], open), (5, [8u8; 32], ended)],
        );
        assert_eq!(told["test_tokens"], true);
        assert_eq!(told["member"], "an-address");
        assert_eq!(told["places"], 16);
        assert_eq!(told["account_nullifier"], "0202");
        let positions = told["positions"].as_array().unwrap();
        assert_eq!(positions.len(), 2);
        assert_eq!(positions[0]["place"], 0);
        assert_eq!(positions[0]["commitment"], hex::encode([9u8; 32]));
        assert_eq!(positions[0]["now"]["state"], "open");
        assert_eq!(positions[0]["trade"]["lots"], "1.000");
        assert_eq!(positions[1]["place"], 5);
        assert_eq!(
            positions[1]["now"],
            json!({"state": "ended", "left_to_claim": "0.250000"})
        );
        // nothing in it is an amount of the account's own
        assert!(told.get("balance").is_none() && told.get("amount").is_none());
        // an account with no position open shows none
        assert_eq!(
            account_report("localnet", "an-address", "0202", &[])["positions"],
            json!([])
        );
    }
}
