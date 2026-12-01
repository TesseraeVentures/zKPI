//! The reconciler and the maker as one machine, driven the way the run loop
//! drives them: each event is logged and fed in, each action it decides is
//! logged and fed back, and a stub answers for the chain.

use std::rc::Rc;

use maker_log::serde_json::{Value, json};
use maker_log::{Action, Body, Event, Machine, body};
use maker_reconcile::{Maker, Settings, check_replay};
use maker_state::testing::{MemoryFiles, Session, price_file, row};
use maker_state::{DAY_NS, Key};

const T0: u64 = 1_794_300_000_000_000_000; // 2026-11-10 08:40:00 UTC
const SECOND: u64 = 1_000_000_000;
const HOUR: u64 = 3_600 * SECOND;

struct Harness {
    maker: Maker<Rc<MemoryFiles>>,
    files: Rc<MemoryFiles>,
    session: Session,
    slot: u64,
}

fn rows(dallas: f64) -> Vec<Value> {
    vec![
        row("dallas_tavg", "1D", 1, 19.445166, 0.806, -5.8396),
        row("dallas_tavg", "1M", 30, dallas, 0.2835, -0.25516),
        row("ercot_west_wind3", "1W", 7, 371.25, 21.5, 3.5),
    ]
}

impl Harness {
    fn new(settings: Settings) -> Self {
        let files = Rc::new(MemoryFiles::new());
        let mut harness = Harness {
            maker: Maker::new(settings, files.clone()),
            files,
            session: Session::new(),
            slot: 1_000,
        };
        harness.feed(
            T0,
            "chain.slot",
            "chain",
            body! {"slot": 1_000, "bundles": true},
        );
        harness
    }

    /// Log an event, feed it in, and log and feed back whatever is decided.
    fn feed(&mut self, ts: u64, kind: &str, source: &str, body: Body) -> Vec<Action> {
        let event = self.session.push(ts, kind, source, body);
        self.take(event)
    }

    fn take(&mut self, event: Event) -> Vec<Action> {
        let actions = self.maker.update(&event);
        for action in &actions {
            let logged = self
                .session
                .push(event.ts, &action.kind, "maker", action.body.clone());
            assert!(
                self.maker.update(&logged).is_empty(),
                "an action led to another action"
            );
        }
        actions
    }

    fn tick(&mut self, ts: u64) -> Vec<Action> {
        self.feed(ts, "clock.tick", "timer", Body::new())
    }

    fn price(&mut self, ts: u64, issue: &str, dallas: f64) -> Vec<Action> {
        let event =
            self.session
                .price_file(ts, &self.files, issue, price_file(issue, rows(dallas)));
        self.take(event)
    }

    fn land(&mut self, ts: u64, sequence: u64) -> Vec<Action> {
        self.slot += 5;
        self.feed(
            ts,
            "chain.update_landed",
            "chain",
            body! {"sequence": sequence, "slot": self.slot},
        )
    }

    fn fail(&mut self, ts: u64, sequence: u64, market: &str) -> Vec<Action> {
        self.feed(
            ts,
            "chain.update_failed",
            "chain",
            body! {"sequence": sequence, "market": market, "reason": "bundle not landed"},
        )
    }

    fn fill(
        &mut self,
        ts: u64,
        key: (&str, &str),
        side: &str,
        lots: &str,
        price: &str,
    ) -> Vec<Action> {
        let event = self.session.paper_fill(
            ts,
            key.0,
            key.1,
            side,
            lots,
            price,
            "trader",
            self.maker.state.sequence,
        );
        self.take(event)
    }

    /// A first price file, published and landed.
    fn live(settings: Settings) -> Self {
        let mut harness = Harness::new(settings);
        let asked = harness.price(T0 + SECOND, "2026-11-10", 13.587994);
        assert_eq!(kinds(&asked), ["action.publish_update"]);
        assert!(harness.land(T0 + 2 * SECOND, 1).is_empty());
        harness
    }
}

fn kinds(actions: &[Action]) -> Vec<&str> {
    actions.iter().map(|action| action.kind.as_str()).collect()
}

fn publish(actions: &[Action]) -> &Body {
    let found: Vec<&Action> = actions
        .iter()
        .filter(|a| a.kind == "action.publish_update")
        .collect();
    assert_eq!(found.len(), 1, "{actions:?}");
    &found[0].body
}

