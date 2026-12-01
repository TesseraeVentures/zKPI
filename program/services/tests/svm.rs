//! The three services against the program's SBF build on an SVM in this process: the whole
//! scenario, and then what each service does when things go wrong. Build the program first
//! (`./build-sbf.sh`). Nothing here touches a cluster.

mod common;

use common::*;
use maker_run::link::Outgoing;
use maker_state::Key;
use serde_json::json;
use solana_address::Address;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_services::chain::{Account, Chain, Landed};
use whether_perps_services::client::Snapshot;
use whether_perps_services::link::Journal;
use whether_perps_services::numbers::USDC;
use whether_perps_services::{keeper, publisher, Res};
use whether_program_core::{Side, LOT_ONE};

fn set(name: &str, pool: i64) -> (Stage, Svm) {
    let mut stage = Stage::new(name);
    let mut svm = Svm::new(&stage.program.id, &stage.authority.pubkey());
    stage.set(&mut svm, pool, 0).unwrap();
    (stage, svm)
}

#[test]
fn two_price_files_a_trade_funding_a_liquidation_and_a_close() {
    let (stage, mut svm) = set("scenario", 50_000 * USDC);
    scenario(&stage, &mut svm);
    clear(&stage.folder);
}

#[test]
fn the_same_when_every_transaction_shares_a_slot_and_the_chain_lists_them_in_no_order() {
    let (stage, mut svm) = set("crowded", 50_000 * USDC);
    svm.crowded = true;
    scenario(&stage, &mut svm);
    clear(&stage.folder);
}

/// A chain that refuses any transaction naming one account, and passes the rest on.
struct Refusing<'a> {
    chain: &'a mut dyn Chain,
    account: Address,
    refused: usize,
}

impl Chain for Refusing<'_> {
    fn slot(&mut self) -> Res<u64> {
        self.chain.slot()
    }
    fn account(&mut self, address: &Address) -> Res<Option<Account>> {
        self.chain.account(address)
    }
    fn program_accounts(
        &mut self,
        program: &Address,
        head: &[u8],
        len: usize,
    ) -> Res<Vec<(Address, Vec<u8>)>> {
        self.chain.program_accounts(program, head, len)
    }
    fn owned(&mut self, program: &Address) -> Res<Vec<(Address, Vec<u8>)>> {
        self.chain.owned(program)
    }
    fn newest(&mut self, address: &Address) -> Res<Option<String>> {
        self.chain.newest(address)
    }
    fn token_accounts(&mut self, owner: &Address, mint: &Address) -> Res<Vec<Address>> {
        self.chain.token_accounts(owner, mint)
    }
    fn send(
        &mut self,
        instructions: &[Instruction],
        payer: &Keypair,
        signers: &[&Keypair],
    ) -> Res<Landed> {
        let named = instructions
            .iter()
            .any(|ix| ix.accounts.iter().any(|meta| meta.pubkey == self.account));
        if named {
            self.refused += 1;
            return Ok(Landed {
                signature: format!("refused{}", self.refused),
                slot: 0,
                error: Some("refused by the test".into()),
                logs: Vec::new(),
            });
        }
        self.chain.send(instructions, payer, signers)
    }
    fn blockhash(&mut self) -> Res<solana_hash::Hash> {
        self.chain.blockhash()
    }
    fn post(&mut self, transaction: &solana_transaction::Transaction) -> Res<String> {
        self.chain.post(transaction)
    }
    fn submit(&mut self, transaction: &solana_transaction::Transaction) -> Res<Landed> {
        self.chain.submit(transaction)
    }
    fn mentions(&mut self, address: &Address, from: u64) -> Res<Vec<(String, u64)>> {
        self.chain.mentions(address, from)
    }
    fn transaction(&mut self, signature: &str) -> Res<Option<Landed>> {
        self.chain.transaction(signature)
    }
}

/// What happens on the chain between two things the publisher does.
type Then<'a> = Box<dyn FnOnce(&mut dyn Chain) + 'a>;

/// A chain that passes everything on, counts what the publisher asks, and lets something else
/// happen on the chain right after one of its readings of the program's accounts.
struct Meanwhile<'a> {
    chain: &'a mut dyn Chain,
    /// Readings of the program's accounts so far.
    readings: usize,
    /// Transactions sent so far.
    sent: usize,
    /// After this many readings, `then` is run once on the chain itself.
    after: usize,
    then: Option<Then<'a>>,
}

