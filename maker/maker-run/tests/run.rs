//! The run loop with the chain stubbed: live sessions on a clock the test
//! holds, their logs replayed, restarts, a feed outage, and the HTTP adapter
//! over a real socket.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use maker_log::serde_json::{self, Value, json};
use maker_log::{Event, LogWriter, body, log_files, read_log, sha256_hex};
use maker_reconcile::{Maker, Settings, check_replay};
use maker_run::files::DiskFiles;
use maker_run::http::Response;
use maker_run::runner::{date_of, iso, trader_id};
use maker_run::{Config, Runner};
use maker_state::testing::{price_file, row};
use maker_state::{DAY_NS, Key};

const T0: u64 = 1_794_300_000_000_000_000; // 2026-11-10 08:40:00 UTC
const SECOND: u64 = 1_000_000_000;
const HOUR: u64 = 3_600 * SECOND;
const ALICE: &str = "alice-0123456789abcdef";
const BOB: &str = "bob-0123456789abcdef00";

struct World {
    root: PathBuf,
    now: u64,
}

fn rows(dallas: f64) -> Vec<Value> {
    vec![
        row("dallas_tavg", "1D", 1, 19.445166, 0.806, -5.8396),
        row("dallas_tavg", "1M", 30, dallas, 0.2835, -0.25516),
        row("ercot_west_wind3", "1W", 7, 371.25, 21.5, 3.5),
    ]
}

impl World {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("maker-run-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("events/prices")).unwrap();
        World { root, now: T0 }
    }

    fn config(&self) -> Config {
        let mut config = Config::new(self.root.join("maker"), self.root.join("events"));
        config.public = Some(self.root.join("public"));
        config.salt = "a-test-salt".into();
        config
    }

    fn open(&self) -> Runner {
        Runner::open(self.config(), self.now).unwrap()
    }

