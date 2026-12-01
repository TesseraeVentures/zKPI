//! The wallet that trades from an account note, with no chain, no venue and no key but its own
//! seed: what it keeps, what it signs, what it sends, that one request is in flight at a time,
//! and that the venue's side rebuilds exactly the transaction the member signed.

use serde_json::{json, Value};
use solana_pubkey::Pubkey;
use spr_keypair::{ShieldedKeypair, SigningKey};
use whether_perps_ring_sdk as sdk;
use whether_perps_ring_wallet::{
    wire::member_address, AccountWallet, Answer, Body, Code, Instance, NoteState, Parts, PositionState, Quoted,
    Request, Seen, Side, Told, GRACE_SECS,
};

const SEED: [u8; 32] = [7u8; 32];
const NOW: u64 = 1_794_573_000;
const DEADLINE: u64 = NOW + 600;
const USDC: u64 = 1_000_000;
const PRICE: i64 = 1_000_000;

fn venue_keys() -> ShieldedKeypair {
    ShieldedKeypair::from_keypair(SigningKey::from_ed25519_bytes(&[9u8; 32])).unwrap()
}

fn instance() -> Instance {
    Instance {
        ring_program: sdk::program_id().to_string(),
        usdc_mint: Pubkey::new_from_array([3u8; 32]).to_string(),
        usdc_asset_id: 2,
        tree: Pubkey::new_from_array([4u8; 32]).to_string(),
        tree_id: 1,
        relayer: Pubkey::new_from_array([5u8; 32]).to_string(),
        venue_viewing_key: hex::encode(venue_keys().viewing_pubkey().as_bytes()),
        till: Pubkey::new_from_array([8u8; 32]).to_string(),
    }
}

/// The market's terms in every quote here: one USDC a point a lot, 8 a lot to open and 4 to stay
/// open, a tenth a lot in fee.
fn terms(side: Side, lots: u64, limit: i64) -> Quoted {
    Quoted {
        market: "dallas_tavg".into(),
        tenor: "1W".into(),
        number: 4,
        days: 7,
        maker: Pubkey::new_from_array([6u8; 32]).to_string(),
        side,
        lots,
        limit,
        sequence: 412,
        deadline: DEADLINE,
        point_value: 1_000_000,
        initial_per_lot: 8_000_000,
        maintenance_per_lot: 4_000_000,
        penalty_per_lot: 1_000_000,
        min_close_share: 200,
        min_left: 100,
        fee_per_lot: 100_000,
        funding_index: 0,
        token: "0a0b".into(),
    }
}

/// A quote as the venue answers it.
fn quote(side: Side, lots: u64, limit: i64) -> Value {
    json!({
        "network": "solana-devnet", "test_tokens": true,
        "market": "dallas_tavg", "tenor": "1W",
        "side": if side == Side::Sell { "sell" } else { "buy" },
        "ring": terms(side, lots, limit).ring_json(),
    })
}

fn grant(amount: u64, fill: u8) -> Answer {
    let mut blinding = [fill; 32];
    blinding[0] = 0;
    Answer::Grant {
        amount,
        blinding: hex::encode(blinding),
        signature: "faucet-signature".into(),
    }
}

fn landed(request: &Request) -> Answer {
    Answer::Done {
        id: request.rebuild(&instance()).unwrap().id().unwrap(),
        landed: true,
        signature: Some("a-signature".into()),
    }
}

fn not_landed(request: &Request) -> Answer {
    Answer::Done {
        id: request.rebuild(&instance()).unwrap().id().unwrap(),
        landed: false,
        signature: None,
    }
}

/// Says every note the wallet asks after is in the tree, at leaves from `from` up.
fn locate(wallet: &mut AccountWallet, from: u64) {
    let found: Vec<(String, u64)> = wallet
        .missing()
        .into_iter()
        .enumerate()
        .map(|(index, hash)| (hash, from + index as u64))
        .collect();
    wallet.located(&found);
}

/// A wallet whose account holds 500 test USDC, in the tree.
fn opened() -> AccountWallet {
    let mut wallet = AccountWallet::create(instance(), SEED).unwrap();
    wallet.settle(&grant(500 * USDC, 1)).unwrap();
    locate(&mut wallet, 11);
    let request = wallet.deposit(DEADLINE).unwrap();
    wallet.settle(&landed(&request)).unwrap();
    locate(&mut wallet, 12);
    wallet
}

/// A wallet with a long of three lots from 100.01, open and in the tree. Returns its id.
fn holding() -> (AccountWallet, String) {
    let mut wallet = opened();
    let request = wallet
        .trade(&quote(Side::Buy, 3_000, 100 * PRICE + 10_000), NOW)
        .unwrap();
    wallet.settle(&landed(&request)).unwrap();
    locate(&mut wallet, 20);
    let id = wallet.positions()[0].id.clone();
    (wallet, id)
}