#[test]
fn a_new_price_file_is_published_once() {
    let mut h = Harness::new(Settings::default());
    assert!(h.tick(T0 + SECOND).is_empty()); // nothing to quote from yet
    let asked = h.price(T0 + 2 * SECOND, "2026-11-10", 13.587994);
    assert_eq!(
        Value::Object(publish(&asked).clone()),
        json!({"sequence": 1, "issue": "2026-11-10", "markets": "all", "bundle": true, "tip_lamports": 10_000})
    );
    // the executor reads the entries the action stands for
    let (sequence, entries) = h.maker.pending_entries().unwrap();
    assert_eq!((sequence, entries.len()), (1, 3));
    assert_eq!(
        entries[&Key::new("dallas_tavg", "1M")].fair.to_string(),
        "13.587994"
    );

    // not again while it is pending, and not again once it has landed
    for second in 3..30 {
        assert!(h.tick(T0 + second * SECOND).is_empty());
    }
    assert!(h.land(T0 + 30 * SECOND, 1).is_empty());
    assert_eq!(h.maker.state.published.len(), 3);
    for second in 31..120 {
        assert!(h.tick(T0 + second * SECOND).is_empty());
    }

    // the next file is the next update
    let asked = h.price(T0 + 6 * HOUR, "2026-11-10", 13.9);
    assert_eq!(publish(&asked)["sequence"], 2);
    h.land(T0 + 6 * HOUR + SECOND, 2);
    assert_eq!(
        h.maker.state.published[&Key::new("dallas_tavg", "1M")]
            .entry
            .fair
            .to_string(),
        "13.900000"
    );
    assert_eq!(h.maker.state.updates_landed, 2);
}

#[test]
fn an_update_goes_as_a_bundle_only_when_the_leader_takes_bundles() {
    let mut h = Harness::new(Settings::default());
    h.feed(
        T0 + SECOND,
        "chain.slot",
        "chain",
        body! {"slot": 1_003, "bundles": false},
    );
    let asked = h.price(T0 + 2 * SECOND, "2026-11-10", 13.587994);
    assert_eq!(
        (&publish(&asked)["bundle"], &publish(&asked)["tip_lamports"]),
        (&json!(false), &json!(0))
    );
}

#[test]
fn a_file_that_moves_nothing_waits_until_an_update_is_due() {
    let mut h = Harness::live(Settings::default());
    // the same fair values again, three hours on: nothing has moved, nothing is sent
    assert!(h.price(T0 + 3 * HOUR, "2026-11-10", 13.587994).is_empty());
    assert!(h.tick(T0 + 5 * HOUR).is_empty());
    // six hours after the last update landed it goes anyway, so the chain's price stays fresh
    let asked = h.tick(T0 + 6 * HOUR + 3 * SECOND);
    assert_eq!(publish(&asked)["sequence"], 2);
    h.land(T0 + 6 * HOUR + 4 * SECOND, 2);
    // and the same file is never published twice, however long the feed is quiet
    assert!(h.tick(T0 + 13 * HOUR).is_empty());
}

#[test]
fn the_publish_threshold_holds_back_a_small_move() {
    let settings = Settings {
        publish_threshold: 500,
        ..Settings::default()
    };
    let mut h = Harness::live(settings);
    let half = h.maker.state.published[&Key::new("dallas_tavg", "1M")]
        .entry
        .half_spread as f64
        / 1e9;
    // a quarter of a half spread: inside the threshold
    assert!(
        h.price(T0 + HOUR, "2026-11-10", 13.587994 + half / 4.0)
            .is_empty()
    );
    // three quarters: past it
    let asked = h.price(T0 + 2 * HOUR, "2026-11-10", 13.587994 + 0.75 * half);
    assert_eq!(publish(&asked)["sequence"], 2);
}

#[test]
fn an_update_with_no_answer_is_sent_again_and_a_failed_one_after_a_wait() {
    let mut h = Harness::new(Settings::default());
    h.price(T0 + SECOND, "2026-11-10", 13.587994);
    assert!(h.tick(T0 + 60 * SECOND).is_empty());
    let again = h.tick(T0 + 62 * SECOND);
    assert_eq!(publish(&again)["sequence"], 1);
    assert_eq!(h.maker.state.pending.as_ref().unwrap().attempts, 2);
    assert!(h.tick(T0 + 63 * SECOND).is_empty());

    // it fails: no longer pending, and sent again once the wait is over
    assert!(h.fail(T0 + 64 * SECOND, 1, "dallas_tavg").is_empty());
    assert!(h.maker.state.pending.is_none());
    assert!(h.tick(T0 + 66 * SECOND).is_empty());
    let retry = h.tick(T0 + 69 * SECOND);
    assert_eq!(publish(&retry)["sequence"], 1);
    assert!(h.land(T0 + 70 * SECOND, 1).is_empty());
    assert!(h.maker.state.failures.is_empty() && h.maker.state.paused.is_empty());
}

