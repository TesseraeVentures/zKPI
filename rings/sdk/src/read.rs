//! Reading the authority's notes back from what the chain shows
//! (`docs/collateral_and_makers_spec.md`, section 17).
//!
//! A position note and a settlement note belong to the ring's authority. Every instruction of
//! the ring program that writes one states it whole, in the clear: its terms, its amount, the
//! position's commitment and the note's blinding. The proof holds the statement to the note. So
//! anyone can find every such note among the ring program's instructions, work out its hash and
//! its nullifier, and tell which are spent. That is the book of the ring's positions, from the
//! chain alone, with no key.
//!
//! Two things an instruction names by an account and not by a value: the maker and the market.
//! Whoever reads an instruction reads those two accounts once, and they never change.
//!
//! Nothing here is taken on trust. A note is booked only if the hash its statement gives is one
//! the pool's own record holds for the same transaction.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use solana_pubkey::Pubkey;
use spr_transaction::{Mint, ShieldedTransaction};
use whether_perps_ring::{
    instructions::{
        keeper::LiquidateIxData,
        perps::{listed_of, maker_of},
        position::{AdjustMarginIxData, OpenPositionIxData},
    },
    tag,
};

use crate::notes::{authority_input, Held, Opening};

/// Where OpenPosition, Liquidate and Reduce name the market's terms and the maker among their
/// accounts, and where AdjustMargin does.
const TRADE_ACCOUNTS: (usize, usize) = (3, 4);
const MARGIN_ACCOUNTS: (usize, usize) = (1, 2);

/// A position as an instruction's data says it. Its maker and its market are accounts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Terms {
    pub sell: bool,
    pub lots: u64,
    pub entry: i64,
    pub funding_entry: i64,
}

/// A note of the authority's as the instruction that writes it states it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Written {
    /// The market's terms account and the maker's account, as the instruction names them.
    pub terms: Pubkey,
    pub maker: Pubkey,
    /// The position's terms, or `None` for a settlement note.
    pub position: Option<Terms>,
    pub commitment: [u8; 32],
    /// The note's amount: a position's margin, or what a settlement note holds for its member.
    pub amount: u64,
    pub blinding: [u8; 32],
}

impl Written {
    /// What the note is, once the two accounts are read: `maker_key` is the key in the maker's
    /// account, and `market` and `days` are the terms account's.
    pub fn opening(&self, maker_key: [u8; 32], market: u16, days: u16) -> Opening {
        match self.position {
            Some(terms) => Opening::Position(Held {
                maker: maker_key,
                market,
                days,
                sell: terms.sell,
                lots: terms.lots,
                entry: terms.entry,
                funding_entry: terms.funding_entry,
                commitment: self.commitment,
            }),
            None => Opening::Settlement {
                commitment: self.commitment,
            },
        }
    }
}

/// What the two accounts an instruction names say, from their data: the maker's key, and the
/// market's number and its tenor in days. `None` if either is not the perps program's account of
/// its kind. The ring program read both as the perps program's own before the instruction ran.
pub fn named_by(terms: &[u8], maker: &[u8]) -> Option<([u8; 32], u16, u16)> {
    let listed = listed_of(terms)?;
    Some((maker_of(maker)?, listed.market, listed.days))
}