impl Chain for Meanwhile<'_> {
    fn slot(&mut self) -> Res<u64> {
        self.chain.slot()
    }
    fn account(&mut self, address: &Address) -> Res<Option<Account>> {
        self.chain.account(address)
    }
    fn program_accounts(
        &mut self,
        program: &Address,
        head: &[u8],
        len: usize,
    ) -> Res<Vec<(Address, Vec<u8>)>> {
        self.chain.program_accounts(program, head, len)
    }
    fn owned(&mut self, program: &Address) -> Res<Vec<(Address, Vec<u8>)>> {
        let read = self.chain.owned(program);
        self.readings += 1;
        if self.readings == self.after {
            if let Some(then) = self.then.take() {
                then(self.chain);
            }
        }
        read
    }
    fn newest(&mut self, address: &Address) -> Res<Option<String>> {
        self.chain.newest(address)
    }
    fn token_accounts(&mut self, owner: &Address, mint: &Address) -> Res<Vec<Address>> {
        self.chain.token_accounts(owner, mint)
    }
    fn send(
        &mut self,
        instructions: &[Instruction],
        payer: &Keypair,
        signers: &[&Keypair],
    ) -> Res<Landed> {
        self.sent += 1;
        self.chain.send(instructions, payer, signers)
    }
    fn blockhash(&mut self) -> Res<solana_hash::Hash> {
        self.chain.blockhash()
    }
    fn post(&mut self, transaction: &solana_transaction::Transaction) -> Res<String> {
        self.chain.post(transaction)
    }
    fn submit(&mut self, transaction: &solana_transaction::Transaction) -> Res<Landed> {
        self.chain.submit(transaction)
    }
    fn mentions(&mut self, address: &Address, from: u64) -> Res<Vec<(String, u64)>> {
        self.chain.mentions(address, from)
    }
    fn transaction(&mut self, signature: &str) -> Res<Option<Landed>> {
        self.chain.transaction(signature)
    }
}

/// The first pass of an instance. With `after`, the house opens every market right after the
/// publisher's `after`th reading of the chain. Returns the pass's report, how many times it
/// read the chain and how many transactions it sent.
fn first_pass(name: &str, after: Option<usize>) -> (publisher::Report, usize, usize) {
    let (stage, mut svm) = set(name, 50_000 * USDC);
    let first = prices("2026-11-21", 20.0);
    let paths = stage.paths();
    let link = stage.link();
    let house = stage.house.pubkey();
    // the maker has decided its first update before anything is listed, as on a first start
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 1,
            entries: update(&first),
        },
    );
    let (report, readings, sent) = {
        let mut meanwhile = Meanwhile {
            chain: &mut svm,
            readings: 0,
            sent: 0,
            after: after.unwrap_or(usize::MAX),
            then: Some(Box::new(|chain: &mut dyn Chain| {
                // every market is listed by now, so the link opens each one for the house
                assert_eq!(link.step(chain, T0, true).unwrap().0, 1);
            })),
        };
        let report = publish(&stage, &mut meanwhile, &first);
        (report, meanwhile.readings, meanwhile.sent)
    };
    // each market's terms and mark are on the chain, and name the house where it has opened
    let snapshot = Snapshot::markets(&mut svm, &stage.program).unwrap();
    assert_eq!(snapshot.terms.len(), 30);
    let makers = u32::from(after.is_some());
    assert!(snapshot
        .terms
        .iter()
        .all(|terms| terms.makers == makers && terms.mark.is_some()));
    if after.is_some() {
        let week = registry(&paths).id(&Key::new("dallas_tavg", "1W")).unwrap();
        assert!(market(&mut svm, &stage.program, &house, week).state.fair > 0);
    }
    clear(&stage.folder);
    (report, readings, sent)
}

#[test]
fn a_maker_that_opens_its_markets_while_they_are_listed_is_named_in_their_terms() {
    // with no maker in any market, a first pass lists and publishes
    let (alone, readings, sent_alone) = first_pass("opens-never", None);
    assert_eq!(
        (alone.listed, alone.published, alone.failed.len()),
        (30, 30, 0)
    );
    assert_eq!(readings, 2, "the plan, and the makers after the listing");

    // The house opens every market right after the publisher's second reading, which is the
    // one it names the makers from: the worst moment. Every transaction of terms is refused
    // for its makers. The publisher reads once more and sends them again, and does not try
    // each market alone.
    let (late, readings, sent) = first_pass("opens-late", Some(2));
    assert_eq!(
        (late.listed, late.published, late.failed.len()),
        (30, 30, 0),
        "{:?}",
        late.failed
    );
    assert_eq!(readings, 3, "one more reading, for the makers that changed");
    let again = sent - sent_alone;
    assert!(
        (2..30).contains(&again),
        "the terms are sent once more in their transactions, not one market at a time: {again}"
    );
}