    /// What the pricing step does: keep the file by its hash and log a
    /// `price.file` event in its own log, as `python -m wat publish --log` does.
    fn publish_prices(&self, issue: &str, dallas: f64) {
        let bytes = price_file(issue, rows(dallas));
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

    /// Turn the loop once a second for some seconds.
    fn run(&mut self, runner: &mut Runner, seconds: u64) {
        for _ in 0..seconds {
            self.now += SECOND;
            runner.step(self.now).unwrap();
        }
    }

    /// Let a long time pass with the loop turning once a minute.
    fn wait(&mut self, runner: &mut Runner, duration: u64) {
        let end = self.now + duration;
        while self.now < end {
            self.now = (self.now + 60 * SECOND).min(end);
            runner.step(self.now).unwrap();
        }
    }

    fn events(&self) -> Vec<(PathBuf, Vec<Event>)> {
        log_files(&self.root.join("maker"))
            .unwrap()
            .into_iter()
            .map(|path| (path.clone(), read_log(&path).unwrap()))
            .collect()
    }

    /// Replay every log file through one fresh maker and compare.
    fn replays(&self, settings: Settings) -> (bool, String) {
        let mut maker = Maker::new(
            settings,
            DiskFiles {
                root: self.root.join("events"),
            },
        );
        let mut all = true;
        for (_, events) in self.events() {
            let verdict = check_replay(&events, &mut maker).unwrap();
            all &=
                verdict.matches() && verdict.unlogged.is_empty() && verdict.unexpected.is_empty();
        }
        (all, maker.state.digest())
    }
}

fn trade(
    runner: &mut Runner,
    now: u64,
    client: &str,
    key: (&str, &str),
    side: &str,
    lots: &str,
) -> (u16, Value) {
    let request =
        json!({"client": client, "market": key.0, "tenor": key.1, "side": side, "lots": lots});
    parsed(runner.trade(now, &request))
}

fn parsed(response: Response) -> (u16, Value) {
    (
        response.status,
        serde_json::from_slice(&response.body).unwrap(),
    )
}

fn kinds(events: &[Event]) -> Vec<&str> {
    events
        .iter()
        .map(|e| e.kind.as_str())
        .filter(|k| !matches!(*k, "clock.tick" | "chain.slot"))
        .collect()
}

/// A runner with a first price file published and landed.
fn live(world: &mut World) -> Runner {
    let mut runner = world.open();
    world.run(&mut runner, 2);
    world.publish_prices("2026-11-10", 13.587994);
    world.run(&mut runner, 3);
    assert_eq!(runner.maker.state.sequence, 1);
    runner
}

#[test]
fn a_live_session_writes_a_log_that_replays_to_the_same_decisions() {
    let mut world = World::new("live");
    let mut runner = live(&mut world);
    let key = ("dallas_tavg", "1M");

    let (status, bought) = trade(&mut runner, world.now, ALICE, key, "buy", "2.000");
    assert_eq!(status, 200, "{bought}");
    assert_eq!(
        (bought["filled"].as_str(), bought["refused"].as_str()),
        (Some("2.000"), Some("0.000"))
    );
    assert_eq!(
        (bought["simulated"].as_bool(), bought["recorded"].as_bool()),
        (Some(true), Some(true))
    );
    let price: f64 = bought["price"].as_str().unwrap().parse().unwrap();
    assert!(price > 13.587994 && price < 13.9, "{price}");
    assert_eq!(bought["position"]["lots"], "2.000");
    let (_, sold) = trade(
        &mut runner,
        world.now + SECOND,
        BOB,
        ("ercot_west_wind3", "1W"),
        "sell",
        "1.500",
    );
    assert_eq!(sold["filled"], "1.500");

    // six hours on the model prices again, and the maker publishes again
    world.wait(&mut runner, 6 * HOUR);
    world.publish_prices("2026-11-10", 13.9);
    world.run(&mut runner, 3);
    assert_eq!(runner.maker.state.sequence, 2);
    assert_eq!(
        runner.chain.markets[&Key::new("dallas_tavg", "1M")].fair,
        13_900_000
    );

    let files = world.events();
    assert_eq!(files.len(), 1);
    let events = &files[0].1;
    assert_eq!(
        kinds(events),
        [
            "price.file",
            "action.publish_update",
            "chain.update_landed",
            "paper.fill",
            "paper.fill",
            "price.file",
            "action.publish_update",
            "chain.update_landed"
        ]
    );
    // log first: each fill is in the log with the price the trader was told
    let fill = events.iter().find(|e| e.kind == "paper.fill").unwrap();
    assert_eq!(
        (fill.source.as_str(), fill.text("price").unwrap()),
        ("demo", bought["price"].as_str().unwrap())
    );
    assert_eq!(
        fill.text("trader").unwrap(),
        trader_id("a-test-salt", ALICE)
    );
    // the log holds an opaque id, never what the client sent, and never the salt
    let text = fs::read_to_string(&files[0].0).unwrap();
    assert!(!text.contains(ALICE) && !text.contains("a-test-salt"));
    // one tick a second while the loop turned each second
    assert!(events.iter().filter(|e| e.kind == "clock.tick").count() >= 5);
    assert!(events.iter().any(|e| e.kind == "chain.slot"));

    let (matched, digest) = world.replays(Settings::default());
    assert!(matched);
    assert_eq!(digest, runner.maker.state.digest());
}

#[test]
fn a_restart_rebuilds_the_state_and_the_chain_from_the_log() {
    let mut world = World::new("restart");
    let mut runner = live(&mut world);
    let key = ("dallas_tavg", "1M");
    trade(&mut runner, world.now, ALICE, key, "buy", "3.000");
    trade(&mut runner, world.now, BOB, key, "sell", "1.000");
    world.run(&mut runner, 2);
    let digest = runner.maker.state.digest();
    let quote_before = parsed(runner.quote(
        world.now + 10 * SECOND,
        &query(&[
            ("market", key.0),
            ("tenor", key.1),
            ("side", "buy"),
            ("lots", "1.000"),
        ]),
    ));
    let before = runner.chain.markets[&Key::new(key.0, key.1)];
    drop(runner);

    world.now += 5 * SECOND;
    let mut again = world.open();
    assert_eq!(again.maker.state.digest(), digest);
    assert_eq!(
        (
            again.replay.files,
            again.replay.unlogged,
            again.replay.unexpected
        ),
        (1, 0, 0)
    );
    assert_eq!(again.replay.actions, 1);
    let market = again.chain.markets[&Key::new(key.0, key.1)];
    assert_eq!(
        (market.inventory, market.open_long, market.open_short),
        (-2_000, 3_000, 1_000)
    );
    assert_eq!(
        (
            market.fair,
            market.half_spread,
            market.slope,
            market.sequence
        ),
        (before.fair, before.half_spread, before.slope, 1)
    );
    assert_eq!(again.chain.sequence, 1);
    let quote_after = parsed(again.quote(
        world.now + 5 * SECOND,
        &query(&[
            ("market", key.0),
            ("tenor", key.1),
            ("side", "buy"),
            ("lots", "1.000"),
        ]),
    ));
    assert_eq!(quote_after.1["price"], quote_before.1["price"]);

    // the price file already relayed is not relayed again, and nothing is republished
    world.run(&mut again, 3);
    let events = &world.events()[0].1;
    assert_eq!(events.iter().filter(|e| e.kind == "price.file").count(), 1);
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "action.publish_update")
            .count(),
        1
    );
    // and the session carries on in the same file, with trades against the same book
    let (status, more) = trade(&mut again, world.now, ALICE, key, "sell", "3.000");
    assert_eq!(
        (status, more["position"]["lots"].as_str()),
        (200, Some("0.000"))
    );
    assert!(world.replays(Settings::default()).0);
}

