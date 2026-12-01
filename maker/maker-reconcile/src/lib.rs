//! The reconciler: compares the curve the house wants with what is on chain,
//! counting the update that is sent and not yet landed, and returns actions.
//!
//! The rules (`docs/maker_stack_spec.md`, sections 4 and 4a):
//!
//! - **Publish** once per new price file, when the house's internal fair value
//!   has moved more than `publish_threshold` half spreads from what is
//!   published, or `publish_every_secs` after the last update landed,
//!   whichever comes first. Never while an update is pending. Never the same
//!   price file twice: republishing an old price would reset the chain's own
//!   staleness clock and hide that the price is old. The one exception is the
//!   guard: with `guard_secs` set, the same prices go out again with a wider
//!   half spread in the minutes before a scheduled release, and that update
//!   carries only what is left of the price's life, so the price turns stale
//!   on chain when it would have. The guard's width comes off with the next
//!   price file, whether or not that file moves any fair value. The same goes
//!   for the guard that follows a forecast run's arrival and for the windows
//!   in which a run is expected (`guard_windows`).
//! - **Resend** after a failure, once `retry_after_secs` have passed, and
//!   resend an update that has had no answer for `pending_timeout_secs`.
//! - **Pause** a market after `max_failures` failed updates in a row, when no
//!   price file has arrived for `pause_after_secs`, and when the house has
//!   lost more than `loss_limit` in it since midnight UTC.
//! - **Resume** it when the cause has gone: an update that carries it has
//!   landed, a fresh price file is in force, or a new day has begun. A market
//!   paused because an update had no answer stays paused until one comes.
//! - **Hedge** in a listed market, only where a hedge rule is configured.
//!   None is by default: how a cell tracks a listed contract is not measured.
//!
//! [`Maker`] is the three machines as one [`Machine`]: state, pricing,
//! reconciler. Replaying a session's log through it gives the actions the
//! live run logged ([`check_replay`]).

use std::collections::BTreeMap;

use maker_log::decimal::Lots;
use maker_log::serde_json::Value;
use maker_log::{Action, Event, LogError, Machine, body, digest, logged_actions};
use maker_pricing::{GUARD_NONE, GuardWindow, Schedule, guard_due, guard_over, moved, wanted};
use maker_state::{DAY_NS, Entry, Files, Key, Paused, State};

const SECOND_NS: u64 = 1_000_000_000;

/// A rule for hedging one market's inventory in a listed contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HedgeRule {
    pub market: String,
    /// The tenors whose inventory the contract is held against.
    pub tenors: Vec<String>,
    pub venue: String,
    pub contract: String,
    /// Contract lots per lot of house inventory, in thousandths.
    pub ratio: i64,
    /// The hedge is adjusted only when it is off by at least this many lots,
    /// in thousandths.
    pub band: i64,
}

/// The reconciler's settings. Starting values, to be tuned in the simulator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Publish when the internal fair value is further than this from the
    /// published one, in thousandths of a half spread.
    pub publish_threshold: i64,
    /// Publish a newer price file this long after the last update landed,
    /// even if nothing has moved past the threshold.
    pub publish_every_secs: u64,
    /// An update with no answer for this long is sent again.
    pub pending_timeout_secs: u64,
    /// The wait after a failed update before the next one.
    pub retry_after_secs: u64,
    /// Failed updates in a row before a market is paused.
    pub max_failures: u64,
    /// How long a market paused for failures is left out of updates before
    /// one carries it again as a probe.
    pub probe_after_secs: u64,
    /// With no price file for this long, every market is paused.
    pub pause_after_secs: u64,
    /// The tip to the block builder when an update goes as a bundle.
    pub tip_lamports: u64,
    /// The house's loss in one market and tenor since midnight UTC that
    /// pauses the market, in thousandths of a lot times one daily move of
    /// fair value. `None` turns the limit off.
    pub loss_limit: Option<i64>,
    pub schedule: Schedule,
    pub hedges: Vec<HedgeRule>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            publish_threshold: 0,
            publish_every_secs: 6 * 3_600,
            pending_timeout_secs: 60,
            retry_after_secs: 5,
            max_failures: 2,
            probe_after_secs: 600,
            pause_after_secs: 18 * 3_600,
            tip_lamports: 10_000,
            // a full book of twenty lots caught by a jump of five daily moves
            loss_limit: Some(100_000),
            schedule: Schedule::default(),
            hedges: Vec::new(),
        }
    }
}