#[test]
fn a_refusal_for_a_markets_makers_is_told_from_any_other() {
    use whether_perps_services::publisher::makers_changed;
    assert!(makers_changed("InstructionError(0, Custom(513))"));
    assert!(makers_changed(r#"{"InstructionError":[2,{"Custom":513}]}"#));
    assert!(makers_changed(
        r#"{"InstructionError": [0, {"Custom": 513}]}"#
    ));
    assert!(!makers_changed("InstructionError(0, Custom(5130))"));
    assert!(!makers_changed(
        r#"{"InstructionError":[0,{"Custom":5135}]}"#
    ));
    assert!(!makers_changed("InstructionError(0, Custom(512))"));
    assert!(!makers_changed("refused by the test"));
}

#[test]
fn one_market_that_cannot_be_published_does_not_hold_up_the_others() {
    let (stage, mut svm) = set("isolated", 0);
    let first = prices("2026-11-21", 20.0);
    assert_eq!(publish(&stage, &mut svm, &first).published, 30);
    let registry = registry(&stage.paths());
    let week = registry.id(&Key::new("phoenix_tavg", "1W")).unwrap();

    // the next day's file, on a chain that refuses anything naming one market
    let second = prices("2026-11-22", 19.0);
    let mut refusing = Refusing {
        chain: &mut svm,
        account: stage.program.terms(week),
        refused: 0,
    };
    let report = publish(&stage, &mut refusing, &second);
    assert_eq!(report.published, 29);
    assert_eq!(report.failed.len(), 1);
    let (market, tenor, reason) = &report.failed[0];
    assert_eq!((market.as_str(), tenor.as_str()), ("phoenix_tavg", "1W"));
    assert!(reason.contains("refused by the test"), "{reason}");
    // its batch was refused whole, then sent one at a time: only it was refused twice
    assert_eq!(refusing.refused, 2);
    // the others are on the new day and it is on the old one
    let dallas = registry.id(&Key::new("dallas_tavg", "1W")).unwrap();
    assert_eq!(terms(&mut svm, &stage.program, dallas).funding_day, 20_779);
    assert_eq!(terms(&mut svm, &stage.program, week).funding_day, 20_778);
    // the next pass, on a chain that answers, publishes the one that is left and no other
    let rest = publish(&stage, &mut svm, &second);
    assert_eq!(
        (rest.published, rest.unchanged, rest.transactions),
        (1, 29, 1)
    );
    assert_eq!(terms(&mut svm, &stage.program, week).funding_day, 20_779);

    // a key that is not the platform's publishes nothing
    let stranger = Keypair::new();
    svm.airdrop(&stranger.pubkey(), SOL).unwrap();
    let prices = whether_perps_services::numbers::Prices::parse(&second).unwrap();
    let mut listed = registry;
    let refused = whether_perps_services::publisher::pass(
        &mut svm,
        &stage.program,
        &stranger,
        &prices,
        &numbers(),
        &mut listed,
    );
    assert_eq!(
        refused.unwrap_err(),
        "this key is not the program's platform key"
    );
    clear(&stage.folder);
}

#[test]
fn the_funds_target_follows_open_interest_and_its_share_is_the_platforms() {
    use whether_perps_services::numbers::Numbers;
    use whether_perps_services::publisher::{fund_pass, FundSet};
    let (stage, mut svm) = set("fund", 50_000 * USDC);
    let p = stage.program;
    let (house, trader) = (stage.house.pubkey(), stage.trader.pubkey());
    // the platform's numbers name the fund: a tenth of the fee below a target of all the
    // maintenance margin that is open, and nothing from the target up
    let mut given = numbers_json();
    given["fund"] = json!({"share": 0.1, "share_above": 0, "target": 1});
    let numbers = Numbers::from_json(&given).unwrap();
    let config = |svm: &mut Svm| Snapshot::config_of(svm, &p).unwrap().unwrap();
    let start = config(&mut svm);
    assert_eq!(
        (start.fund_target, start.fund_share, start.fund_share_above),
        (FUND_TARGET, FUND_SHARE, 0),
        "as it was initialized"
    );

    // the first pass publishes, and ends by setting the fund. Nothing is open: no target.
    let first = prices("2026-11-21", 20.0);
    let report = publish_with(&stage, &mut svm, &first, &given);
    assert_eq!((report.listed, report.published), (30, 30));
    let nothing_open = FundSet {
        target: 0,
        share: 100,
        share_above: 0,
        open_maintenance: 0,
    };
    assert_eq!(report.fund, Some(nothing_open));
    assert!(
        report.line().contains("the fund's target set to 0.000000"),
        "{}",
        report.line()
    );
    let set = config(&mut svm);
    assert_eq!(
        (set.fund_target, set.fund_share, set.fund_share_above),
        (0, 100, 0)
    );
    // a second pass has nothing to send, of the fund either
    let again = publish_with(&stage, &mut svm, &first, &given);
    assert_eq!((again.fund, again.transactions), (None, 0));
    // numbers that do not name the fund leave it as it is
    let silent = publish(&stage, &mut svm, &first);
    assert_eq!((silent.fund, silent.transactions), (None, 0));
    assert_eq!(config(&mut svm), set);

    // the house quotes, and a trader buys two lots of Dallas at a week
    leave(
        &stage.paths(),
        &Outgoing::Update {
            sequence: 1,
            entries: update(&first),
        },
    );
    assert_eq!(stage.link().step(&mut svm, T0, true).unwrap().0, 1);
    let week = registry(&stage.paths())
        .id(&Key::new("dallas_tavg", "1W"))
        .unwrap();
    let buy = |svm: &mut Svm, lots: i64| -> (i64, i64) {
        let before = (balance(svm, &p.insurance()), balance(svm, &p.treasury()));
        let trade = p.trade(
            &trader,
            &stage.tokens_of(&stage.trader),
            &house,
            week,
            &TOKEN_PROGRAM_ID,
            Side::Buy,
            lots,
            None,
            None,
        );
        svm.send(&[trade], &stage.trader, &[])
            .unwrap()
            .ok()
            .unwrap();
        (
            balance(svm, &p.insurance()) - before.0,
            balance(svm, &p.treasury()) - before.1,
        )
    };
    // the fee is a fifth of a unit a lot. With no target yet the fund takes none of it.
    assert_eq!(buy(&mut svm, 2 * LOT_ONE), (0, 2 * USDC / 5));
    // two lots are open, each holding 60 at maintenance: the target is 120
    let opened = fund_pass(&mut svm, &p, &stage.platform, &numbers).unwrap();
    assert_eq!(
        opened,
        Some(FundSet {
            target: 120 * USDC,
            share: 100,
            share_above: 0,
            open_maintenance: 120 * USDC,
        })
    );
    assert_eq!(config(&mut svm).fund_target, 120 * USDC);
    // now the fund is below its target, and takes its tenth of the next fee
    assert_eq!(buy(&mut svm, LOT_ONE), (USDC / 50, 9 * USDC / 50));
    // three lots: 180. A target that far from the chain's is set again.
    let grown = fund_pass(&mut svm, &p, &stage.platform, &numbers)
        .unwrap()
        .unwrap();
    assert_eq!(
        (grown.target, grown.open_maintenance),
        (180 * USDC, 180 * USDC)
    );
    // a hundredth of a lot more moves the target by a third of a hundredth of itself: left
    assert_eq!(
        buy(&mut svm, LOT_ONE / 100),
        (USDC / 5_000, 9 * USDC / 5_000)
    );
    assert_eq!(fund_pass(&mut svm, &p, &stage.platform, &numbers), Ok(None));
    assert_eq!(config(&mut svm).fund_target, 180 * USDC);
    // a share the platform changes is set, whatever the target
    let mut richer = given.clone();
    richer["fund"]["share_above"] = json!(0.02);
    let changed = fund_pass(
        &mut svm,
        &p,
        &stage.platform,
        &Numbers::from_json(&richer).unwrap(),
    )
    .unwrap()
    .unwrap();
    assert_eq!((changed.share, changed.share_above), (100, 20));
    assert_eq!(changed.target, 180 * USDC + 3 * USDC / 5, "3.01 lots at 60");
    // a key that is not the platform's sets nothing
    let stranger = Keypair::new();
    svm.airdrop(&stranger.pubkey(), SOL).unwrap();
    let before = config(&mut svm);
    assert!(fund_pass(&mut svm, &p, &stranger, &numbers).is_err());
    assert_eq!(config(&mut svm), before);
    // setting the fund moved no money: it holds its tenth of the two fees paid while it was
    // below its target, a lot's and a hundredth of a lot's
    assert_eq!(balance(&mut svm, &p.insurance()), USDC / 50 + USDC / 5_000);
    clear(&stage.folder);
}

#[test]
fn an_update_that_stops_part_way_is_answered_as_failed_and_sent_again() {
    let (stage, mut svm) = set("partway", 50_000 * USDC);
    let first = prices("2026-11-21", 20.0);
    publish(&stage, &mut svm, &first);
    let paths = stage.paths();
    let link = stage.link();
    let house = stage.house.pubkey();

    // an update for a market the platform has not listed is refused before anything is sent
    let mut unknown = update(&first);
    let any = unknown.values().next().copied().unwrap();
    unknown.insert(Key::new("nowhere_tavg", "1W"), any);
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 1,
            entries: unknown,
        },
    );
    assert_eq!(link.step(&mut svm, T0, true).unwrap().0, 1);
    let events = link_log(&paths);
    let failed = of_kind(&events, "chain.update_failed");
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].body["sequence"], 1);
    assert_eq!(failed[0].body["market"].as_str(), Some("nowhere_tavg"));
    assert_eq!(
        maker(&mut svm, &stage.program, &house).sequence,
        0,
        "nothing was sent"
    );

    // an update the chain refuses at its second transaction: the first has landed
    let registry = registry(&paths);
    let entries = update(&first);
    // the entries go in the order of their names: the tenth is in the first transaction, and
    // the market refused is far enough on to be in a later one
    let late = entries.keys().nth(25).unwrap().clone();
    let mut refusing = Refusing {
        chain: &mut svm,
        account: stage.program.market(&house, registry.id(&late).unwrap()),
        refused: 0,
    };
    // every market is opened first, on the chain that answers
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 2,
            entries: entries.clone(),
        },
    );
    assert_eq!(link.step(refusing.chain, T0 + 1, true).unwrap().0, 1);
    let whole = maker(refusing.chain, &stage.program, &house).sequence;
    assert!(
        whole >= 2,
        "an update of thirty entries is more than one transaction"
    );
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 3,
            entries,
        },
    );
    assert_eq!(link.step(&mut refusing, T0 + 2, true).unwrap().0, 1);
    assert!(refusing.refused > 0);
    let events = link_log(&paths);
    let failed = of_kind(&events, "chain.update_failed");
    assert_eq!(failed.len(), 2);
    assert_eq!(failed[1].body["sequence"], 3);
    assert!(failed[1].body["reason"]
        .as_str()
        .unwrap()
        .contains("refused by the test"));
    // what landed of it is in the journal under the maker's sequence, so its fills are named
    let after = maker(&mut svm, &stage.program, &house).sequence;
    assert!(after > whole && after < 2 * whole, "part of it landed");
    assert_eq!(journal(&paths).updates.last(), Some(&(whole + 1, after, 3)));
    assert_eq!(journal(&paths).maker_sequence(after), 3);
    // the maker publishes again, and it lands whole
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 4,
            entries: update(&first),
        },
    );
    assert_eq!(link.step(&mut svm, T0 + 3, true).unwrap().0, 1);
    let events = link_log(&paths);
    let landed = of_kind(&events, "chain.update_landed");
    assert_eq!(landed.last().unwrap().body["sequence"], 4);
    clear(&stage.folder);
}