fn query(pairs: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn a_feed_outage_pauses_the_venue_and_a_fresh_price_file_brings_it_back() {
    let mut world = World::new("outage");
    let mut runner = live(&mut world);
    let key = ("dallas_tavg", "1M");
    trade(&mut runner, world.now, ALICE, key, "buy", "2.000");

    // the pricing step stops. The loop keeps turning for nineteen hours.
    world.wait(&mut runner, 19 * HOUR);
    assert_eq!(runner.maker.state.paused.len(), 2);
    assert!(
        runner.maker.state.paused["dallas_tavg"]
            .reason
            .starts_with("stale: no price file for 18 hours")
    );
    assert!(runner.chain.markets[&Key::new(key.0, key.1)].paused);
    // nothing that adds to the house's exposure fills, and a trader can still get out
    let (status, refused) = trade(&mut runner, world.now, BOB, key, "buy", "1.000");
    assert_eq!((status, refused["error"].as_str()), (409, Some("paused")));
    let (status, out) = trade(&mut runner, world.now, ALICE, key, "sell", "2.000");
    assert_eq!((status, out["filled"].as_str()), (200, Some("2.000")));
    // an old price was never republished to look fresh
    assert_eq!(runner.maker.state.sequence, 1);

    world.publish_prices("2026-11-11", 14.1);
    world.run(&mut runner, 4);
    assert!(runner.maker.state.paused.is_empty());
    assert_eq!(runner.maker.state.sequence, 2);
    let (status, _) = trade(&mut runner, world.now, BOB, key, "buy", "1.000");
    assert_eq!(status, 200);
    assert!(world.replays(Settings::default()).0);
}

#[test]
fn an_inbox_that_cannot_be_read_is_reported_and_does_not_stop_the_loop() {
    let mut world = World::new("inbox");
    let mut runner = live(&mut world);
    let log = world
        .root
        .join("events")
        .join(format!("{}.jsonl", date_of(world.now)));
    let good = fs::read(&log).unwrap();
    fs::write(&log, [good.as_slice(), b"not json\n"].concat()).unwrap();
    world.run(&mut runner, 3);
    assert!(
        runner
            .inbox_error
            .as_ref()
            .unwrap()
            .contains("not an event")
    );
    let (status, _) = trade(
        &mut runner,
        world.now,
        ALICE,
        ("dallas_tavg", "1M"),
        "buy",
        "1.000",
    );
    assert_eq!(status, 200);
    let shown = runner.status(world.now);
    assert!(
        shown["inbox_error"]
            .as_str()
            .unwrap()
            .contains("not an event")
    );
    // mended: the inbox is read again from where it stopped
    fs::write(&log, &good).unwrap();
    world.publish_prices("2026-11-10", 13.7);
    world.run(&mut runner, 3);
    assert_eq!(
        (runner.inbox_error.clone(), runner.maker.state.sequence),
        (None, 2)
    );
    // an event type the inbox does not carry is passed over, not relayed
    let mut writer = LogWriter::open(&log, true).unwrap();
    writer
        .append(world.now, "paper.fill", "demo", body! {"market": "x"})
        .unwrap();
    world.run(&mut runner, 2);
    assert_eq!(runner.maker.state.bad_events, 0);
}

#[test]
fn failed_updates_pause_a_market_then_a_probe_brings_it_back() {
    let mut world = World::new("failures");
    let mut runner = live(&mut world);
    runner
        .chain
        .fail_next_updates(2, "dallas_tavg", "bundle not landed: leader skipped");
    world.wait(&mut runner, HOUR);
    world.publish_prices("2026-11-10", 13.9);
    world.run(&mut runner, 20);
    // two failures in a row: paused, and the next update left it out and landed
    assert!(runner.maker.state.paused.contains_key("dallas_tavg"));
    assert!(!runner.maker.state.paused.contains_key("ercot_west_wind3"));
    assert_eq!(
        (
            runner.maker.state.sequence,
            runner.maker.state.updates_failed
        ),
        (2, 2)
    );
    assert!(runner.chain.markets[&Key::new("dallas_tavg", "1M")].paused);
    assert_eq!(
        runner.chain.markets[&Key::new("dallas_tavg", "1M")].fair,
        13_587_994
    );
    // ten minutes on a probe carries it again, lands, and the market is resumed
    world.wait(&mut runner, 11 * 60 * SECOND);
    world.run(&mut runner, 3);
    assert!(runner.maker.state.paused.is_empty());
    assert_eq!(
        runner.chain.markets[&Key::new("dallas_tavg", "1M")].fair,
        13_900_000
    );
    assert!(!runner.chain.markets[&Key::new("dallas_tavg", "1M")].paused);
    let kinds: Vec<String> = world.events()[0]
        .1
        .iter()
        .filter(|e| e.is_action())
        .map(|e| e.kind.clone())
        .collect();
    assert_eq!(
        kinds.iter().filter(|k| *k == "action.pause_market").count(),
        1
    );
    assert_eq!(kinds.last().unwrap(), "action.resume_market");
    assert!(world.replays(Settings::default()).0);
}

#[test]
fn the_log_turns_over_at_midnight_and_funding_is_charged_across_it() {
    let mut world = World::new("midnight");
    let mut runner = live(&mut world);
    let key = Key::new("dallas_tavg", "1M");
    trade(
        &mut runner,
        world.now,
        ALICE,
        ("dallas_tavg", "1M"),
        "buy",
        "2.000",
    );
    let midnight = (T0 / DAY_NS + 1) * DAY_NS;
    world.wait(&mut runner, midnight - world.now + 2 * 60 * SECOND);
    let files = world.events();
    let names: Vec<String> = files
        .iter()
        .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["2026-11-10.jsonl", "2026-11-11.jsonl"]);
    assert_eq!(files[1].1[0].seq, 0);
    assert!(files[1].1[0].ts >= midnight);
    // the long received the roll for the one day boundary: 2 lots at -0.255160 a day
    let trader = trader_id("a-test-salt", ALICE);
    assert_eq!(
        runner.maker.state.positions[&trader][&key].funding,
        2_000 * -255_160
    );
    let (_, account) = parsed(runner.account(&query(&[("client", ALICE)])));
    assert_eq!(account["positions"][0]["funding"], "0.510320000");
    // the two files replay as one session, and a restart reads both
    let (matched, digest) = world.replays(Settings::default());
    assert!(matched);
    assert_eq!(digest, runner.maker.state.digest());
    drop(runner);
    let again = world.open();
    assert_eq!(
        (again.replay.files, again.maker.state.digest()),
        (2, digest)
    );
}