#[test]
fn a_market_whose_updates_keep_failing_is_paused_left_out_probed_and_resumed() {
    let mut h = Harness::live(Settings::default());
    let asked = h.price(T0 + HOUR, "2026-11-10", 13.9);
    assert_eq!(publish(&asked)["sequence"], 2);
    assert!(h.fail(T0 + HOUR + SECOND, 2, "dallas_tavg").is_empty());
    h.tick(T0 + HOUR + 7 * SECOND); // the retry
    let second = h.fail(T0 + HOUR + 8 * SECOND, 2, "dallas_tavg");
    assert_eq!(kinds(&second), ["action.pause_market"]);
    assert_eq!(second[0].body["market"], "dallas_tavg");
    assert!(
        second[0].body["reason"]
            .as_str()
            .unwrap()
            .starts_with("failed: 2 updates in a row")
    );
    assert!(!h.maker.state.paused.contains_key("ercot_west_wind3"));

    // the next update leaves the paused market out, so the others stay fresh
    let asked = h.tick(T0 + HOUR + 14 * SECOND);
    assert_eq!(publish(&asked)["markets"], json!(["ercot_west_wind3"]));
    assert!(h.land(T0 + HOUR + 15 * SECOND, 2).is_empty());
    assert!(h.maker.state.paused.contains_key("dallas_tavg"));
    assert_eq!(
        h.maker.state.published[&Key::new("dallas_tavg", "1M")].sequence,
        1
    );
    for minute in 1..10 {
        assert!(
            h.tick(T0 + HOUR + 15 * SECOND + minute * 60 * SECOND)
                .is_empty()
        );
    }

    // ten minutes on, an update carries it again as a probe
    let probe = h.tick(T0 + HOUR + 11 * 60 * SECOND);
    assert_eq!(
        (&publish(&probe)["markets"], &publish(&probe)["sequence"]),
        (&json!("all"), &json!(3))
    );
    let landed = h.land(T0 + HOUR + 11 * 60 * SECOND + SECOND, 3);
    assert_eq!(kinds(&landed), ["action.resume_market"]);
    assert!(h.maker.state.paused.is_empty() && h.maker.state.failures.is_empty());
    assert_eq!(
        h.maker.state.published[&Key::new("dallas_tavg", "1M")]
            .entry
            .fair
            .to_string(),
        "13.900000"
    );
    assert!(h.tick(T0 + 2 * HOUR).is_empty());
}

#[test]
fn a_probe_that_fails_leaves_the_market_paused_for_another_wait() {
    let mut h = Harness::live(Settings::default());
    h.price(T0 + HOUR, "2026-11-10", 13.9);
    h.fail(T0 + HOUR + SECOND, 2, "dallas_tavg");
    h.tick(T0 + HOUR + 7 * SECOND);
    h.fail(T0 + HOUR + 8 * SECOND, 2, "dallas_tavg");
    h.tick(T0 + HOUR + 14 * SECOND);
    h.land(T0 + HOUR + 15 * SECOND, 2);
    let probe = h.tick(T0 + HOUR + 11 * 60 * SECOND);
    assert_eq!(publish(&probe)["markets"], "all");
    assert!(
        h.fail(T0 + HOUR + 11 * 60 * SECOND + SECOND, 3, "dallas_tavg")
            .is_empty()
    );
    assert!(h.maker.state.paused.contains_key("dallas_tavg"));
    // no update is owed to the other market, so nothing is sent until the next probe
    for minute in 12..21 {
        assert!(
            h.tick(T0 + HOUR + minute * 60 * SECOND).is_empty(),
            "minute {minute}"
        );
    }
    let probe = h.tick(T0 + HOUR + 22 * 60 * SECOND);
    assert_eq!(publish(&probe)["markets"], "all");
}

#[test]
fn a_failure_that_names_no_market_pauses_them_all_until_an_update_lands() {
    let mut h = Harness::live(Settings::default());
    h.price(T0 + HOUR, "2026-11-10", 13.9);
    h.fail(T0 + HOUR + SECOND, 2, "all");
    h.tick(T0 + HOUR + 7 * SECOND);
    let paused = h.fail(T0 + HOUR + 8 * SECOND, 2, "all");
    assert_eq!(
        kinds(&paused),
        ["action.pause_market", "action.pause_market"]
    );
    // every market is cooling off: nothing is sent until the wait is over
    assert!(h.tick(T0 + HOUR + 60 * SECOND).is_empty());
    let probe = h.tick(T0 + HOUR + 11 * 60 * SECOND);
    assert_eq!(publish(&probe)["markets"], "all");
    let landed = h.land(T0 + HOUR + 11 * 60 * SECOND + SECOND, 2);
    assert_eq!(
        kinds(&landed),
        ["action.resume_market", "action.resume_market"]
    );
    assert!(h.maker.state.paused.is_empty());
}

#[test]
fn an_update_sent_twice_with_no_answer_pauses_every_market() {
    let mut h = Harness::live(Settings::default());
    h.price(T0 + HOUR, "2026-11-10", 13.9);
    let again = h.tick(T0 + HOUR + 62 * SECOND);
    assert_eq!(kinds(&again), ["action.publish_update"]);
    let third = h.tick(T0 + HOUR + 124 * SECOND);
    assert_eq!(
        kinds(&third),
        [
            "action.pause_market",
            "action.pause_market",
            "action.publish_update"
        ]
    );
    assert!(
        third[0].body["reason"]
            .as_str()
            .unwrap()
            .contains("no answer")
    );
    // it lands at last: fresh again
    let landed = h.land(T0 + HOUR + 125 * SECOND, 2);
    assert_eq!(
        kinds(&landed),
        ["action.resume_market", "action.resume_market"]
    );
}