#[test]
fn a_link_that_stopped_between_its_two_writes_reports_each_fill_once() {
    let (stage, mut svm) = set("once", 50_000 * USDC);
    let first = prices("2026-11-21", 20.0);
    publish(&stage, &mut svm, &first);
    let paths = stage.paths();
    let link = stage.link();
    let (house, trader) = (stage.house.pubkey(), stage.trader.pubkey());
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 1,
            entries: update(&first),
        },
    );
    link.step(&mut svm, T0, true).unwrap();
    let week = registry(&paths).id(&Key::new("dallas_tavg", "1W")).unwrap();
    let buy = stage.program.trade(
        &trader,
        &stage.tokens_of(&stage.trader),
        &house,
        week,
        &TOKEN_PROGRAM_ID,
        Side::Buy,
        LOT_ONE,
        None,
        None,
    );
    svm.send(std::slice::from_ref(&buy), &stage.trader, &[])
        .unwrap()
        .ok()
        .unwrap();

    // a link that noted the transaction and stopped before it wrote the fill
    let before = journal(&paths);
    let signature = svm
        .mentions(&stage.program.maker(&house), 0)
        .unwrap()
        .last()
        .expect("the trade")
        .0
        .clone();
    assert!(
        before.done.iter().all(|(done, _)| *done != signature),
        "not dealt with yet"
    );
    let events = link_log(&paths);
    let file = format!("{}.jsonl", &maker_run::runner::iso(T0)[..10]);
    let stopped = Journal {
        doing: Some((signature.clone(), file.clone(), events.len() as u64)),
        ..before.clone()
    };
    stopped.save(&paths.journal).unwrap();
    assert_eq!(link.fills(&mut svm, T0 + 1).unwrap(), 1, "it writes it now");
    assert!(journal(&paths)
        .done
        .iter()
        .any(|(done, _)| *done == signature));

    // a link that wrote the fill and stopped before it noted that it had
    let stopped = Journal {
        doing: Some((signature.clone(), file, events.len() as u64)),
        ..before
    };
    stopped.save(&paths.journal).unwrap();
    assert_eq!(
        link.fills(&mut svm, T0 + 2).unwrap(),
        0,
        "it does not write it again"
    );
    assert_eq!(of_kind(&link_log(&paths), "chain.fill").len(), 1);
    assert_eq!(journal(&paths).doing, None);

    // a pause reaches every tenor of the market, and a resume lifts it
    leave(
        &paths,
        &Outgoing::Pause {
            market: "dallas_tavg".into(),
            paused: true,
        },
    );
    assert_eq!(link.step(&mut svm, T0 + 3, true).unwrap().0, 1);
    let registry = registry(&paths);
    for id in registry.ids_of("dallas_tavg") {
        assert!(market(&mut svm, &stage.program, &house, id).state.paused);
    }
    let phoenix = registry.id(&Key::new("phoenix_tavg", "1W")).unwrap();
    assert!(
        !market(&mut svm, &stage.program, &house, phoenix)
            .state
            .paused
    );
    // a paused market fills only what reduces the house: the long may sell, no one may buy
    assert!(svm
        .send(&[buy], &stage.trader, &[])
        .unwrap()
        .error
        .is_some());
    leave(
        &paths,
        &Outgoing::Pause {
            market: "dallas_tavg".into(),
            paused: false,
        },
    );
    link.step(&mut svm, T0 + 4, true).unwrap();
    assert!(!market(&mut svm, &stage.program, &house, week).state.paused);
    clear(&stage.folder);
}

