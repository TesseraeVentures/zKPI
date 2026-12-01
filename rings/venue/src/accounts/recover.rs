//! The book of the ring's positions, read back from the chain.
//!
//! The service keeps its book in its journal. A service that starts with no journal has lost
//! it, or is new. It then reads every transaction of the ring: the pool's record of what each
//! published and spent, and the ring program's own instructions, each of which states in the
//! clear the note of the authority's it writes (`docs/collateral_and_makers_spec.md`, section
//! 17). It books the notes that are unspent: the open positions, and what keepers left that no
//! member has claimed.
//!
//! It needs no key and no one's word. Any keeper can read the same book, also of a position that
//! was opened by a transaction this service never saw. A statement is booked only if the hash it
//! gives is one the pool holds for that transaction.
//!
//! A service that is running reads the chain the same way before each pass of its keeper, and
//! takes into its book what others did ([`catch_up`]): a position opened past it, a position
//! another keeper liquidated, one its member closed elsewhere.

use std::collections::{HashMap, HashSet};

use anyhow::{anyhow, Result};
use solana_pubkey::Pubkey;
use spr_transaction::Mint;
use whether_perps_ring_sdk::{
    self as sdk,
    read::{AuthorityNote, StatedNote, Written},
    Opening,
};

use super::journal::{Booked, Effect, Left};
use crate::chain::{address, Chain};
use crate::instance::Addresses;

/// A note read back, as what it does to the book.
pub fn effect_of(note: &AuthorityNote) -> Effect {
    match note.opening {
        Opening::Position(held) => Effect::Written {
            position: Booked {
                commitment: hex::encode(held.commitment),
                maker: hex::encode(held.maker),
                market: held.market,
                days: held.days,
                sell: held.sell,
                lots: held.lots,
                entry: held.entry,
                funding_entry: held.funding_entry,
                margin: note.amount,
                blinding: hex::encode(note.blinding),
                hash: hex::encode(note.hash),
            },
        },
        Opening::Settlement { commitment } => Effect::Ended {
            left: Left {
                commitment: hex::encode(commitment),
                amount: note.amount,
                blinding: hex::encode(note.blinding),
                hash: hex::encode(note.hash),
            },
        },
    }
}

/// What the book holds, from the notes that were read: each unspent note of the instance's
/// tree, the open positions before what keepers left.
pub fn book_of(notes: &[AuthorityNote], tree_id: u16) -> Vec<Effect> {
    let live = || notes.iter().filter(|note| !note.spent && note.tree_id == tree_id);
    live()
        .filter(|note| matches!(note.opening, Opening::Position(_)))
        .chain(live().filter(|note| matches!(note.opening, Opening::Settlement { .. })))
        .map(effect_of)
        .collect()
}

/// The statements with the two accounts each names read: the maker's key, and the market and
/// its tenor. `accounts` holds the data of each account that was found. A statement whose
/// accounts are not the perps program's is of no position, and is an error: the ring program
/// would not have taken it.
pub fn resolved(written: &[([u8; 64], Written)], accounts: &HashMap<Pubkey, Vec<u8>>) -> Result<Vec<StatedNote>> {
    written
        .iter()
        .map(|(signature, written)| {
            let named = accounts
                .get(&written.terms)
                .zip(accounts.get(&written.maker))
                .and_then(|(terms, maker)| sdk::read::named_by(terms, maker))
                .ok_or_else(|| {
                    anyhow!(
                        "an instruction of the ring names {} and {}, which are not a market's terms and a maker",
                        written.terms,
                        written.maker
                    )
                })?;
            Ok(StatedNote {
                signature: *signature,
                opening: written.opening(named.0, named.1, named.2),
                amount: written.amount,
                blinding: written.blinding,
            })
        })
        .collect()
}

/// What the ring program's instructions stated, by the signature of the transaction that held
/// them. It is kept between two readings, so that the RPC is asked for a transaction once.
pub type Examined = HashMap<[u8; 64], Vec<Written>>;

