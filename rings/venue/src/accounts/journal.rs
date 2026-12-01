//! What the ring service on account notes must not forget, in one file it only ever adds lines
//! to: who was given test USDC and when, every transaction it was about to send, what became of
//! each, and from those the book of the ring's open positions.
//!
//! A transaction is written down, and synced to disk, before it is sent. So one the journal does
//! not hold was never sent, and one it holds with no answer may be on chain: the pool's tree says
//! which, because it has landed when the note it is named by is there. A member's request is
//! named by the account note it writes, and a keeper's transaction by the one note it writes. On
//! start the file is read back whole. A torn last line is dropped: whatever it was recording was
//! not yet relied on.
//!
//! A journal that is lost loses the answers and who was given test USDC. It does not lose the
//! book: every instruction that writes a position's note states it in the clear, so a service
//! that starts with no journal reads the open positions, and what keepers left, back from the
//! chain ([`super::recover`]) and writes them down as found.
//!
//! The book is what a keeper works from. Each transaction's record says what it does to the book
//! if it lands: a position's note written or written again, a position closed, a position ended
//! with what is left for its member, or that claimed. A position's note is the authority's, so
//! whoever holds its opening can liquidate it by the rules. The book holds no key and no secret
//! of a member's.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use whether_perps_ring_wallet::Answer;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "line", rename_all = "snake_case")]
enum Line {
    /// Test USDC was shielded for a member.
    Grant {
        address: String,
        index: u64,
        amount: u64,
        blinding: String,
        signature: String,
        at: u64,
    },
    /// A transaction is about to be sent. Its id is the hash of the note it is named by, and
    /// `effect` what it does to the book of positions if it lands.
    Intended {
        id: String,
        kind: String,
        deadline: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effect: Option<Effect>,
    },
    /// What became of a request: it landed, or it can no longer land.
    Answered {
        id: String,
        landed: bool,
        signature: Option<String>,
    },
    /// A note read back from the chain, by a service that started with no
    /// journal: a position that is open, or what a keeper left that is not claimed.
    Found { effect: Effect },
}

/// An open position as the book holds it: everything its note commits to, and the note's
/// opening. Its `commitment` is what names it, to the venue and to its member's wallet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Booked {
    pub commitment: String,
    /// The maker's key, in hex.
    pub maker: String,
    pub market: u16,
    pub days: u16,
    pub sell: bool,
    pub lots: u64,
    pub entry: i64,
    pub funding_entry: i64,
    /// The note's amount: the margin it holds.
    pub margin: u64,
    pub blinding: String,
    pub hash: String,
}

/// What a keeper's ending of a position left its member: a settlement note, which may hold
/// nothing, until the member claims it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    pub commitment: String,
    pub amount: u64,
    pub blinding: String,
    pub hash: String,
}

/// What a transaction does to the book of positions if it lands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "does", rename_all = "snake_case")]
pub enum Effect {
    /// A position's note is written: a new position, or one written again with another margin,
    /// or smaller after a keeper closed part of it.
    Written { position: Booked },
    /// A member closed the position.
    Closed { commitment: String },
    /// A keeper ended the position.
    Ended { left: Left },
    /// The member claimed what a keeper's ending left.
    Claimed { commitment: String },
}

/// A member's last grant from the faucet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub index: u64,
    pub amount: u64,
    pub blinding: String,
    pub signature: String,
    pub at: u64,
}

/// A transaction that was sent, or was about to be, and has no answer yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Intent {
    /// A member's `open`, `fund`, `trade`, `close`, `margin`, `claim` or `withdraw`, or a keeper's
    /// `liquidate` or `reduce`.
    pub kind: String,
    /// Unix seconds: after this the transaction cannot land.
    pub deadline: u64,
    pub effect: Option<Effect>,
}

pub struct Journal {
    path: PathBuf,
    file: File,
    grants: BTreeMap<String, Grant>,
    next_grant: u64,
    intents: BTreeMap<String, Intent>,
    answers: BTreeMap<String, Answer>,
    /// The open positions, by commitment.
    open: BTreeMap<String, Booked>,
    /// What keepers left and has not been claimed, by the position's commitment.
    ended: BTreeMap<String, Left>,
    /// The hash of every note the book has ever held. A note the book once held and holds no
    /// more was spent, whatever a reading of the chain that runs behind may show.
    seen: BTreeSet<String>,
    /// Whether the file held nothing when it was opened.
    new: bool,
}