#[test]
fn an_account_is_made_from_the_first_grant_and_added_to_from_the_next() {
    let mut wallet = AccountWallet::create(instance(), SEED).unwrap();
    assert_eq!((wallet.balance(), wallet.waiting(), wallet.arriving()), (0, 0, 0));
    assert!(wallet.account().is_none());
    // nothing to put in, and nothing to trade from
    assert_eq!(wallet.deposit(DEADLINE).unwrap_err().code, Code::Funds);
    assert_eq!(
        wallet
            .trade(&quote(Side::Buy, 3_000, 100 * PRICE), NOW)
            .unwrap_err()
            .code,
        Code::Account
    );

    wallet.settle(&grant(500 * USDC, 1)).unwrap();
    assert_eq!((wallet.waiting(), wallet.arriving()), (0, 500 * USDC));
    // a grant that is not in the tree yet cannot be spent
    assert_eq!(wallet.deposit(DEADLINE).unwrap_err().code, Code::Funds);
    locate(&mut wallet, 11);
    assert_eq!((wallet.waiting(), wallet.arriving()), (500 * USDC, 0));

    // the first deposit makes the account
    let request = wallet.deposit(DEADLINE).unwrap();
    assert!(matches!(request.body, Body::Open { .. }));
    let flying = wallet.in_flight().unwrap();
    assert_eq!((flying.kind, flying.deadline), ("open", DEADLINE));
    assert!(matches!(&wallet.notes()[0].state, NoteState::Spending { by } if by == flying.id));
    // one request at a time
    assert_eq!(wallet.deposit(DEADLINE).unwrap_err().code, Code::Busy);
    wallet.settle(&landed(&request)).unwrap();
    assert!(wallet.in_flight().is_none());
    assert_eq!((wallet.balance(), wallet.waiting()), (500 * USDC, 0));
    assert_eq!(wallet.notes()[0].state, NoteState::Spent);
    let account = wallet.account().unwrap().clone();
    assert_eq!(account.list, vec![hex::encode([0u8; 32]); 16]);
    // the account note is not seen in the tree yet, so nothing is made from it
    assert_eq!(
        wallet
            .trade(&quote(Side::Buy, 3_000, 100 * PRICE), NOW)
            .unwrap_err()
            .code,
        Code::Account
    );
    locate(&mut wallet, 12);
    assert_eq!(wallet.account().unwrap().leaf, Some(12));

    // the next grant is added to it, and the list is kept
    wallet.settle(&grant(50 * USDC, 2)).unwrap();
    locate(&mut wallet, 13);
    let request = wallet.deposit(DEADLINE).unwrap();
    assert!(matches!(request.body, Body::Fund { .. }));
    wallet.settle(&landed(&request)).unwrap();
    assert_eq!(wallet.balance(), 550 * USDC);
    assert_eq!(wallet.account().unwrap().list, account.list);
    assert_ne!(wallet.account().unwrap().hash, account.hash);

    // the same grant told twice is one note, and the same answer told twice changes nothing
    wallet.settle(&grant(50 * USDC, 2)).unwrap();
    wallet.settle(&landed(&request)).unwrap();
    assert_eq!((wallet.notes().len(), wallet.balance()), (2, 550 * USDC));
}

#[test]
fn a_saved_wallet_opens_only_as_what_it_is() {
    let (wallet, _) = holding();
    let saved = wallet.save();
    let restored = AccountWallet::restore(instance(), &saved).unwrap();
    assert_eq!(restored.save(), saved);
    assert_eq!(
        (restored.address(), restored.balance()),
        (wallet.address(), wallet.balance())
    );
    assert_eq!(restored.positions(), wallet.positions());

    // what is not a saved wallet, and a wallet of another version: the first ring's was version 1
    for broken in [
        "",
        "{}",
        "not json",
        &saved.replace("\"version\":2", "\"version\":3"),
        &saved.replace("\"version\":2", "\"version\":1"),
    ] {
        assert_eq!(
            AccountWallet::restore(instance(), broken).err().map(|e| e.code),
            Some(Code::Wallet),
            "{broken}"
        );
    }
    // an instance whose till is no address is not one this wallet trades on
    let no_till = Instance {
        till: "not an address".to_string(),
        ..instance()
    };
    assert_eq!(
        AccountWallet::create(no_till.clone(), SEED).err().map(|e| e.code),
        Some(Code::Instance)
    );
    assert_eq!(
        AccountWallet::restore(no_till, &saved).err().map(|e| e.code),
        Some(Code::Instance)
    );
}