#[test]
fn what_the_maker_asked_again_is_carried_out_once() {
    let (stage, mut svm) = set("asked-again", 50_000 * USDC);
    let first = prices("2026-11-21", 20.0);
    publish(&stage, &mut svm, &first);
    let paths = stage.paths();
    let link = stage.link();
    let house = stage.house.pubkey();
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 1,
            entries: update(&first),
        },
    );
    let mut counting = Counting::new(&mut svm);
    assert_eq!(link.step(&mut counting, T0, true).unwrap().0, 1);
    let sends = |asked: &[&str]| asked.iter().filter(|name| **name == "send").count();
    let asked = counting.take();
    // the house's markets are open now: an update from here on is its publishing alone
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 2,
            entries: update(&first),
        },
    );
    assert_eq!(link.step(&mut counting, T0 + 1, true).unwrap().0, 1);
    let one_update = sends(&counting.take());
    assert!(one_update >= 1 && one_update < sends(&asked));

    // The link was down while the maker timed out: five times it paused two markets, asked
    // for update 3 again with a newer price and resumed them, and then it paused one.
    let newer = prices("2026-11-21", 21.5);
    let pause = |market: &str, paused: bool| {
        leave(
            &paths,
            &Outgoing::Pause {
                market: market.into(),
                paused,
            },
        );
    };
    for _ in 0..5 {
        pause("dallas_tavg", true);
        pause("phoenix_tavg", true);
        leave(
            &paths,
            &Outgoing::Update {
                sequence: 3,
                entries: update(&newer),
            },
        );
        pause("dallas_tavg", false);
        pause("phoenix_tavg", false);
    }
    pause("dallas_tavg", true);
    assert_eq!(link.step(&mut counting, T0 + 2, true).unwrap().0, 26);
    let asked = counting.take();
    // one update and one pause, where every asking in turn was five updates and twenty-one
    // pauses; phoenix was resumed last and never paused on the chain, so nothing is sent for it
    assert_eq!(sends(&asked), one_update + 1, "{asked:?}");
    // the house's markets are read once for the pauses of the pass
    assert_eq!(
        asked
            .iter()
            .filter(|name| **name == "program_accounts")
            .count(),
        2,
        "{asked:?}"
    );
    let landed = of_kind(&link_log(&paths), "chain.update_landed")
        .iter()
        .map(|event| event.body["sequence"].as_u64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(landed, [1, 2, 3], "each sequence is answered once");
    let registry = registry(&paths);
    for id in registry.ids_of("dallas_tavg") {
        assert!(market(&mut svm, &stage.program, &house, id).state.paused);
    }
    for id in registry.ids_of("phoenix_tavg") {
        assert!(!market(&mut svm, &stage.program, &house, id).state.paused);
    }
    let week = registry.id(&Key::new("dallas_tavg", "1W")).unwrap();
    assert_eq!(
        market(&mut svm, &stage.program, &house, week).state.fair,
        update(&newer)[&Key::new("dallas_tavg", "1W")].fair.0,
        "the price the maker asked for last"
    );

    // a pause of a market that is paused already sends nothing
    pause("dallas_tavg", true);
    let mut counting = Counting::new(&mut svm);
    assert_eq!(link.step(&mut counting, T0 + 3, true).unwrap().0, 1);
    assert_eq!(sends(&counting.take()), 0);
    clear(&stage.folder);
}