#[test]
fn the_perps_instances_settings_change_the_wait_for_an_answer_and_the_guard() {
    let text = include_str!("../../../deploy/zkpi/maker-settings.json");
    let settings = Settings::from_json(&maker_log::serde_json::from_str(text).unwrap()).unwrap();
    assert_eq!(settings.pending_timeout_secs, 900);
    // the guard Ben turned on on 27 November: four times the half spread in each window
    assert_eq!(settings.schedule.guard_widen_milli, 4_000);
    assert!(!settings.schedule.guard_windows.is_empty());
    let default = Settings::default();
    let mut schedule = settings.schedule.clone();
    schedule.guard_widen_milli = default.schedule.guard_widen_milli;
    schedule.guard_windows = default.schedule.guard_windows.clone();
    assert_eq!(
        Settings {
            pending_timeout_secs: default.pending_timeout_secs,
            schedule,
            ..settings
        },
        default
    );
}

#[test]
fn a_market_paused_for_an_update_with_no_answer_stays_paused_until_one_comes() {
    let mut h = Harness::live(Settings::default());
    h.price(T0 + HOUR, "2026-11-10", 13.9);
    h.tick(T0 + HOUR + 62 * SECOND);
    let third = h.tick(T0 + HOUR + 124 * SECOND);
    assert_eq!(
        kinds(&third),
        [
            "action.pause_market",
            "action.pause_market",
            "action.publish_update"
        ]
    );
    // The update was sent again a second ago, and that is not an answer: nothing is resumed.
    assert!(h.tick(T0 + HOUR + 125 * SECOND).is_empty());
    assert_eq!(h.maker.state.paused.len(), 2);
    // An hour of silence: the update is asked for again each minute and nothing else is done.
    let mut asked = 0;
    for minute in 3..63 {
        for second in [5, 15, 25, 35, 45, 55] {
            let actions = h.tick(T0 + HOUR + (minute * 60 + second) * SECOND);
            assert!(
                kinds(&actions)
                    .iter()
                    .all(|kind| *kind == "action.publish_update"),
                "{:?}",
                kinds(&actions)
            );
            asked += actions.len();
        }
    }
    assert!((50..=60).contains(&asked), "{asked}");
    assert_eq!(h.maker.state.paused.len(), 2);
    // The answer comes, and only then are the markets back.
    let landed = h.land(T0 + 2 * HOUR + 4 * 60 * SECOND, 2);
    assert_eq!(
        kinds(&landed),
        ["action.resume_market", "action.resume_market"]
    );
    assert!(h.maker.state.paused.is_empty());
}

#[test]
fn a_feed_outage_pauses_every_market_and_a_fresh_file_brings_them_back() {
    let mut h = Harness::live(Settings::default());
    assert!(h.tick(T0 + 17 * HOUR).is_empty());
    let stale = h.tick(T0 + 18 * HOUR + 2 * SECOND);
    assert_eq!(
        kinds(&stale),
        ["action.pause_market", "action.pause_market"]
    );
    assert_eq!(stale[0].body["reason"], "stale: no price file for 18 hours");
    assert!(h.tick(T0 + 30 * HOUR).is_empty()); // still down, already paused, nothing resent

    // the feed is back: the file is published first, and only once it has landed
    // are the markets resumed
    let asked = h.price(T0 + 31 * HOUR, "2026-11-11", 14.2);
    assert_eq!(kinds(&asked), ["action.publish_update"]);
    let landed = h.land(T0 + 31 * HOUR + SECOND, 2);
    assert_eq!(
        kinds(&landed),
        ["action.resume_market", "action.resume_market"]
    );
    assert!(h.maker.state.paused.is_empty());
}

#[test]
fn a_daily_loss_past_the_limit_pauses_the_market_until_the_next_day() {
    // five lot-moves: the 1M tenor moves 0.2835 a day, so a loss past 1.4175 unit-lots
    let settings = Settings {
        loss_limit: Some(5_000),
        ..Settings::default()
    };
    let mut h = Harness::live(settings);
    let key = ("dallas_tavg", "1M");
    // a trader buys ten lots at 13.70, then the model's fair value jumps by 0.2
    assert!(
        h.fill(T0 + HOUR, key, "buy", "10.000", "13.700000")
            .is_empty()
    );
    let jump = h.price(T0 + 2 * HOUR, "2026-11-10", 13.587994 + 0.3);
    assert_eq!(
        kinds(&jump),
        ["action.pause_market", "action.publish_update"]
    );
    assert!(
        jump[0].body["reason"]
            .as_str()
            .unwrap()
            .starts_with("loss: the house is down more than 5.000 lot-moves today in 1M")
    );
    assert_eq!(jump[0].body["market"], "dallas_tavg");
    h.land(T0 + 2 * HOUR + SECOND, 2);
    assert!(h.maker.state.paused.contains_key("dallas_tavg"));
    assert!(h.tick(T0 + 10 * HOUR).is_empty());
    // midnight UTC: a new day's loss starts from nothing
    let midnight = (T0 / DAY_NS + 1) * DAY_NS;
    let resumed = h.tick(midnight + SECOND);
    assert_eq!(kinds(&resumed), ["action.resume_market"]);

    // with the limit off, the same loss pauses nothing
    let mut calm = Harness::live(Settings {
        loss_limit: None,
        ..Settings::default()
    });
    calm.fill(T0 + HOUR, key, "buy", "10.000", "13.700000");
    assert_eq!(
        kinds(&calm.price(T0 + 2 * HOUR, "2026-11-10", 13.887994)),
        ["action.publish_update"]
    );
}