#[test]
fn a_member_shows_one_position_to_one_auditor_and_nothing_else_of_theirs() {
    let mut wallet = opened();
    let request = wallet
        .trade(&quote(Side::Buy, 3_000, 100 * PRICE + 10_000), NOW)
        .unwrap();
    wallet.settle(&landed(&request)).unwrap();
    locate(&mut wallet, 20);
    let id = wallet.positions()[0].id.clone();
    let secret = wallet.positions()[0].close_secret.clone();
    let challenge = hex::encode([0x5au8; 32]);

    let shown = wallet.show_position(&id, &challenge).unwrap();
    // It holds for the auditor who chose the value, and names the position by its commitment.
    assert_eq!(shown.check(&challenge).unwrap(), id);
    assert_eq!(shown.address, wallet.address());
    // What is handed over is the close key, which the venue was sent with the trade, and not
    // the closing secret. Nor is the seed in it.
    let Body::Trade { close_key, .. } = &request.body else {
        panic!("a trade is a trade");
    };
    assert_eq!(&shown.close_key, close_key);
    let text = serde_json::to_string(&shown).unwrap();
    assert!(!text.contains(&secret) && !text.contains(&hex::encode(SEED)));
    // As text it is the same statement.
    let read: whether_perps_ring_wallet::Shown = serde_json::from_str(&text).unwrap();
    assert_eq!(read, shown);

    // Another auditor's value, a value changed after the signing, another address, and another
    // kind of statement all fail.
    let other = hex::encode([0x5bu8; 32]);
    assert!(shown.check(&other).is_err());
    let mut replayed = shown.clone();
    replayed.challenge = other.clone();
    assert!(replayed.check(&other).is_err());
    let stranger = AccountWallet::create(instance(), [33u8; 32]).unwrap();
    let mut claimed = shown.clone();
    claimed.address = stranger.address();
    assert!(claimed.check(&challenge).is_err());
    let mut renamed = shown.clone();
    renamed.kind = "positions".into();
    assert!(renamed.check(&challenge).is_err());

    // A value that is not 32 bytes, and a position the wallet does not hold, are refused.
    assert_eq!(wallet.show_position(&id, "5a5a").unwrap_err().code, Code::Request);
    assert_eq!(
        wallet.show_position(&"00".repeat(32), &challenge).unwrap_err().code,
        Code::Position
    );
    // A position that was closed can still be shown: what is shown is that the trade was theirs.
    let closing = wallet.close(&id, &quote(Side::Sell, 3_000, 101 * PRICE), NOW).unwrap();
    wallet.settle(&landed(&closing)).unwrap();
    assert_eq!(wallet.show_position(&id, &challenge).unwrap(), shown);
}

#[test]
fn a_withdrawal_takes_what_is_free_and_names_who_is_paid() {
    // 500 in the account, less a margin of 24 and a fee of 0.3
    let (mut wallet, _) = holding();
    let free = 500 * USDC - 24 * USDC - 300_000;
    assert_eq!(wallet.balance(), free);
    let paid = Pubkey::new_from_array([21u8; 32]);
    let to = paid.to_string();
    // a position keeps its margin: only what is free can be taken
    assert_eq!(wallet.withdraw(free + 1, &to, DEADLINE).unwrap_err().code, Code::Funds);
    assert_eq!(wallet.withdraw(0, &to, DEADLINE).unwrap_err().code, Code::Request);
    assert_eq!(
        wallet.withdraw(USDC, "not an address", DEADLINE).unwrap_err().code,
        Code::Request
    );
    assert!(
        wallet.in_flight().is_none(),
        "a withdrawal that was refused is not in flight"
    );

    let request = wallet.withdraw(100 * USDC, &to, DEADLINE).unwrap();
    assert_eq!(request.body.kind(), "withdraw");
    let built = request.rebuild(&instance()).unwrap();
    let Parts::Withdraw {
        amount,
        to: named,
        token_account,
        ..
    } = &built.parts
    else {
        panic!("a withdrawal builds as one");
    };
    let mint = Pubkey::new_from_array([3u8; 32]);
    assert_eq!((*amount, *named), (100 * USDC, paid));
    assert_eq!(*token_account, sdk::token_account(&paid, &mint));
    assert_eq!(built.account().amount, free - 100 * USDC);
    assert_eq!(wallet.in_flight().map(|flying| flying.kind), Some("withdraw"));
    // one request at a time
    assert_eq!(wallet.withdraw(USDC, &to, DEADLINE).unwrap_err().code, Code::Busy);

    // The member signed who is paid and how much: neither can be changed by whoever relays it.
    let changed = |change: &dyn Fn(&mut Request)| {
        let mut other = request.clone();
        change(&mut other);
        other.rebuild(&instance()).err().map(|error| error.code)
    };
    assert_eq!(
        changed(&|r| {
            if let Body::Withdraw { to, .. } = &mut r.body {
                *to = Pubkey::new_from_array([22u8; 32]).to_string();
            }
        }),
        Some(Code::Request)
    );
    assert_eq!(
        changed(&|r| {
            if let Body::Withdraw { amount, .. } = &mut r.body {
                *amount += 1;
            }
        }),
        Some(Code::Request)
    );

    // not sent: the account is as it was. Landed: it holds the rest, and the position is untouched.
    let mut refused = AccountWallet::restore(instance(), &wallet.save()).unwrap();
    refused.settle(&not_landed(&request)).unwrap();
    assert_eq!(refused.balance(), free);
    wallet.settle(&landed(&request)).unwrap();
    assert_eq!(wallet.balance(), free - 100 * USDC);
    assert_eq!(wallet.positions().len(), 1);
    assert_eq!(wallet.positions()[0].state, PositionState::Open);

    // a withdrawal does not pay the ring's own till
    let own_till = Instance {
        till: sdk::token_account(&paid, &mint).to_string(),
        ..instance()
    };
    let mut other = AccountWallet::restore(own_till, &wallet.save()).unwrap();
    locate(&mut other, 40);
    assert_eq!(other.withdraw(USDC, &to, DEADLINE).unwrap_err().code, Code::Request);
}