impl Settings {
    /// Settings from a JSON object. A field left out keeps its default, and a
    /// field this does not know is refused, so a misspelt name cannot pass as
    /// a setting.
    pub fn from_json(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or("the settings must be a JSON object")?;
        let mut settings = Settings::default();
        let whole = |name: &str, value: &Value| {
            value
                .as_u64()
                .ok_or(format!("{name} must be a whole number, zero or more"))
        };
        for (name, value) in object {
            match name.as_str() {
                "publish_threshold" => {
                    settings.publish_threshold = whole(name, value)?.min(i64::MAX as u64) as i64
                }
                "publish_every_secs" => settings.publish_every_secs = whole(name, value)?,
                "pending_timeout_secs" => settings.pending_timeout_secs = whole(name, value)?,
                "retry_after_secs" => settings.retry_after_secs = whole(name, value)?,
                "max_failures" => settings.max_failures = whole(name, value)?.max(1),
                "probe_after_secs" => settings.probe_after_secs = whole(name, value)?,
                "pause_after_secs" => settings.pause_after_secs = whole(name, value)?,
                "tip_lamports" => settings.tip_lamports = whole(name, value)?,
                "loss_limit" => {
                    settings.loss_limit = match value {
                        Value::Null => None,
                        _ => Some(whole(name, value)?.min(i64::MAX as u64) as i64),
                    }
                }
                "release_minutes_utc" => {
                    let minutes = value
                        .as_array()
                        .ok_or("release_minutes_utc must be a list")?;
                    settings.schedule.release_minutes_utc = minutes
                        .iter()
                        .map(|m| m.as_u64().filter(|m| *m < 1_440).map(|m| m as u32))
                        .collect::<Option<Vec<u32>>>()
                        .ok_or("release_minutes_utc holds minutes of the day, 0 to 1439")?;
                }
                "release_window_secs" => {
                    settings.schedule.release_window_secs = whole(name, value)?
                }
                "stale_after_secs" => settings.schedule.stale_after_secs = whole(name, value)?,
                "guard_secs" => settings.schedule.guard_secs = whole(name, value)?,
                "guard_widen" => {
                    // a factor on the half spread, held in thousandths
                    settings.schedule.guard_widen_milli = value
                        .as_f64()
                        .filter(|factor| (1.0..=1_000.0).contains(factor))
                        .map(|factor| (factor * GUARD_NONE as f64).round() as u64)
                        .ok_or("guard_widen is a factor on the half spread, from 1 to 1000")?;
                }
                "guard_windows" => {
                    let windows = value.as_array().ok_or("guard_windows must be a list")?;
                    settings.schedule.guard_windows = windows
                        .iter()
                        .map(guard_window)
                        .collect::<Result<Vec<_>, String>>()?;
                }
                "hedges" => {
                    let rules = value.as_array().ok_or("hedges must be a list")?;
                    settings.hedges = rules
                        .iter()
                        .map(hedge_rule)
                        .collect::<Result<Vec<_>, String>>()?;
                }
                other => return Err(format!("unknown setting: {other}")),
            }
        }
        Ok(settings)
    }
}

/// One guard window from the settings file: a model, the hour its run starts
/// at, and the minutes after that at which the guard opens and closes.
fn guard_window(value: &Value) -> Result<GuardWindow, String> {
    let object = value.as_object().ok_or("a guard window is a JSON object")?;
    const NAMES: [&str; 4] = ["model", "run_hour", "opens_after_mins", "closes_after_mins"];
    if let Some(other) = object.keys().find(|name| !NAMES.contains(&name.as_str())) {
        return Err(format!("unknown setting in a guard window: {other}"));
    }
    let whole = |name: &str| {
        object
            .get(name)
            .and_then(Value::as_u64)
            .and_then(|number| u32::try_from(number).ok())
            .ok_or(format!(
                "a guard window needs `{name}`, a whole number, zero or more"
            ))
    };
    let window = GuardWindow {
        model: object
            .get("model")
            .and_then(Value::as_str)
            .ok_or("a guard window needs `model`")?
            .to_string(),
        run_hour: whole("run_hour")?,
        opens_after_mins: whole("opens_after_mins")?,
        closes_after_mins: whole("closes_after_mins")?,
    };
    match window.problem() {
        Some(problem) => Err(problem),
        None => Ok(window),
    }
}