#[test]
fn a_hedge_follows_inventory_only_where_a_rule_says_how() {
    let rule = json!({"hedges": [{"market": "ercot_west_wind3", "tenors": ["1W"], "venue": "CME",
        "contract": "Wind Power U.S. Texas ERCOT", "ratio": "0.750", "band": "1.000"}]});
    let mut h = Harness::live(Settings::from_json(&rule).unwrap());
    let key = ("ercot_west_wind3", "1W");
    // a trader sells one lot: the house is long one, the hedge would be 0.75, inside the band
    assert!(
        h.fill(T0 + HOUR, key, "sell", "1.000", "371.000000")
            .is_empty()
    );
    // three more: long four, so sell three of the listed contract
    let hedged = h.fill(T0 + HOUR + SECOND, key, "sell", "3.000", "370.500000");
    assert_eq!(kinds(&hedged), ["action.hedge"]);
    assert_eq!(
        Value::Object(hedged[0].body.clone()),
        json!({"venue": "CME", "contract": "Wind Power U.S. Texas ERCOT", "side": "sell",
               "size": "3.000", "reason": "inventory 4.000 lots in ercot_west_wind3"})
    );
    assert!(h.tick(T0 + HOUR + 2 * SECOND).is_empty()); // the hedge is on: nothing more to do
    // the trader buys the four back: the hedge comes off
    let unwound = h.fill(T0 + HOUR + 3 * SECOND, key, "buy", "4.000", "372.000000");
    assert_eq!(
        (
            unwound[0].body["side"].as_str(),
            unwound[0].body["size"].as_str()
        ),
        (Some("buy"), Some("3.000"))
    );

    // and with no rule the same inventory hedges nothing
    let mut plain = Harness::live(Settings::default());
    assert!(
        plain
            .fill(T0 + HOUR, key, "sell", "8.000", "370.000000")
            .is_empty()
    );
}

#[test]
fn a_replay_of_the_log_decides_what_the_live_run_logged() {
    let mut h = Harness::live(Settings::default());
    h.price(T0 + HOUR, "2026-11-10", 13.9);
    h.fail(T0 + HOUR + SECOND, 2, "dallas_tavg");
    h.tick(T0 + HOUR + 7 * SECOND);
    h.fail(T0 + HOUR + 8 * SECOND, 2, "dallas_tavg");
    h.tick(T0 + HOUR + 14 * SECOND);
    h.land(T0 + HOUR + 15 * SECOND, 2);
    h.fill(
        T0 + HOUR + 20 * SECOND,
        ("ercot_west_wind3", "1W"),
        "buy",
        "2.000",
        "372.100000",
    );
    h.tick(T0 + HOUR + 11 * 60 * SECOND);
    h.land(T0 + HOUR + 11 * 60 * SECOND + SECOND, 3);
    h.tick(T0 + 20 * HOUR);
    let events = h.session.events.clone();
    let logged = events.iter().filter(|e| e.is_action()).count();
    assert!(logged >= 7, "{logged}");

    let mut fresh = Maker::new(Settings::default(), h.files.clone());
    let verdict = check_replay(&events, &mut fresh).unwrap();
    assert!(verdict.matches(), "{verdict:?}");
    assert!(verdict.unlogged.is_empty() && verdict.unexpected.is_empty());
    assert_eq!(verdict.events, events.len());
    assert_eq!(fresh.state.digest(), h.maker.state.digest());

    // other settings would have decided otherwise, and the check says so
    let mut other = Maker::new(
        Settings {
            max_failures: 5,
            ..Settings::default()
        },
        h.files.clone(),
    );
    let verdict = check_replay(&events, &mut other).unwrap();
    assert!(!verdict.matches());
    assert!(
        verdict
            .unexpected
            .iter()
            .any(|(_, a)| a.kind == "action.pause_market")
    );

    // a crash between an event and its action leaves the action out of the log:
    // the replay decides it, and reports it as never logged
    let cut = events
        .iter()
        .position(|e| e.kind == "action.pause_market")
        .unwrap();
    let mut torn = events[..cut].to_vec();
    torn.push(Event {
        seq: cut as u64,
        ts: events[cut].ts,
        kind: "clock.tick".into(),
        source: "timer".into(),
        body: Body::new(),
    });
    let mut fresh = Maker::new(Settings::default(), h.files.clone());
    let verdict = check_replay(&torn, &mut fresh).unwrap();
    assert_eq!(verdict.unlogged.len(), 2); // decided at the failure, and again at the next event
    assert!(verdict.unexpected.is_empty());
}

fn guarded() -> Settings {
    let mut settings = Settings::default();
    settings.schedule.guard_secs = 900;
    settings.schedule.guard_widen_milli = 3_000;
    settings
}