#[test]
fn a_trade_posts_the_margin_pays_the_fee_and_puts_the_position_on_the_list() {
    let mut wallet = opened();
    let limit = 100 * PRICE + 10_000;
    assert_eq!(
        wallet
            .trade(&quote(Side::Buy, 3_000, limit), DEADLINE)
            .unwrap_err()
            .code,
        Code::Expired
    );
    // more than the account covers: 63 lots post 504
    assert_eq!(
        wallet.trade(&quote(Side::Buy, 63_000, limit), NOW).unwrap_err().code,
        Code::Funds
    );
    assert!(wallet.in_flight().is_none() && wallet.positions().is_empty());

    let request = wallet.trade(&quote(Side::Buy, 3_000, limit), NOW).unwrap();
    let built = request.rebuild(&instance()).unwrap();
    let Parts::Trade {
        margin,
        fee,
        place,
        held,
        ..
    } = &built.parts
    else {
        panic!("a trade builds as a trade");
    };
    // three lots post 24 and pay 0.3
    assert_eq!((*margin, *fee, *place), (24 * USDC, 300_000, 0));
    assert_eq!(built.position().unwrap().amount, 24 * USDC);
    assert_eq!(built.account().amount, 500 * USDC - 24 * USDC - 300_000);
    assert_eq!(
        (held.entry, held.funding_entry, held.lots, held.sell),
        (limit, 0, 3_000, false)
    );
    // the position is held as pending, and the account is as it was until the trade lands
    let position = wallet.positions()[0].clone();
    assert_eq!(
        (position.state, position.place, position.margin, position.entry),
        (PositionState::Pending, 0, 24 * USDC, limit)
    );
    assert_eq!(position.id, hex::encode(held.commitment));
    assert_eq!(wallet.balance(), 500 * USDC);
    assert_eq!(wallet.in_flight().unwrap().id, built.id().unwrap());
    // one request at a time
    assert_eq!(
        wallet.trade(&quote(Side::Sell, 1_000, limit), NOW).unwrap_err().code,
        Code::Busy
    );

    // the account note it writes is seen in the tree: it landed, whatever was heard of its send
    let after = wallet.in_flight().unwrap().id.to_string();
    assert!(wallet.missing().contains(&after));
    assert!(wallet.located(&[(after.clone(), 30)]));
    assert!(wallet.in_flight().is_none());
    let account = wallet.account().unwrap();
    assert_eq!(
        (account.hash.as_str(), account.leaf, account.amount),
        (after.as_str(), Some(30), 475_700_000)
    );
    assert_eq!(account.list[0], position.id);
    assert!(account.list[1..].iter().all(|place| *place == hex::encode([0u8; 32])));
    assert_eq!(wallet.positions()[0].state, PositionState::Open);
    // its note is still to be found
    assert_eq!(wallet.missing(), vec![position.hash.clone()]);
    locate(&mut wallet, 31);
    assert_eq!(wallet.positions()[0].leaf, Some(31));

    // a second position takes the next place, with another secret and so another commitment
    let second = wallet.trade(&quote(Side::Sell, 1_000, 99 * PRICE), NOW).unwrap();
    wallet.settle(&landed(&second)).unwrap();
    let other = wallet.positions()[1].clone();
    assert_eq!(
        (other.place, other.side, other.state),
        (1, Side::Sell, PositionState::Open)
    );
    assert_ne!(
        (other.id.clone(), other.close_secret.clone()),
        (position.id, position.close_secret)
    );
    assert_eq!(other.opened.as_deref(), Some("a-signature"));
    assert_eq!(wallet.account().unwrap().list[1], other.id);
    assert_eq!(wallet.balance(), 475_700_000 - 8 * USDC - 100_000);
}