fn hedge_rule(value: &Value) -> Result<HedgeRule, String> {
    let text = |name: &str| {
        value[name]
            .as_str()
            .map(str::to_string)
            .ok_or(format!("a hedge rule needs `{name}`"))
    };
    let lots = |name: &str| {
        value[name]
            .as_str()
            .and_then(|size| Lots::parse(size).ok())
            .map(|size| size.0)
            .ok_or(format!(
                "a hedge rule's `{name}` is a decimal string of lots"
            ))
    };
    let tenors = value["tenors"]
        .as_array()
        .and_then(|names| {
            names
                .iter()
                .map(|n| n.as_str().map(str::to_string))
                .collect()
        })
        .ok_or("a hedge rule needs `tenors`, a list")?;
    let rule = HedgeRule {
        market: text("market")?,
        tenors,
        venue: text("venue")?,
        contract: text("contract")?,
        ratio: lots("ratio")?,
        band: lots("band")?,
    };
    if rule.ratio <= 0 || rule.band <= 0 {
        return Err("a hedge rule's ratio and band must be more than zero".into());
    }
    Ok(rule)
}

/// What the reconciler decided: the actions, and the entries of the update it
/// asked for, if it asked for one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Decision {
    pub actions: Vec<Action>,
    pub update: Option<(u64, BTreeMap<Key, Entry>)>,
}

fn pause(market: &str, reason: String) -> Action {
    Action {
        kind: "action.pause_market".into(),
        body: body! {"market": market, "reason": reason},
    }
}

fn hours(ns: u64) -> u64 {
    ns / (3_600 * SECOND_NS)
}

/// Updates that have failed in a row for a market: those that named it, or
/// those that named no market the price file holds, which are failures of the
/// whole update.
fn failure_count(state: &State, market: &str) -> u64 {
    let Some(file) = &state.price_file else {
        return 0;
    };
    let unnamed: u64 = state
        .failures
        .iter()
        .filter(|(name, _)| !file.rows.keys().any(|key| &key.market == *name))
        .map(|(_, count)| *count)
        .sum();
    state
        .failures
        .get(market)
        .copied()
        .unwrap_or(0)
        .max(unnamed)
}

/// Why a market should be paused now, if it should.
fn pause_reason(state: &State, settings: &Settings, market: &str) -> Option<String> {
    let file = state.price_file.as_ref()?;
    let now = state.ts;
    if now.saturating_sub(file.ts) > settings.pause_after_secs * SECOND_NS {
        return Some(format!(
            "stale: no price file for {} hours",
            hours(now - file.ts)
        ));
    }
    let count = failure_count(state, market);
    if count >= settings.max_failures {
        let why = state
            .last_failure
            .as_ref()
            .map_or("", |(_, _, reason)| reason.as_str());
        return Some(format!(
            "failed: {count} updates in a row did not land ({why})"
        ));
    }
    if let Some(pending) = &state.pending
        && pending.attempts >= settings.max_failures
        && now.saturating_sub(pending.asked_ts) > settings.pending_timeout_secs * SECOND_NS
    {
        return Some(format!(
            "failed: update {} was sent {} times with no answer",
            pending.sequence, pending.attempts
        ));
    }
    if let Some(limit) = settings.loss_limit {
        for (key, row) in file.rows.range(Key::new(market, "")..) {
            if key.market != market {
                break;
            }
            let Some(day) = state.house_day_pnl(key) else {
                continue;
            };
            // profit is in millionths times thousandths; the limit in thousandths of a
            // lot times one daily move
            let move_nano = (row.daily_move * 1e9).round() as i128;
            if -day * 1_000 > (limit as i128) * move_nano {
                return Some(format!(
                    "loss: the house is down more than {} lot-moves today in {}",
                    Lots(limit),
                    key.tenor
                ));
            }
        }
    }
    None
}