#[test]
fn the_guard_sends_the_same_prices_wider_before_a_release_and_never_narrows_them_itself() {
    // T0 is 08:40 UTC: the next release is 12:00, 12,000 seconds on, and the guard is 900
    let key = Key::new("dallas_tavg", "1M");
    let mut plain = Harness::live(Settings::default());
    assert!(plain.tick(T0 + 11_500 * SECOND).is_empty()); // no guard unless it is set

    let mut h = Harness::live(guarded());
    let narrow = h.maker.state.published[&key].entry;
    assert!(h.tick(T0 + 11_099 * SECOND).is_empty());
    let asked = h.tick(T0 + 11_100 * SECOND);
    assert_eq!(kinds(&asked), ["action.publish_update"]);
    assert_eq!(
        Value::Object(publish(&asked).clone()),
        json!({"sequence": 2, "issue": "2026-11-10", "markets": "all", "bundle": true, "tip_lamports": 10_000})
    );
    let (_, entries) = h.maker.pending_entries().unwrap();
    let wide = entries[&key];
    assert_eq!(
        (wide.fair, wide.half_spread, wide.slope),
        (narrow.fair, narrow.half_spread * 3, narrow.slope)
    );
    // the price is as old as it was: less of its life goes with the second update
    assert!(wide.stale_after_slots < narrow.stale_after_slots);
    assert!(wide.stale_after_slots > 0);

    // once only, through the release and after it: narrowing waits for the next file
    assert!(h.tick(T0 + 11_101 * SECOND).is_empty());
    assert!(h.land(T0 + 11_102 * SECOND, 2).is_empty());
    for second in (11_160..14_400).step_by(60) {
        assert!(h.tick(T0 + second * SECOND).is_empty(), "{second}");
    }
    assert_eq!(
        h.maker.state.published[&key].entry.half_spread,
        narrow.half_spread * 3
    );

    // the next file, at 12:40 UTC, brings the usual width back
    let asked = h.price(T0 + 4 * HOUR, "2026-11-10", 13.9);
    assert_eq!(publish(&asked)["sequence"], 3);
    h.land(T0 + 4 * HOUR + SECOND, 3);
    assert_eq!(
        h.maker.state.published[&key].entry.half_spread,
        narrow.half_spread
    );
    // and the guard comes again before 18:00 UTC
    assert!(h.tick(T0 + 9 * HOUR).is_empty()); // 17:40
    let asked = h.tick(T0 + 9 * HOUR + 6 * 60 * SECOND); // 17:46
    assert_eq!(publish(&asked)["sequence"], 4);
    h.land(T0 + 9 * HOUR + 6 * 60 * SECOND + SECOND, 4);

    // the session replays to what was logged, under the same settings
    let events = h.session.events.clone();
    let mut fresh = Maker::new(guarded(), h.files.clone());
    let verdict = check_replay(&events, &mut fresh).unwrap();
    assert!(verdict.matches(), "{verdict:?}");
    assert_eq!(fresh.state.digest(), h.maker.state.digest());
}

#[test]
fn a_forecast_run_that_arrives_is_answered_with_a_wider_spread_until_it_is_priced() {
    let mut settings = Settings::default();
    settings.schedule.guard_widen_milli = 4_000; // no guard before a release: only the arrival
    let mut h = Harness::live(settings.clone());
    let key = Key::new("dallas_tavg", "1M");
    let narrow = h.maker.state.published[&key].entry;
    assert!(h.tick(T0 + 60 * SECOND).is_empty());

    // the feed says ECMWF's run can be read: the same prices go out four times as wide
    let asked = h.feed(
        T0 + 600 * SECOND,
        "forecast.run",
        "feed",
        body! {"model": "ecmwf_ifs025", "run": "2026-11-10T00:00:00Z", "path": "runs/x.json", "sha256": "00"},
    );
    assert_eq!(kinds(&asked), ["action.publish_update"]);
    assert_eq!(publish(&asked)["sequence"], 2);
    let (_, entries) = h.maker.pending_entries().unwrap();
    assert_eq!(
        (entries[&key].fair, entries[&key].half_spread),
        (narrow.fair, narrow.half_spread * 4)
    );
    h.land(T0 + 601 * SECOND, 2);
    // another model's run while the first is unpriced changes nothing on chain
    let again = h.feed(
        T0 + 700 * SECOND,
        "forecast.run",
        "feed",
        body! {"model": "ncep_gfs013", "run": "2026-11-10T00:00:00Z", "path": "runs/y.json", "sha256": "01"},
    );
    assert!(again.is_empty());
    for second in (720..3_600).step_by(120) {
        assert!(h.tick(T0 + second * SECOND).is_empty(), "{second}");
    }

    // the reprice lands: the usual width is back with the new prices
    let asked = h.price(T0 + HOUR, "2026-11-10", 13.9);
    assert_eq!(publish(&asked)["sequence"], 3);
    h.land(T0 + HOUR + SECOND, 3);
    assert_eq!(
        h.maker.state.published[&key].entry.half_spread,
        narrow.half_spread
    );
    assert!(h.tick(T0 + HOUR + 60 * SECOND).is_empty());

    // A reprice that moves nothing still takes the guard's width off. On the host the
    // first reprice after an arrival can price the same forecasts again, and without
    // this the wide spread stayed until the next update fell due, six hours on.
    let asked = h.feed(
        T0 + 2 * HOUR,
        "forecast.run",
        "feed",
        body! {"model": "dwd_icon", "run": "2026-11-10T06:00:00Z", "path": "runs/z.json", "sha256": "02"},
    );
    assert_eq!(publish(&asked)["sequence"], 4);
    h.land(T0 + 2 * HOUR + SECOND, 4);
    assert_eq!(
        h.maker.state.published[&key].entry.half_spread,
        narrow.half_spread * 4
    );
    let same = h.price(T0 + 2 * HOUR + 300 * SECOND, "2026-11-10", 13.9);
    assert_eq!(kinds(&same), ["action.publish_update"]);
    assert_eq!(publish(&same)["sequence"], 5);
    h.land(T0 + 2 * HOUR + 301 * SECOND, 5);
    assert_eq!(
        h.maker.state.published[&key].entry.half_spread,
        narrow.half_spread
    );
    assert!(h.tick(T0 + 2 * HOUR + 400 * SECOND).is_empty());

    // with the guard off a run's arrival is noted and nothing is sent
    let mut plain = Harness::live(Settings::default());
    let quiet = plain.feed(
        T0 + 600 * SECOND,
        "forecast.run",
        "feed",
        body! {"model": "ecmwf_ifs025", "run": "2026-11-10T00:00:00Z", "path": "runs/x.json", "sha256": "00"},
    );
    assert!(quiet.is_empty());
    assert!(plain.maker.state.feed.unpriced_run_since.is_some());

    let events = h.session.events.clone();
    let mut fresh = Maker::new(settings, h.files.clone());
    assert!(check_replay(&events, &mut fresh).unwrap().matches());
}