#[test]
fn a_request_that_did_not_land_leaves_the_wallet_as_it_was() {
    let mut wallet = opened();
    let before = wallet.account().unwrap().clone();
    let request = wallet.trade(&quote(Side::Buy, 3_000, 100 * PRICE), NOW).unwrap();
    wallet.settle(&not_landed(&request)).unwrap();
    assert!(wallet.in_flight().is_none() && wallet.positions().is_empty());
    assert_eq!(wallet.account().unwrap(), &before);

    // a deposit that did not land gives its note back
    wallet.settle(&grant(50 * USDC, 2)).unwrap();
    locate(&mut wallet, 14);
    let request = wallet.deposit(DEADLINE).unwrap();
    wallet.settle(&not_landed(&request)).unwrap();
    assert_eq!((wallet.balance(), wallet.waiting()), (500 * USDC, 50 * USDC));

    // A request the venue has no record of is given up only once its deadline is well past:
    // before that it may still be on its way.
    let request = wallet.trade(&quote(Side::Buy, 3_000, 100 * PRICE), NOW).unwrap();
    let id = request.rebuild(&instance()).unwrap().id().unwrap();
    assert!(!wallet.forget(&id, DEADLINE + GRACE_SECS));
    assert!(!wallet.forget("another", DEADLINE + GRACE_SECS + 1));
    assert_eq!(wallet.positions().len(), 1);
    assert!(wallet.forget(&id, DEADLINE + GRACE_SECS + 1));
    assert!(wallet.in_flight().is_none() && wallet.positions().is_empty());
    assert_eq!(wallet.account().unwrap(), &before);
}

#[test]
fn a_close_pays_what_the_rules_pay_into_the_account_and_clears_the_list() {
    let (mut wallet, id) = holding();
    let entry = 100 * PRICE + 10_000;
    let balance = wallet.balance();
    assert_eq!(balance, 475_700_000);

    // at 102.01 the three lots have made 6: the margin comes back with it, less the fee
    let up = quote(Side::Sell, 3_000, entry + 2 * PRICE);
    assert_eq!(wallet.value(&id, &up).unwrap(), (24_000_000 + 5_700_000, 5_700_000));
    // at 98.01 they have lost 6
    let down = quote(Side::Sell, 3_000, entry - 2 * PRICE);
    assert_eq!(wallet.value(&id, &down).unwrap(), (24_000_000 - 6_300_000, -6_300_000));
    // at 90.01 they have lost 30, more than the margin: the margin is gone and the fee is still due
    let wiped = quote(Side::Sell, 3_000, entry - 10 * PRICE);
    assert_eq!(wallet.value(&id, &wiped).unwrap(), (-300_000, -24_300_000));

    // a close is quoted on the other side, for the whole size, on the position's own market
    assert_eq!(
        wallet
            .close(&id, &quote(Side::Buy, 3_000, entry), NOW)
            .unwrap_err()
            .code,
        Code::Quote
    );
    assert_eq!(
        wallet
            .close(&id, &quote(Side::Sell, 2_000, entry), NOW)
            .unwrap_err()
            .code,
        Code::Quote
    );
    assert_eq!(wallet.close(&id, &up, DEADLINE).unwrap_err().code, Code::Expired);
    assert_eq!(wallet.close("no such", &up, NOW).unwrap_err().code, Code::Position);
    assert!(wallet.in_flight().is_none());

    let request = wallet.close(&id, &down, NOW).unwrap();
    let built = request.rebuild(&instance()).unwrap();
    let Parts::Close {
        out_of_the_notes,
        margin,
        place,
        ..
    } = &built.parts
    else {
        panic!("a close builds as a close");
    };
    assert_eq!((*out_of_the_notes, *margin, *place), (6_300_000, 24 * USDC, 0));
    assert_eq!(built.account().amount, balance + 17_700_000);
    assert!(built.position().is_none());
    assert_eq!(wallet.positions()[0].state, PositionState::Closing);

    // it did not land: the position is open again
    wallet.settle(&not_landed(&request)).unwrap();
    assert_eq!(wallet.positions()[0].state, PositionState::Open);
    assert_eq!(wallet.balance(), balance);

    // closed at a profit
    let request = wallet.close(&id, &up, NOW).unwrap();
    wallet.settle(&landed(&request)).unwrap();
    let closed = wallet.positions()[0].clone();
    assert_eq!(
        (closed.state, closed.exit, closed.paid, closed.closed.as_deref()),
        (
            PositionState::Closed,
            Some(entry + 2 * PRICE),
            Some(29_700_000),
            Some("a-signature")
        )
    );
    assert_eq!(wallet.balance(), balance + 29_700_000);
    assert!(wallet
        .account()
        .unwrap()
        .list
        .iter()
        .all(|place| *place == hex::encode([0u8; 32])));
    // a closed position is not closed again
    locate(&mut wallet, 40);
    assert_eq!(wallet.close(&id, &up, NOW).unwrap_err().code, Code::Position);
}

