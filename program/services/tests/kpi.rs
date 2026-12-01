//! The services beside `program/kpi` against its SBF build on an SVM in this process
//! (`./build-sbf.sh` first): the platform lists the indices and the week's contract from the
//! file `python -m zkpi onchain` wrote for epoch 1098, the attestor posts and makes final,
//! the house quotes and a taker enters, and the contract is settled and paid, or runs out of
//! time and pays back. A range of three goes the same way from its listing to its claim, and
//! a contract of a card that is not approved is neither listed nor quoted. A chain of options
//! is listed as slopes, a call and a put are entered, alone and as two legs, and each stake
//! is paid its part of its unit or paid back. Nothing here touches a cluster.

mod common;

use base64::Engine;
use common::*;
use maker_run::http::Request;
use serde_json::{json, Value};
use solana_address::Address;
use solana_keypair::Keypair;
use solana_message::Message;
use solana_signer::Signer;
use whether_kpi::instruction::Quote;
use whether_kpi::processor::BPF_LOADER_UPGRADEABLE_ID;
use whether_kpi::state::StakeAccount;
use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
use whether_perps_services::chain::Chain;
use whether_perps_services::kpi::{
    attest, kind_name, kind_of, list_contracts, list_indices, side_name, signed_check, taker_part,
    Did, File, FileContract, Held, Kpi, OptionKind, Rfq, RfqSettings, Seen,
};
use whether_perps_services::numbers::USDC;
use whether_program_core::kpi::{step, Kind};

/// The file made on 28 November 2026 from the published indices of epoch 1098. Of its four
/// contract cards only `SOL-BURN-7E` is approved: the other three are proposed.
const FILE: &[u8] = include_bytes!("../../../tests/fixtures/zkpi/onchain.json");
/// The same file as it is once the owner has approved all four cards
/// (`tests/test_zkpi_chain.py` holds it to the Python that writes it).
const APPROVED: &[u8] = include_bytes!("../../../tests/fixtures/zkpi/onchain_approved.json");
/// The challenge window of the tests, in slots.
const WINDOW: u64 = 20;
/// The burn's index.
const BURN: u16 = 1;

struct World {
    svm: Svm,
    kpi: Kpi,
    platform: Keypair,
    attestor: Keypair,
    house: Keypair,
    quoter: Keypair,
    relayer: Keypair,
    taker: Keypair,
    mint: Address,
    taker_tokens: Address,
    house_tokens: Address,
}

fn file() -> File {
    File::parse(FILE).unwrap()
}

fn approved() -> File {
    File::parse(APPROVED).unwrap()
}

/// This Friday's contract of a card, as a file names it.
fn named<'a>(file: &'a File, card: &str) -> &'a FileContract {
    file.contracts
        .iter()
        .find(|named| named.card == card && named.levels.is_some())
        .unwrap_or_else(|| panic!("the file names no contract of {card} with its levels"))
}

/// The moment the file was written, which the tests take as now.
fn now() -> u64 {
    file().written_at
}

fn world() -> World {
    let kpi = Kpi {
        id: Keypair::new().pubkey(),
    };
    let keys: Vec<Keypair> = (0..7).map(|_| Keypair::new()).collect();
    let Ok([authority, platform, attestor, house, quoter, relayer, taker]) =
        <[Keypair; 7]>::try_from(keys)
    else {
        panic!("seven keys");
    };
    // the bench's own program is the perps program: `program/kpi` is loaded beside it
    let mut svm = Svm::new(&Keypair::new().pubkey(), &authority.pubkey());
    svm.svm
        .add_program(kpi.id, &whether_kpi_tests::program_bytes())
        .expect("the program loads");
    let data = Address::find_program_address(&[kpi.id.as_ref()], &BPF_LOADER_UPGRADEABLE_ID).0;
    let mut account = svm.svm.get_account(&data).expect("the ProgramData");
    account.data[12] = 1;
    account.data[13..45].copy_from_slice(authority.pubkey().as_ref());
    svm.svm.set_account(data, account).unwrap();
    for key in [&authority, &platform, &attestor, &house, &relayer, &taker] {
        svm.airdrop(&key.pubkey(), 20 * SOL).unwrap();
    }
    let mint = Keypair::new();
    let who = platform.pubkey();
    svm.send(
        &create_mint(&who, &mint.pubkey(), &who),
        &platform,
        &[&mint],
    )
    .unwrap()
    .ok()
    .unwrap();
    let mut tokens = Vec::new();
    for (owner, amount) in [(&taker, 1_000 * USDC), (&house, 50_000 * USDC)] {
        let account = Keypair::new();
        let made = create_tokens(
            &who,
            &account.pubkey(),
            &mint.pubkey(),
            &owner.pubkey(),
            &who,
            amount,
        );
        svm.send(&made, &platform, &[&account])
            .unwrap()
            .ok()
            .unwrap();
        tokens.push(account.pubkey());
    }
    let init = kpi.initialize(
        &authority.pubkey(),
        &who,
        &[attestor.pubkey()],
        1,
        WINDOW,
        15,
        &mint.pubkey(),
        &TOKEN_PROGRAM_ID,
    );
    svm.send(&[init], &authority, &[]).unwrap().ok().unwrap();
    World {
        svm,
        kpi,
        platform,
        attestor,
        house,
        quoter,
        relayer,
        taker,
        mint: mint.pubkey(),
        taker_tokens: tokens[0],
        house_tokens: tokens[1],
    }
}

impl World {
    fn wait(&mut self, slots: u64) {
        let now = self.svm.slot().unwrap();
        self.svm.svm.warp_to_slot(now + slots);
    }

    fn pass(&mut self, file: &File) -> Did {
        attest(&mut self.svm, &self.kpi, &self.attestor, file).unwrap()
    }

    /// Passes of the attestor, a window apart, until one has nothing left to do.
    fn attest_all(&mut self, file: &File) -> Did {
        let mut all = Did::default();
        for _ in 0..40 {
            let did = self.pass(file);
            assert_eq!(did.failed, Vec::<String>::new());
            if did.idle() {
                return all;
            }
            all.posted += did.posted;
            all.finalized += did.finalized;
            all.counted += did.counted;
            all.claimed += did.claimed;
            all.refunded += did.refunded;
            all.closed += did.closed;
            self.wait(WINDOW);
        }
        panic!("the attestor never came to rest");
    }

    /// The house admitted, with a pool of 10,000 and its quoting key named.
    fn open_the_house(&mut self) {
        let (kpi, house, platform) = (self.kpi, self.house.pubkey(), self.platform.pubkey());
        let steps = [kpi.admit_maker(&platform, &house, true, &self.mint, &TOKEN_PROGRAM_ID)];
        self.svm
            .send(&steps, &self.platform, &[])
            .unwrap()
            .ok()
            .unwrap();
        let steps = [
            kpi.fund_pool(
                &house,
                &house,
                &self.house_tokens,
                &TOKEN_PROGRAM_ID,
                10_000 * USDC,
            ),
            kpi.set_quoter(&house, &self.quoter.pubkey()),
        ];
        self.svm
            .send(&steps, &self.house, &[])
            .unwrap()
            .ok()
            .unwrap();
    }

    /// The quote service, looking at the chain for every request.
    fn rfq(&self) -> Rfq {
        self.rfq_holding(0)
    }

    /// The quote service, answering the pages from one look at the chain for `hold_secs`.
    fn rfq_holding(&self, hold_secs: u64) -> Rfq {
        self.rfq_at(hold_secs, 400)
    }

    /// The quote service on a cluster whose slot is `slot_ms` milliseconds.
    fn rfq_at(&self, hold_secs: u64, slot_ms: u64) -> Rfq {
        Rfq::new(
            self.kpi,
            self.house.pubkey(),
            self.quoter.insecure_clone(),
            self.relayer.insecure_clone(),
            RfqSettings {
                prefix: "/zkpi".into(),
                network: "localnet".into(),
                quotes_per_minute: 3,
                hold_secs,
                slot_ms,
            },
            1_795_915_862_000,
        )
    }

    fn ask(&mut self, rfq: &mut Rfq, file: &File, method: &str, path: &str, body: Value) -> Value {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let request = Request {
            method: method.into(),
            path: format!("/zkpi/api/{path}"),
            query: query
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            body: if body.is_null() {
                Vec::new()
            } else {
                body.to_string().into_bytes()
            },
        };
        let response = rfq.handle(&mut self.svm, file, now(), &request);
        let mut value: Value = serde_json::from_slice(&response.body).unwrap();
        value["status"] = json!(response.status);
        value
    }

    /// The taker's signature of a prepared entry into the week's over and under on the burn,
    /// as their browser makes it.
    fn sign(&self, quote: &Value) -> String {
        self.sign_into(quote, self.contract())
    }

    /// The taker's signature of a prepared entry into `contract`.
    fn sign_into(&self, quote: &Value, contract: Address) -> String {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(quote["message"].as_str().unwrap())
            .unwrap();
        // The taker reads what they sign. The service's key pays, which is the first key of a
        // message, and the message names the program, the contract and the taker.
        assert_eq!(&bytes[4..36], self.relayer.pubkey().as_ref());
        let names = |key: Address| bytes.windows(32).any(|part| part == key.as_ref());
        assert!(names(self.kpi.id) && names(contract) && names(self.taker.pubkey()));
        let signature = self.taker.sign_message(&bytes);
        base64::engine::general_purpose::STANDARD.encode(signature.as_ref())
    }

    /// The week's over and under on the burn.
    fn contract(&self) -> Address {
        named(&file(), "SOL-BURN-7E").address(&self.kpi)
    }

    /// A quote asked for and, if it is given, signed by the taker and entered.
    fn take(&mut self, rfq: &mut Rfq, file: &File, contract: Address, side: Value, units: i64) {
        let asked = json!({"taker": self.taker.pubkey().to_string(),
                           "contract": contract.to_string(), "side": side, "units": units});
        let quote = self.ask(rfq, file, "POST", "quote", asked);
        assert_eq!(quote["status"], 200, "{quote}");
        let signature = self.sign_into(&quote, contract);
        let entered = self.ask(
            rfq,
            file,
            "POST",
            "enter",
            json!({"id": quote["id"], "signature": signature}),
        );
        assert_eq!(entered["status"], 200, "{entered}");
    }
}

/// The file with the burn observed for five more epochs at `value` each, and the averages
/// the rule gives after them.
fn with_five_more(value: i64) -> File {
    five_more(file(), value)
}

/// `file` with the burn observed for five more epochs at `value` each.
fn five_more(mut file: File, value: i64) -> File {
    let burn = file
        .indices
        .iter_mut()
        .find(|index| index.id == BURN)
        .unwrap();
    let mut last = *burn.observations.last().unwrap();
    for epoch in last.epoch + 1..=last.epoch + 5 {
        let average = step(Some(last.average), value, burn.steps).unwrap();
        last = Seen {
            epoch,
            value,
            average,
            index: average.clamp(burn.floor, burn.cap),
            inputs: [epoch as u8; 32],
        };
        burn.observations.push(last);
    }
    file.epoch = last.epoch;
    file
}