#[test]
fn a_trade_is_checked_before_it_reaches_the_venue() {
    let mut world = World::new("checks");
    let mut runner = live(&mut world);
    let now = world.now;
    let mut ask = |request: Value| parsed(runner.trade(now, &request));
    let base = json!({"client": ALICE, "market": "dallas_tavg", "tenor": "1M", "side": "buy", "lots": "1.000"});
    let with = |field: &str, value: Value| {
        let mut request = base.clone();
        request[field] = value;
        request
    };
    for (request, code) in [
        (with("client", json!("short")), "bad_request"),
        (
            with("client", json!("has spaces in it and more")),
            "bad_request",
        ),
        (with("side", json!("hold")), "bad_request"),
        (with("lots", json!(1.5)), "bad_request"), // a float is never taken for a size
        (with("lots", json!("1.2345")), "bad_request"),
        (with("lots", json!("0.000")), "bad_request"),
        (with("lots", json!("25.001")), "bad_request"),
        (with("lots", json!("-1.000")), "bad_request"),
        (with("limit_price", json!(14.0)), "bad_request"),
        (with("expected_sequence", json!("1")), "bad_request"),
        (with("market", json!("atlantis_tavg")), "unknown_market"),
        (with("tenor", json!("7Y")), "unknown_market"),
        (with("limit_price", json!("13.000000")), "limit_price"),
        (with("expected_sequence", json!(9)), "wrong_sequence"),
    ] {
        let (status, answer) = ask(request.clone());
        assert_eq!(answer["error"], code, "{request}");
        assert!((400..500).contains(&status) && answer["message"].is_string());
    }
    // nothing above reached the log
    assert!(!world.events()[0].1.iter().any(|e| e.kind == "paper.fill"));
    // with a limit it can meet and the update in force, it fills
    let mut request = with("limit_price", json!("14.500000"));
    request["expected_sequence"] = json!(1);
    assert_eq!(ask(request).0, 200);
}