/// The note an instruction of the ring program states it writes, from the instruction's data
/// and its accounts. `None` for an instruction that writes no note of the authority's, and for
/// data that is not one of the ring program's instructions.
pub fn written_by(data: &[u8], accounts: &[Pubkey]) -> Option<Written> {
    let (tag, rest) = data.split_first()?;
    let named = |(terms, maker): (usize, usize)| Some((*accounts.get(terms)?, *accounts.get(maker)?));
    match *tag {
        tag::OPEN_POSITION => {
            let ix: OpenPositionIxData = wincode::deserialize_exact(rest).ok()?;
            let (terms, maker) = named(TRADE_ACCOUNTS)?;
            Some(Written {
                terms,
                maker,
                position: Some(Terms {
                    sell: ix.sell,
                    lots: ix.lots,
                    entry: ix.limit,
                    funding_entry: ix.funding_entry,
                }),
                commitment: ix.note.commitment,
                amount: ix.margin,
                blinding: ix.note.blinding,
            })
        }
        tag::ADJUST_MARGIN => {
            let ix: AdjustMarginIxData = wincode::deserialize_exact(rest).ok()?;
            let (terms, maker) = named(MARGIN_ACCOUNTS)?;
            Some(Written {
                terms,
                maker,
                position: Some(Terms {
                    sell: ix.sell,
                    lots: ix.lots,
                    entry: ix.entry,
                    funding_entry: ix.funding_entry,
                }),
                commitment: ix.note.commitment,
                amount: ix.margin_after,
                blinding: ix.note.blinding,
            })
        }
        tag::LIQUIDATE | tag::REDUCE => {
            let ix: LiquidateIxData = wincode::deserialize_exact(rest).ok()?;
            let (terms, maker) = named(TRADE_ACCOUNTS)?;
            Some(Written {
                terms,
                maker,
                // a size left open is the position, smaller: none is a settlement note
                position: (ix.lots_left > 0).then_some(Terms {
                    sell: ix.sell,
                    lots: ix.lots_left,
                    entry: ix.entry,
                    funding_entry: ix.funding_now,
                }),
                commitment: ix.note.commitment,
                amount: ix.amount,
                blinding: ix.note.blinding,
            })
        }
        _ => None,
    }
}

/// A note of the authority's as one transaction's instruction states it, with its accounts read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatedNote {
    /// The signature of the transaction whose instruction stated it.
    pub signature: [u8; 64],
    pub opening: Opening,
    pub amount: u64,
    pub blinding: [u8; 32],
}

/// A note of the authority's that the chain shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorityNote {
    pub opening: Opening,
    /// The note's amount: a position's margin, or what a settlement note holds for its member.
    pub amount: u64,
    pub blinding: [u8; 32],
    pub hash: [u8; 32],
    pub tree_id: u16,
    pub leaf: u64,
    /// Whether one of the transactions read spends it.
    pub spent: bool,
    /// The transaction whose instruction stated it, by its signature, and the slot it landed in.
    pub signature: [u8; 64],
    pub slot: u64,
}

/// Where a position stands, as the chain shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Its note stands: the position as it is now, and the margin it holds.
    Open { held: Held, margin: u64 },
    /// A keeper ended it, and what it left its member waits to be claimed.
    Ended { amount: u64 },
    /// No note stands for it: its member closed it, or claimed what a keeper's ending left.
    Gone,
}

/// What the chain shows of one position, from the trade that opened it to now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct History {
    /// The position as the trade opened it, and the margin it then posted.
    pub opened: Held,
    pub opened_margin: u64,
    /// The trade: the transaction whose instruction first stated the position's commitment, by
    /// its signature, and the slot it landed in.
    pub opened_in: [u8; 64],
    pub opened_slot: u64,
    pub now: Standing,
}

/// What `notes` show of the position with `commitment`, or `None` if they hold no position for
/// it. `notes` must be every note of the authority's the chain shows, in the order written
/// ([`authority_notes`] over the whole of the ring's record gives them so).
pub fn history_of(notes: &[AuthorityNote], commitment: &[u8; 32]) -> Option<History> {
    let mut of_it = notes.iter().filter(|note| &note.opening.commitment() == commitment);
    let first = of_it.clone().min_by_key(|note| note.slot)?;
    // A commitment enters the ring only by a trade, whose note is a position's.
    let Opening::Position(opened) = first.opening else {
        return None;
    };
    let now = match of_it.find(|note| !note.spent) {
        Some(note) => match note.opening {
            Opening::Position(held) => Standing::Open {
                held,
                margin: note.amount,
            },
            Opening::Settlement { .. } => Standing::Ended { amount: note.amount },
        },
        None => Standing::Gone,
    };
    Some(History {
        opened,
        opened_margin: first.amount,
        opened_in: first.signature,
        opened_slot: first.slot,
        now,
    })
}