#[test]
fn a_file_that_moves_nothing_is_still_held_back_when_no_guard_is_set() {
    // the rule that takes a guard's width off must not change a maker with no guard
    let mut h = Harness::live(Settings::default());
    assert!(h.price(T0 + HOUR, "2026-11-10", 13.587994).is_empty());
    assert!(h.tick(T0 + HOUR + 60 * SECOND).is_empty());
    assert_eq!(h.maker.state.sequence, 1);
}

#[test]
fn a_guard_that_fails_to_land_is_sent_again_like_any_update() {
    let mut h = Harness::live(guarded());
    let asked = h.tick(T0 + 11_100 * SECOND);
    assert_eq!(publish(&asked)["sequence"], 2);
    assert!(h.fail(T0 + 11_101 * SECOND, 2, "").is_empty());
    assert!(h.tick(T0 + 11_103 * SECOND).is_empty()); // waiting out retry_after_secs
    let again = h.tick(T0 + 11_107 * SECOND);
    assert_eq!(publish(&again)["sequence"], 2);
    h.land(T0 + 11_108 * SECOND, 2);
    assert!(h.tick(T0 + 11_200 * SECOND).is_empty());
}

#[test]
fn settings_keep_their_defaults_and_refuse_a_name_they_do_not_know() {
    assert_eq!(
        Settings::from_json(&json!({})).unwrap(),
        Settings::default()
    );
    let set = Settings::from_json(
        &json!({"publish_threshold": 250, "max_failures": 0, "loss_limit": null,
        "release_minutes_utc": [30, 750], "release_window_secs": 600}),
    )
    .unwrap();
    assert_eq!(
        (set.publish_threshold, set.max_failures, set.loss_limit),
        (250, 1, None)
    );
    assert_eq!(
        (
            set.schedule.release_minutes_utc.clone(),
            set.schedule.release_window_secs
        ),
        (vec![30, 750], 600)
    );
    let guard = Settings::from_json(&json!({"guard_secs": 900, "guard_widen": 2.5})).unwrap();
    assert_eq!(
        (guard.schedule.guard_secs, guard.schedule.guard_widen_milli),
        (900, 2_500)
    );
    assert_eq!(
        (
            Settings::default().schedule.guard_secs,
            Settings::default().schedule.guard_widen_milli
        ),
        (0, 1_000)
    );
    for bad in [
        json!({"guard_widen": 0.5}),
        json!({"guard_widen": "wide"}),
        json!({"guard_secs": -1}),
        json!({"publish_treshold": 1}),
        json!({"max_failures": -1}),
        json!({"release_minutes_utc": [1_440]}),
        json!([]),
        json!({"guard_windows": {}}),
        json!({"guard_windows": [{"model": "dwd_icon", "run_hour": 6, "opens_after_mins": 200}]}),
        json!({"guard_windows": [{"model": "dwd_icon", "run_hour": 24, "opens_after_mins": 200, "closes_after_mins": 260}]}),
        json!({"guard_windows": [{"model": "dwd_icon", "run_hour": 6, "opens_after_mins": 260, "closes_after_mins": 200}]}),
        json!({"guard_windows": [{"model": "dwd_icon", "run_hour": 6, "opens_after_mins": 200, "closes_after_mins": 260, "widen": 4}]}),
        json!({"guard_windows": [{"model": 7, "run_hour": 6, "opens_after_mins": 200, "closes_after_mins": 260}]}),
        json!({"hedges": [{"market": "m"}]}),
        json!({"hedges": [{"market": "m", "tenors": [], "venue": "v", "contract": "c", "ratio": "0", "band": "1"}]}),
    ] {
        assert!(Settings::from_json(&bad).is_err(), "{bad}");
    }
}