#[test]
fn margin_moves_between_the_account_and_the_position() {
    let (mut wallet, id) = holding();
    let balance = wallet.balance();
    let before = wallet.positions()[0].clone();
    assert_eq!(wallet.margin(&id, 24 * USDC, DEADLINE).unwrap_err().code, Code::Request);
    // more than the account holds
    assert_eq!(
        wallet.margin(&id, 24 * USDC + balance + 1, DEADLINE).unwrap_err().code,
        Code::Funds
    );
    assert!(wallet.in_flight().is_none());

    let request = wallet.margin(&id, 29 * USDC, DEADLINE).unwrap();
    let built = request.rebuild(&instance()).unwrap();
    assert_eq!(
        (built.position().unwrap().amount, built.account().amount),
        (29 * USDC, balance - 5 * USDC)
    );
    // until it lands the position is as it was
    assert_eq!(wallet.positions()[0], before);
    wallet.settle(&landed(&request)).unwrap();
    let after = wallet.positions()[0].clone();
    assert_eq!(
        (after.margin, after.state, after.leaf),
        (29 * USDC, PositionState::Open, None)
    );
    assert_ne!(after.hash, before.hash);
    assert_eq!(
        (after.id.clone(), after.place, after.entry),
        (before.id, before.place, before.entry)
    );
    assert_eq!(wallet.balance(), balance - 5 * USDC);
    // the list is the same: the position is the same position
    assert_eq!(wallet.account().unwrap().list[0], after.id);

    // its new note must be seen in the tree before it is touched again
    assert_eq!(
        wallet.margin(&id, 26 * USDC, DEADLINE).unwrap_err().code,
        Code::Position
    );
    locate(&mut wallet, 50);
    let request = wallet.margin(&id, 26 * USDC, DEADLINE).unwrap();
    wallet.settle(&landed(&request)).unwrap();
    assert_eq!(
        (wallet.positions()[0].margin, wallet.balance()),
        (26 * USDC, balance - 2 * USDC)
    );
}

#[test]
fn what_a_keeper_leaves_is_learned_from_the_venue_and_claimed() {
    let (mut wallet, id) = holding();
    let balance = wallet.balance();
    let mut blinding = [5u8; 32];
    blinding[0] = 0;

    // a keeper closed part of it: 0.857 lots are left with 11.142 of margin
    let part = Seen::Open {
        lots: 857,
        funding_entry: -1_000,
        margin: 11_142_000,
        blinding: hex::encode(blinding),
        leaf: 60,
    };
    let before = wallet.positions()[0].clone();
    assert!(wallet.seen(&id, &part).unwrap());
    let left = wallet.positions()[0].clone();
    assert_eq!(
        (left.lots, left.funding_entry, left.margin, left.leaf, left.state),
        (857, -1_000, 11_142_000, Some(60), PositionState::Open)
    );
    assert_ne!(left.hash, before.hash);
    assert_eq!(
        (left.id.clone(), left.place, left.entry),
        (before.id, before.place, before.entry)
    );
    // told again, nothing changes; and a keeper never leaves a position larger, or empty
    assert!(!wallet.seen(&id, &part).unwrap());
    for lots in [0, 858] {
        let wrong = Seen::Open {
            lots,
            funding_entry: 0,
            margin: 1,
            blinding: hex::encode(blinding),
            leaf: 61,
        };
        assert_eq!(wallet.seen(&id, &wrong).unwrap_err().code, Code::Request);
    }
    assert_eq!(wallet.claim(&id, DEADLINE).unwrap_err().code, Code::Position);

    // the keeper closed the rest: 2.5 is left for the member
    let ended = Seen::Ended {
        amount: 2_500_000,
        blinding: hex::encode(blinding),
        leaf: 62,
    };
    assert!(wallet.seen(&id, &ended).unwrap());
    let position = wallet.positions()[0].clone();
    assert_eq!(position.state, PositionState::Ended);
    assert_eq!(
        position.settlement.as_ref().map(|left| (left.amount, left.leaf)),
        Some((2_500_000, 62))
    );
    // it is no longer the member's to close or to move margin on
    assert_eq!(
        wallet
            .close(&id, &quote(Side::Sell, 857, 100 * PRICE), NOW)
            .unwrap_err()
            .code,
        Code::Position
    );
    assert_eq!(
        wallet.margin(&id, 12 * USDC, DEADLINE).unwrap_err().code,
        Code::Position
    );
    // and it is still on the list until it is claimed
    assert_eq!(wallet.account().unwrap().list[0], id);

    let request = wallet.claim(&id, DEADLINE).unwrap();
    assert!(matches!(request.body, Body::Claim { .. }));
    let built = request.rebuild(&instance()).unwrap();
    assert_eq!(built.account().amount, balance + 2_500_000);
    assert_eq!(wallet.positions()[0].state, PositionState::Claiming);
    wallet.settle(&not_landed(&request)).unwrap();
    assert_eq!(wallet.positions()[0].state, PositionState::Ended);
    let request = wallet.claim(&id, DEADLINE).unwrap();
    wallet.settle(&landed(&request)).unwrap();
    assert_eq!(wallet.positions()[0].state, PositionState::Claimed);
    assert_eq!(wallet.balance(), balance + 2_500_000);
    assert!(wallet
        .account()
        .unwrap()
        .list
        .iter()
        .all(|place| *place == hex::encode([0u8; 32])));
    // once claimed, nothing the venue says of it changes it
    assert!(!wallet.seen(&id, &ended).unwrap());

    // a position ended with nothing left is claimed all the same, to clear the list
    let (mut wallet, id) = holding();
    let balance = wallet.balance();
    let nothing = Seen::Ended {
        amount: 0,
        blinding: hex::encode(blinding),
        leaf: 63,
    };
    assert!(wallet.seen(&id, &nothing).unwrap());
    let request = wallet.claim(&id, DEADLINE).unwrap();
    wallet.settle(&landed(&request)).unwrap();
    assert_eq!(
        (wallet.balance(), wallet.positions()[0].state),
        (balance, PositionState::Claimed)
    );
    assert!(wallet.account().unwrap().list.iter().all(|place| *place != id));
}