/// Every note of the authority's that the chain shows, spent or not. It reads the whole of the
/// ring's record or fails: part of it could show a note as unspent that a later transaction
/// spent. `examined` holds what earlier readings found, and takes what this one finds.
pub fn read_notes(chain: &Chain, addresses: &Addresses, examined: &mut Examined) -> Result<Vec<AuthorityNote>> {
    let usdc = Mint::new(address(&addresses.usdc_mint()), addresses.usdc_asset_id);
    let ring = sdk::program_id();
    let record = chain.ring_history(&ring)?;
    // What each transaction's instructions state, in the record's order, once for each.
    let mut read = HashSet::new();
    let mut written = Vec::new();
    for transaction in &record {
        let signature = transaction.tx_signature;
        let bytes: [u8; 64] = signature
            .as_ref()
            .try_into()
            .map_err(|_| anyhow!("a signature is 64 bytes"))?;
        if !read.insert(bytes) {
            continue;
        }
        let stated = match examined.entry(bytes) {
            std::collections::hash_map::Entry::Occupied(held) => held.into_mut(),
            std::collections::hash_map::Entry::Vacant(place) => place.insert(
                chain
                    .instructions_for(&signature, &ring)?
                    .iter()
                    .filter_map(|(data, accounts)| sdk::read::written_by(data, accounts))
                    .collect(),
            ),
        };
        written.extend(stated.iter().map(|stated| (bytes, *stated)));
    }
    // The makers and the markets they name, each read once.
    let mut named: Vec<Pubkey> = written
        .iter()
        .flat_map(|(_, written)| [written.terms, written.maker])
        .collect();
    named.sort();
    named.dedup();
    let accounts: HashMap<Pubkey, Vec<u8>> = named
        .iter()
        .copied()
        .zip(chain.accounts(&named)?)
        .filter_map(|(key, data)| Some((key, data?)))
        .collect();
    sdk::read::authority_notes(usdc, &resolved(&written, &accounts)?, &record)
}

/// Reads the book back from the chain, for a service that has none.
pub fn read_back(chain: &Chain, addresses: &Addresses) -> Result<Vec<Effect>> {
    let notes = read_notes(chain, addresses, &mut Examined::new())?;
    Ok(book_of(&notes, addresses.tree_id))
}