/// Whether what paused a market has gone.
fn may_resume(state: &State, settings: &Settings, paused: &Paused) -> bool {
    match paused.cause() {
        // The failure count is cleared when an update that carries the market lands. An update
        // that has been sent `max_failures` times and has no answer yet is still the cause:
        // sending it again restarts its clock, and that is not an answer.
        "failed" => state
            .pending
            .as_ref()
            .is_none_or(|pending| pending.attempts < settings.max_failures),
        "stale" => state
            .price_file
            .as_ref()
            .is_some_and(|f| state.published_file_seq == Some(f.seq)),
        "loss" => state.ts / DAY_NS > paused.day,
        _ => false, // not a pause this reconciler made
    }
}

/// The markets an update should carry: all of them, less any paused for
/// failures that is still inside its cooling-off time.
fn carried(state: &State, settings: &Settings) -> Option<Vec<String>> {
    let file = state.price_file.as_ref()?;
    let cooling = |market: &str| {
        state.paused.get(market).is_some_and(|paused| {
            paused.cause() == "failed"
                && failure_count(state, market) >= settings.max_failures
                && state.ts.saturating_sub(state.last_asked_ts.max(paused.ts))
                    < settings.probe_after_secs * SECOND_NS
        })
    };
    let all = file.markets();
    let keep: Vec<String> = all
        .iter()
        .filter(|market| !cooling(market))
        .map(|m| m.to_string())
        .collect();
    if keep.len() == all.len() {
        None
    } else {
        Some(keep)
    }
}

/// Take the state and return what to do about it.
pub fn decide(state: &State, settings: &Settings) -> Decision {
    let mut decision = Decision::default();
    let Some(file) = &state.price_file else {
        return decision; // nothing to quote from yet
    };
    let now = state.ts;

    // pause and resume, market by market
    for market in file.markets() {
        let wanted = pause_reason(state, settings, market);
        match (state.paused.get(market), wanted) {
            (None, Some(reason)) => decision.actions.push(pause(market, reason)),
            (Some(paused), None) if may_resume(state, settings, paused) => {
                decision.actions.push(Action {
                    kind: "action.resume_market".into(),
                    body: body! {"market": market},
                })
            }
            _ => {}
        }
    }

    // publish
    let since = |ts: u64| now.saturating_sub(ts);
    let markets = carried(state, settings);
    let nothing_to_carry = markets.as_ref().is_some_and(|names| names.is_empty());
    let send = match &state.pending {
        Some(pending) => since(pending.asked_ts) > settings.pending_timeout_secs * SECOND_NS,
        None => {
            let waited = state
                .last_failure
                .as_ref()
                .is_none_or(|(ts, _, _)| since(*ts) >= settings.retry_after_secs * SECOND_NS);
            let newer = state.published_file_seq != Some(file.seq);
            let due = since(state.landed_ts) >= settings.publish_every_secs * SECOND_NS;
            // a market back from its cooling-off time, to be carried again as a probe
            let probe = state.paused.iter().any(|(market, paused)| {
                paused.cause() == "failed"
                    && failure_count(state, market) >= settings.max_failures
                    && markets.as_ref().is_none_or(|names| names.contains(market))
            });
            // the minutes before a release: the same prices, published again wider
            let guard = guard_due(state, &settings.schedule, markets.as_deref());
            // a guard that has ended: the next price file takes its width off, even
            // one that moves no fair value
            let unguard = newer && guard_over(state, &settings.schedule, markets.as_deref());
            waited
                && (state.published.is_empty()
                    || (newer && (due || moved(state, settings.publish_threshold, None)))
                    || probe
                    || guard
                    || unguard)
        }
    };
    if send && !nothing_to_carry {
        let sequence = state.sequence + 1;
        let entries = wanted(state, &settings.schedule, markets.as_deref());
        if !entries.is_empty() {
            let named = match &markets {
                Some(names) => Value::from(names.clone()),
                None => Value::from("all"),
            };
            let tip = if state.bundles {
                settings.tip_lamports
            } else {
                0
            };
            decision.actions.push(Action {
                kind: "action.publish_update".into(),
                body: body! {"sequence": sequence, "issue": file.issue.as_str(), "markets": named,
                "bundle": state.bundles, "tip_lamports": tip},
            });
            decision.update = Some((sequence, entries));
        }
    }

    // hedge, where a rule says how
    for rule in &settings.hedges {
        let inventory: i64 = rule
            .tenors
            .iter()
            .map(|tenor| state.inventory(&Key::new(&rule.market, tenor)))
            .sum();
        // the house long the index sells the listed contract against it
        let target = -((inventory as i128) * (rule.ratio as i128) / 1_000) as i64;
        let held = state
            .hedged
            .get(&(rule.venue.clone(), rule.contract.clone()))
            .copied()
            .unwrap_or(0);
        let off = target - held;
        if off.abs() >= rule.band {
            decision.actions.push(Action {
                kind: "action.hedge".into(),
                body: body! {
                    "venue": rule.venue.as_str(), "contract": rule.contract.as_str(),
                    "side": if off > 0 { "buy" } else { "sell" },
                    "size": Lots(off.abs()).to_string(),
                    "reason": format!("inventory {} lots in {}", Lots(inventory), rule.market),
                },
            });
        }
    }
    decision
}