#[test]
fn a_wallet_asks_after_its_open_positions_with_the_key_that_opens_each() {
    let (mut wallet, id) = holding();
    let watch = wallet.watch().unwrap();
    assert_eq!(watch.address, wallet.address());
    assert_eq!(watch.positions.len(), 1);
    assert_eq!(watch.positions[0].id, id);
    // the close key opens the position's commitment for this member, which is how the venue
    // knows the asker is the position's wallet
    let owner = member_address(&watch.address).unwrap().owner_hash().unwrap();
    let key: [u8; 32] = hex::decode(&watch.positions[0].close_key).unwrap().try_into().unwrap();
    assert_eq!(hex::encode(sdk::commitment(&owner, &key).unwrap()), id);
    // it travels as JSON
    let sent = serde_json::to_value(&watch).unwrap();
    assert_eq!(sent["positions"][0]["id"], id);

    let mut blinding = [5u8; 32];
    blinding[0] = 0;
    // nothing to tell, a position that is not this wallet's, and a position left smaller
    let told = |positions: Value| -> Told { serde_json::from_value(json!({"positions": positions})).unwrap() };
    assert!(!wallet.told(&told(json!({id.clone(): null}))).unwrap());
    let part = json!({"is": "open", "lots": 857, "funding_entry": -1000, "margin": 11_142_000u64,
        "blinding": hex::encode(blinding), "leaf": 60});
    assert!(!wallet.told(&told(json!({"ab".repeat(32): part.clone()}))).unwrap());
    assert!(wallet.told(&told(json!({id.clone(): part.clone()}))).unwrap());
    assert_eq!(
        (wallet.positions()[0].lots, wallet.positions()[0].margin),
        (857, 11_142_000)
    );
    assert!(!wallet.told(&told(json!({id.clone(): part}))).unwrap());
    // ended: it is no longer asked after, and it waits to be claimed
    let ended = json!({"is": "ended", "amount": 2_500_000u64, "blinding": hex::encode(blinding), "leaf": 62});
    assert!(wallet.told(&told(json!({id.clone(): ended}))).unwrap());
    assert_eq!(wallet.positions()[0].state, PositionState::Ended);
    assert!(wallet.watch().unwrap().positions.is_empty());
}