#[test]
fn the_file_is_read_whole_and_a_broken_one_is_refused() {
    let file = file();
    assert_eq!(
        (file.epoch, file.quote_units, file.quote_slots),
        (1098, 500, 150)
    );
    assert_eq!(file.indices.len(), 3);
    let burn = &file.indices[0];
    assert_eq!(
        (burn.card.as_str(), burn.id, burn.steps),
        ("SOL-REV-PERP", BURN, 7)
    );
    assert_eq!((burn.floor, burn.cap), (0, 2_400_000_000));
    let last = burn.observations.last().unwrap();
    assert_eq!(
        (last.epoch, last.value, last.average),
        (1098, 393_205_907, 427_336_257)
    );
    // Four cards, each with this Friday's contract and the next one's: the three over and
    // unders, then the range.
    let cards: Vec<(&str, u8)> = file
        .contracts
        .iter()
        .map(|named| (named.card.as_str(), named.level_count))
        .collect();
    assert_eq!(
        cards,
        [
            ("SOL-BURN-7E", 1),
            ("SOL-BURN-7E", 1),
            ("JITO-TIPS-7E", 1),
            ("JITO-TIPS-7E", 1),
            ("SOL-APY-7E", 1),
            ("SOL-APY-7E", 1),
            ("SOL-BURN-RANGE-7E", 2),
            ("SOL-BURN-RANGE-7E", 2),
        ]
    );
    // this Friday's contract on the burn, and the next one, which cannot be listed yet
    let (this, next) = (&file.contracts[0], &file.contracts[1]);
    assert_eq!(
        (this.first_epoch, this.last_epoch, this.epochs),
        (1097, 1103, 7)
    );
    assert_eq!((this.level(), this.listable), (Some(3_011_907_401), true));
    assert_eq!((this.ask(1), this.ask(0)), (Some(104_186), None));
    assert_eq!((this.approved, this.as_of), (true, Some(1098)));
    assert_eq!(
        (next.level(), next.listable, next.ask(1)),
        (None, false, None)
    );
    // The range on the burn is on the same epochs, with two levels and three sides. It is
    // proposed, as the tips and the staking return are: priced, with nothing to list and no ask.
    let range = named(&file, "SOL-BURN-RANGE-7E");
    assert_eq!(
        (range.first_epoch, range.last_epoch, range.index),
        (1097, 1103, BURN)
    );
    assert_eq!(range.levels, Some(vec![3_000_598_682, 3_053_752_522]));
    assert_eq!(range.asks, [None, None, None]);
    assert_ne!(
        range.address(&Kpi {
            id: Address::default()
        }),
        this.address(&Kpi {
            id: Address::default()
        })
    );
    for named in file
        .contracts
        .iter()
        .filter(|named| named.card != "SOL-BURN-7E")
    {
        assert!(!named.approved && !named.listable, "{}", named.card);
        assert!(named.asks.iter().all(Option::is_none), "{}", named.card);
    }
    // once the owner approves them, each has its asks: a range's by the number of the side
    let approved = approved();
    assert!(approved.contracts.iter().all(|named| named.approved));
    let range = named(&approved, "SOL-BURN-RANGE-7E");
    assert_eq!(range.asks, [None, Some(80_881), Some(90_162)]);
    assert_eq!(
        (range.ask(2), range.ask(3), range.listable),
        (Some(90_162), None, true)
    );
    let tips = named(&approved, "JITO-TIPS-7E");
    assert_eq!((tips.index, tips.level()), (2, Some(10_240_946_975)));
    assert_eq!((tips.ask(0), tips.ask(1)), (Some(773_954), Some(346_046)));
    assert_eq!(
        (
            side_name(1, 1),
            side_name(2, 1),
            side_name(2, 3),
            side_name(1, 2)
        ),
        (Some("yes"), Some("mid"), None, None)
    );
    assert_eq!((kind_name(1), kind_name(2)), ("over_under", "range"));

    let broken = |change: &dyn Fn(&mut Value)| {
        let mut raw: Value = serde_json::from_slice(FILE).unwrap();
        change(&mut raw);
        File::parse(&serde_json::to_vec(&raw).unwrap()).unwrap_err()
    };
    assert!(
        broken(&|raw| raw["indices"]["SOL-REV-PERP"]["card_sha256"] = json!("abc"))
            .contains("not a hash")
    );
    assert!(broken(&|raw| raw["indices"]["JITO-MEV-PERP"]["id"] = json!(1)).contains("one number"));
    assert!(broken(&|raw| raw["binaries"][0]["closes_at"] = json!("soon")).contains("closes_at"));
    // a contract's two ways of saying its level and its asks agree, or the file is refused
    assert!(broken(&|raw| raw["binaries"][0]["level"] = json!(5)).contains("disagree"));
    assert!(broken(&|raw| raw["binaries"][0]["asks"]["no"] = json!(5)).contains("disagree"));
    assert!(
        broken(&|raw| raw["binaries"][0]["side_asks"] = json!([null])).contains("one ask a side")
    );
    assert!(
        broken(&|raw| raw["binaries"][0]["side_asks"][1] = json!(1_000_000))
            .contains("not a price below the payout")
    );
    assert!(broken(&|raw| raw["binaries"][0]["approved"] = json!("yes")).contains("approved"));
    // a range has two rising levels and three asks, and is among the ranges
    assert!(broken(&|raw| raw["ranges"][0]["levels"] = json!([9, 9])).contains("rising"));
    assert!(broken(&|raw| raw["ranges"][0]["levels"] = json!([9])).contains("rising"));
    assert!(
        broken(&|raw| raw["ranges"][0]["side_asks"] = json!([null, null]))
            .contains("one ask a side")
    );
    assert!(broken(&|raw| raw["ranges"][0]["kind"] = json!("over_under")).contains("not a range"));
    assert!(broken(&|raw| raw["binaries"][0]["kind"] = json!("range"))
        .contains("not an over and under"));
    assert!(broken(&|raw| raw["ranges"] = json!({})).contains("not a list"));
    // and no two contracts of a file are one contract on the chain
    assert!(broken(&|raw| {
        let again = raw["ranges"][0].clone();
        raw["ranges"].as_array_mut().unwrap().push(again);
    })
    .contains("one contract on the chain"));
    assert!(broken(&|raw| {
        let rows = raw["indices"]["SOL-REV-PERP"]["observations"]
            .as_array_mut()
            .unwrap();
        rows.swap(0, 1);
    })
    .contains("not in order"));
    assert!(File::parse(b"{").is_err());
}

/// The file as it was written before a card could be a range or be proposed: an over and
/// under with `level` and `asks` and nothing more, and no `ranges`. It reads as it always did.
#[test]
fn a_file_written_before_there_were_ranges_reads_as_it_did() {
    let mut raw: Value = serde_json::from_slice(FILE).unwrap();
    raw.as_object_mut().unwrap().remove("ranges");
    let rows = raw["binaries"].as_array_mut().unwrap();
    rows.retain(|row| row["card"] == "SOL-BURN-7E");
    for row in rows.iter_mut() {
        for added in [
            "kind",
            "approved",
            "as_of",
            "levels",
            "probabilities",
            "side_asks",
        ] {
            row.as_object_mut().unwrap().remove(added);
        }
    }
    let old = File::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
    let new = file();
    assert_eq!(old.contracts.len(), 2);
    for (was, is) in old.contracts.iter().zip(&new.contracts) {
        assert_eq!((was.as_of, was.approved), (None, true));
        assert_eq!(
            FileContract {
                as_of: is.as_of,
                ..was.clone()
            },
            *is
        );
    }
    assert_eq!(old.indices, new.indices);
}

#[test]
fn the_chains_average_is_the_python_one_and_a_contract_settles_and_pays() {
    let mut w = world();
    let (kpi, file) = (w.kpi, file());
    // The platform lists each index as of epoch 1096, the eve of the contract's window, so
    // that the chain holds the two epochs of the window already observed.
    let listed = list_indices(&mut w.svm, &kpi, &w.platform, &file, Some(1096)).unwrap();
    assert_eq!(listed.len(), 3, "{listed:?}");
    assert!(
        list_indices(&mut w.svm, &kpi, &w.platform, &file, Some(1096))
            .unwrap()
            .is_empty()
    );
    // a window that began before the chain's index did could never settle: it is not listed
    let early = list_contracts(&mut w.svm, &kpi, &w.platform, &file, now(), 400).unwrap();
    assert_eq!(
        Held::read(&mut w.svm, &kpi).unwrap().contracts.len(),
        1,
        "{early:?}"
    );

    // the attestor posts 1097 and 1098 for each index, each made final after its window
    let did = w.attest_all(&file);
    assert_eq!((did.posted, did.finalized), (6, 6));
    let held = Held::read(&mut w.svm, &kpi).unwrap();
    for named in &file.indices {
        let index = held.index(named.id).unwrap();
        let last = named.observations.last().unwrap();
        // the same rule in Python and on the chain, to the last digit, on real observations
        assert_eq!(index.state.average, Some(last.average), "{}", named.card);
        assert_eq!((index.state.index, index.state.epoch), (last.index, 1098));
        assert_eq!(index.kept.of(1098), Some(last.value));
        assert_eq!(index.card, named.card_sha256);
    }
    // an attestor that is not one posts nothing
    let stranger = Keypair::new();
    assert!(attest(&mut w.svm, &kpi, &stranger, &file)
        .unwrap_err()
        .contains("not one of the program's attestors"));

    // the house quotes YES at 0.104186, and does not offer NO
    w.open_the_house();
    let mut rfq = w.rfq();
    let contract = w.contract();
    let seen = w.ask(&mut rfq, &file, "GET", "contracts", Value::Null);
    assert_eq!(seen["status"], 200);
    let row = &seen["contracts"][0];
    assert_eq!(row["contract"], contract.to_string());
    assert_eq!(
        (&row["state"], &row["level"]),
        (&json!("open"), &json!("3011.907401"))
    );
    assert_eq!(row["asks"], json!({"yes": "0.104186", "no": null}));
    assert_eq!(
        (&seen["pool"], &seen["test_tokens"]),
        (&json!("10000.000000"), &json!(true))
    );
    let wanted = |side: &str, units: i64, taker: &Keypair| {
        json!({"taker": taker.pubkey().to_string(), "contract": contract.to_string(),
               "side": side, "units": units})
    };
    let no = w.ask(
        &mut rfq,
        &file,
        "POST",
        "quote",
        wanted("no", 100, &w.taker.insecure_clone()),
    );
    assert_eq!(
        (&no["status"], &no["error"]),
        (&json!(409), &json!("no_offer"))
    );
    for (body, code) in [
        (wanted("yes", 0, &w.taker.insecure_clone()), "units"),
        (wanted("yes", 501, &w.taker.insecure_clone()), "units"),
        (wanted("maybe", 1, &w.taker.insecure_clone()), "side"),
        (wanted("yes", 1, &w.house.insecure_clone()), "taker"),
        (wanted("yes", 1, &Keypair::new()), "tokens"),
    ] {
        let refused = w.ask(&mut rfq, &file, "POST", "quote", body);
        assert_eq!(refused["error"], code, "{refused}");
    }

    // a hundred units of YES: 10.4186 to the escrow and a fee of 0.15, and the house locks
    // the rest of the hundred
    let before = (
        balance(&mut w.svm, &w.taker_tokens),
        w.svm.svm.get_balance(&w.taker.pubkey()),
    );
    let quote = w.ask(
        &mut rfq,
        &file,
        "POST",
        "quote",
        wanted("yes", 100, &w.taker.insecure_clone()),
    );
    assert_eq!(quote["status"], 200, "{quote}");
    assert_eq!(
        (&quote["price"], &quote["pays"]),
        (&json!("0.104186"), &json!("10.418600"))
    );
    assert_eq!(
        (&quote["fee"], &quote["wins"]),
        (&json!("0.150000"), &json!("100.000000"))
    );
    // a signature that is not the taker's is refused, and the quote is gone with it
    let forged = base64::engine::general_purpose::STANDARD.encode([7u8; 64]);
    let refused = w.ask(
        &mut rfq,
        &file,
        "POST",
        "enter",
        json!({"id": quote["id"], "signature": forged}),
    );
    assert_eq!(refused["error"], "signature");
    let signature = w.sign(&quote);
    let gone = w.ask(
        &mut rfq,
        &file,
        "POST",
        "enter",
        json!({"id": quote["id"], "signature": signature}),
    );
    assert_eq!(
        (&gone["status"], &gone["error"]),
        (&json!(410), &json!("gone"))
    );
    let quote = w.ask(
        &mut rfq,
        &file,
        "POST",
        "quote",
        wanted("yes", 100, &w.taker.insecure_clone()),
    );
    let signature = w.sign(&quote);
    let entered = w.ask(
        &mut rfq,
        &file,
        "POST",
        "enter",
        json!({"id": quote["id"], "signature": signature}),
    );
    assert_eq!(entered["status"], 200, "{entered}");
    assert_eq!(
        balance(&mut w.svm, &w.taker_tokens),
        before.0 - 10_418_600 - 150_000
    );
    // the service paid the fee and the rent: the taker's own lamports are untouched
    assert_eq!(w.svm.svm.get_balance(&w.taker.pubkey()), before.1);
    assert_eq!(balance(&mut w.svm, &kpi.escrow(&contract)), 100 * USDC);
    assert_eq!(
        balance(&mut w.svm, &kpi.pool(&w.house.pubkey())),
        10_000 * USDC - 89_581_400
    );
    let mine = w.ask(
        &mut rfq,
        &file,
        "GET",
        &format!("stakes?taker={}", w.taker.pubkey()),
        Value::Null,
    );
    assert_eq!(
        mine["stakes"],
        json!([{"contract": contract.to_string(), "kind": "over_under", "side": "yes",
                "side_number": 1, "units": 100, "paid": "10.418600", "state": "open"}])
    );
    // no more quotes in a minute than the service is set to give
    let third = w.ask(
        &mut rfq,
        &file,
        "POST",
        "quote",
        wanted("yes", 1, &w.taker.insecure_clone()),
    );
    assert_eq!(third["status"], 200);
    let busy = w.ask(
        &mut rfq,
        &file,
        "POST",
        "quote",
        wanted("yes", 1, &w.taker.insecure_clone()),
    );
    assert_eq!(
        (&busy["status"], &busy["error"]),
        (&json!(429), &json!("busy"))
    );

    // The burn runs at 600 SOL an epoch for the five epochs left, so the seven sum past the
    // level. The attestor posts each, counts it into the contract, and pays the stake.
    let later = with_five_more(600_000_000);
    let first = w.pass(&later);
    assert_eq!((first.posted, first.failed.len()), (1, 0), "{first:?}");
    // the house's price was made before that epoch: on a file older than the chain's index
    // it does not quote
    let asked = wanted("yes", 1, &w.taker.insecure_clone());
    let stale = w.ask(&mut w.rfq(), &file, "POST", "quote", asked);
    assert_eq!(stale["error"], "stale", "{stale}");
    w.wait(WINDOW);
    let did = w.attest_all(&later);
    assert_eq!((did.posted, did.finalized), (4, 5));
    assert!(
        did.counted >= 1 && did.claimed == 1 && did.refunded == 0,
        "{did:?}"
    );
    let held = Held::read(&mut w.svm, &kpi).unwrap();
    let state = held.contract(&contract).unwrap().state;
    assert!(state.settled && state.outcome == 1 && state.open_units == 0);
    // the two epochs the file observed and the five at 600
    let observed: i64 = file.indices[0]
        .observations
        .iter()
        .filter(|row| row.epoch >= 1097)
        .map(|row| row.value)
        .sum();
    assert_eq!(state.sum, observed + 5 * 600_000_000);
    assert!(held.stakes.is_empty());
    // YES was right: the taker has the hundred, and the escrow is empty
    assert_eq!(
        balance(&mut w.svm, &w.taker_tokens),
        before.0 - 10_418_600 - 150_000 + 100 * USDC
    );
    assert_eq!(balance(&mut w.svm, &kpi.escrow(&contract)), 0);
    let chain_average = held.index(BURN).unwrap().state.average;
    let file_average = later.indices[0].observations.last().unwrap().average;
    assert_eq!(chain_average, Some(file_average));
    // the record of the quote that was taken was closed on the way, once its last slot had
    // passed, and its rent went back to the service that paid it
    assert_eq!(did.closed, 1, "{did:?}");
    assert!(Held::read(&mut w.svm, &kpi).unwrap().used.is_empty());
}