#[test]
fn one_trader_is_capped_and_the_house_refuses_past_its_limits() {
    let mut world = World::new("limits");
    let mut runner = live(&mut world);
    let key = ("dallas_tavg", "1M");
    // the slot cap: eight lots of new exposure in one slot, the rest refused
    let (_, first) = trade(&mut runner, world.now, ALICE, key, "buy", "12.000");
    assert_eq!(
        (first["filled"].as_str(), first["refused"].as_str()),
        (Some("8.000"), Some("4.000"))
    );
    let (status, same_slot) = trade(&mut runner, world.now, BOB, key, "buy", "1.000");
    assert_eq!(
        (status, same_slot["error"].as_str()),
        (409, Some("refused"))
    );
    // a new slot: Alice goes on to the position cap of twenty lots and no further
    for _ in 0..2 {
        world.now += SECOND;
        trade(&mut runner, world.now, ALICE, key, "buy", "8.000");
    }
    let trader = trader_id("a-test-salt", ALICE);
    assert_eq!(
        runner
            .maker
            .state
            .position(&trader, &Key::new(key.0, key.1)),
        20_000
    );
    world.now += SECOND;
    let (status, capped) = trade(&mut runner, world.now, ALICE, key, "buy", "1.000");
    assert_eq!(
        (status, capped["error"].as_str()),
        (409, Some("position_limit"))
    );
    // the house is at its own limit of twenty: nobody else can buy, anyone can sell
    let (status, full) = trade(&mut runner, world.now, BOB, key, "buy", "1.000");
    assert_eq!((status, full["error"].as_str()), (409, Some("refused")));
    let (status, sold) = trade(&mut runner, world.now, BOB, key, "sell", "2.000");
    assert_eq!((status, sold["filled"].as_str()), (200, Some("2.000")));
    // each buy cost more than the last, as the curve says
    let prices: Vec<f64> = world.events()[0]
        .1
        .iter()
        .filter(|e| e.kind == "paper.fill" && e.text("side") == Ok("buy"))
        .map(|e| e.text("price").unwrap().parse().unwrap())
        .collect();
    assert!(
        prices.windows(2).all(|pair| pair[1] > pair[0]),
        "{prices:?}"
    );
    assert!(world.replays(Settings::default()).0);
}