#[test]
fn a_window_widens_before_its_run_can_be_public_and_the_reprice_takes_the_width_off() {
    // T0 is 08:40 UTC. ICON's 06:00 run is expected from 09:20 to 10:20, and ECMWF's
    // 00:00 run from 10:30 to 11:00.
    let settings = Settings::from_json(&json!({"guard_widen": 4, "guard_windows": [
        {"model": "dwd_icon", "run_hour": 6, "opens_after_mins": 200, "closes_after_mins": 260},
        {"model": "ecmwf_ifs025", "run_hour": 0, "opens_after_mins": 630, "closes_after_mins": 660},
    ]}))
    .unwrap();
    assert_eq!(settings.schedule.guard_windows.len(), 2);
    assert_eq!(settings.schedule.guard_windows[1].closes_after_mins, 660);
    let minute = 60 * SECOND;
    let mut h = Harness::live(settings.clone());
    let key = Key::new("dallas_tavg", "1M");
    let narrow = h.maker.state.published[&key].entry;
    assert!(h.tick(T0 + 39 * minute).is_empty());

    // the window opens: the same prices, four times as wide
    let asked = h.tick(T0 + 40 * minute);
    assert_eq!(kinds(&asked), ["action.publish_update"]);
    let sequence = publish(&asked)["sequence"].as_u64().unwrap();
    let (_, entries) = h.maker.pending_entries().unwrap();
    assert_eq!(
        (entries[&key].fair, entries[&key].half_spread),
        (narrow.fair, narrow.half_spread * 4)
    );
    h.land(T0 + 40 * minute + SECOND, sequence);
    assert!(h.tick(T0 + 45 * minute).is_empty());

    // a reprice for some other reason moves the price and leaves the width on
    let asked = h.price(T0 + 50 * minute, "2026-11-10", 13.9);
    assert_eq!(kinds(&asked), ["action.publish_update"]);
    h.land(
        T0 + 50 * minute + SECOND,
        publish(&asked)["sequence"].as_u64().unwrap(),
    );
    assert_eq!(
        h.maker.state.published[&key].entry.half_spread,
        narrow.half_spread * 4
    );
    // and one that moves nothing is not sent: there is no width to take off yet
    assert!(h.price(T0 + 55 * minute, "2026-11-10", 13.9).is_empty());

    // the run comes: nothing to send, the spread is already wide
    let arrived = h.feed(
        T0 + 70 * minute,
        "forecast.run",
        "feed",
        body! {"model": "dwd_icon", "run": "2026-11-10T06:00:00Z", "path": "runs/x.json", "sha256": "00"},
    );
    assert!(arrived.is_empty());
    assert!(h.tick(T0 + 72 * minute).is_empty());
    // the reprice made from it takes the width off, inside the window as it still is
    let asked = h.price(T0 + 74 * minute, "2026-11-10", 13.95);
    assert_eq!(kinds(&asked), ["action.publish_update"]);
    h.land(
        T0 + 74 * minute + SECOND,
        publish(&asked)["sequence"].as_u64().unwrap(),
    );
    assert_eq!(
        h.maker.state.published[&key].entry.half_spread,
        narrow.half_spread
    );
    assert!(h.tick(T0 + 90 * minute).is_empty());

    // the second window opens and its run never comes: wide at 10:30, and the maker
    // does not narrow it by itself when the window closes at 11:00
    let asked = h.tick(T0 + 110 * minute);
    assert_eq!(kinds(&asked), ["action.publish_update"]);
    h.land(
        T0 + 110 * minute + SECOND,
        publish(&asked)["sequence"].as_u64().unwrap(),
    );
    assert_eq!(
        h.maker.state.published[&key].entry.half_spread,
        narrow.half_spread * 4
    );
    assert!(h.tick(T0 + 140 * minute).is_empty());
    assert!(h.tick(T0 + 141 * minute).is_empty());
    // the next price file does, even one that moves nothing
    let asked = h.price(T0 + 150 * minute, "2026-11-10", 13.95);
    assert_eq!(kinds(&asked), ["action.publish_update"]);
    h.land(
        T0 + 150 * minute + SECOND,
        publish(&asked)["sequence"].as_u64().unwrap(),
    );
    assert_eq!(
        h.maker.state.published[&key].entry.half_spread,
        narrow.half_spread
    );

    // the session replays under its own settings, and not under the defaults
    let events = h.session.events.clone();
    let mut fresh = Maker::new(settings, h.files.clone());
    assert!(check_replay(&events, &mut fresh).unwrap().matches());
    let mut plain = Maker::new(Settings::default(), h.files.clone());
    assert!(!check_replay(&events, &mut plain).unwrap().matches());
}