/// The maker as one machine: state, pricing and reconciler.
pub struct Maker<F: Files> {
    pub state: State,
    pub settings: Settings,
    pub files: F,
    /// The update just decided, until its action comes back from the log.
    decided: Option<(u64, BTreeMap<Key, Entry>)>,
}

impl<F: Files> Maker<F> {
    pub fn new(settings: Settings, files: F) -> Self {
        Maker {
            state: State::new(),
            settings,
            files,
            decided: None,
        }
    }

    /// The entries of the update the maker has asked for and the chain has
    /// not answered: what the executor puts in the transaction.
    pub fn pending_entries(&self) -> Option<(u64, &BTreeMap<Key, Entry>)> {
        self.state
            .pending
            .as_ref()
            .map(|pending| (pending.sequence, &pending.entries))
    }
}

impl<F: Files> Machine for Maker<F> {
    fn update(&mut self, event: &Event) -> Vec<Action> {
        self.state.apply(event, &self.files);
        if event.is_action() {
            // an action the maker itself decided, back from the log: nothing new follows
            if event.kind == "action.publish_update"
                && let Some((sequence, entries)) = self.decided.take()
            {
                self.state.attach_entries(sequence, entries);
            }
            return Vec::new();
        }
        let decision = decide(&self.state, &self.settings);
        self.decided = decision.update;
        decision.actions
    }
}

/// A replay set against what the live run logged.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub events: usize,
    /// The digest of what the replay decided, and of what the log holds.
    pub decided: String,
    pub logged: String,
    /// Actions the replay decided that the log does not hold. A crash between
    /// an event and its action leaves one of these, and the next run decides
    /// it again.
    pub unlogged: Vec<(u64, Action)>,
    /// Actions in the log that the replay did not decide. There should be
    /// none: one means the log, the price files or the settings are not those
    /// of the run that wrote it.
    pub unexpected: Vec<(u64, Action)>,
}

impl Verdict {
    pub fn matches(&self) -> bool {
        self.decided == self.logged
    }
}

/// Replay one log file's events through a machine and compare what it decides
/// with the actions the file holds.
pub fn check_replay(events: &[Event], machine: &mut dyn Machine) -> Result<Verdict, LogError> {
    let decided = maker_log::replay(events, machine)?;
    let logged = logged_actions(events);
    let mut unlogged = Vec::new();
    let mut remaining = logged.iter().peekable();
    for item in &decided {
        if remaining.peek() == Some(&item) {
            remaining.next();
        } else {
            unlogged.push(item.clone());
        }
    }
    Ok(Verdict {
        events: events.len(),
        decided: digest(&decided),
        logged: digest(&logged),
        unlogged,
        unexpected: remaining.cloned().collect(),
    })
}