#[test]
fn the_venue_rebuilds_the_transaction_the_member_signed_or_nothing() {
    let (mut wallet, id) = holding();
    let request = wallet.close(&id, &quote(Side::Sell, 3_000, 101 * PRICE), NOW).unwrap();
    let built = request.rebuild(&instance()).unwrap();
    assert_eq!(wallet.in_flight().unwrap().id, built.id().unwrap());
    assert_eq!(built.owner.to_string(), wallet.address());

    // it travels as JSON and comes back the same
    let sent = serde_json::to_string(&request).unwrap();
    let received: Request = serde_json::from_str(&sent).unwrap();
    assert_eq!(received, request);
    assert_eq!(
        received.rebuild(&instance()).unwrap().id().unwrap(),
        built.id().unwrap()
    );
    assert_eq!(serde_json::to_value(&request).unwrap()["body"]["kind"], "close");

    let refused = |change: &dyn Fn(&mut Request)| {
        let mut other = request.clone();
        change(&mut other);
        other.rebuild(&instance()).err().map(|error| error.code)
    };
    // another limit than the member signed: the amounts are others, and the signature is not for them
    assert_eq!(
        refused(&|r| {
            if let Body::Close { terms, .. } = &mut r.body {
                terms.limit += 1;
            }
        }),
        Some(Code::Request)
    );
    // another fee, another funding index, another account balance, another margin
    assert_eq!(
        refused(&|r| {
            if let Body::Close { terms, .. } = &mut r.body {
                terms.fee_per_lot = 0;
            }
        }),
        Some(Code::Request)
    );
    assert_eq!(
        refused(&|r| {
            if let Body::Close { terms, .. } = &mut r.body {
                terms.funding_index = 1;
            }
        }),
        Some(Code::Request)
    );
    assert_eq!(
        refused(&|r| {
            if let Body::Close { account, .. } = &mut r.body {
                account.amount += 1;
            }
        }),
        Some(Code::Request)
    );
    // a closing secret that is not the position's gives another commitment, which is not on the list
    assert_eq!(
        refused(&|r| {
            if let Body::Close { position, .. } = &mut r.body {
                position.close_secret = hex::encode([0u8; 32]);
            }
        }),
        Some(Code::Request)
    );
    // another place of the list, a deadline that is not the quote's, another member's secret
    assert_eq!(
        refused(&|r| {
            if let Body::Close { position, .. } = &mut r.body {
                position.place = 1;
            }
        }),
        Some(Code::Request)
    );
    assert_eq!(refused(&|r| r.deadline += 1), Some(Code::Request));
    assert_eq!(
        refused(&|r| r.member.nullifier_secret = hex::encode([1u8; 31])),
        Some(Code::Request)
    );
    assert_eq!(refused(&|r| r.signature = hex::encode([0u8; 64])), Some(Code::Request));
    assert_eq!(refused(&|r| r.envelope.outputs.clear()), Some(Code::Request));
    // The signature does not name who relays: the pool lets anyone send a transaction the
    // member signed, and it is the same request whoever does.
    let elsewhere = Instance {
        relayer: Pubkey::new_from_array([15u8; 32]).to_string(),
        ..instance()
    };
    assert_eq!(request.rebuild(&elsewhere).unwrap().id().unwrap(), built.id().unwrap());
    // It does name where the public amount goes: paid to another till, it is another transaction.
    let other_till = Instance {
        till: Pubkey::new_from_array([16u8; 32]).to_string(),
        ..instance()
    };
    assert_eq!(
        request.rebuild(&other_till).err().map(|error| error.code),
        Some(Code::Request)
    );

    // a trade signed by one member is not another member's trade
    let mut wallet = opened();
    let trade = wallet.trade(&quote(Side::Buy, 3_000, 100 * PRICE), NOW).unwrap();
    let other = AccountWallet::create(instance(), [8u8; 32]).unwrap();
    let mut stolen = trade.clone();
    stolen.member = other.member().unwrap();
    assert_eq!(
        stolen.rebuild(&instance()).err().map(|error| error.code),
        Some(Code::Request)
    );
    // a list of the wrong length is not a list
    let mut short = trade.clone();
    if let Body::Trade { account, .. } = &mut short.body {
        account.list.pop();
    }
    assert_eq!(
        short.rebuild(&instance()).err().map(|error| error.code),
        Some(Code::Request)
    );
    // and a place that is taken is not one a position goes into
    let (mut wallet, _) = holding();
    let second = wallet.trade(&quote(Side::Buy, 1_000, 100 * PRICE), NOW).unwrap();
    let mut taken = second.clone();
    if let Body::Trade { place, .. } = &mut taken.body {
        *place = 0;
    }
    assert_eq!(
        taken.rebuild(&instance()).err().map(|error| error.code),
        Some(Code::Request)
    );
}

#[test]
fn an_account_holds_sixteen_positions_and_no_more() {
    let mut wallet = opened();
    for index in 0..16u64 {
        let request = wallet.trade(&quote(Side::Buy, 1_000, 100 * PRICE), NOW).unwrap();
        wallet.settle(&landed(&request)).unwrap();
        locate(&mut wallet, 100 + 2 * index);
    }
    assert_eq!(wallet.positions().len(), 16);
    let list = wallet.account().unwrap().list.clone();
    for (place, position) in wallet.positions().iter().enumerate() {
        assert_eq!((position.place, &list[place]), (place, &position.id));
    }
    assert_eq!(
        wallet
            .trade(&quote(Side::Buy, 1_000, 100 * PRICE), NOW)
            .unwrap_err()
            .code,
        Code::Position
    );
    // closing one frees its place, and the next position takes it
    let fifth = wallet.positions()[4].id.clone();
    let request = wallet
        .close(&fifth, &quote(Side::Sell, 1_000, 100 * PRICE), NOW)
        .unwrap();
    wallet.settle(&landed(&request)).unwrap();
    locate(&mut wallet, 200);
    let request = wallet.trade(&quote(Side::Sell, 1_000, 100 * PRICE), NOW).unwrap();
    wallet.settle(&landed(&request)).unwrap();
    let newest = wallet.positions().last().unwrap().clone();
    assert_eq!((newest.place, newest.side), (4, Side::Sell));
    assert_eq!(wallet.account().unwrap().list[4], newest.id);
}