#[test]
fn the_page_files_show_the_venue_and_the_maker_and_no_secret() {
    let mut world = World::new("public");
    let mut runner = live(&mut world);
    trade(
        &mut runner,
        world.now,
        ALICE,
        ("dallas_tavg", "1M"),
        "buy",
        "2.000",
    );
    world.run(&mut runner, 2);
    let public = world.root.join("public");
    for name in ["venue.json", "maker.json"] {
        let path = public.join(name);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o644,
            "{name}"
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains(ALICE) && !text.contains("a-test-salt"),
            "{name}"
        );
    }
    assert!(
        fs::read_dir(&public).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with('.'))
    );

    let venue: Value =
        serde_json::from_slice(&fs::read(public.join("venue.json")).unwrap()).unwrap();
    assert_eq!(
        (venue["simulated"].as_bool(), venue["sequence"].as_u64()),
        (Some(true), Some(1))
    );
    let tenor = &venue["markets"]["dallas_tavg"]["tenors"]["1M"];
    assert_eq!(
        (tenor["fair"].as_str(), tenor["inventory"].as_str()),
        (Some("13.587994"), Some("-2.000"))
    );
    assert_eq!(
        (tenor["open_long"].as_str(), tenor["fills"].as_u64()),
        (Some("2.000"), Some(1))
    );
    let number = |v: &Value| v.as_str().unwrap().parse::<f64>().unwrap();
    // the house is short two, so its quote sits above fair, and size costs more
    assert!(number(&tenor["bid"]) < number(&tenor["ask"]));
    assert!(
        number(&tenor["ask"]) > 13.587994
            && number(&tenor["buy"]["5"]) > number(&tenor["buy"]["1"])
    );
    assert!(number(&tenor["sell"]["1"]) > number(&tenor["sell"]["5"]));
    assert_eq!(venue["markets"]["dallas_tavg"]["paused"], Value::Null);
    assert_eq!(venue["limits"]["max_position"], "20.000");
    // a wind sale can never be priced below zero
    assert!(number(&venue["markets"]["ercot_west_wind3"]["tenors"]["1W"]["sell"]["5"]) >= 0.0);

    let maker: Value =
        serde_json::from_slice(&fs::read(public.join("maker.json")).unwrap()).unwrap();
    assert_eq!(maker["published"]["sequence"], 1);
    assert_eq!(
        (
            maker["demo"]["trades"].as_u64(),
            maker["demo"]["traders"].as_u64()
        ),
        (Some(1), Some(1))
    );
    assert_eq!(maker["replay"]["matched"], true);
    assert_eq!(maker["chain"]["stub"], true);
    assert_eq!(maker["book"][0]["inventory"], "-2.000");
    let recent: Vec<&str> = maker["recent"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        recent,
        [
            "price.file",
            "action.publish_update",
            "chain.update_landed",
            "paper.fill"
        ]
    );
    assert_eq!(iso(T0), "2026-11-10T08:40:00Z");
    assert_eq!(date_of(951_782_400 * SECOND), "2000-02-29");
}

