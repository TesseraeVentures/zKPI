//! The run loop with a real chain behind a link. The test plays the link: it
//! takes what the maker leaves in the outbox and writes the chain's slots,
//! answers and fills into a log of its own, as the process that holds the
//! house's key does. The maker holds no key and sends nothing.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use maker_log::serde_json::{self, Value, json};
use maker_log::{Body, Event, LogWriter, body, log_files, read_log, sha256_hex};
use maker_reconcile::{Maker, Settings, check_replay};
use maker_run::files::DiskFiles;
use maker_run::http::Request;
use maker_run::link::{Outbox, Outgoing, answered, waiting};
use maker_run::runner::date_of;
use maker_run::{Config, Link, Runner};
use maker_state::testing::{price_file, row};
use maker_state::{Entry, Key};

const T0: u64 = 1_794_300_000_000_000_000; // 2026-11-10 08:40:00 UTC
const SECOND: u64 = 1_000_000_000;
const HOUR: u64 = 3_600 * SECOND;
/// A slot of a real chain: nowhere near the stub's count from 1970.
const SLOT0: u64 = 521_826_000;

struct World {
    root: PathBuf,
    now: u64,
    slot: u64,
}

impl World {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("maker-link-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("events/prices")).unwrap();
        World {
            root,
            now: T0,
            slot: SLOT0,
        }
    }

    fn link(&self) -> Link {
        Link {
            outbox: self.root.join("outbox"),
            inbox: self.root.join("chain"),
            network: "solana-devnet".into(),
        }
    }

    fn config(&self) -> Config {
        let mut config = Config::new(self.root.join("maker"), self.root.join("events"));
        config.public = Some(self.root.join("public"));
        config.link = Some(self.link());
        config
    }

    fn open(&self) -> Runner {
        Runner::open(self.config(), self.now).unwrap()
    }

    fn publish_prices(&self, issue: &str, dallas: f64) {
        let rows = vec![
            row("dallas_tavg", "1D", 1, 19.445166, 0.806, -5.8396),
            row("dallas_tavg", "1W", 7, dallas, 0.2835, -0.25516),
            row("ercot_west_wind3", "1W", 7, 371.25, 21.5, 3.5),
        ];
        let bytes = price_file(issue, rows);
        let sha256 = sha256_hex(&bytes);
        let path = format!("prices/{sha256}.json");
        fs::write(self.root.join("events").join(&path), &bytes).unwrap();
        let log = self
            .root
            .join("events")
            .join(format!("{}.jsonl", date_of(self.now)));
        let mut writer = LogWriter::open(&log, true).unwrap();
        let ts = self.now.max(writer.last_ts());
        writer
            .append(
                ts,
                "price.file",
                "pricing",
                body! {"issue": issue, "rows": 3, "path": path, "sha256": sha256},
            )
            .unwrap();
    }

    /// The link writes one event of the chain's into its own log.
    fn chain_says(&self, kind: &str, body: Body) {
        let folder = self.root.join("chain");
        fs::create_dir_all(&folder).unwrap();
        let log = folder.join(format!("{}.jsonl", date_of(self.now)));
        let mut writer = LogWriter::open(&log, true).unwrap();
        let ts = self.now.max(writer.last_ts());
        writer.append(ts, kind, "chain", body).unwrap();
    }

    /// A second passes: the chain moves on two and a half slots, the link
    /// says which slot it is, and the loop turns.
    fn tick(&mut self, runner: &mut Runner) {
        self.now += SECOND;
        self.slot += 2 + (self.now / SECOND) % 2;
        self.chain_says("chain.slot", body! {"slot": self.slot, "bundles": false});
        runner.step(self.now).unwrap();
    }

    fn run(&mut self, runner: &mut Runner, seconds: u64) {
        for _ in 0..seconds {
            self.tick(runner);
        }
    }

    /// The loop turning once a minute, with the chain's slot told each time.
    fn wait(&mut self, runner: &mut Runner, duration: u64) {
        let end = self.now + duration;
        while self.now < end {
            let step = (60 * SECOND).min(end - self.now);
            self.now += step;
            self.slot += step / SECOND * 5 / 2;
            self.chain_says("chain.slot", body! {"slot": self.slot, "bundles": false});
            runner.step(self.now).unwrap();
        }
    }

    fn outbox(&self) -> Vec<(PathBuf, Outgoing)> {
        waiting(&self.root.join("outbox")).unwrap()
    }