#[test]
fn a_keeper_closes_winners_against_a_pool_below_its_floor() {
    // a pool that holds what one lot at a week needs, and little more
    let (stage, mut svm) = set("short", 130 * USDC);
    let first = prices("2026-11-21", 20.0);
    publish(&stage, &mut svm, &first);
    let paths = stage.paths();
    let link = stage.link();
    let (house, trader) = (stage.house.pubkey(), stage.trader.pubkey());
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 1,
            entries: update(&first),
        },
    );
    link.step(&mut svm, T0, true).unwrap();
    let week = registry(&paths).id(&Key::new("dallas_tavg", "1W")).unwrap();
    let p = stage.program;
    let buy = p.trade(
        &trader,
        &stage.tokens_of(&stage.trader),
        &house,
        week,
        &TOKEN_PROGRAM_ID,
        Side::Buy,
        LOT_ONE,
        None,
        None,
    );
    svm.send(std::slice::from_ref(&buy), &stage.trader, &[])
        .unwrap()
        .ok()
        .unwrap();
    // a second lot is more than the pool covers: the program refuses it
    assert!(svm
        .send(&[buy], &stage.trader, &[])
        .unwrap()
        .error
        .is_some());
    let keeper_tokens = stage.tokens_of(&stage.keeper);
    assert!(keep(&mut svm, &p, &stage.keeper, &keeper_tokens).idle());

    // the price rises ten daily moves: the long is owed a hundred, and the pool holds 130
    // against a floor of the sixty its own lot needs and the hundred it owes
    let second = prices("2026-11-22", 25.0);
    publish(&stage, &mut svm, &second);
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 2,
            entries: update(&second),
        },
    );
    link.step(&mut svm, T0 + 1, true).unwrap();
    let wallet = balance(&mut svm, &stage.tokens_of(&stage.trader));
    let held = position(&mut svm, &p, &trader, &house, week).unwrap();
    let did = keep(&mut svm, &p, &stage.keeper, &keeper_tokens);
    assert!(did.failed.is_empty(), "{:?}", did.failed);
    assert_eq!((did.marks, did.liquidations, did.reductions), (10, 0, 1));
    // closed whole at the mark and paid in full: its margin, and what it had made
    assert_eq!(position(&mut svm, &p, &trader, &house, week), None);
    let funded = terms(&mut svm, &p, week);
    let gain = whether_program_core::collateral::pnl(
        held.lots,
        held.entry,
        held.funding_entry,
        25_000_000,
        funded.funding_index,
        funded.point_value,
    )
    .unwrap();
    assert!(gain > 90 * USDC);
    assert_eq!(
        balance(&mut svm, &stage.tokens_of(&stage.trader)),
        wallet + held.margin + gain
    );
    assert_eq!(market(&mut svm, &p, &house, week).state.inventory, 0);
    // the link reports it as the sale it was, at the mark
    assert_eq!(link.step(&mut svm, T0 + 2, true).unwrap().1, 1);
    let events = link_log(&paths);
    let fills = of_kind(&events, "chain.fill");
    assert_eq!(fills[1].body["side"].as_str(), Some("sell"));
    assert_eq!(fills[1].body["price"].as_str(), Some("25.000000"));
    // nothing more to do
    assert!(keep(&mut svm, &p, &stage.keeper, &keeper_tokens).idle());
    clear(&stage.folder);
}