#[test]
fn a_log_the_maker_would_not_have_written_stops_a_strict_start() {
    let mut world = World::new("strict");
    let runner = live(&mut world);
    drop(runner);
    let log = &world.events()[0].0.clone();
    let mut writer = LogWriter::open(log, true).unwrap();
    writer
        .append(
            world.now,
            "action.pause_market",
            "maker",
            body! {"market": "dallas_tavg", "reason": "by hand"},
        )
        .unwrap();
    drop(writer);
    let refused = Runner::open(world.config(), world.now + SECOND)
        .err()
        .unwrap();
    assert!(
        refused.contains("a replay does not decide it") && refused.contains("action.pause_market")
    );
    let mut config = world.config();
    config.strict = false;
    let lenient = Runner::open(config, world.now + SECOND).unwrap();
    assert_eq!(lenient.replay.unexpected, 1);
    assert_eq!(lenient.status(world.now)["replay"]["matched"], false);
}

fn http(runner: &mut Runner, now: u64, raw: &str) -> (u16, String, String) {
    let mut stream = TcpStream::connect(runner.address().unwrap()).unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    runner.step(now).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, head.to_string(), body.to_string())
}

fn post(path: &str, body: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

fn get(path: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n")
}

#[test]
fn the_http_adapter_answers_trades_quotes_accounts_and_the_page() {
    let mut world = World::new("http");
    let site = world.root.join("site");
    fs::create_dir_all(site.join("assets")).unwrap();
    fs::write(
        site.join("index.html"),
        "<!doctype html><title>page</title>",
    )
    .unwrap();
    fs::write(site.join("assets/app.js"), "export {};").unwrap();
    fs::write(site.join(".secret"), "no").unwrap();
    fs::write(world.root.join("outside.txt"), "no").unwrap();
    let mut config = world.config();
    config.listen = Some("127.0.0.1:0".parse().unwrap());
    config.site = Some(site);
    let mut runner = Runner::open(config, world.now).unwrap();
    world.run(&mut runner, 2);
    world.publish_prices("2026-11-10", 13.587994);
    world.run(&mut runner, 3);
    let mut now = world.now;
    let mut call = |runner: &mut Runner, raw: String| {
        now += SECOND;
        http(runner, now, &raw)
    };

    let order = json!({"client": ALICE, "market": "dallas_tavg", "tenor": "1M", "side": "buy", "lots": "1.000"});
    let (status, head, body) = call(&mut runner, post("/api/trade", &order.to_string()));
    assert_eq!(status, 200, "{body}");
    assert!(
        head.contains("Content-Type: application/json") && head.contains("Cache-Control: no-store")
    );
    let filled: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(filled["filled"], "1.000");

    let (status, _, body) = call(&mut runner, get(&format!("/api/account?client={ALICE}")));
    let account: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        (status, account["positions"][0]["lots"].as_str()),
        (200, Some("1.000"))
    );
    assert_eq!(account["positions"][0]["entry"], filled["price"]);

    let (status, _, body) = call(
        &mut runner,
        get("/api/quote?market=dallas_tavg&tenor=1M&side=sell&lots=2.000"),
    );
    let quote: Value = serde_json::from_str(&body).unwrap();
    assert_eq!((status, quote["filled"].as_str()), (200, Some("2.000")));
    let (status, _, body) = call(&mut runner, get("/api/health"));
    assert!(status == 200 && body.contains("\"ok\":true"));
    let (status, _, body) = call(&mut runner, get("/data/venue.json"));
    assert!(status == 200 && body.contains("\"dallas_tavg\""));

    // the page, served from here when no web server is in front
    let (status, head, body) = call(&mut runner, get("/"));
    assert!(status == 200 && head.contains("text/html") && body.contains("<title>page</title>"));
    let (status, head, _) = call(&mut runner, get("/assets/app.js"));
    assert!(status == 200 && head.contains("text/javascript"));
    for hidden in [
        "/.secret",
        "/../outside.txt",
        "/assets/../../outside.txt",
        "/%2e%2e/outside.txt",
        "/nothing.html",
    ] {
        assert_eq!(call(&mut runner, get(hidden)).0, 404, "{hidden}");
    }

    // what is not a call this answers
    assert_eq!(call(&mut runner, post("/api/trade", "not json")).0, 400);
    assert_eq!(call(&mut runner, post("/api/trade", "[1,2]")).0, 400);
    assert_eq!(call(&mut runner, get("/api/trade")).0, 405);
    assert_eq!(call(&mut runner, post("/api/quote", "{}")).0, 405);
    assert_eq!(
        call(
            &mut runner,
            "DELETE /assets/app.js HTTP/1.1\r\n\r\n".to_string()
        )
        .0,
        405
    );
    assert_eq!(call(&mut runner, "nonsense\r\n\r\n".to_string()).0, 400);
    let large = format!(
        "POST /api/trade HTTP/1.1\r\nContent-Length: 999999\r\n\r\n{}",
        "x".repeat(64)
    );
    assert_eq!(call(&mut runner, large).0, 413);
    // a client that sends half a request and stops is dropped after the timeout
    let mut slow = TcpStream::connect(runner.address().unwrap()).unwrap();
    slow.write_all(b"POST /api/trade HTTP/1.1\r\nContent-Length: 50\r\n\r\n{")
        .unwrap();
    let (status, _, _) = {
        let late = world.now + 10 * HOUR;
        runner.step(late).unwrap();
        let mut answer = String::new();
        slow.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 400"), "{answer}");
        // and the loop is still turning
        http(&mut runner, late + SECOND, &get("/api/health"))
    };
    assert_eq!(status, 200);
}