/// What brings a book that is kept to what the chain shows: what others did that no request of
/// this service made. `open` and `left` are the book, `seen` says whether the book has ever held
/// the note with a hash, and `notes` is every note of the authority's the chain shows.
///
/// - A note that stands and that the book never held is booked: a position someone opened past
///   this service, or what another keeper left of one.
/// - A position whose note is spent, with nothing standing in its place, is gone: its member
///   closed it elsewhere, or it was ended and claimed.
/// - What a keeper left, once its note is spent, was claimed.
///
/// A note the book once held is never booked again, so a reading of the chain that runs behind
/// does not bring back what this service has seen spent. And a note the chain does not show yet
/// is left as the book has it.
pub fn catch_up(
    open: &[Booked],
    left: &[Left],
    seen: &dyn Fn(&str) -> bool,
    notes: &[AuthorityNote],
    tree_id: u16,
) -> Vec<Effect> {
    let of_the_tree = || notes.iter().filter(|note| note.tree_id == tree_id);
    let spent: HashSet<String> = of_the_tree()
        .filter(|note| note.spent)
        .map(|note| hex::encode(note.hash))
        .collect();
    let mut effects = Vec::new();
    // The commitments this reading gives a note to.
    let mut renewed = HashSet::new();
    let standing = || of_the_tree().filter(|note| !note.spent);
    let found = standing()
        .filter(|note| matches!(note.opening, Opening::Position(_)))
        .chain(standing().filter(|note| matches!(note.opening, Opening::Settlement { .. })));
    for note in found {
        if seen(&hex::encode(note.hash)) {
            continue;
        }
        renewed.insert(hex::encode(note.opening.commitment()));
        effects.push(effect_of(note));
    }
    for position in open {
        if spent.contains(&position.hash) && !renewed.contains(&position.commitment) {
            effects.push(Effect::Closed {
                commitment: position.commitment.clone(),
            });
        }
    }
    for ending in left {
        if spent.contains(&ending.hash) && !renewed.contains(&ending.commitment) {
            effects.push(Effect::Claimed {
                commitment: ending.commitment.clone(),
            });
        }
    }
    effects
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(opening: Opening, amount: u64, fill: u8, spent: bool, tree_id: u16) -> AuthorityNote {
        AuthorityNote {
            opening,
            amount,
            blinding: [fill; 32],
            hash: [fill.wrapping_add(100); 32],
            tree_id,
            leaf: u64::from(fill),
            spent,
            signature: [fill; 64],
            slot: u64::from(fill),
        }
    }

    fn held(commitment: u8, lots: u64) -> sdk::Held {
        sdk::Held {
            maker: [6u8; 32],
            market: 7,
            days: 30,
            sell: false,
            lots,
            entry: 100_010_000,
            funding_entry: -250_000,
            commitment: [commitment; 32],
        }
    }

    #[test]
    fn a_statement_whose_accounts_are_not_a_market_and_a_maker_is_an_error() {
        let key = |fill: u8| Pubkey::new_from_array([fill; 32]);
        let written = Written {
            terms: key(1),
            maker: key(2),
            position: None,
            commitment: [3; 32],
            amount: 700_000,
            blinding: [4; 32],
        };
        // no statement, no question
        assert!(resolved(&[], &HashMap::new()).unwrap().is_empty());
        // accounts that were not found, and accounts that hold something else
        let stated = [([5u8; 64], written)];
        assert!(resolved(&stated, &HashMap::new()).is_err());
        let other: HashMap<Pubkey, Vec<u8>> = [(key(1), vec![0u8; 64]), (key(2), vec![0u8; 64])].into();
        let error = resolved(&stated, &other).unwrap_err().to_string();
        assert!(
            error.contains(&key(1).to_string()) && error.contains(&key(2).to_string()),
            "{error}"
        );
    }

    /// A book position and an ending as `effect_of` would have booked the note.
    fn in_the_book(note: &AuthorityNote) -> (Option<Booked>, Option<Left>) {
        match effect_of(note) {
            Effect::Written { position } => (Some(position), None),
            Effect::Ended { left } => (None, Some(left)),
            _ => (None, None),
        }
    }

    #[test]
    fn a_kept_book_takes_in_what_others_did_and_nothing_it_has_seen_spent() {
        let commitment = |fill: u8| hex::encode([fill; 32]);
        // The book: three open positions and one ending that waits to be claimed.
        let first = note(Opening::Position(held(1, 3_000)), 24_000_000, 1, false, 1);
        let second = note(Opening::Position(held(2, 1_000)), 8_000_000, 2, false, 1);
        let third = note(Opening::Position(held(3, 1_000)), 8_000_000, 3, false, 1);
        let waiting = note(Opening::Settlement { commitment: [4u8; 32] }, 700_000, 4, false, 1);
        let open: Vec<Booked> = [&first, &second, &third]
            .iter()
            .filter_map(|note| in_the_book(note).0)
            .collect();
        let left: Vec<Left> = in_the_book(&waiting).1.into_iter().collect();
        let seen = |hash: &str| {
            [&first, &second, &third, &waiting]
                .iter()
                .any(|note| hex::encode(note.hash) == hash)
        };
        let spent = |note: &AuthorityNote| AuthorityNote {
            spent: true,
            ..note.clone()
        };

        // The chain as the book has it: nothing to do.
        let same = [first.clone(), second.clone(), third.clone(), waiting.clone()];
        assert!(catch_up(&open, &left, &seen, &same, 1).is_empty());

        // What others did since:
        let chain = [
            // another keeper liquidated part of the first, and wrote it again, smaller
            spent(&first),
            note(Opening::Position(held(1, 2_000)), 9_500_000, 11, false, 1),
            // another keeper ended the second, and left its member something
            spent(&second),
            note(Opening::Settlement { commitment: [2u8; 32] }, 150_000, 12, false, 1),
            // the third's member closed it with software of their own
            spent(&third),
            // the ending that waited was claimed
            spent(&waiting),
            // someone opened a position past this service
            note(Opening::Position(held(5, 4_000)), 32_000_000, 13, false, 1),
            // and one was opened, ended and claimed between two readings: it leaves nothing
            note(Opening::Position(held(6, 1_000)), 8_000_000, 14, true, 1),
            note(Opening::Settlement { commitment: [6u8; 32] }, 0, 15, true, 1),
            // a note of another tree is no part of this instance
            note(Opening::Position(held(7, 1_000)), 8_000_000, 16, false, 2),
        ];
        let effects = catch_up(&open, &left, &seen, &chain, 1);
        let mut book = (open.clone(), left.clone());
        for effect in &effects {
            match effect {
                Effect::Written { position } => {
                    book.0.retain(|held| held.commitment != position.commitment);
                    book.0.push(position.clone());
                }
                Effect::Closed { commitment } => book.0.retain(|held| &held.commitment != commitment),
                Effect::Ended { left } => {
                    book.0.retain(|held| held.commitment != left.commitment);
                    book.1.push(left.clone());
                }
                Effect::Claimed { commitment } => book.1.retain(|left| &left.commitment != commitment),
            }
        }
        let mut open_now: Vec<(String, u64, u64)> = book
            .0
            .iter()
            .map(|held| (held.commitment.clone(), held.lots, held.margin))
            .collect();
        open_now.sort();
        assert_eq!(
            open_now,
            vec![(commitment(1), 2_000, 9_500_000), (commitment(5), 4_000, 32_000_000)]
        );
        assert_eq!(
            book.1
                .iter()
                .map(|left| (left.commitment.clone(), left.amount))
                .collect::<Vec<_>>(),
            vec![(commitment(2), 150_000)]
        );
        assert_eq!(effects.len(), 5, "{effects:?}");

        // A reading that runs behind shows a note standing that the book has seen spent: a
        // position this service closed is not brought back.
        let closed_here = note(Opening::Position(held(8, 1_000)), 8_000_000, 20, false, 1);
        let knows = |hash: &str| hex::encode(closed_here.hash) == hash;
        assert!(catch_up(&[], &[], &knows, std::slice::from_ref(&closed_here), 1).is_empty());
        // A note the chain does not show yet is left as the book has it.
        assert!(catch_up(&open, &left, &seen, &[], 1).is_empty());
    }

    #[test]
    fn the_book_is_the_unspent_notes_of_the_tree_and_nothing_else() {
        let notes = [
            // a position that was liquidated in part: its first note is spent, its second stands
            note(Opening::Position(held(1, 3_000)), 24_000_000, 1, true, 1),
            note(Opening::Position(held(1, 2_000)), 9_500_000, 2, false, 1),
            // a position a keeper ended, and what it left
            note(Opening::Position(held(2, 1_000)), 8_000_000, 3, true, 1),
            note(Opening::Settlement { commitment: [2u8; 32] }, 700_000, 4, false, 1),
            // one that was ended and claimed
            note(Opening::Settlement { commitment: [3u8; 32] }, 0, 5, true, 1),
            // and a note of another tree, which is no part of this instance
            note(Opening::Position(held(4, 1_000)), 8_000_000, 6, false, 2),
        ];
        let book = book_of(&notes, 1);
        assert_eq!(book.len(), 2);
        let Effect::Written { position } = &book[0] else {
            panic!("the open position comes first");
        };
        assert_eq!(position.commitment, hex::encode([1u8; 32]));
        assert_eq!((position.lots, position.margin), (2_000, 9_500_000));
        assert_eq!(position.blinding, hex::encode([2u8; 32]));
        assert_eq!(position.hash, hex::encode([102u8; 32]));
        assert_eq!(
            (
                position.market,
                position.days,
                position.sell,
                position.entry,
                position.funding_entry
            ),
            (7, 30, false, 100_010_000, -250_000)
        );
        assert_eq!(position.maker, hex::encode([6u8; 32]));
        let Effect::Ended { left } = &book[1] else {
            panic!("what a keeper left comes after");
        };
        assert_eq!(left.commitment, hex::encode([2u8; 32]));
        assert_eq!(
            (left.amount, left.blinding.as_str()),
            (700_000, hex::encode([4u8; 32]).as_str())
        );
        assert!(book_of(&[], 1).is_empty());
    }
}