impl Journal {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("{}", parent.display()))?;
        }
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(anyhow!("{}: {error}", path.display())),
        };
        // A last line with no line end was never finished: whatever it recorded was not yet relied
        // on. It is cut off, so the next line written starts clean.
        let whole = text.ends_with('\n') || text.is_empty();
        let kept = if whole {
            text.len()
        } else {
            text.rfind('\n').map_or(0, |at| at + 1)
        };
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("{}", path.display()))?;
        if !whole {
            file.set_len(kept as u64)
                .and_then(|()| file.sync_data())
                .with_context(|| format!("{}", path.display()))?;
        }
        let mut journal = Journal {
            path: path.to_path_buf(),
            file,
            grants: BTreeMap::new(),
            next_grant: 0,
            intents: BTreeMap::new(),
            answers: BTreeMap::new(),
            open: BTreeMap::new(),
            ended: BTreeMap::new(),
            seen: BTreeSet::new(),
            new: text[..kept].trim().is_empty(),
        };
        for (number, line) in text[..kept].lines().enumerate() {
            let line = serde_json::from_str::<Line>(line)
                .map_err(|error| anyhow!("{}: line {} does not parse: {error}", path.display(), number + 1))?;
            journal.apply(line);
        }
        Ok(journal)
    }

    fn apply(&mut self, line: Line) {
        match line {
            Line::Grant {
                address,
                index,
                amount,
                blinding,
                signature,
                at,
            } => {
                self.next_grant = self.next_grant.max(index + 1);
                self.grants.insert(
                    address,
                    Grant {
                        index,
                        amount,
                        blinding,
                        signature,
                        at,
                    },
                );
            }
            Line::Intended {
                id,
                kind,
                deadline,
                effect,
            } => {
                self.intents.insert(id, Intent { kind, deadline, effect });
            }
            Line::Answered { id, landed, signature } => {
                let effect = self.intents.remove(&id).and_then(|intent| intent.effect);
                if let (true, Some(effect)) = (landed, effect) {
                    self.book(effect);
                }
                self.answers.insert(id.clone(), Answer::Done { id, landed, signature });
            }
            Line::Found { effect } => self.book(effect),
        }
    }

    /// Whether the journal held nothing when it was opened: a new instance, or one whose
    /// journal was lost. Either way the book is then read back from the chain.
    pub fn is_new(&self) -> bool {
        self.new
    }

    /// Books a note read back from the chain.
    pub fn found(&mut self, effect: Effect) -> Result<()> {
        self.write(Line::Found { effect })
    }

    fn book(&mut self, effect: Effect) {
        match effect {
            Effect::Written { position } => {
                self.seen.insert(position.hash.clone());
                self.open.insert(position.commitment.clone(), position);
            }
            Effect::Closed { commitment } => {
                self.open.remove(&commitment);
            }
            Effect::Ended { left } => {
                self.seen.insert(left.hash.clone());
                self.open.remove(&left.commitment);
                self.ended.insert(left.commitment.clone(), left);
            }
            Effect::Claimed { commitment } => {
                self.ended.remove(&commitment);
            }
        }
    }

    fn write(&mut self, line: Line) -> Result<()> {
        let mut text = serde_json::to_string(&line)?;
        text.push('\n');
        self.file
            .write_all(text.as_bytes())
            .and_then(|()| self.file.sync_data())
            .with_context(|| format!("{}", self.path.display()))?;
        self.apply(line);
        Ok(())
    }

    pub fn grant_of(&self, address: &str) -> Option<&Grant> {
        self.grants.get(address)
    }

    /// The number the next grant's blinding is derived under. Never used twice.
    pub fn next_grant(&self) -> u64 {
        self.next_grant
    }

    pub fn granted(&mut self, address: &str, grant: Grant) -> Result<()> {
        self.write(Line::Grant {
            address: address.to_string(),
            index: grant.index,
            amount: grant.amount,
            blinding: grant.blinding,
            signature: grant.signature,
            at: grant.at,
        })
    }

    /// Records that the transaction `id` is about to be sent, and what it does to the book if
    /// it lands. Call it before the send.
    pub fn intended(&mut self, id: &str, kind: &str, deadline: u64, effect: Option<Effect>) -> Result<()> {
        self.write(Line::Intended {
            id: id.to_string(),
            kind: kind.to_string(),
            deadline,
            effect,
        })
    }

    /// The request `id`, if it was to be sent and has no answer yet.
    pub fn intent(&self, id: &str) -> Option<&Intent> {
        self.intents.get(id)
    }

    /// Every request that was to be sent and has no answer yet.
    pub fn open_intents(&self) -> Vec<(String, Intent)> {
        self.intents
            .iter()
            .map(|(id, intent)| (id.clone(), intent.clone()))
            .collect()
    }

    /// Records what became of the request `id`.
    pub fn answered(&mut self, id: &str, landed: bool, signature: Option<String>) -> Result<()> {
        self.write(Line::Answered {
            id: id.to_string(),
            landed,
            signature,
        })
    }

    /// The venue's answer to the request `id`, if it has given one. The last one stands.
    pub fn answer(&self, id: &str) -> Option<&Answer> {
        self.answers.get(id)
    }

    /// Every open position the book holds.
    pub fn positions(&self) -> Vec<Booked> {
        self.open.values().cloned().collect()
    }

    /// The open position with this commitment.
    pub fn position(&self, commitment: &str) -> Option<&Booked> {
        self.open.get(commitment)
    }

    /// What a keeper's ending of the position with this commitment left, until it is claimed.
    pub fn left(&self, commitment: &str) -> Option<&Left> {
        self.ended.get(commitment)
    }

    /// How many endings wait to be claimed.
    pub fn unclaimed(&self) -> usize {
        self.ended.len()
    }

    /// Every ending that waits to be claimed.
    pub fn left_behind(&self) -> Vec<Left> {
        self.ended.values().cloned().collect()
    }

    /// Whether the book has ever held the note with this hash, in hex.
    pub fn has_seen(&self, hash: &str) -> bool {
        self.seen.contains(hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("whether-accounts-journal-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder.join("journal.jsonl")
    }

    #[test]
    fn what_was_written_is_there_after_a_restart() {
        let path = fresh("restart");
        {
            let mut journal = Journal::open(&path).unwrap();
            assert_eq!(journal.next_grant(), 0);
            journal
                .granted(
                    "member-a",
                    Grant {
                        index: 0,
                        amount: 500_000_000,
                        blinding: "00ab".into(),
                        signature: "sig-0".into(),
                        at: 1_000,
                    },
                )
                .unwrap();
            journal.intended("aa", "open", 2_000, None).unwrap();
            journal.intended("bb", "trade", 2_100, None).unwrap();
            journal.intended("cc", "close", 2_200, None).unwrap();
            journal.answered("aa", true, Some("sig-1".into())).unwrap();
            journal.answered("bb", false, None).unwrap();
        }
        let journal = Journal::open(&path).unwrap();
        assert_eq!(journal.next_grant(), 1);
        assert_eq!(journal.grant_of("member-a").unwrap().amount, 500_000_000);
        assert!(journal.grant_of("member-b").is_none());
        assert_eq!(
            journal.answer("aa"),
            Some(&Answer::Done {
                id: "aa".into(),
                landed: true,
                signature: Some("sig-1".into())
            })
        );
        assert_eq!(
            journal.answer("bb"),
            Some(&Answer::Done {
                id: "bb".into(),
                landed: false,
                signature: None
            })
        );
        // an answer closes its intent, and a request with none is still open
        assert!(journal.intent("aa").is_none() && journal.intent("bb").is_none());
        assert_eq!(
            journal.open_intents(),
            vec![(
                "cc".to_string(),
                Intent {
                    kind: "close".into(),
                    deadline: 2_200,
                    effect: None
                }
            )]
        );
        assert!(journal.answer("cc").is_none() && journal.answer("dd").is_none());
    }

    #[test]
    fn a_journal_that_starts_empty_books_what_is_read_back_and_keeps_it() {
        let path = fresh("found");
        let open = Booked {
            commitment: "c1".into(),
            maker: "m".into(),
            market: 7,
            days: 30,
            sell: false,
            lots: 2_000,
            entry: 100_010_000,
            funding_entry: 0,
            margin: 9_500_000,
            blinding: "b1".into(),
            hash: "h1".into(),
        };
        let left = Left {
            commitment: "c2".into(),
            amount: 700_000,
            blinding: "b2".into(),
            hash: "h2".into(),
        };
        {
            let mut journal = Journal::open(&path).unwrap();
            assert!(journal.is_new(), "a journal with no file is new");
            journal.found(Effect::Written { position: open.clone() }).unwrap();
            journal.found(Effect::Ended { left: left.clone() }).unwrap();
            assert_eq!(journal.positions(), vec![open.clone()]);
            assert_eq!(journal.left("c2"), Some(&left));
        }
        // Started again it is no longer new, and it holds what was found.
        let mut journal = Journal::open(&path).unwrap();
        assert!(!journal.is_new());
        assert_eq!(journal.position("c1"), Some(&open));
        assert_eq!(journal.unclaimed(), 1);
        assert_eq!(journal.left_behind(), vec![left.clone()]);
        // What others are found to have done is booked the same way: the position closed
        // elsewhere, and the ending claimed. The book then holds neither, and still knows it
        // once held both notes, so a reading that runs behind does not bring them back.
        journal
            .found(Effect::Closed {
                commitment: "c1".into(),
            })
            .unwrap();
        journal
            .found(Effect::Claimed {
                commitment: "c2".into(),
            })
            .unwrap();
        assert!(journal.positions().is_empty() && journal.left_behind().is_empty());
        assert!(journal.has_seen("h1") && journal.has_seen("h2") && !journal.has_seen("h3"));
        let reopened = Journal::open(&path).unwrap();
        assert!(reopened.positions().is_empty() && reopened.unclaimed() == 0);
        assert!(reopened.has_seen("h1") && reopened.has_seen("h2") && !reopened.has_seen("h3"));
        drop(reopened);
        journal.found(Effect::Written { position: open.clone() }).unwrap();
        journal.found(Effect::Ended { left: left.clone() }).unwrap();
        journal.found(Effect::Written { position: open.clone() }).unwrap();
        assert_eq!(journal.unclaimed(), 1);
        // What is found is kept like anything else: a keeper's ending and a claim act on it.
        journal
            .intended(
                "k1",
                "liquidate",
                2_000,
                Some(Effect::Ended {
                    left: Left {
                        commitment: "c1".into(),
                        amount: 0,
                        blinding: "b3".into(),
                        hash: "h3".into(),
                    },
                }),
            )
            .unwrap();
        journal.answered("k1", true, None).unwrap();
        journal
            .intended(
                "m1",
                "claim",
                2_100,
                Some(Effect::Claimed {
                    commitment: "c2".into(),
                }),
            )
            .unwrap();
        journal.answered("m1", true, None).unwrap();
        assert!(journal.positions().is_empty());
        assert_eq!(journal.unclaimed(), 1);
        assert!(journal.left("c2").is_none() && journal.left("c1").is_some());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_later_answer_stands_over_an_earlier_one() {
        let path = fresh("later");
        let mut journal = Journal::open(&path).unwrap();
        journal.intended("aa", "trade", 2_000, None).unwrap();
        journal.answered("aa", false, None).unwrap();
        journal.intended("aa", "trade", 2_000, None).unwrap();
        assert!(journal.intent("aa").is_some());
        journal.answered("aa", true, Some("sig".into())).unwrap();
        let journal = Journal::open(&path).unwrap();
        assert!(matches!(journal.answer("aa"), Some(Answer::Done { landed: true, .. })));
        assert!(journal.open_intents().is_empty());
    }

    fn booked(commitment: &str, lots: u64, margin: u64, hash: &str) -> Booked {
        Booked {
            commitment: commitment.into(),
            maker: "06".repeat(32),
            market: 7,
            days: 30,
            sell: false,
            lots,
            entry: 100_260_000,
            funding_entry: 0,
            margin,
            blinding: "00ab".into(),
            hash: hash.into(),
        }
    }

    #[test]
    fn the_book_holds_what_landed_and_nothing_that_did_not() {
        let path = fresh("book");
        {
            let mut journal = Journal::open(&path).unwrap();
            // a trade that lands opens a position, and one that does not opens nothing
            let first = Effect::Written {
                position: booked("k1", 3_000, 24_000_000, "h1"),
            };
            journal.intended("t1", "trade", 2_000, Some(first)).unwrap();
            assert!(journal.positions().is_empty(), "nothing is booked before it lands");
            journal.answered("t1", true, None).unwrap();
            let second = Effect::Written {
                position: booked("k2", 1_000, 8_000_000, "h2"),
            };
            journal.intended("t2", "trade", 2_000, Some(second)).unwrap();
            journal.answered("t2", false, None).unwrap();
            assert_eq!(journal.positions(), vec![booked("k1", 3_000, 24_000_000, "h1")]);
            // a change of margin writes the note again, and a keeper leaves it smaller
            let more = Effect::Written {
                position: booked("k1", 3_000, 29_000_000, "h3"),
            };
            journal.intended("m1", "margin", 2_000, Some(more)).unwrap();
            journal.answered("m1", true, None).unwrap();
            let smaller = Effect::Written {
                position: booked("k1", 2_400, 22_000_000, "h4"),
            };
            journal.intended("h4", "liquidate", 2_000, Some(smaller)).unwrap();
            journal.answered("h4", true, None).unwrap();
            assert_eq!(journal.position("k1").unwrap().hash, "h4");
            // a third position, closed by its member
            let third = Effect::Written {
                position: booked("k3", 1_000, 8_000_000, "h5"),
            };
            journal.intended("t3", "trade", 2_000, Some(third)).unwrap();
            journal.answered("t3", true, None).unwrap();
            let closed = Effect::Closed {
                commitment: "k3".into(),
            };
            journal.intended("c3", "close", 2_000, Some(closed)).unwrap();
            journal.answered("c3", true, None).unwrap();
            // the first ended by a keeper, with something left
            let ended = Effect::Ended {
                left: Left {
                    commitment: "k1".into(),
                    amount: 3_250_000,
                    blinding: "00cd".into(),
                    hash: "h6".into(),
                },
            };
            journal.intended("h6", "liquidate", 2_000, Some(ended)).unwrap();
            assert!(journal.left("k1").is_none() && journal.position("k1").is_some());
            journal.answered("h6", true, None).unwrap();
        }
        // and all of it is there after a restart
        let mut journal = Journal::open(&path).unwrap();
        assert!(journal.positions().is_empty());
        assert_eq!(journal.left("k1").unwrap().amount, 3_250_000);
        assert_eq!(journal.unclaimed(), 1);
        let claimed = Effect::Claimed {
            commitment: "k1".into(),
        };
        journal.intended("c1", "claim", 2_000, Some(claimed)).unwrap();
        journal.answered("c1", true, None).unwrap();
        assert!(journal.left("k1").is_none() && journal.unclaimed() == 0);
    }

    #[test]
    fn a_record_written_before_the_book_was_kept_still_reads() {
        let path = fresh("older");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            b"{\"line\":\"intended\",\"id\":\"aa\",\"kind\":\"open\",\"deadline\":2000}\n",
        )
        .unwrap();
        let journal = Journal::open(&path).unwrap();
        assert_eq!(journal.intent("aa").unwrap().effect, None);
    }

    #[test]
    fn a_torn_last_line_is_dropped_and_a_damaged_one_is_refused() {
        let path = fresh("torn");
        {
            let mut journal = Journal::open(&path).unwrap();
            journal.intended("aa", "open", 2_000, None).unwrap();
        }
        // a crash in the middle of a line
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"{\"line\":\"answered\",\"id\":\"aa\",\"lan").unwrap();
        drop(file);
        {
            let mut journal = Journal::open(&path).unwrap();
            assert!(journal.intent("aa").is_some(), "the torn answer was not relied on");
            journal.answered("aa", true, None).unwrap();
        }
        let journal = Journal::open(&path).unwrap();
        assert!(matches!(journal.answer("aa"), Some(Answer::Done { landed: true, .. })));

        // a whole line that is not one of the journal's is not skipped over
        let path = fresh("damaged");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{\"line\":\"something else\"}\n").unwrap();
        assert!(Journal::open(&path).is_err());
    }
}