/// Every note in `stated` that the pool's record holds, in the order stated: each is the
/// authority's note its statement gives, under the tree the pool put it in, and its hash is one
/// the pool published for the transaction that stated it. A statement that gives no such hash is
/// passed over. A note is spent if any of `transactions` carries its nullifier, so the whole of
/// the ring's record must be given for `spent` to mean what it says.
pub fn authority_notes(
    usdc: Mint,
    stated: &[StatedNote],
    transactions: &[ShieldedTransaction],
) -> Result<Vec<AuthorityNote>> {
    let mut published: HashMap<&[u8], Vec<&ShieldedTransaction>> = HashMap::new();
    let mut spent = HashSet::new();
    for transaction in transactions {
        published
            .entry(transaction.tx_signature.as_ref())
            .or_default()
            .push(transaction);
        spent.extend(transaction.nullifiers.iter().copied());
    }
    let mut seen = HashSet::new();
    let mut notes = Vec::new();
    for statement in stated {
        let data = statement.opening.data_hash()?;
        let slots = published
            .get(&statement.signature[..])
            .into_iter()
            .flatten()
            .flat_map(|transaction| {
                transaction
                    .output_slots
                    .iter()
                    .map(move |slot| (transaction.slot, slot))
            });
        for (landed, slot) in slots {
            let context = &slot.output_context;
            // The note as the authority would spend it, under the tree the pool put it in.
            let note = authority_input(
                usdc,
                statement.amount,
                statement.blinding,
                Some(data),
                context.tree_id,
                context.leaf_index,
            )?;
            if note.utxo_hash != context.hash || !seen.insert(note.utxo_hash) {
                continue;
            }
            notes.push(AuthorityNote {
                opening: statement.opening,
                amount: statement.amount,
                blinding: statement.blinding,
                hash: note.utxo_hash,
                tree_id: context.tree_id,
                leaf: context.leaf_index,
                spent: spent.contains(&note.nullifier),
                signature: statement.signature,
                slot: landed,
            });
            break;
        }
    }
    Ok(notes)
}

#[cfg(all(test, feature = "client"))]
mod tests {
    use solana_address::Address;
    use spr_interface::instruction::instruction_data::transact::{
        CircuitId, InterfaceTransfer, TransactIxData, TransactProof,
    };
    use spr_program::instruction::{TransactInterfaceTransferAccounts, TransactSplWithdrawalAccounts};
    use spr_transaction::{OutputContext, OutputSlot};
    use whether_perps_ring::instructions::shared::Proof;

    use super::*;
    use crate::client::{self, CollateralAccounts, Left};

    fn key(fill: u8) -> Pubkey {
        Pubkey::new_from_array([fill; 32])
    }

    fn perps() -> CollateralAccounts {
        CollateralAccounts {
            program: key(20),
            config: key(21),
            terms: key(22),
            maker: key(23),
            market: key(24),
            pool: key(25),
            till: key(26),
            insurance: key(27),
            treasury: key(28),
            token_program: key(29),
        }
    }

    fn proof() -> Proof {
        Proof {
            a: [0; 32],
            b: [0; 64],
            c: [0; 32],
        }
    }

    /// A pool transaction as an instruction carries one. What it holds is not read here.
    fn pool_transaction() -> TransactIxData {
        TransactIxData {
            expiry_unix_ts: 1_800_000_000,
            tx_viewing_pk: [0; 33],
            salt: [0; 16],
            interface_transfers: Vec::new(),
            data_hash: None,
            ring_data_hash: None,
            outputs: Vec::new(),
            messages: Vec::new(),
            private_tx_hash: [0; 32],
            circuit: CircuitId::RingAuthority(1, 2, 0),
            proof: TransactProof::zeroed(),
            inputs: Vec::new(),
            tree_contexts: Vec::new(),
        }
    }