    /// The link sends the one update that is waiting, and the chain takes it.
    fn land(&mut self, runner: &mut Runner) -> (u64, BTreeMap<Key, Entry>) {
        let mut found = None;
        for (path, outgoing) in self.outbox() {
            if let Outgoing::Update { sequence, entries } = outgoing {
                self.chain_says(
                    "chain.update_landed",
                    body! {"sequence": sequence, "slot": self.slot},
                );
                answered(&path).unwrap();
                found = Some((sequence, entries));
            }
        }
        self.run(runner, 1);
        found.expect("an update was waiting in the outbox")
    }

    fn events(&self) -> Vec<Event> {
        log_files(&self.root.join("maker"))
            .unwrap()
            .into_iter()
            .flat_map(|path| read_log(&path).unwrap())
            .collect()
    }

    fn replays(&self) -> (bool, String) {
        let mut maker = Maker::new(
            Settings::default(),
            DiskFiles {
                root: self.root.join("events"),
            },
        );
        let mut all = true;
        for path in log_files(&self.root.join("maker")).unwrap() {
            let verdict = check_replay(&read_log(&path).unwrap(), &mut maker).unwrap();
            all &=
                verdict.matches() && verdict.unlogged.is_empty() && verdict.unexpected.is_empty();
        }
        (all, maker.state.digest())
    }

    fn page(&self, name: &str) -> Value {
        serde_json::from_slice(&fs::read(self.root.join("public").join(name)).unwrap()).unwrap()
    }
}

/// A linked runner with a first price file priced and waiting in the outbox.
fn asked(world: &mut World) -> Runner {
    let mut runner = world.open();
    world.run(&mut runner, 2);
    world.publish_prices("2026-11-10", 13.587994);
    world.run(&mut runner, 3);
    runner
}

fn get(runner: &mut Runner, now: u64, path: &str) -> (u16, Value) {
    let request = Request {
        method: "GET".into(),
        path: path.split('?').next().unwrap().into(),
        query: BTreeMap::new(),
        body: Vec::new(),
    };
    let response = runner.handle(now, &request);
    (
        response.status,
        serde_json::from_slice(&response.body).unwrap(),
    )
}

#[test]
fn an_update_waits_in_the_outbox_until_the_chain_says_it_landed() {
    let mut world = World::new("lands");
    let mut runner = asked(&mut world);

    // The maker decided the update and logged it. Nothing is in force: no key is
    // here, so nothing was sent, and the picture of the chain is empty.
    let waiting = world.outbox();
    assert_eq!(waiting.len(), 1);
    let Outgoing::Update { sequence, entries } = &waiting[0].1 else {
        panic!("the outbox holds {:?}", waiting[0].1);
    };
    assert_eq!((*sequence, entries.len()), (1, 3));
    assert_eq!(runner.maker.state.sequence, 0);
    assert!(runner.maker.state.pending.is_some());
    assert!(runner.chain.markets.is_empty());
    // The release slots are counted in the chain's own slots, not from 1970.
    let entry = entries[&Key::new("dallas_tavg", "1W")];
    assert_eq!(entry.fair.0, 13_587_994);
    assert!(
        entry.release_slot > SLOT0 && entry.release_slot < SLOT0 + 400_000,
        "the release is due at slot {}",
        entry.release_slot
    );

    let landed_at = world.slot;
    let (sequence, entries) = world.land(&mut runner);
    assert_eq!(sequence, 1);
    assert_eq!(runner.maker.state.sequence, 1);
    assert!(runner.maker.state.pending.is_none());
    assert!(world.outbox().is_empty());
    let key = Key::new("dallas_tavg", "1W");
    assert_eq!(runner.maker.state.published[&key].slot, landed_at);
    assert_eq!(runner.chain.markets[&key].fair, entries[&key].fair.0);
    assert_eq!(runner.chain.markets.len(), 3);

    let (matched, digest) = world.replays();
    assert!(matched);
    assert_eq!(digest, runner.maker.state.digest());
}