/// The inbox the Python pricing step writes (`tests/fixtures/inbox/`, pinned by
/// `tests/test_inbox_fixture.py`): the maker relays its event, reads the price file it
/// names by hash, and publishes.
#[test]
fn the_maker_runs_on_the_inbox_the_python_pricing_step_writes() {
    let mut world = World::new("python");
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/inbox");
    let inbox = world.root.join("events");
    for entry in fs::read_dir(fixture.join("prices")).unwrap() {
        let path = entry.unwrap().path();
        fs::copy(&path, inbox.join("prices").join(path.file_name().unwrap())).unwrap();
    }
    fs::copy(
        fixture.join("2026-11-12.jsonl"),
        inbox.join("2026-11-12.jsonl"),
    )
    .unwrap();
    let mut runner = world.open();
    world.run(&mut runner, 3);
    let state = &runner.maker.state;
    assert_eq!(
        (
            state.sequence,
            state.price_file_error.clone(),
            state.bad_events
        ),
        (1, None, 0)
    );
    let file = state.price_file.clone().unwrap();
    assert_eq!((file.issue.as_str(), file.rows.len()), ("2026-11-12", 3));
    assert_eq!(
        runner.chain.markets[&Key::new("dallas_tavg", "1M")].fair,
        13_587_994
    );
    assert_eq!(
        runner.chain.markets[&Key::new("ercot_west_wind3", "1W")]
            .settings
            .floor,
        Some(0)
    );
    let (status, bought) = trade(
        &mut runner,
        world.now,
        ALICE,
        ("ercot_west_wind3", "1W"),
        "buy",
        "1.000",
    );
    assert_eq!((status, bought["filled"].as_str()), (200, Some("1.000")));
    // the relayed event keeps the body the pricing step wrote
    let events = &world.events()[0].1;
    let relayed = events.iter().find(|e| e.kind == "price.file").unwrap();
    assert_eq!(
        (relayed.source.as_str(), relayed.count("rows").unwrap()),
        ("pricing", 3)
    );
    assert!(world.replays(Settings::default()).0);
}