    fn held() -> Held {
        Held {
            maker: [6; 32],
            market: 7,
            days: 30,
            sell: true,
            lots: 3_000,
            entry: -2_250_000,
            funding_entry: -40_000,
            commitment: [9; 32],
        }
    }

    fn keys(instruction: &solana_instruction::Instruction) -> Vec<Pubkey> {
        instruction.accounts.iter().map(|meta| meta.pubkey).collect()
    }

    fn till() -> TransactInterfaceTransferAccounts {
        TransactInterfaceTransferAccounts::SplWithdrawal(TransactSplWithdrawalAccounts {
            mint: key(30),
            spl_interface: key(31),
            user_token_account: key(26),
            token_program: key(29),
        })
    }

    #[test]
    fn each_instruction_that_writes_a_note_of_the_authoritys_states_it_whole() {
        let (held, perps, tree, payer) = (held(), perps(), key(40), key(41));
        let blinding = [5u8; 32];
        let as_stated = |terms: Terms, amount: u64| Written {
            terms: perps.terms,
            maker: perps.maker,
            position: Some(terms),
            commitment: held.commitment,
            amount,
            blinding,
        };
        let its_terms = Terms {
            sell: true,
            lots: 3_000,
            entry: -2_250_000,
            funding_entry: -40_000,
        };

        // an opening: the position, at the member's limit, with its margin
        let opening = client::open_position(
            payer,
            &perps,
            tree,
            proof(),
            &held,
            24_000_000,
            blinding,
            9,
            TransactIxData {
                // the taker fee, which an opening pays to the till
                interface_transfers: vec![InterfaceTransfer::SplWithdrawal {
                    amount: 300_000,
                    spl_interface_bump: 255,
                }],
                ..pool_transaction()
            },
            till(),
        )
        .unwrap();
        let read = written_by(&opening.data, &keys(&opening)).unwrap();
        assert_eq!(read, as_stated(its_terms, 24_000_000));
        assert_eq!(
            read.opening(held.maker, held.market, held.days),
            Opening::Position(held)
        );

        // a change of margin: the same position, with the margin it holds after
        let change = client::adjust_margin(
            payer,
            &perps,
            tree,
            proof(),
            &held,
            24_000_000,
            29_000_000,
            blinding,
            pool_transaction(),
        )
        .unwrap();
        assert_eq!(
            written_by(&change.data, &keys(&change)),
            Some(as_stated(its_terms, 29_000_000))
        );

        // a part liquidated: the position, smaller, settled to the funding index of the moment
        let part = Left {
            lots: 857,
            funding: -12_000,
            amount: 11_142_000,
            blinding,
        };
        let liquidated = client::liquidate(
            payer,
            &perps,
            key(42),
            tree,
            proof(),
            &held,
            24_000_000,
            &part,
            pool_transaction(),
            None,
        )
        .unwrap();
        let smaller = Terms {
            lots: 857,
            funding_entry: -12_000,
            ..its_terms
        };
        assert_eq!(
            written_by(&liquidated.data, &keys(&liquidated)),
            Some(as_stated(smaller, 11_142_000))
        );

        // a whole ending, by a liquidation or against a short pool: a settlement note
        let whole = Left {
            lots: 0,
            funding: -12_000,
            amount: 700_000,
            blinding,
        };
        let ended = client::liquidate(
            payer,
            &perps,
            key(42),
            tree,
            proof(),
            &held,
            24_000_000,
            &whole,
            pool_transaction(),
            None,
        )
        .unwrap();
        let reduced = client::reduce(
            payer,
            &perps,
            tree,
            proof(),
            &held,
            24_000_000,
            &whole,
            pool_transaction(),
            None,
        )
        .unwrap();
        for instruction in [&ended, &reduced] {
            let read = written_by(&instruction.data, &keys(instruction)).unwrap();
            assert_eq!(
                read,
                Written {
                    position: None,
                    ..as_stated(its_terms, 700_000)
                }
            );
            assert_eq!(
                read.opening(held.maker, held.market, held.days),
                Opening::Settlement {
                    commitment: held.commitment
                }
            );
        }

        // A close and a claim write no note of the authority's.
        let close = client::close_position(
            payer,
            &perps,
            tree,
            proof(),
            &held,
            24_000_000,
            -2_000_000,
            9,
            pool_transaction(),
            None,
        )
        .unwrap();
        let claim = client::claim(payer, tree, proof(), pool_transaction()).unwrap();
        for instruction in [&close, &claim] {
            assert_eq!(written_by(&instruction.data, &keys(instruction)), None);
        }
        // Data that is cut short or runs on, a number that is no instruction, and an instruction
        // without the accounts it names say nothing.
        let accounts = keys(&opening);
        assert_eq!(written_by(&opening.data[..opening.data.len() - 1], &accounts), None);
        let mut longer = opening.data.clone();
        longer.push(0);
        assert_eq!(written_by(&longer, &accounts), None);
        let mut other = opening.data.clone();
        other[0] = 200;
        assert_eq!(written_by(&other, &accounts), None);
        assert_eq!(written_by(&[], &accounts), None);
        assert_eq!(written_by(&opening.data, &accounts[..4]), None);
    }