#[test]
fn a_fill_on_the_chain_moves_the_house_and_the_page_says_which_network() {
    let mut world = World::new("fills");
    let mut runner = asked(&mut world);
    world.land(&mut runner);
    let key = Key::new("dallas_tavg", "1W");

    // A member bought three lots through the ring. The link read the program's log.
    world.chain_says(
        "chain.fill",
        body! {"market": "dallas_tavg", "tenor": "1W", "side": "buy", "lots": "3.000",
        "price": "13.912004", "trader": "ring", "slot": world.slot, "sequence": 1,
        "priority": false},
    );
    world.run(&mut runner, 2);
    assert_eq!(runner.maker.state.inventory(&key), -3_000);
    assert_eq!(runner.chain.markets[&key].inventory, -3_000);
    assert_eq!(runner.chain.markets[&key].open_long, 3_000);

    let venue = world.page("venue.json");
    assert_eq!(venue["network"], "solana-devnet");
    assert_eq!(venue["test_tokens"], true);
    assert!(venue.get("simulated").is_none());
    // The page's slot is the chain's, as of the second the file was written.
    let shown = venue["slot"].as_u64().unwrap();
    assert!(shown > SLOT0 && world.slot - shown <= 6, "slot {shown}");
    let tenor = &venue["markets"]["dallas_tavg"]["tenors"]["1W"];
    assert_eq!(tenor["inventory"], "-3.000");
    assert_eq!(tenor["open_long"], "3.000");
    assert_eq!(tenor["fills"], 1);
    assert_eq!(tenor["last_price"], "13.912004");

    let status = world.page("maker.json");
    assert_eq!(status["network"], "solana-devnet");
    assert!(status.get("simulated").is_none());
    assert_eq!(status["chain"]["stub"], false);
    assert_eq!(status["link_error"], Value::Null);
    assert_eq!(status["log"]["by_type"]["chain.fill"], 1);

    let kinds: Vec<String> = world
        .events()
        .iter()
        .map(|event| event.kind.clone())
        .filter(|kind| kind.starts_with("chain.") && kind != "chain.slot")
        .collect();
    assert_eq!(kinds, ["chain.update_landed", "chain.fill"]);
    assert!(
        world
            .events()
            .iter()
            .all(|event| event.kind != "paper.fill")
    );
    assert!(world.replays().0);
}

#[test]
fn nothing_is_simulated_when_a_chain_is_linked() {
    let mut world = World::new("closed");
    let mut runner = asked(&mut world);
    world.land(&mut runner);
    for path in ["/api/quote", "/api/account"] {
        let (status, answer) = get(&mut runner, world.now, path);
        assert_eq!((status, answer["error"].as_str()), (404, Some("not_here")));
    }
    let request = Request {
        method: "POST".into(),
        path: "/api/trade".into(),
        query: BTreeMap::new(),
        body: serde_json::to_vec(&json!({"client": "alice-0123456789abcdef",
            "market": "dallas_tavg", "tenor": "1W", "side": "buy", "lots": "1.000"}))
        .unwrap(),
    };
    let response = runner.handle(world.now, &request);
    assert_eq!(response.status, 404);
    assert_eq!(runner.trades, 0);
    assert_eq!(
        runner.maker.state.inventory(&Key::new("dallas_tavg", "1W")),
        0
    );

    let (status, health) = get(&mut runner, world.now, "/api/health");
    assert_eq!(status, 200);
    assert_eq!(health["network"], "solana-devnet");
    assert!(health.get("simulated").is_none());
}

#[test]
fn a_failed_update_is_asked_again_under_a_new_number() {
    let mut world = World::new("fails");
    let mut runner = asked(&mut world);
    let (path, first) = world.outbox().remove(0);
    let Outgoing::Update { sequence, .. } = first else {
        panic!("not an update");
    };
    world.chain_says(
        "chain.update_failed",
        body! {"sequence": sequence, "market": "all", "reason": "the transaction expired"},
    );
    answered(&path).unwrap();
    world.run(&mut runner, 1);
    assert_eq!(runner.maker.state.updates_failed, 1);
    assert_eq!(runner.maker.state.sequence, 0);

    // The maker asks again. The file has a new number, so the link never mistakes
    // it for the one it already answered.
    world.run(&mut runner, 30);
    let again = world.outbox();
    assert_eq!(again.len(), 1);
    assert_ne!(again[0].0, path);
    assert!(again[0].0.file_name() > path.file_name());
    let (sequence, _) = world.land(&mut runner);
    assert_eq!(sequence, 1);
    assert_eq!(runner.maker.state.sequence, 1);
    assert!(world.replays().0);
}

#[test]
fn a_pause_is_left_for_the_link_and_shown_at_once() {
    let mut world = World::new("pauses");
    let mut runner = asked(&mut world);
    world.land(&mut runner);
    // The pricing step stops. After eighteen hours the maker pauses every market.
    world.wait(&mut runner, 19 * HOUR);
    assert_eq!(runner.maker.state.paused.len(), 2);
    let pauses: Vec<(String, bool)> = world
        .outbox()
        .into_iter()
        .filter_map(|(_, outgoing)| match outgoing {
            Outgoing::Pause { market, paused } => Some((market, paused)),
            Outgoing::Update { .. } => None,
        })
        .collect();
    assert_eq!(
        pauses,
        [
            ("dallas_tavg".to_string(), true),
            ("ercot_west_wind3".to_string(), true)
        ]
    );
    assert!(runner.chain.markets[&Key::new("dallas_tavg", "1W")].paused);
    assert_eq!(
        world.page("venue.json")["markets"]["dallas_tavg"]["paused"]
            .as_str()
            .map(|reason| reason.starts_with("stale")),
        Some(true)
    );
    assert!(world.replays().0);
}