#[test]
fn a_keeper_on_a_chain_where_nothing_has_happened_asks_one_thing() {
    let (stage, mut svm) = set("quiet", 50_000 * USDC);
    let first = prices("2026-11-21", 20.0);
    publish(&stage, &mut svm, &first);
    let paths = stage.paths();
    let link = stage.link();
    let (house, trader) = (stage.house.pubkey(), stage.trader.pubkey());
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 1,
            entries: update(&first),
        },
    );
    link.step(&mut svm, T0, true).unwrap();
    let week = registry(&paths).id(&Key::new("dallas_tavg", "1W")).unwrap();
    let p = stage.program;
    let tokens = stage.tokens_of(&stage.keeper);
    let mut watch = keeper::Watch::default();
    let mut pass = |chain: &mut dyn Chain, now_ms: u64| {
        keeper::pass(chain, &p, &stage.keeper, &tokens, &mut watch, now_ms).unwrap()
    };

    // the first pass reads the chain, and finds every mark where the rule puts it
    let reads = svm.reads;
    let did = pass(&mut svm, 0);
    assert!(did.read && did.idle(), "{did:?}");
    assert_eq!(svm.reads, reads + 1);
    // while no transaction names the program, a pass reads nothing
    for now_ms in [10_000, 20_000, 30_000] {
        let did = pass(&mut svm, now_ms);
        assert!(!did.read && did.idle(), "{did:?}");
    }
    assert_eq!(svm.reads, reads + 1);

    // a trade names it: the next pass reads the chain again, once
    let buy = p.trade(
        &trader,
        &stage.tokens_of(&stage.trader),
        &house,
        week,
        &TOKEN_PROGRAM_ID,
        Side::Buy,
        2 * LOT_ONE,
        None,
        None,
    );
    svm.send(&[buy], &stage.trader, &[]).unwrap().ok().unwrap();
    let did = pass(&mut svm, 40_000);
    assert!(did.read && did.idle(), "{did:?}");
    assert!(!pass(&mut svm, 50_000).read);
    assert_eq!(svm.reads, reads + 2);

    // The price falls eight daily moves and the house says so: ten marks are behind and the
    // position is below maintenance. The chain refuses the liquidation.
    let second = prices("2026-11-22", 16.0);
    publish(&stage, &mut svm, &second);
    std::fs::write(&paths.prices, &second).unwrap();
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 2,
            entries: update(&second),
        },
    );
    link.step(&mut svm, T0 + 1, true).unwrap();
    let held = p.position(&trader, &house, week);
    let mut refusing = Refusing {
        chain: &mut svm,
        account: held,
        refused: 0,
    };
    let did = pass(&mut refusing, 60_000);
    assert_eq!(
        (did.marks, did.liquidations, did.failed.len()),
        (10, 0, 1),
        "{did:?}"
    );
    assert_eq!(refusing.refused, 1);
    // The next pass reads what its own transactions left. The refused liquidation is left
    // alone for five minutes, so it is not sent on every pass, and passes until then read
    // nothing.
    let did = pass(&mut refusing, 70_000);
    assert!(did.read && did.idle(), "{did:?}");
    for now_ms in [80_000, 200_000, 60_000 + keeper::TRY_AGAIN_MS - 1] {
        let did = pass(&mut refusing, now_ms);
        assert!(!did.read && did.idle(), "{did:?}");
    }
    assert_eq!(refusing.refused, 1);
    // when it is due it is tried again, with no transaction to say so
    let due = 60_000 + keeper::TRY_AGAIN_MS;
    let did = pass(&mut refusing, due);
    assert_eq!((did.liquidations, did.failed.len()), (0, 1), "{did:?}");
    assert_eq!(refusing.refused, 2);
    // and once the chain takes it, it is done
    let did = pass(&mut svm, due + keeper::TRY_AGAIN_MS);
    assert_eq!((did.liquidations, did.failed.len()), (1, 0), "{did:?}");

    // a chain that says nothing has changed is still read whole within the hour
    let settled = due + keeper::TRY_AGAIN_MS + 10_000;
    let did = pass(&mut svm, settled);
    assert!(did.read && did.idle(), "{did:?}");
    assert!(!pass(&mut svm, settled + keeper::READ_AT_LEAST_MS - 1).read);
    assert!(pass(&mut svm, settled + keeper::READ_AT_LEAST_MS).read);
    clear(&stage.folder);
}