    fn usdc() -> Mint {
        Mint::new(Address::new_from_array([3u8; 32]), 1)
    }

    #[test]
    fn a_positions_history_is_its_trade_and_the_note_that_stands_for_it_now() {
        let shown = |opening: Opening, amount: u64, fill: u8, spent: bool| AuthorityNote {
            opening,
            amount,
            blinding: [fill; 32],
            hash: [fill; 32],
            tree_id: 1,
            leaf: u64::from(fill),
            spent,
            signature: [fill; 64],
            slot: 100 + u64::from(fill),
        };
        let opened = held();
        let commitment = opened.commitment;
        let smaller = Held {
            lots: 857,
            funding_entry: -12_000,
            ..opened
        };
        let other = Held {
            commitment: [8; 32],
            ..opened
        };
        let left = Opening::Settlement { commitment };

        // Opened, and nothing since: it stands as the trade made it.
        let trade = shown(Opening::Position(opened), 24_000_000, 1, false);
        let history = history_of(std::slice::from_ref(&trade), &commitment).unwrap();
        assert_eq!(
            (
                history.opened,
                history.opened_margin,
                history.opened_in,
                history.opened_slot
            ),
            (opened, 24_000_000, [1; 64], 101)
        );
        assert_eq!(
            history.now,
            Standing::Open {
                held: opened,
                margin: 24_000_000
            }
        );

        // A keeper liquidated part of it. The trade is still the trade, and the smaller note is
        // what stands. Another member's position beside it changes nothing.
        let spent_trade = AuthorityNote {
            spent: true,
            ..trade.clone()
        };
        let notes = [
            spent_trade.clone(),
            shown(Opening::Position(other), 8_000_000, 2, false),
            shown(Opening::Position(smaller), 11_142_000, 3, false),
        ];
        let history = history_of(&notes, &commitment).unwrap();
        assert_eq!((history.opened, history.opened_in), (opened, [1; 64]));
        assert_eq!(
            history.now,
            Standing::Open {
                held: smaller,
                margin: 11_142_000
            }
        );

        // The keeper ended it: what is left waits to be claimed. Then the member claimed it.
        let ended = [
            spent_trade.clone(),
            shown(Opening::Position(smaller), 11_142_000, 3, true),
            shown(left, 700_000, 4, false),
        ];
        assert_eq!(
            history_of(&ended, &commitment).unwrap().now,
            Standing::Ended { amount: 700_000 }
        );
        let claimed = [spent_trade.clone(), shown(left, 700_000, 4, true)];
        let history = history_of(&claimed, &commitment).unwrap();
        assert_eq!(history.now, Standing::Gone);
        assert_eq!(
            history.opened_in, [1; 64],
            "a position that is gone still has its trade"
        );
        // Closed by its member, no note was ever written after the trade's.
        assert_eq!(
            history_of(std::slice::from_ref(&spent_trade), &commitment).unwrap().now,
            Standing::Gone
        );

        // A commitment no trade stated is a position of no one's.
        assert_eq!(history_of(&notes, &[7; 32]), None);
        assert_eq!(history_of(&[], &commitment), None);
        // A settlement note with no trade before it is not a position's history.
        assert_eq!(history_of(&[shown(left, 700_000, 4, false)], &commitment), None);
    }