#[test]
fn a_contract_whose_epochs_are_not_all_posted_pays_each_side_back() {
    let mut w = world();
    let (kpi, file) = (w.kpi, file());
    list_indices(&mut w.svm, &kpi, &w.platform, &file, Some(1096)).unwrap();
    w.attest_all(&file);
    let said = list_contracts(&mut w.svm, &kpi, &w.platform, &file, now(), 400).unwrap();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("listed at") && said[0].contains("3011907401"));
    // listed once: the same file again lists nothing
    assert!(
        list_contracts(&mut w.svm, &kpi, &w.platform, &file, now(), 400)
            .unwrap()
            .is_empty()
    );
    let contract = w.contract();
    let held = Held::read(&mut w.svm, &kpi).unwrap();
    let state = held.contract(&contract).unwrap().state;
    let slot = w.svm.slot().unwrap();
    // the file's moments as slots of 400 milliseconds from now
    let named = &file.contracts[0];
    let slots = |moment: u64| (moment - now()) * 1_000 / 400;
    assert!(state.close_slot.abs_diff(slot + slots(named.closes_at)) < 10);
    assert!(
        state
            .timeout_slot
            .abs_diff(slot + slots(named.times_out_at))
            < 10
    );
    assert_eq!(
        (state.first_epoch, state.epochs, state.levels[0]),
        (1097, 7, 3_011_907_401)
    );

    w.open_the_house();
    let mut rfq = w.rfq();
    let before = balance(&mut w.svm, &w.taker_tokens);
    let body = json!({"taker": w.taker.pubkey().to_string(), "contract": contract.to_string(),
                      "side": "yes", "units": 40});
    let quote = w.ask(&mut rfq, &file, "POST", "quote", body);
    let signature = w.sign(&quote);
    let entered = w.ask(
        &mut rfq,
        &file,
        "POST",
        "enter",
        json!({"id": quote["id"], "signature": signature}),
    );
    assert_eq!(entered["status"], 200, "{entered}");

    // The two observed epochs are counted, and no more are ever posted. Entries stop at the
    // close, and at the time-out the attestor pays each side back what it put in.
    let did = w.attest_all(&file);
    assert_eq!(
        (did.counted, did.claimed, did.refunded),
        (1, 0, 0),
        "{did:?}"
    );
    w.svm.svm.warp_to_slot(state.close_slot);
    let closed = w.ask(&mut rfq, &file, "GET", "contracts", Value::Null);
    assert_eq!(closed["contracts"][0]["state"], "closed");
    assert_eq!(
        closed["contracts"][0]["asks"],
        json!({"yes": null, "no": null})
    );
    w.svm.svm.warp_to_slot(state.timeout_slot);
    let did = w.pass(&file);
    assert_eq!((did.refunded, did.failed.len()), (1, 0), "{did:?}");
    // the taker is out the fee alone, and the house nothing
    assert_eq!(balance(&mut w.svm, &w.taker_tokens), before - 60_000);
    assert_eq!(
        balance(&mut w.svm, &kpi.pool(&w.house.pubkey())),
        10_000 * USDC
    );
    assert_eq!(balance(&mut w.svm, &kpi.escrow(&contract)), 0);
    let after = w.ask(&mut rfq, &file, "GET", "contracts", Value::Null);
    assert_eq!(after["contracts"][0]["state"], "pays back");
}

#[test]
fn an_average_that_is_not_the_files_stops_the_attestor_for_that_index() {
    let mut w = world();
    let (kpi, mut file) = (w.kpi, file());
    list_indices(&mut w.svm, &kpi, &w.platform, &file, Some(1097)).unwrap();
    // a file whose average for the epoch the chain stands at is another number
    let burn = &mut file.indices[0];
    let at = burn
        .observations
        .iter()
        .position(|row| row.epoch == 1097)
        .unwrap();
    burn.observations[at].average += 1;
    let did = w.pass(&file);
    assert_eq!(did.posted, 2, "the other two indices go on");
    assert_eq!(did.failed.len(), 1);
    assert!(
        did.failed[0].contains("SOL-REV-PERP epoch 1097"),
        "{:?}",
        did.failed
    );
    let held = Held::read(&mut w.svm, &kpi).unwrap();
    assert_eq!(held.index(BURN).unwrap().state.epoch, 1097);
    // an index the chain holds under another collar is said, and left as it is
    file.indices[0].cap += 1;
    let said = list_indices(&mut w.svm, &kpi, &w.platform, &file, None).unwrap();
    assert_eq!(said.len(), 1);
    assert!(said[0].contains("another card, collar or step"));
}

/// A quote as a taker's page is given it, kept for the page's own tests
/// (`site/test/zkpi-model.test.mjs`): the message, and who and what it names. Run with
/// `WRITE_FIXTURES=1` to write it again. Its keys are this test's, made here and gone with it.
#[test]
fn the_entry_a_takers_page_checks_before_it_signs() {
    let mut w = world();
    let (kpi, file) = (w.kpi, file());
    list_indices(&mut w.svm, &kpi, &w.platform, &file, Some(1096)).unwrap();
    w.attest_all(&file);
    list_contracts(&mut w.svm, &kpi, &w.platform, &file, now(), 400).unwrap();
    w.open_the_house();
    let mut rfq = w.rfq();
    let contract = w.contract();
    let seen = w.ask(&mut rfq, &file, "GET", "contracts", Value::Null);
    assert_eq!(seen["program"], kpi.id.to_string());
    assert_eq!(seen["relayer"], w.relayer.pubkey().to_string());
    assert_eq!(seen["maker"], w.house.pubkey().to_string());
    // and what it tells a visitor of how long a quote waits and how a value becomes final
    assert_eq!(
        (&seen["quote_secs"], &seen["window_slots"], &seen["fee_bps"]),
        (&json!(60), &json!(WINDOW), &json!(15))
    );
    assert_eq!(seen["attestors"], json!({"needed": 1, "of": 1}));
    // The chain takes a quote for the file's 150 slots. A page counts down the seconds that
    // is on this cluster, and never more than the service keeps a prepared entry: 60 at 400
    // milliseconds a slot, 36 at devnet's 240 on 28 November 2026, 15 on a localnet's 100.
    for (slot_ms, seconds) in [(400, 60), (240, 36), (100, 15), (1_000, 60), (1, 1)] {
        let mut other = w.rfq_at(0, slot_ms);
        let seen = w.ask(&mut other, &file, "GET", "contracts", Value::Null);
        assert_eq!(seen["quote_secs"], json!(seconds), "{slot_ms}");
    }
    let asked = json!({"taker": w.taker.pubkey().to_string(), "contract": contract.to_string(),
                       "side": "yes", "units": 100});
    let quote = w.ask(&mut rfq, &file, "POST", "quote", asked.clone());
    assert_eq!(quote["status"], 200, "{quote}");
    let kept = json!({
        "program": seen["program"], "relayer": seen["relayer"], "maker": seen["maker"],
        "taker": asked["taker"], "contract": asked["contract"],
        "asked": {"side": "yes", "units": 100},
        "quote": quote,
        "signature": w.sign(&quote),
    });
    if std::env::var_os("WRITE_FIXTURES").is_some() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../site/test/fixtures/zkpi-entry.json"
        );
        std::fs::write(path, serde_json::to_string_pretty(&kept).unwrap() + "\n").unwrap();
    }
    // the kept one has the shape of this one
    let held: Value =
        serde_json::from_str(include_str!("../../../site/test/fixtures/zkpi-entry.json")).unwrap();
    let names =
        |value: &Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(names(&held), names(&kept));
    assert_eq!(names(&held["quote"]), names(&kept["quote"]));
    for name in [
        "price",
        "pays",
        "fee",
        "wins",
        "units",
        "side",
        "side_number",
    ] {
        assert_eq!(held["quote"][name], kept["quote"][name], "{name}");
    }
}

#[test]
fn the_pages_are_answered_from_one_reading_until_the_chain_moves() {
    let mut w = world();
    let (kpi, file) = (w.kpi, file());
    list_indices(&mut w.svm, &kpi, &w.platform, &file, Some(1096)).unwrap();
    w.attest_all(&file);
    list_contracts(&mut w.svm, &kpi, &w.platform, &file, now(), 400).unwrap();
    w.open_the_house();
    let mut rfq = w.rfq_holding(20);
    let (contract, taker) = (w.contract(), w.taker.insecure_clone());
    let request = |method: &str, name: &str, body: Value| Request {
        method: method.into(),
        path: format!("/zkpi/api/{name}"),
        query: [("taker".to_string(), taker.pubkey().to_string())].into(),
        body: if body.is_null() {
            Vec::new()
        } else {
            body.to_string().into_bytes()
        },
    };
    let read = |rfq: &mut Rfq, chain: &mut Counting, at: u64, name: &str| -> Value {
        let response = rfq.handle(chain, &file, at, &request("GET", name, Value::Null));
        assert_eq!(response.status, 200);
        serde_json::from_slice(&response.body).unwrap()
    };
    let everything = ["newest", "slot", "owned", "account"];
    let mut chain = Counting::new(&mut w.svm);

    // the first page reads the chain: its newest transaction, its slot, every account of the
    // program and the house's pool
    let first = read(&mut rfq, &mut chain, now(), "contracts");
    assert_eq!(chain.take(), everything);
    // and the pages after it, for twenty seconds, ask the chain nothing
    for at in [now(), now() + 7, now() + 19] {
        assert_eq!(read(&mut rfq, &mut chain, at, "contracts"), first);
        assert_eq!(
            read(&mut rfq, &mut chain, at, "stakes")["stakes"],
            json!([])
        );
    }
    assert!(chain.take().is_empty());
    // then one look: nothing has named the program since, so no account is read again
    assert_eq!(read(&mut rfq, &mut chain, now() + 20, "contracts"), first);
    assert_eq!(chain.take(), ["newest", "slot"]);

    // an entry lands, and the next page is answered from a new reading though the twenty
    // seconds are not over
    let asked = json!({"taker": taker.pubkey().to_string(), "contract": contract.to_string(),
                       "side": "yes", "units": 100});
    let response = rfq.handle(
        &mut chain,
        &file,
        now() + 21,
        &request("POST", "quote", asked),
    );
    assert_eq!(response.status, 200);
    let quote: Value = serde_json::from_slice(&response.body).unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(quote["message"].as_str().unwrap())
        .unwrap();
    let signature =
        base64::engine::general_purpose::STANDARD.encode(taker.sign_message(&bytes).as_ref());
    let sent = json!({"id": quote["id"], "signature": signature});
    let response = rfq.handle(
        &mut chain,
        &file,
        now() + 22,
        &request("POST", "enter", sent),
    );
    assert_eq!(response.status, 200, "{:?}", response.body);
    chain.take();
    let after = read(&mut rfq, &mut chain, now() + 23, "contracts");
    assert_eq!(chain.take(), everything);
    assert_eq!(after["contracts"][0]["open_units"], 100);
    let stakes = read(&mut rfq, &mut chain, now() + 23, "stakes");
    assert_eq!(stakes["stakes"][0]["units"], 100);
    assert!(chain.take().is_empty());

    // a reading is kept ten minutes at most, whatever the chain says of its newest
    // transaction: tokens can reach the pool with no transaction that names the program
    read(&mut rfq, &mut chain, now() + 23 + 599, "contracts");
    assert_eq!(chain.take(), ["newest", "slot"]);
    read(&mut rfq, &mut chain, now() + 23 + 599 + 20, "contracts");
    assert_eq!(chain.take(), everything);
}