#[test]
fn the_link_and_the_fund_step_ask_the_chain_only_when_they_are_due() {
    use whether_perps_services::publisher::fund_pass_if_changed;
    let (stage, mut svm) = set("due", 50_000 * USDC);
    let mut given = numbers_json();
    given["fund"] = json!({"share": 0.1, "share_above": 0, "target": 1});
    let numbers = stage.folder.join("numbers.json");
    std::fs::write(&numbers, given.to_string()).unwrap();
    let first = prices("2026-11-21", 20.0);
    publish_with(&stage, &mut svm, &first, &given);
    let paths = stage.paths();
    let link = stage.link();
    let p = stage.program;
    let mut chain = Counting::new(&mut svm);

    // ── the link. A turn with nothing waiting, when the chain is not due, asks nothing.
    assert_eq!(link.step(&mut chain, T0, false).unwrap(), (0, 0));
    assert!(chain.take().is_empty());
    // A turn that is due asks for the slot and for what has named the house. The first one
    // also reads each transaction it has not seen, once.
    assert_eq!(link.step(&mut chain, T0 + 1, true).unwrap(), (0, 0));
    let asked = chain.take();
    assert_eq!(asked[..2], ["slot", "mentions"]);
    assert!(
        asked[2..].iter().all(|name| *name == "transaction"),
        "{asked:?}"
    );
    assert_eq!(link.step(&mut chain, T0 + 1, true).unwrap(), (0, 0));
    assert_eq!(chain.take(), ["slot", "mentions"]);
    // and a turn that sent something asks at once, due or not
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 1,
            entries: update(&first),
        },
    );
    assert_eq!(link.step(&mut chain, T0 + 2, false).unwrap().0, 1);
    let asked = chain.take();
    assert!(asked.contains(&"send"), "{asked:?}");
    let after = asked.iter().rposition(|name| *name == "send").unwrap();
    assert!(asked[after..].contains(&"slot"), "{asked:?}");
    assert!(asked[after..].contains(&"mentions"), "{asked:?}");

    // ── the fund. The first asking reads the chain and finds the fund as the numbers say.
    let mut seen = None;
    let set = fund_pass_if_changed(&mut chain, &p, &stage.platform, &numbers, &mut seen);
    assert_eq!(set, Ok(None));
    assert_eq!(chain.take(), ["newest", "owned"]);
    // nothing has named the program since: one small request, and no reading
    for _ in 0..3 {
        let set = fund_pass_if_changed(&mut chain, &p, &stage.platform, &numbers, &mut seen);
        assert_eq!(set, Ok(None));
        assert_eq!(chain.take(), ["newest"]);
    }
    // a trade opens two lots, and the target follows them
    let week = registry(&paths).id(&Key::new("dallas_tavg", "1W")).unwrap();
    let buy = p.trade(
        &stage.trader.pubkey(),
        &stage.tokens_of(&stage.trader),
        &stage.house.pubkey(),
        week,
        &TOKEN_PROGRAM_ID,
        Side::Buy,
        2 * LOT_ONE,
        None,
        None,
    );
    chain
        .chain
        .send(&[buy], &stage.trader, &[])
        .unwrap()
        .ok()
        .unwrap();
    let set = fund_pass_if_changed(&mut chain, &p, &stage.platform, &numbers, &mut seen)
        .unwrap()
        .expect("the target is set");
    assert!(set.target > 0);
    assert_eq!(chain.take(), ["newest", "owned", "send"]);
    // setting it named the program, so the next asking reads once more and then rests
    let set = fund_pass_if_changed(&mut chain, &p, &stage.platform, &numbers, &mut seen);
    assert_eq!(set, Ok(None));
    assert_eq!(chain.take(), ["newest", "owned"]);
    let set = fund_pass_if_changed(&mut chain, &p, &stage.platform, &numbers, &mut seen);
    assert_eq!(set, Ok(None));
    assert_eq!(chain.take(), ["newest"]);
    clear(&stage.folder);
}