    fn recorded(signature: [u8; 64], outputs: &[([u8; 32], u64)], nullifiers: &[[u8; 32]]) -> ShieldedTransaction {
        ShieldedTransaction {
            slot: 1,
            tx_signature: signature.into(),
            event_index: Some(0),
            tx_viewing_pk: None,
            salt: None,
            output_slots: outputs
                .iter()
                .map(|(hash, leaf)| OutputSlot {
                    view_tag: [0; 32],
                    output_context: OutputContext {
                        hash: *hash,
                        tree_id: 1,
                        leaf_index: *leaf,
                    },
                    payload: Vec::new(),
                })
                .collect(),
            messages: Vec::new(),
            nullifiers: nullifiers.to_vec(),
            proofless: false,
            ring_config: None,
            ring_program_id: Some(crate::notes::ring()),
        }
    }

    #[test]
    fn a_statement_is_booked_only_as_the_note_the_pool_holds_for_its_transaction() {
        let opening = Opening::Position(held());
        let statement = StatedNote {
            signature: [1; 64],
            opening,
            amount: 24_000_000,
            blinding: [5; 32],
        };
        let note = authority_input(
            usdc(),
            statement.amount,
            statement.blinding,
            Some(opening.data_hash().unwrap()),
            1,
            7,
        )
        .unwrap();
        // The transaction wrote the member's account note beside the position's.
        let opened = recorded([1; 64], &[(note.utxo_hash, 7), ([8; 32], 8)], &[[70; 32]]);
        let read = authority_notes(usdc(), std::slice::from_ref(&statement), std::slice::from_ref(&opened)).unwrap();
        assert_eq!(
            read,
            vec![AuthorityNote {
                opening,
                amount: 24_000_000,
                blinding: [5; 32],
                hash: note.utxo_hash,
                tree_id: 1,
                leaf: 7,
                spent: false,
                signature: [1; 64],
                slot: 1,
            }]
        );
        // A later transaction that carries the note's nullifier spent it.
        let closed = recorded([2; 64], &[([9; 32], 9)], &[note.nullifier]);
        let read = authority_notes(
            usdc(),
            std::slice::from_ref(&statement),
            &[opened.clone(), closed.clone()],
        )
        .unwrap();
        assert!(read.len() == 1 && read[0].spent);

        // A statement of another amount, another blinding or another position gives another
        // hash, which the pool does not hold: nothing is booked from it.
        let mut other_terms = held();
        other_terms.lots += 1;
        for false_statement in [
            StatedNote {
                amount: statement.amount + 1,
                ..statement.clone()
            },
            StatedNote {
                blinding: [6; 32],
                ..statement.clone()
            },
            StatedNote {
                opening: Opening::Position(other_terms),
                ..statement.clone()
            },
            StatedNote {
                opening: Opening::Settlement {
                    commitment: held().commitment,
                },
                ..statement.clone()
            },
            // and the true statement, said of a transaction that did not write the note
            StatedNote {
                signature: [2; 64],
                ..statement.clone()
            },
        ] {
            assert!(
                authority_notes(usdc(), &[false_statement], &[opened.clone(), closed.clone()])
                    .unwrap()
                    .is_empty()
            );
        }
        // Said twice, a note is booked once. With no record, nothing is.
        let twice = [statement.clone(), statement.clone()];
        assert_eq!(
            authority_notes(usdc(), &twice, std::slice::from_ref(&opened))
                .unwrap()
                .len(),
            1
        );
        assert!(authority_notes(usdc(), &twice, &[]).unwrap().is_empty());
    }
}