#[test]
fn a_restart_carries_on_from_the_log_and_never_reuses_an_outbox_number() {
    let mut world = World::new("restart");
    let mut runner = asked(&mut world);
    world.land(&mut runner);
    let digest = runner.maker.state.digest();
    drop(runner);
    assert!(world.outbox().is_empty());

    let mut runner = world.open();
    assert_eq!(runner.replay.unexpected, 0);
    assert_eq!(runner.maker.state.digest(), digest);
    assert_eq!(runner.maker.state.sequence, 1);
    assert_eq!(runner.chain.markets.len(), 3);
    world.run(&mut runner, 2);

    // An hour on, a new price file: the second update takes the second number,
    // though the first file is long gone.
    world.wait(&mut runner, HOUR);
    world.publish_prices("2026-11-10", 13.9);
    world.run(&mut runner, 3);
    let waiting = world.outbox();
    assert_eq!(waiting.len(), 1);
    assert_eq!(
        waiting[0].0.file_name().unwrap().to_str(),
        Some("000000000002.json")
    );
    let (sequence, _) = world.land(&mut runner);
    assert_eq!(sequence, 2);
    assert_eq!(
        runner.chain.markets[&Key::new("dallas_tavg", "1W")].fair,
        13_900_000
    );
    assert!(world.replays().0);
}

#[test]
fn a_link_that_cannot_be_read_is_reported_and_does_not_stop_the_loop() {
    let mut world = World::new("unreadable");
    let mut runner = asked(&mut world);
    world.land(&mut runner);
    let log = world
        .root
        .join("chain")
        .join(format!("{}.jsonl", date_of(world.now)));
    let mut text = fs::read_to_string(&log).unwrap();
    text.push_str("{\"this is not an event\"}\n{\"nor\": \"this\"}\n");
    fs::write(&log, text).unwrap();
    world.now += SECOND;
    runner.step(world.now).unwrap();
    assert!(runner.link_error.is_some());
    world.now += 5 * SECOND;
    runner.step(world.now).unwrap();
    assert_eq!(runner.maker.state.sequence, 1);
    assert!(world.page("maker.json")["link_error"].is_string());
}

#[test]
fn the_outbox_carries_exactly_what_the_maker_decided() {
    let folder = std::env::temp_dir().join(format!("maker-link-{}-outbox", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    let counter = folder.join("outbox.counter");
    let mut outbox = Outbox::open(&folder.join("out"), &counter).unwrap();
    let mut entries = BTreeMap::new();
    entries.insert(
        Key::new("oslo_tmin", "3D"),
        Entry {
            fair: maker_log::decimal::Price(-4_250_000),
            half_spread: 150_000_000,
            slope: 20_000_000,
            release_slot: 521_900_000,
            release_window_slots: 600,
            stale_after_slots: 54_000,
        },
    );
    let update = Outgoing::Update {
        sequence: 7,
        entries,
    };
    let pause = Outgoing::Pause {
        market: "oslo_tmin".into(),
        paused: true,
    };
    let first = outbox.put(&update).unwrap();
    outbox.put(&pause).unwrap();
    let read = waiting(&folder.join("out")).unwrap();
    assert_eq!(read.len(), 2);
    assert_eq!((&read[0].1, &read[1].1), (&update, &pause));
    assert_eq!(Outgoing::from_json(&update.to_json()).unwrap(), update);

    // Answered files go, and a reopened outbox still counts on from where it was.
    for (path, _) in &read {
        answered(path).unwrap();
    }
    answered(&first).unwrap();
    drop(outbox);
    let mut outbox = Outbox::open(&folder.join("out"), &counter).unwrap();
    let third = outbox.put(&pause).unwrap();
    assert_eq!(
        third.file_name().unwrap().to_str(),
        Some("000000000003.json")
    );

    // A file that does not parse stops the outbox there: nothing is sent past it.
    outbox.put(&update).unwrap();
    fs::write(
        folder.join("out/000000000005.json"),
        b"{\"kind\": \"mint\"}",
    )
    .unwrap();
    assert!(waiting(&folder.join("out")).unwrap_err().contains("mint"));
    // Other files in the folder are not the outbox's.
    fs::remove_file(folder.join("out/000000000005.json")).unwrap();
    fs::write(folder.join("out/notes.txt"), b"not an outbox file").unwrap();
    assert_eq!(waiting(&folder.join("out")).unwrap().len(), 2);
}