/// The house's pool, in the mint's smallest unit.
fn pool(w: &mut World) -> i64 {
    let address = w.kpi.pool(&w.house.pubkey());
    balance(&mut w.svm, &address)
}

#[test]
fn a_range_of_three_from_its_listing_to_its_claim() {
    let mut w = world();
    let (kpi, file) = (w.kpi, approved());
    list_indices(&mut w.svm, &kpi, &w.platform, &file, Some(1096)).unwrap();
    w.attest_all(&file);
    // every approved card's contract of this Friday is listed: three over and unders, each on
    // its own index, and the range with its two levels
    let said = list_contracts(&mut w.svm, &kpi, &w.platform, &file, now(), 400).unwrap();
    assert_eq!(said.len(), 4, "{said:?}");
    assert!(said[3].starts_with("SOL-BURN-RANGE-7E epochs 1097 to 1103: listed at"));
    assert!(said[3].ends_with("with levels 3000598682 and 3053752522"));
    assert!(said[1].contains("JITO-TIPS-7E") && said[1].ends_with("with level 10240946975"));
    assert!(
        list_contracts(&mut w.svm, &kpi, &w.platform, &file, now(), 400)
            .unwrap()
            .is_empty()
    );
    let range = named(&file, "SOL-BURN-RANGE-7E").address(&kpi);
    // the range and the over and under on the same index and epochs are two contracts
    assert_ne!(range, w.contract());
    let held = Held::read(&mut w.svm, &kpi).unwrap();
    assert_eq!(held.contracts.len(), 4);
    let state = held.contract(&range).unwrap().state;
    assert_eq!(
        (state.level_count, state.levels, state.sides()),
        (2, [3_000_598_682, 3_053_752_522], 3)
    );
    assert_eq!((state.first_epoch, state.epochs), (1097, 7));
    for card in ["JITO-TIPS-7E", "SOL-APY-7E"] {
        let listed = named(&file, card);
        let state = held.contract(&listed.address(&kpi)).unwrap().state;
        assert_eq!(
            (state.level_count, Some(state.levels[0])),
            (1, listed.level()),
            "{card}"
        );
    }

    // the board is told every contract with its sides: a range's three, each with its number,
    // its name and what the house offers it at
    w.open_the_house();
    let mut rfq = w.rfq();
    let seen = w.ask(&mut rfq, &file, "GET", "contracts", Value::Null);
    let rows = seen["contracts"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    let row = |address: Address| {
        rows.iter()
            .find(|row| row["contract"] == address.to_string())
            .unwrap()
            .clone()
    };
    let shown = row(range);
    assert_eq!(
        (&shown["card"], &shown["kind"], &shown["state"]),
        (&json!("SOL-BURN-RANGE-7E"), &json!("range"), &json!("open"))
    );
    assert_eq!(shown["levels"], json!(["3000.598682", "3053.752522"]));
    assert_eq!(
        shown["sides"],
        json!([
            {"side": 0, "name": "low", "ask": null},
            {"side": 1, "name": "mid", "ask": "0.080881"},
            {"side": 2, "name": "high", "ask": "0.090162"},
        ])
    );
    // a range has no YES and no NO
    assert_eq!(shown["asks"], json!({"yes": null, "no": null}));
    assert_eq!(shown["outcome_side"], Value::Null);
    // an over and under has its two sides both ways, as it always had them
    let burn = row(w.contract());
    assert_eq!(
        (&burn["kind"], &burn["levels"], &burn["level"]),
        (
            &json!("over_under"),
            &json!(["3011.907401"]),
            &json!("3011.907401")
        )
    );
    assert_eq!(burn["asks"], json!({"yes": "0.104186", "no": null}));
    assert_eq!(
        burn["sides"],
        json!([
            {"side": 0, "name": "no", "ask": null},
            {"side": 1, "name": "yes", "ask": "0.104186"},
        ])
    );
    let tips = row(named(&file, "JITO-TIPS-7E").address(&kpi));
    assert_eq!(
        (&tips["card"], &tips["index"], &tips["asks"]),
        (
            &json!("JITO-TIPS-7E"),
            &json!(2),
            &json!({"yes": "0.346046", "no": "0.773954"})
        )
    );

    // a side is asked for by its name or its number, and only a side the contract has
    let taker = w.taker.pubkey().to_string();
    let wanted = |side: Value, units: i64| json!({"taker": taker, "contract": range.to_string(), "side": side, "units": units});
    for (side, status, code) in [
        (json!("yes"), 400, "side"),
        (json!("no"), 400, "side"),
        (json!(3), 400, "side"),
        (json!(-1), 400, "side"),
        (json!("middle"), 400, "side"),
        (json!(1.5), 400, "side"),
        (json!("low"), 409, "no_offer"),
        (json!(0), 409, "no_offer"),
    ] {
        let refused = w.ask(&mut rfq, &file, "POST", "quote", wanted(side.clone(), 10));
        assert_eq!(
            (&refused["status"], &refused["error"]),
            (&json!(status), &json!(code)),
            "{side}: {refused}"
        );
    }
    // and a range's side is not a side of an over and under
    let on_burn = json!({"taker": w.taker.pubkey().to_string(),
                         "contract": w.contract().to_string(), "side": "mid", "units": 10});
    assert_eq!(
        w.ask(&mut rfq, &file, "POST", "quote", on_burn.clone())["error"],
        "side"
    );
    let mut by_number = on_burn;
    by_number["side"] = json!(2);
    assert_eq!(
        w.ask(&mut rfq, &file, "POST", "quote", by_number)["error"],
        "side"
    );

    // a hundred of MID by its name: 8.0881 to the escrow and a fee of 0.15
    let before = (balance(&mut w.svm, &w.taker_tokens), pool(&mut w));
    let quote = w.ask(&mut rfq, &file, "POST", "quote", wanted(json!("mid"), 100));
    assert_eq!(quote["status"], 200, "{quote}");
    assert_eq!(
        (&quote["side"], &quote["side_number"], &quote["price"]),
        (&json!("mid"), &json!(1), &json!("0.080881"))
    );
    assert_eq!(
        (&quote["pays"], &quote["fee"], &quote["wins"]),
        (&json!("8.088100"), &json!("0.150000"), &json!("100.000000"))
    );
    let signature = w.sign_into(&quote, range);
    // The quote as a taker's page is given it, kept for the page's own tests
    // (`site/test/zkpi-model.test.mjs`). Run with `WRITE_FIXTURES=1` to write it again. Its
    // keys are this test's, made here and gone with it.
    let kept = json!({
        "program": seen["program"], "relayer": seen["relayer"], "maker": seen["maker"],
        "taker": w.taker.pubkey().to_string(), "contract": range.to_string(),
        "asked": {"side": "mid", "units": 100},
        "quote": quote,
        "signature": signature,
    });
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../site/test/fixtures/zkpi-range-entry.json"
    );
    if std::env::var_os("WRITE_FIXTURES").is_some() {
        std::fs::write(path, serde_json::to_string_pretty(&kept).unwrap() + "\n").unwrap();
    }
    // the kept one is of this quote: the same figures, under the same names
    let on_file: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let names =
        |value: &Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(names(&on_file), names(&kept));
    assert_eq!(names(&on_file["quote"]), names(&kept["quote"]));
    for name in [
        "price",
        "pays",
        "fee",
        "wins",
        "units",
        "side",
        "side_number",
    ] {
        assert_eq!(on_file["quote"][name], kept["quote"][name], "{name}");
    }
    let entered = w.ask(
        &mut rfq,
        &file,
        "POST",
        "enter",
        json!({"id": quote["id"], "signature": signature}),
    );
    assert_eq!(entered["status"], 200, "{entered}");
    // fifty of HIGH by its number: 4.5081 and a fee of 0.075
    w.take(&mut rfq, &file, range, json!(2), 50);
    assert_eq!(
        balance(&mut w.svm, &w.taker_tokens),
        before.0 - 8_088_100 - 150_000 - 4_508_100 - 75_000
    );
    // each unit is backed by one whole test USDC: the house locks the rest of each
    assert_eq!(balance(&mut w.svm, &kpi.escrow(&range)), 150 * USDC);
    assert_eq!(pool(&mut w), before.1 - 91_911_900 - 45_491_900);
    let mine = w.ask(
        &mut rfq,
        &file,
        "GET",
        &format!("stakes?taker={}", w.taker.pubkey()),
        Value::Null,
    );
    assert_eq!(
        mine["stakes"],
        json!([
            {"contract": range.to_string(), "kind": "range", "side": "mid", "side_number": 1,
             "units": 100, "paid": "8.088100", "state": "open"},
            {"contract": range.to_string(), "kind": "range", "side": "high", "side_number": 2,
             "units": 50, "paid": "4.508100", "state": "open"},
        ])
    );
    let shown = w.ask(&mut rfq, &file, "GET", "contracts", Value::Null);
    let open: Vec<&Value> = shown["contracts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["open_units"] != 0)
        .collect();
    assert_eq!(open.len(), 1);
    assert_eq!(
        (&open[0]["contract"], &open[0]["open_units"]),
        (&json!(range.to_string()), &json!(150))
    );

    // The burn runs at 445 SOL an epoch for the five epochs left: the seven sum to 3,025.49,
    // between the two levels. MID is paid, and HIGH is not.
    let later = five_more(approved(), 445_000_000);
    let did = w.attest_all(&later);
    assert_eq!((did.posted, did.finalized), (5, 5), "{did:?}");
    assert_eq!((did.claimed, did.refunded), (2, 0), "{did:?}");
    let held = Held::read(&mut w.svm, &kpi).unwrap();
    let state = held.contract(&range).unwrap().state;
    let observed: i64 = file.indices[0]
        .observations
        .iter()
        .filter(|row| row.epoch >= 1097)
        .map(|row| row.value)
        .sum();
    assert_eq!(state.sum, observed + 5 * 445_000_000);
    assert!(state.levels[0] <= state.sum && state.sum < state.levels[1]);
    assert!(state.settled && state.outcome == 1 && state.open_units == 0);
    // the over and under on the same epochs settled on the same sum, which is above its
    // level, the median that lies between the range's two
    let burn = held.contract(&w.contract()).unwrap().state;
    assert!(burn.settled && burn.outcome == 1 && burn.sum == state.sum);
    assert!(state.levels[0] < burn.levels[0] && burn.levels[0] < state.levels[1]);
    assert!(held.stakes.is_empty());
    // the taker has the hundred of MID, and the fifty of HIGH went to the house
    assert_eq!(
        balance(&mut w.svm, &w.taker_tokens),
        before.0 - 8_088_100 - 150_000 - 4_508_100 - 75_000 + 100 * USDC
    );
    assert_eq!(pool(&mut w), before.1 - 91_911_900 - 45_491_900 + 50 * USDC);
    assert_eq!(balance(&mut w.svm, &kpi.escrow(&range)), 0);
    let after = w.ask(&mut w.rfq(), &later, "GET", "contracts", Value::Null);
    let settled = after["contracts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["contract"] == range.to_string())
        .unwrap();
    assert_eq!(
        (
            &settled["state"],
            &settled["outcome"],
            &settled["outcome_side"]
        ),
        (&json!("settled"), &json!("mid"), &json!(1))
    );
    assert_eq!(settled["sides"][1]["ask"], Value::Null);
}

#[test]
fn a_range_that_does_not_settle_pays_each_side_back() {
    let mut w = world();
    let (kpi, file) = (w.kpi, approved());
    list_indices(&mut w.svm, &kpi, &w.platform, &file, Some(1096)).unwrap();
    w.attest_all(&file);
    list_contracts(&mut w.svm, &kpi, &w.platform, &file, now(), 400).unwrap();
    let range = named(&file, "SOL-BURN-RANGE-7E").address(&kpi);
    w.open_the_house();
    let mut rfq = w.rfq();
    let before = (balance(&mut w.svm, &w.taker_tokens), pool(&mut w));
    w.take(&mut rfq, &file, range, json!("high"), 40);
    // no more epochs are ever posted: at the time-out each side has back what it put in
    w.attest_all(&file);
    let state = Held::read(&mut w.svm, &kpi)
        .unwrap()
        .contract(&range)
        .unwrap()
        .state;
    w.svm.svm.warp_to_slot(state.timeout_slot);
    let did = w.pass(&file);
    assert_eq!((did.refunded, did.failed.len()), (1, 0), "{did:?}");
    // the taker is out the fee alone, and the house nothing
    assert_eq!(balance(&mut w.svm, &w.taker_tokens), before.0 - 60_000);
    assert_eq!(pool(&mut w), before.1);
    let after = w.ask(&mut rfq, &file, "GET", "contracts", Value::Null);
    let row = after["contracts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["contract"] == range.to_string())
        .unwrap();
    assert_eq!(
        (&row["state"], &row["outcome"], &row["outcome_side"]),
        (&json!("pays back"), &Value::Null, &Value::Null)
    );
}

#[test]
fn a_contract_of_a_card_that_is_not_approved_is_not_listed_and_not_quoted() {
    let mut w = world();
    let (kpi, file) = (w.kpi, file());
    list_indices(&mut w.svm, &kpi, &w.platform, &file, Some(1096)).unwrap();
    w.attest_all(&file);
    // of the four cards' contracts the file names, the one approved card's is listed
    let said = list_contracts(&mut w.svm, &kpi, &w.platform, &file, now(), 400).unwrap();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("SOL-BURN-7E epochs 1097 to 1103: listed at"));
    let held = Held::read(&mut w.svm, &kpi).unwrap();
    assert_eq!(held.contracts.len(), 1);
    assert_eq!(held.contracts[0].0, w.contract());

    // A file that says a proposed contract may be listed and gives it asks is still a file
    // of a proposed contract: the mark alone stops the listing.
    let mut raw: Value = serde_json::from_slice(APPROVED).unwrap();
    for list in ["binaries", "ranges"] {
        for row in raw[list].as_array_mut().unwrap() {
            if row["card"] != "SOL-BURN-7E" {
                row["approved"] = json!(false);
            }
        }
    }
    let marked = File::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
    let range = named(&marked, "SOL-BURN-RANGE-7E");
    assert!(range.listable && range.ask(1).is_some() && !range.approved);
    assert!(
        list_contracts(&mut w.svm, &kpi, &w.platform, &marked, now(), 400)
            .unwrap()
            .is_empty()
    );
    assert_eq!(Held::read(&mut w.svm, &kpi).unwrap().contracts.len(), 1);

    // Say the range were on the chain all the same, listed by the platform's own hand. The
    // house's service shows it with no price and quotes no side of it, from the plain file
    // and from the marked one.
    let (address, levels) = (range.address(&kpi), range.levels.clone().unwrap());
    let slot = w.svm.slot().unwrap();
    let step = kpi.list_contract(
        &w.platform.pubkey(),
        range.index,
        range.first_epoch,
        range.epochs,
        &levels,
        (slot + 100_000, slot + 200_000),
        &w.mint,
        &TOKEN_PROGRAM_ID,
    );
    w.svm.send(&[step], &w.platform, &[]).unwrap().ok().unwrap();
    w.open_the_house();
    for given in [&file, &marked] {
        let mut rfq = w.rfq();
        let seen = w.ask(&mut rfq, given, "GET", "contracts", Value::Null);
        let rows = seen["contracts"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let row = rows
            .iter()
            .find(|row| row["contract"] == address.to_string())
            .unwrap();
        assert_eq!(
            (&row["kind"], &row["state"]),
            (&json!("range"), &json!("open"))
        );
        for side in row["sides"].as_array().unwrap() {
            assert_eq!(side["ask"], Value::Null, "{side}");
        }
        for side in [json!("low"), json!("mid"), json!("high"), json!(1)] {
            let asked = json!({"taker": w.taker.pubkey().to_string(),
                               "contract": address.to_string(), "side": side, "units": 10});
            let refused = w.ask(&mut rfq, given, "POST", "quote", asked);
            assert_eq!(
                (&refused["status"], &refused["error"]),
                (&json!(409), &json!("no_offer")),
                "{refused}"
            );
        }
        // the approved card beside it is quoted as ever
        let burn = rows
            .iter()
            .find(|row| row["contract"] == w.contract().to_string())
            .unwrap();
        assert_eq!(burn["asks"], json!({"yes": "0.104186", "no": null}));
    }
    assert!(Held::read(&mut w.svm, &kpi).unwrap().stakes.is_empty());
}

// ─── options: chains of slopes ───────────────────────────────────────────────

/// The file as it is once the owner has approved the two cards of options as well
/// (`tests/test_zkpi_option.py` holds it to the Python that writes it).
const OPTIONS: &[u8] = include_bytes!("../../../tests/fixtures/zkpi/onchain_options.json");
/// The index of the tips, which the first card of options is on.
const TIPS: u16 = 2;
/// The numbers of four contracts of this Friday's chain on the tips, whose strikes are means
/// of 1,080 to 2,160 SOL an epoch by 180: the call and the put struck at 1,620, the call
/// struck at 2,160 and the call struck at 1,080.
const CALL_1620: u8 = 6;
const PUT_1620: u8 = 7;
const CALL_2160: u8 = 12;
const CALL_1080: u8 = 0;
/// The most a legacy transaction of Solana may be, in bytes.
const PACKET: usize = 1232;

fn with_options() -> File {
    File::parse(OPTIONS).unwrap()
}

/// This Friday's option of the tips with this number, as a file names it.
fn option_named(file: &File, number: u8) -> &FileContract {
    file.options
        .iter()
        .find(|named| named.index == TIPS && named.last_epoch == 1103 && named.number == number)
        .unwrap_or_else(|| panic!("the file names no option {number} of this Friday's tips"))
}

/// `file` with one index observed for five more epochs at `value` each.
fn five_more_of(mut file: File, id: u16, value: i64) -> File {
    let index = file
        .indices
        .iter_mut()
        .find(|index| index.id == id)
        .unwrap();
    let mut last = *index.observations.last().unwrap();
    for epoch in last.epoch + 1..=last.epoch + 5 {
        let average = step(Some(last.average), value, index.steps).unwrap();
        last = Seen {
            epoch,
            value,
            average,
            index: average.clamp(index.floor, index.cap),
            inputs: [epoch as u8; 32],
        };
        index.observations.push(last);
    }
    file.epoch = file.epoch.max(last.epoch);
    file
}

/// What the tips of the two observed epochs of this Friday's window come to.
fn tips_observed(file: &File) -> i64 {
    file.indices
        .iter()
        .find(|index| index.id == TIPS)
        .unwrap()
        .observations
        .iter()
        .filter(|row| row.epoch >= 1097)
        .map(|row| row.value)
        .sum()
}

/// The high side's part of `units` of the slope from `low` to `high` at `value`, worked out
/// here and not by the program's rule: the whole escrow times how far the value is up the
/// slope, rounded down.
fn high_part(units: i64, value: i64, low: i64, high: i64) -> i64 {
    let above = i128::from(value.clamp(low, high) - low);
    (i128::from(units) * 1_000_000 * above / i128::from(high - low)) as i64
}

impl World {
    /// The indices listed from the eve of this Friday's window and posted, every contract
    /// and every option of `file` listed, and the house open.
    fn with_chains(&mut self, file: &File) -> Vec<String> {
        let kpi = self.kpi;
        list_indices(&mut self.svm, &kpi, &self.platform, file, Some(1096)).unwrap();
        self.attest_all(file);
        let said = list_contracts(&mut self.svm, &kpi, &self.platform, file, now(), 400).unwrap();
        self.open_the_house();
        said
    }

    /// The quote service with room for every quote a test asks for.
    fn rfq_for_many(&self) -> Rfq {
        Rfq::new(
            self.kpi,
            self.house.pubkey(),
            self.quoter.insecure_clone(),
            self.relayer.insecure_clone(),
            RfqSettings {
                prefix: "/zkpi".into(),
                network: "localnet".into(),
                quotes_per_minute: 100,
                hold_secs: 0,
                slot_ms: 400,
            },
            1_795_915_862_000,
        )
    }

    /// The row of `/api/options` for the contract at `address`.
    fn option_row(&mut self, rfq: &mut Rfq, file: &File, address: Address) -> Value {
        let seen = self.ask(rfq, file, "GET", "options", Value::Null);
        assert_eq!(seen["status"], 200, "{seen}");
        seen["options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["contract"] == address.to_string())
            .unwrap_or_else(|| panic!("no option at {address}"))
            .clone()
    }

    /// What the taker holds, as `/api/stakes` says it.
    fn held_by_taker(&mut self, rfq: &mut Rfq, file: &File) -> Vec<Value> {
        let path = format!("stakes?taker={}", self.taker.pubkey());
        self.ask(rfq, file, "GET", &path, Value::Null)["stakes"]
            .as_array()
            .unwrap()
            .clone()
    }
}

#[test]
fn the_files_options_are_read_as_slopes_and_a_broken_one_is_refused() {
    let file = with_options();
    // the contracts by levels are what they were, and the options are beside them
    assert_eq!(file.contracts, approved().contracts);
    assert_eq!(file.options.len(), 2 * 3 * 14);
    assert_eq!(file.named().count(), 8 + 84);
    let kpi = Kpi {
        id: Address::default(),
    };
    let mut places = std::collections::BTreeSet::new();
    for named in &file.options {
        assert_eq!((named.kind, named.level_count), (Kind::Slope, 2));
        assert!(named.approved && named.listable && named.asks.len() == 2);
        let levels = named.levels.clone().unwrap();
        assert!(0 <= levels[0] && levels[0] < levels[1]);
        // a call is the even number of its strike and a put the odd one
        let option = named.option().unwrap();
        assert_eq!(option, OptionKind::of(named.number));
        assert_eq!(
            option.name(),
            if named.number % 2 == 0 { "call" } else { "put" }
        );
        assert!(
            places.insert(named.address(&kpi)),
            "two options at one address"
        );
        assert_eq!(
            named.address(&kpi),
            kpi.contract_as(named.index, named.last_epoch, 2, Kind::Slope, named.number)
        );
    }
    // no option is at the address of a contract by levels, a range with its two levels least
    for named in &file.contracts {
        assert_eq!(named.option(), None);
        assert!(!places.contains(&named.address(&kpi)));
    }
    let call = option_named(&file, CALL_1620);
    assert_eq!(
        (
            call.card.as_str(),
            call.first_epoch,
            call.epochs,
            call.as_of
        ),
        ("JITO-TIPS-OPT-7E", 1097, 7, Some(1098))
    );
    assert_eq!(call.levels, Some(vec![11_340_000_000, 16_380_000_000]));
    // the low side, which writes the call, is too sure to be offered: the call is at 0.085747
    assert_eq!(call.asks, [None, Some(85_747)]);
    let put = option_named(&file, PUT_1620);
    assert_eq!(put.levels, Some(vec![6_300_000_000, 11_340_000_000]));
    assert_eq!(put.asks, [Some(450_278), Some(669_722)]);
    assert_eq!((OptionKind::Call.side(), OptionKind::Put.side()), (1, 0));
    assert_eq!(OptionKind::Call.strike(&[5, 9]), 5);
    assert_eq!(OptionKind::Put.strike(&[5, 9]), 9);
    // the far chain is the one of the Friday four weeks on, with the last fourteen numbers
    let far: Vec<u8> = file
        .options
        .iter()
        .filter(|named| named.index == TIPS && named.last_epoch == 1129)
        .map(|named| named.number)
        .collect();
    assert_eq!(far, (28..42).collect::<Vec<u8>>());

    // in the file as it stands, with no card of options approved, each is proposed
    let plain = file_of(FILE);
    assert_eq!(plain.options.len(), 84);
    for named in &plain.options {
        assert!(!named.approved && !named.listable);
        assert_eq!(named.asks, [None, None]);
    }
    // a file written before an option existed names none
    let mut raw: Value = serde_json::from_slice(OPTIONS).unwrap();
    raw.as_object_mut().unwrap().remove("options");
    raw.as_object_mut().unwrap().remove("option_chains");
    let old = File::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
    assert!(old.options.is_empty());
    assert_eq!(old.contracts, file.contracts);

    let broken = |change: &dyn Fn(&mut Value)| {
        let mut raw: Value = serde_json::from_slice(OPTIONS).unwrap();
        change(&mut raw);
        File::parse(&serde_json::to_vec(&raw).unwrap()).unwrap_err()
    };
    assert!(broken(&|raw| raw["options"] = json!({})).contains("not a list"));
    assert!(broken(&|raw| raw["options"][0]["kind"] = json!("range")).contains("not a slope"));
    // what an option says of itself is what its number says
    assert!(broken(&|raw| raw["options"][0]["option"] = json!("put")).contains("by its number"));
    assert!(broken(&|raw| raw["options"][0]["side"] = json!(0)).contains("by its number"));
    assert!(broken(&|raw| raw["options"][0]["number"] = json!(1)).contains("by its number"));
    assert!(broken(&|raw| raw["options"][0]["number"] = json!(256)).contains("number"));
    assert!(broken(&|raw| raw["options"][0]["strike"] = json!(5)).contains("is struck at"));
    assert!(broken(&|raw| raw["options"][0]["levels"] = json!([9, 9])).contains("rising"));
    assert!(broken(&|raw| raw["options"][0]["levels"] = json!([9])).contains("rising"));
    assert!(broken(&|raw| raw["options"][0]["levels"] = json!([-1, 9])).contains("rising"));
    assert!(
        broken(&|raw| raw["options"][0]["side_asks"] = json!([null, null, null]))
            .contains("one ask a side")
    );
    assert!(
        broken(&|raw| raw["options"][0]["side_asks"][1] = json!(1_000_000))
            .contains("not a price below the payout")
    );
    assert!(broken(&|raw| raw["options"][0]["approved"] = json!("yes")).contains("approved"));
    assert!(broken(&|raw| {
        raw["options"][0].as_object_mut().unwrap().remove("as_of");
    })
    .contains("as_of"));
    assert!(broken(&|raw| {
        let again = raw["options"][0].clone();
        raw["options"].as_array_mut().unwrap().push(again);
    })
    .contains("one contract on the chain"));
}

fn file_of(bytes: &[u8]) -> File {
    File::parse(bytes).unwrap()
}

#[test]
fn a_chain_is_listed_as_slopes_and_served_as_calls_and_puts() {
    let mut w = world();
    let (kpi, file) = (w.kpi, with_options());
    let said = w.with_chains(&file);
    // the four contracts by levels and every option of the three chains of both cards
    assert_eq!(said.len(), 4 + 84, "{said:?}");
    let call = option_named(&file, CALL_1620).address(&kpi);
    assert!(said.iter().any(|line| line
        == &format!(
            "JITO-TIPS-OPT-7E epochs 1097 to 1103, 6 call struck at 11340000000: listed at \
             {call} as the slope from 11340000000 to 16380000000"
        )));
    // listed once: the same file again lists nothing
    assert!(
        list_contracts(&mut w.svm, &kpi, &w.platform, &file, now(), 400)
            .unwrap()
            .is_empty()
    );
    let held = Held::read(&mut w.svm, &kpi).unwrap();
    assert_eq!(held.contracts.len(), 88);
    // each option is on the chain as the file names it: a slope, with its number, its two
    // levels and two sides
    for named in &file.options {
        let account = held.contract(&named.address(&kpi)).unwrap();
        let state = account.state;
        assert_eq!((state.kind, account.number), (Kind::Slope, named.number));
        assert_eq!((state.level_count, state.sides()), (2, 2));
        assert_eq!(Some(state.levels.to_vec()), named.levels);
        assert_eq!(
            (state.first_epoch, state.epochs, account.index),
            (named.first_epoch, named.epochs, named.index)
        );
        assert_eq!(kind_of(&state), "slope");
    }
    // the far chain's entries stop, and it pays back, weeks later than this Friday's
    let near = held.contract(&call).unwrap().state;
    let far = file
        .options
        .iter()
        .find(|named| named.index == TIPS && named.last_epoch == 1129)
        .unwrap();
    let far = held.contract(&far.address(&kpi)).unwrap().state;
    assert!(far.close_slot > near.timeout_slot && far.timeout_slot > far.close_slot);

    // The board's request is answered with the contracts by levels alone. A slope has two
    // levels, as a range has, and is no range.
    let mut rfq = w.rfq_for_many();
    let board = w.ask(&mut rfq, &file, "GET", "contracts", Value::Null);
    let rows = board["contracts"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|row| row["kind"] != "slope"));
    assert_eq!(rows.iter().filter(|row| row["kind"] == "range").count(), 1);

    // the options have a request of their own, with what the board is told beside them
    let seen = w.ask(&mut rfq, &file, "GET", "options", Value::Null);
    assert_eq!(seen["status"], 200, "{seen}");
    for name in [
        "network",
        "test_tokens",
        "slot",
        "program",
        "relayer",
        "maker",
        "pool",
        "most_units",
        "quote_secs",
        "attestors",
        "window_slots",
        "fee_bps",
    ] {
        assert_eq!(seen[name], board[name], "{name}");
    }
    assert_eq!(seen["options"].as_array().unwrap().len(), 84);
    assert_eq!(seen["contracts"], Value::Null);
    let row = w.option_row(&mut rfq, &file, call);
    let named = option_named(&file, CALL_1620);
    assert_eq!(
        row,
        json!({
            "contract": call.to_string(), "card": "JITO-TIPS-OPT-7E", "kind": "slope",
            "option": "call", "option_side": 1, "number": 6, "index": 2,
            "first_epoch": 1097, "last_epoch": 1103, "epochs": 7,
            "strike": "11340.000000", "levels": ["11340.000000", "16380.000000"],
            "sides": [
                {"side": 0, "name": "low", "takes": "write", "ask": null},
                {"side": 1, "name": "high", "takes": "buy", "ask": "0.085747"},
            ],
            "settles_on": named.settles_on, "closes_at": named.closes_at,
            "state": "open", "counted": 0, "sum": "0.000000", "high_share": null,
            "open_units": 0, "index_epoch": 1098, "index_value": row["index_value"],
        })
    );
    let put = option_named(&file, PUT_1620).address(&kpi);
    let row = w.option_row(&mut rfq, &file, put);
    assert_eq!(
        (&row["option"], &row["option_side"], &row["strike"]),
        (&json!("put"), &json!(0), &json!("11340.000000"))
    );
    assert_eq!(row["levels"], json!(["6300.000000", "11340.000000"]));
    assert_eq!(
        row["sides"],
        json!([
            {"side": 0, "name": "low", "takes": "buy", "ask": "0.450278"},
            {"side": 1, "name": "high", "takes": "write", "ask": "0.669722"},
        ])
    );
    // every row says which option it is by its number, as the file does
    for row in seen["options"].as_array().unwrap() {
        let number = row["number"].as_u64().unwrap();
        assert_eq!(row["option"], if number % 2 == 0 { "call" } else { "put" });
    }
}

#[test]
fn a_call_and_a_put_are_entered_counted_settled_and_claimed_to_the_last_unit() {
    let mut w = world();
    let (kpi, file) = (w.kpi, with_options());
    w.with_chains(&file);
    let mut rfq = w.rfq_for_many();
    let address = |number: u8| option_named(&file, number).address(&kpi);
    let (call, put, high_call, low_call) = (
        address(CALL_1620),
        address(PUT_1620),
        address(CALL_2160),
        address(CALL_1080),
    );
    let taker = w.taker.pubkey().to_string();
    let before = (balance(&mut w.svm, &w.taker_tokens), pool(&mut w));

    // a side is asked for by its name or its number, and only a side a slope has
    let wanted = |contract: Address, side: Value, units: i64| json!({"taker": taker, "contract": contract.to_string(), "side": side, "units": units});
    for (side, status, code) in [
        (json!("yes"), 400, "side"),
        (json!("mid"), 400, "side"),
        (json!(2), 400, "side"),
        (json!("call"), 400, "side"),
        // the low side of this call, which writes it, is not offered
        (json!("low"), 409, "no_offer"),
        (json!(0), 409, "no_offer"),
    ] {
        let refused = w.ask(
            &mut rfq,
            &file,
            "POST",
            "quote",
            wanted(call, side.clone(), 10),
        );
        assert_eq!(
            (&refused["status"], &refused["error"]),
            (&json!(status), &json!(code)),
            "{side}: {refused}"
        );
    }

    // A hundred of the call struck at 1,620: 8.5747 to the escrow. The fee is the lower of
    // 15 hundredths of a percent of the hundred, 0.15, and a tenth of 8.5747.
    let quote = w.ask(
        &mut rfq,
        &file,
        "POST",
        "quote",
        wanted(call, json!("high"), 100),
    );
    assert_eq!(quote["status"], 200, "{quote}");
    assert_eq!(
        (&quote["side"], &quote["side_number"], &quote["price"]),
        (&json!("high"), &json!(1), &json!("0.085747"))
    );
    assert_eq!(
        (&quote["pays"], &quote["fee"], &quote["wins"]),
        (&json!("8.574700"), &json!("0.150000"), &json!("100.000000"))
    );
    assert_eq!(
        (
            &quote["kind"],
            &quote["option"],
            &quote["strike"],
            &quote["takes"]
        ),
        (
            &json!("slope"),
            &json!("call"),
            &json!("11340.000000"),
            &json!("buy")
        )
    );
    let signature = w.sign_into(&quote, call);
    let entered = w.ask(
        &mut rfq,
        &file,
        "POST",
        "enter",
        json!({"id": quote["id"], "signature": signature}),
    );
    assert_eq!(entered["status"], 200, "{entered}");
    // fifty of the put struck at 1,620, by the number of its side: 22.5139 and a fee of 0.075
    w.take(&mut rfq, &file, put, json!(0), 50);
    // twenty of that put written, which is its high side: 13.39444 and a fee of 0.03
    w.take(&mut rfq, &file, put, json!("high"), 20);
    // ten of the call struck at 2,160, at 0.062325, and ten of the call struck at 1,080
    w.take(&mut rfq, &file, high_call, json!(1), 10);
    w.take(&mut rfq, &file, low_call, json!("high"), 10);
    let paid = 8_574_700 + 22_513_900 + 13_394_440 + 623_250 + 4_478_770;
    let fees = 150_000 + 75_000 + 30_000 + 15_000 + 15_000;
    assert_eq!(balance(&mut w.svm, &w.taker_tokens), before.0 - paid - fees);
    // every unit holds exactly 1.00: the house locked the rest of each
    assert_eq!(pool(&mut w), before.1 - (190 * USDC - paid));
    for (contract, units) in [(call, 100), (put, 70), (high_call, 10), (low_call, 10)] {
        assert_eq!(balance(&mut w.svm, &kpi.escrow(&contract)), units * USDC);
    }
    // a fee on a slope is never the fee of a contract by levels where a tenth of the price
    // is the lower: one unit at a price of 0.01 pays a tenth of it, 0.001, and not 0.0015
    let cheap = whether_program_core::kpi::enter_as(Kind::Slope, 1, 10_000, 15).unwrap();
    let levels = whether_program_core::kpi::enter_as(Kind::Levels, 1, 10_000, 15).unwrap();
    assert_eq!((cheap.fee, levels.fee), (1_000, 1_500));

    // what the taker holds: each stake with its option and whether it was bought or written
    let mine = w.held_by_taker(&mut rfq, &file);
    assert_eq!(mine.len(), 5);
    let stake = |contract: Address, side: u8| {
        mine.iter()
            .find(|row| row["contract"] == contract.to_string() && row["side_number"] == side)
            .unwrap()
            .clone()
    };
    assert_eq!(
        stake(call, 1),
        json!({"contract": call.to_string(), "kind": "slope", "option": "call",
               "strike": "11340.000000", "levels": ["11340.000000", "16380.000000"],
               "side": "high", "side_number": 1, "takes": "buy", "units": 100,
               "paid": "8.574700", "state": "open", "receives": null})
    );
    assert_eq!(
        (&stake(put, 0)["takes"], &stake(put, 0)["side"]),
        (&json!("buy"), &json!("low"))
    );
    assert_eq!(
        (&stake(put, 1)["takes"], &stake(put, 1)["side"]),
        (&json!("write"), &json!("high"))
    );

    // The tips run at 2,000 SOL an epoch for the five epochs left. The seven sum to the two
    // observed and 10,000 more: above the put's strike, inside the call's slope from 11,340
    // to 16,380, below the strike of the call struck at 2,160, and beyond the cap of the
    // call struck at 1,080.
    let later = five_more_of(with_options(), TIPS, 2_000_000_000);
    let sum = tips_observed(&file) + 10_000_000_000;
    assert_eq!(sum, 12_658_175_108);
    assert!(11_340_000_000 < sum && sum < 15_120_000_000 && sum > 12_600_000_000);
    // pass by pass until the call has settled: its stakes are still to be claimed
    let mut passes = 0;
    while !Held::read(&mut w.svm, &kpi)
        .unwrap()
        .contract(&call)
        .unwrap()
        .state
        .settled
    {
        let did = w.pass(&later);
        assert_eq!(did.failed, Vec::<String>::new());
        w.wait(WINDOW);
        passes += 1;
        assert!(passes < 60, "the call never settled");
    }
    let held = Held::read(&mut w.svm, &kpi).unwrap();
    let state = held.contract(&call).unwrap().state;
    assert!(state.settled && state.sum == sum && state.counted == 7);
    // a slope keeps an outcome and nothing is paid by it: one of its two levels is reached
    assert_eq!(state.outcome, 1);
    // the call's part: a hundred units, 1,318.175108 up a slope 5,040 wide
    let part = high_part(100, sum, 11_340_000_000, 16_380_000_000);
    assert_eq!(part, 26_154_268);
    let settled = w.held_by_taker(&mut rfq, &later);
    // between the settlement and the claim, each stake says what it is paid
    let receives = |contract: Address, side: u8| {
        let row = settled
            .iter()
            .find(|row| row["contract"] == contract.to_string() && row["side_number"] == side)
            .expect("the stake is still to be claimed");
        assert_eq!(row["state"], "settled");
        row["receives"].clone()
    };
    assert_eq!(receives(call, 1), json!("26.154268"));
    assert_eq!(receives(put, 0), json!("0.000000"));
    assert_eq!(receives(put, 1), json!("20.000000"));
    let row = w.option_row(&mut rfq, &later, call);
    assert_eq!(
        (&row["state"], &row["sum"], &row["high_share"]),
        (
            &json!("settled"),
            &json!("12658.175108"),
            &json!("0.261542")
        )
    );
    assert_eq!(row["sides"][1]["ask"], Value::Null);

    // the attestor's sweep pays every stake: each side its part, and the pool the rest
    let did = w.attest_all(&later);
    assert_eq!(did.refunded, 0, "{did:?}");
    let held = Held::read(&mut w.svm, &kpi).unwrap();
    assert!(held.stakes.is_empty());
    for contract in [call, put, high_call, low_call] {
        let state = held.contract(&contract).unwrap().state;
        assert!(state.settled && state.sum == sum && state.open_units == 0);
        assert_eq!(balance(&mut w.svm, &kpi.escrow(&contract)), 0);
    }
    // the taker: the call's part, nothing for the put bought, the whole twenty of the put
    // written, nothing for the call struck above the sum, and the whole ten of the call
    // whose cap the sum passed
    let to_taker = part + 20 * USDC + 10 * USDC;
    assert_eq!(
        balance(&mut w.svm, &w.taker_tokens),
        before.0 - paid - fees + to_taker
    );
    // and the house's pool has the rest of every unit: nothing is left anywhere else
    assert_eq!(
        pool(&mut w),
        before.1 - (190 * USDC - paid) + (190 * USDC - to_taker)
    );
}

#[test]
fn a_stake_is_paid_its_part_whether_the_sum_is_below_inside_or_above_the_levels() {
    // one slope from 100 to 200, a stake of seven units on each side, at five sums
    for (sum, high) in [
        (50, 0),
        (100, 0),
        (133, 2_310_000),
        (200, 7_000_000),
        (900, 7_000_000),
    ] {
        let mut contract =
            whether_program_core::kpi::Contract::of(Kind::Slope, 10, 1, &[100, 200], 5, 9).unwrap();
        let mut stakes = Vec::new();
        for side in [0u8, 1] {
            let mut stake = StakeAccount {
                bump: 0,
                contract: [1; 32],
                taker: [2; 32],
                maker: [3; 32],
                payer: [4; 32],
                state: whether_program_core::kpi::Stake::empty(side),
            };
            contract.enter(&mut stake.state, 7, 400_000, 15, 1).unwrap();
            stakes.push(stake);
        }
        // not settled: the program would refuse a claim, so nothing is known of a part
        assert_eq!(taker_part(&contract, &stakes[0]), None);
        contract
            .count(
                whether_program_core::kpi::Final {
                    epoch: 10,
                    value: sum,
                },
                2,
            )
            .unwrap();
        assert_eq!(high_part(7, sum, 100, 200), high);
        assert_eq!(taker_part(&contract, &stakes[1]), Some(high), "{sum}");
        assert_eq!(
            taker_part(&contract, &stakes[0]),
            Some(7_000_000 - high),
            "{sum}"
        );
        // and working a part out moves nothing in the contract
        assert_eq!(contract.open_units, 14);
    }
    // by levels it is all of the escrow or none of it
    let mut contract = whether_program_core::kpi::Contract::new(10, 1, &[100], 5, 9).unwrap();
    let mut stake = StakeAccount {
        bump: 0,
        contract: [1; 32],
        taker: [2; 32],
        maker: [3; 32],
        payer: [4; 32],
        state: whether_program_core::kpi::Stake::empty(1),
    };
    contract.enter(&mut stake.state, 7, 400_000, 15, 1).unwrap();
    contract
        .count(
            whether_program_core::kpi::Final {
                epoch: 10,
                value: 99,
            },
            2,
        )
        .unwrap();
    assert_eq!(taker_part(&contract, &stake), Some(0));
}

#[test]
fn two_legs_are_prepared_together_signed_together_and_sent_in_order() {
    let mut w = world();
    let (kpi, file) = (w.kpi, with_options());
    w.with_chains(&file);
    let mut rfq = w.rfq_for_many();
    let (call, put) = (
        option_named(&file, CALL_1620).address(&kpi),
        option_named(&file, PUT_1620).address(&kpi),
    );
    let taker = w.taker.pubkey().to_string();
    let leg = |contract: Address, side: Value, units: i64| json!({"contract": contract.to_string(), "side": side, "units": units});
    let asked = |legs: Value| json!({"taker": taker, "legs": legs});

    // Why two transactions: the two entries in one would be longer than a transaction of
    // Solana may be, since each carries the whole of the quote the house signed.
    let quote = Quote {
        side: 1,
        units: 10,
        price: 85_747,
        last_slot: 1_000,
        id: 7,
    };
    let entry = |contract: &Address| {
        let bytes = quote.bytes(
            &kpi.id.to_bytes(),
            &w.house.pubkey().to_bytes(),
            &w.taker.pubkey().to_bytes(),
            &contract.to_bytes(),
        );
        [
            signed_check(&w.quoter, &bytes),
            kpi.enter(
                &w.taker.pubkey(),
                &w.relayer.pubkey(),
                contract,
                &w.house.pubkey(),
                &w.taker_tokens,
                &TOKEN_PROGRAM_ID,
                10,
                &quote,
            ),
        ]
    };
    let size = |steps: &[solana_instruction::Instruction]| {
        // one byte for how many signatures, the two of them, and the message
        1 + 2 * 64
            + Message::new(steps, Some(&w.relayer.pubkey()))
                .serialize()
                .len()
    };
    let (first, second) = (entry(&call), entry(&put));
    assert_eq!(size(&first), 1_022);
    assert_eq!(size(&[first.as_slice(), second.as_slice()].concat()), 1_462);
    assert!(size(&first) <= PACKET && size(&[first, second].concat()) > PACKET);

    // two legs, no more and no fewer, and not the same side of one contract twice
    for (legs, code) in [
        (json!([leg(call, json!(1), 10)]), "legs"),
        (
            json!([
                leg(call, json!(1), 10),
                leg(put, json!(0), 10),
                leg(put, json!(1), 10)
            ]),
            "legs",
        ),
        (json!("both"), "legs"),
        (
            json!([leg(call, json!(1), 10), leg(call, json!("high"), 5)]),
            "legs",
        ),
        (
            json!([leg(call, json!(1), 10), leg(put, json!("mid"), 10)]),
            "side",
        ),
        (
            json!([leg(call, json!(1), 10), leg(put, json!(0), 501)]),
            "units",
        ),
        // the call's low side is not offered, so the pair is not
        (
            json!([leg(put, json!(0), 10), leg(call, json!(0), 10)]),
            "no_offer",
        ),
    ] {
        let refused = w.ask(&mut rfq, &file, "POST", "quote", asked(legs.clone()));
        assert_eq!(refused["error"], code, "{legs}: {refused}");
    }
    // an address that holds too little for the two legs together is told so before either
    // is prepared
    let poor = Keypair::new();
    let account = Keypair::new();
    let made = create_tokens(
        &w.platform.pubkey(),
        &account.pubkey(),
        &w.mint,
        &poor.pubkey(),
        &w.platform.pubkey(),
        5 * USDC,
    );
    w.svm
        .send(&made, &w.platform, &[&account])
        .unwrap()
        .ok()
        .unwrap();
    let short = json!({"taker": poor.pubkey().to_string(),
                       "legs": [leg(call, json!(1), 10), leg(put, json!(0), 10)]});
    let refused = w.ask(&mut rfq, &file, "POST", "quote", short);
    assert_eq!(
        (&refused["status"], &refused["error"]),
        (&json!(409), &json!("balance")),
        "{refused}"
    );

    // a straddle: ten of the call and ten of the put struck at 1,620
    let before = (balance(&mut w.svm, &w.taker_tokens), pool(&mut w));
    let straddle = asked(json!([
        leg(call, json!("high"), 10),
        leg(put, json!("low"), 10)
    ]));
    let quote = w.ask(&mut rfq, &file, "POST", "quote", straddle.clone());
    assert_eq!(quote["status"], 200, "{quote}");
    let legs = quote["legs"].as_array().unwrap();
    assert_eq!(legs.len(), 2);
    assert_eq!(
        (
            &legs[0]["option"],
            &legs[0]["takes"],
            &legs[0]["price"],
            &legs[0]["pays"],
            &legs[0]["fee"]
        ),
        (
            &json!("call"),
            &json!("buy"),
            &json!("0.085747"),
            &json!("0.857470"),
            &json!("0.015000")
        )
    );
    assert_eq!(
        (
            &legs[1]["option"],
            &legs[1]["takes"],
            &legs[1]["price"],
            &legs[1]["pays"],
            &legs[1]["fee"]
        ),
        (
            &json!("put"),
            &json!("buy"),
            &json!("0.450278"),
            &json!("4.502780"),
            &json!("0.015000")
        )
    );
    assert_eq!(
        (&quote["pays"], &quote["fee"]),
        (&json!("5.360250"), &json!("0.030000"))
    );
    // an answer to two legs has no message of its own: each leg has one
    assert_eq!(quote["message"], Value::Null);
    let signatures = [w.sign_into(&legs[0], call), w.sign_into(&legs[1], put)];
    // one signature for two entries, or one that is not the taker's, sends nothing
    for bad in [
        json!({"id": quote["id"], "signatures": [signatures[0]]}),
        json!({"id": quote["id"], "signature": signatures[0]}),
    ] {
        let again = w.ask(&mut rfq, &file, "POST", "quote", straddle.clone());
        let mut bad = bad;
        bad["id"] = again["id"].clone();
        let refused = w.ask(&mut rfq, &file, "POST", "enter", bad);
        assert_eq!(refused["error"], "signature", "{refused}");
    }
    let again = w.ask(&mut rfq, &file, "POST", "quote", straddle.clone());
    let legs_again = again["legs"].as_array().unwrap();
    let forged = base64::engine::general_purpose::STANDARD.encode([7u8; 64]);
    let refused = w.ask(
        &mut rfq,
        &file,
        "POST",
        "enter",
        json!({"id": again["id"], "signatures": [w.sign_into(&legs_again[0], call), forged]}),
    );
    assert_eq!(refused["error"], "signature");
    assert_eq!(balance(&mut w.svm, &w.taker_tokens), before.0);
    assert!(Held::read(&mut w.svm, &kpi).unwrap().stakes.is_empty());

    // Both signed and sent: two entries, in order. A cluster takes a transaction's
    // blockhash for about as long as it takes a quote, so the second entry, prepared with
    // the first, is still good when the first has landed. The bench keeps its blockhash
    // from here on for the same reason.
    w.svm.lasting_blockhash = true;
    let entered = w.ask(
        &mut rfq,
        &file,
        "POST",
        "enter",
        json!({"id": quote["id"], "signatures": signatures}),
    );
    assert_eq!(entered["status"], 200, "{entered}");
    assert_eq!(entered["entered"].as_array().unwrap().len(), 2, "{entered}");
    assert_eq!(entered["refused"], Value::Null);
    assert_eq!(
        balance(&mut w.svm, &w.taker_tokens),
        before.0 - 857_470 - 4_502_780 - 30_000
    );
    assert_eq!(pool(&mut w), before.1 - (20 * USDC - 857_470 - 4_502_780));
    let mine = w.held_by_taker(&mut rfq, &file);
    assert_eq!(mine.len(), 2);
    assert!(mine
        .iter()
        .all(|row| row["units"] == 10 && row["takes"] == "buy"));
    // taken once: the same signatures again find nothing
    let gone = w.ask(
        &mut rfq,
        &file,
        "POST",
        "enter",
        json!({"id": quote["id"], "signatures": signatures}),
    );
    assert_eq!(gone["error"], "gone");

    // The first leg may land where the second does not. Here the house takes from its pool,
    // between the quote and the entry, all but what the first leg locks and a little less
    // than the second would.
    let quote = w.ask(&mut rfq, &file, "POST", "quote", straddle);
    let legs = quote["legs"].as_array().unwrap();
    let signatures = [w.sign_into(&legs[0], call), w.sign_into(&legs[1], put)];
    let locks = (10 * USDC - 857_470) + (10 * USDC - 4_502_780);
    let held = pool(&mut w);
    let step = kpi.withdraw_pool(
        &w.house.pubkey(),
        &w.house_tokens,
        &TOKEN_PROGRAM_ID,
        held - locks + 1,
    );
    w.svm.send(&[step], &w.house, &[]).unwrap().ok().unwrap();
    let before = balance(&mut w.svm, &w.taker_tokens);
    let partly = w.ask(
        &mut rfq,
        &file,
        "POST",
        "enter",
        json!({"id": quote["id"], "signatures": signatures}),
    );
    assert_eq!(partly["status"], 200, "{partly}");
    assert_eq!(partly["entered"].as_array().unwrap().len(), 1);
    assert_eq!(partly["refused"]["leg"], 1);
    assert!(partly["refused"]["message"]
        .as_str()
        .unwrap()
        .starts_with("The chain refused the entry"));
    // the call was entered and the put was not
    assert_eq!(
        balance(&mut w.svm, &w.taker_tokens),
        before - 857_470 - 15_000
    );
    let mine = w.held_by_taker(&mut rfq, &file);
    let units = |option: &str| {
        mine.iter()
            .find(|row| row["option"] == option)
            .map(|row| row["units"].clone())
    };
    assert_eq!(
        (units("call"), units("put")),
        (Some(json!(20)), Some(json!(10)))
    );
}

#[test]
fn an_option_that_does_not_settle_pays_the_buyer_and_the_writer_back() {
    let mut w = world();
    let (kpi, file) = (w.kpi, with_options());
    w.with_chains(&file);
    let mut rfq = w.rfq_for_many();
    let (call, put) = (
        option_named(&file, CALL_1620).address(&kpi),
        option_named(&file, PUT_1620).address(&kpi),
    );
    let before = (balance(&mut w.svm, &w.taker_tokens), pool(&mut w));
    w.take(&mut rfq, &file, call, json!("high"), 40);
    w.take(&mut rfq, &file, put, json!("high"), 30);
    // no more epochs are ever posted: the two observed are counted, and at the time-out
    // each side has back what it put in
    let did = w.attest_all(&file);
    assert_eq!((did.claimed, did.refunded), (0, 0), "{did:?}");
    let state = Held::read(&mut w.svm, &kpi)
        .unwrap()
        .contract(&call)
        .unwrap()
        .state;
    assert_eq!((state.counted, state.sum), (2, tips_observed(&file)));
    w.svm.svm.warp_to_slot(state.close_slot);
    let row = w.option_row(&mut rfq, &file, call);
    assert_eq!(
        (&row["state"], &row["sides"][1]["ask"]),
        (&json!("closed"), &Value::Null)
    );
    w.svm.svm.warp_to_slot(state.timeout_slot);
    let mine = w.held_by_taker(&mut rfq, &file);
    assert!(mine
        .iter()
        .all(|row| row["state"] == "pays back" && row["receives"].is_null()));
    let did = w.pass(&file);
    assert_eq!((did.refunded, did.failed.len()), (2, 0), "{did:?}");
    // the taker is out the two fees alone, 0.06 and 0.045, and the house nothing
    assert_eq!(
        balance(&mut w.svm, &w.taker_tokens),
        before.0 - 60_000 - 45_000
    );
    assert_eq!(pool(&mut w), before.1);
    let row = w.option_row(&mut rfq, &file, call);
    assert_eq!(
        (&row["state"], &row["high_share"]),
        (&json!("pays back"), &Value::Null)
    );
}

#[test]
fn an_option_of_a_card_that_is_not_approved_is_not_listed_and_not_quoted() {
    let mut w = world();
    // the file as it stands: no card of options is approved
    let (kpi, file) = (w.kpi, file());
    let said = w.with_chains(&file);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("SOL-BURN-7E epochs 1097 to 1103: listed at"));
    assert_eq!(Held::read(&mut w.svm, &kpi).unwrap().contracts.len(), 1);
    let mut rfq = w.rfq_for_many();
    let seen = w.ask(&mut rfq, &file, "GET", "options", Value::Null);
    assert_eq!(seen["options"], json!([]));

    // A file that says a proposed option may be listed and gives it asks is still a file of
    // a proposed option: the mark alone stops the listing.
    let mut raw: Value = serde_json::from_slice(OPTIONS).unwrap();
    for row in raw["options"].as_array_mut().unwrap() {
        row["approved"] = json!(false);
    }
    let marked = File::parse(&serde_json::to_vec(&raw).unwrap()).unwrap();
    let named = option_named(&marked, PUT_1620);
    assert!(named.listable && named.ask(0).is_some() && !named.approved);
    let said = list_contracts(&mut w.svm, &kpi, &w.platform, &marked, now(), 400).unwrap();
    // the three contract cards the marked file approves are listed, and no option
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(said.iter().all(|line| !line.contains("OPT")));
    let held = Held::read(&mut w.svm, &kpi).unwrap();
    assert!(held
        .contracts
        .iter()
        .all(|(_, contract)| contract.state.kind == Kind::Levels));

    // Say the put were on the chain all the same, listed by the platform's own hand. The
    // house's service shows it with no price and quotes no side of it, alone or as a leg.
    let (address, levels) = (named.address(&kpi), named.levels.clone().unwrap());
    let slot = w.svm.slot().unwrap();
    let step = kpi.list_contract_as(
        &w.platform.pubkey(),
        named.index,
        named.first_epoch,
        named.epochs,
        &levels,
        (slot + 100_000, slot + 200_000),
        (Kind::Slope, named.number),
        &w.mint,
        &TOKEN_PROGRAM_ID,
    );
    w.svm.send(&[step], &w.platform, &[]).unwrap().ok().unwrap();
    for given in [&file, &marked] {
        let row = w.option_row(&mut rfq, given, address);
        assert_eq!(
            (&row["kind"], &row["option"], &row["state"]),
            (&json!("slope"), &json!("put"), &json!("open"))
        );
        for side in row["sides"].as_array().unwrap() {
            assert_eq!(side["ask"], Value::Null, "{side}");
        }
        for side in [json!("low"), json!("high"), json!(0), json!(1)] {
            let asked = json!({"taker": w.taker.pubkey().to_string(),
                               "contract": address.to_string(), "side": side, "units": 10});
            let refused = w.ask(&mut rfq, given, "POST", "quote", asked);
            assert_eq!(
                (&refused["status"], &refused["error"]),
                (&json!(409), &json!("no_offer")),
                "{refused}"
            );
        }
        // the board's contracts are what they were: the slope is not among them
        let board = w.ask(&mut rfq, given, "GET", "contracts", Value::Null);
        assert!(board["contracts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["contract"] != address.to_string()));
    }
    assert!(Held::read(&mut w.svm, &kpi).unwrap().stakes.is_empty());
}

/// Quotes on options as a taker's page is given them, kept for the page's own tests
/// (`site/test/zkpi-options.test.mjs`): a call asked for by itself, and a straddle of two
/// legs, each with its message and who and what it names. Run with `WRITE_FIXTURES=1` to
/// write it again. Its keys are this test's, made here and gone with it.
#[test]
fn the_entries_the_options_page_checks_before_it_signs() {
    let mut w = world();
    let (kpi, file) = (w.kpi, with_options());
    w.with_chains(&file);
    let mut rfq = w.rfq_for_many();
    let (call, put) = (
        option_named(&file, CALL_1620).address(&kpi),
        option_named(&file, PUT_1620).address(&kpi),
    );
    let seen = w.ask(&mut rfq, &file, "GET", "options", Value::Null);
    let taker = w.taker.pubkey().to_string();
    let rows: Vec<Value> = [call, put]
        .iter()
        .map(|address| w.option_row(&mut rfq, &file, *address))
        .collect();
    let asked = json!({"taker": taker, "contract": call.to_string(), "side": 1, "units": 100});
    let single = w.ask(&mut rfq, &file, "POST", "quote", asked);
    assert_eq!(single["status"], 200, "{single}");
    let legs = json!({"taker": taker, "legs": [
        {"contract": call.to_string(), "side": 1, "units": 10},
        {"contract": put.to_string(), "side": 0, "units": 10},
    ]});
    let straddle = w.ask(&mut rfq, &file, "POST", "quote", legs);
    assert_eq!(straddle["status"], 200, "{straddle}");
    let of_legs = straddle["legs"].as_array().unwrap();
    let kept = json!({
        "program": seen["program"], "relayer": seen["relayer"], "maker": seen["maker"],
        "fee_bps": seen["fee_bps"], "most_units": seen["most_units"],
        "taker": taker, "options": rows,
        "single": {
            "asked": {"contract": call.to_string(), "side": 1, "units": 100},
            "quote": single,
            "signature": w.sign_into(&single, call),
        },
        "straddle": {
            "asked": [{"contract": call.to_string(), "side": 1, "units": 10},
                      {"contract": put.to_string(), "side": 0, "units": 10}],
            "quote": straddle,
            "signatures": [w.sign_into(&of_legs[0], call), w.sign_into(&of_legs[1], put)],
        },
    });
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../site/test/fixtures/zkpi-option-entry.json"
    );
    if std::env::var_os("WRITE_FIXTURES").is_some() {
        std::fs::write(path, serde_json::to_string_pretty(&kept).unwrap() + "\n").unwrap();
    }
    // the kept one is of these quotes: the same figures, under the same names
    let on_file: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let names =
        |value: &Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(names(&on_file), names(&kept));
    assert_eq!(
        names(&on_file["single"]["quote"]),
        names(&kept["single"]["quote"])
    );
    assert_eq!(
        names(&on_file["straddle"]["quote"]),
        names(&kept["straddle"]["quote"])
    );
    for name in [
        "price",
        "pays",
        "fee",
        "wins",
        "units",
        "side",
        "side_number",
        "kind",
        "option",
        "strike",
        "takes",
    ] {
        assert_eq!(
            on_file["single"]["quote"][name], kept["single"]["quote"][name],
            "{name}"
        );
        for leg in 0..2 {
            assert_eq!(
                on_file["straddle"]["quote"]["legs"][leg][name],
                kept["straddle"]["quote"]["legs"][leg][name],
                "{name}"
            );
        }
    }
    // the rows are the chain's own, apart from the addresses of this run's program
    for (was, is) in on_file["options"].as_array().unwrap().iter().zip(&rows) {
        for name in [
            "option", "strike", "levels", "number", "sides", "state", "epochs",
        ] {
            assert_eq!(was[name], is[name], "{name}");
        }
    }
}
