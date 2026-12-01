//! `maker guard`: where the guard should sit, from the arrivals the watcher logged.
//!
//! The watcher (`python -m wat runs`) keeps `forecast_runs.json`: for each
//! model's runs, when the run started, when it became public and when this
//! house saw it. This reads that file and does two things.
//!
//! - It makes a window for each run: from a margin before the shortest wait
//!   seen to a margin after the longest. Those are the maker's
//!   `guard_windows`, and the settings file it prints is what turns them on.
//! - With a price file, it reruns the simulator with runs arriving at times
//!   drawn from the ones seen, and sets the forms of the guard side by side:
//!   none, the feed's notice alone, a fixed schedule, and the windows.
//!
//! The arrival times are measured. With `--moves`, so are how long the house
//! takes to reprice and how far each model's run moves a fair value, from
//! `python -m wat reprices`. The flow is not: the uninformed traders are the
//! quoting rule's own assumption and the informed ones are settings.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use maker_log::serde_json::{Map, Value, json};
use maker_pricing::{GuardWindow, WINDOW_MOST_MINS, run_time};
use maker_reconcile::Settings;
use maker_sim::{Arrivals, RunGroup, SimSettings, simulate, synthetic_arrivals};

const SECOND_NS: u64 = 1_000_000_000;

/// What the watcher's file holds, by run.
#[derive(Debug, Clone, PartialEq)]
pub struct Observed {
    /// The runs seen often enough to draw from, by model and hour.
    pub groups: Vec<RunGroup>,
    /// How long after each run was public this house saw it, in seconds. The
    /// first arrival of each model is left out: it was public before the
    /// watching began.
    pub notice_secs: Vec<u64>,
    /// The runs seen too seldom to make a window from: model, hour, arrivals.
    pub seldom: Vec<(String, u32, usize)>,
}

/// Read `forecast_runs.json`. A run seen fewer than `least` times makes no
/// window and is named in `seldom`.
pub fn read(bytes: &[u8], least: usize) -> Result<Observed, String> {
    let file: Value = maker_log::serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let models = file["models"]
        .as_object()
        .ok_or("the arrivals file has no `models`")?;
    let mut waits: BTreeMap<(String, u32), Vec<u64>> = BTreeMap::new();
    let mut notice_secs = Vec::new();
    for (model, held) in models {
        let arrivals = held["arrivals"]
            .as_array()
            .ok_or(format!("{model}: no `arrivals`"))?;
        for arrival in arrivals {
            let time = |name: &str| {
                arrival[name]
                    .as_str()
                    .and_then(run_time)
                    .ok_or(format!("{model}: an arrival's `{name}` is not a time"))
            };
            let (run, available, seen) = (time("run")?, time("available")?, time("seen")?);
            if available < run {
                return Err(format!("{model}: a run was public before it started"));
            }
            let hour = (run % maker_state::DAY_NS / (3_600 * SECOND_NS)) as u32;
            waits
                .entry((model.clone(), hour))
                .or_default()
                .push((available - run) / SECOND_NS);
            if arrival["first"].as_bool() != Some(true) {
                notice_secs.push(seen.saturating_sub(available) / SECOND_NS);
            }
        }
    }
    let (mut groups, mut seldom) = (Vec::new(), Vec::new());
    for ((model, run_hour), mut waits_secs) in waits {
        if waits_secs.len() < least.max(1) {
            seldom.push((model, run_hour, waits_secs.len()));
        } else {
            waits_secs.sort_unstable();
            groups.push(RunGroup {
                model,
                run_hour,
                waits_secs,
                moves: BTreeMap::new(),
            });
        }
    }
    notice_secs.sort_unstable();
    if groups.is_empty() {
        return Err(format!(
            "no run has been seen {least} times yet: the watcher needs longer"
        ));
    }
    if notice_secs.is_empty() {
        return Err("no arrival has a time to notice it: the watcher needs longer".into());
    }
    Ok(Observed {
        groups,
        notice_secs,
        seldom,
    })
}

/// What `python -m wat reprices` measured from the house's own log.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Moves {
    /// How long the house takes to make a price file, in seconds.
    pub reprice_secs: Option<u64>,
    /// By model and tenor: how far one run moves a fair value, in daily moves.
    pub by_model: BTreeMap<String, BTreeMap<String, f64>>,
}

/// Read `reprices.json`.
pub fn read_moves(bytes: &[u8]) -> Result<Moves, String> {
    let file: Value = maker_log::serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let groups = file["moves"]
        .as_object()
        .ok_or("the reprices file has no `moves`")?;
    let mut by_model = BTreeMap::new();
    for (name, group) in groups {
        let tenors = group["by_tenor"]
            .as_object()
            .ok_or(format!("{name}: no `by_tenor`"))?;
        let mut sizes = BTreeMap::new();
        for (tenor, held) in tenors {
            let size = held["rms"]
                .as_f64()
                .filter(|size| size.is_finite() && *size >= 0.0)
                .ok_or(format!("{name} {tenor}: `rms` is a size, zero or more"))?;
            sizes.insert(tenor.clone(), size);
        }
        by_model.insert(name.clone(), sizes);
    }
    Ok(Moves {
        reprice_secs: file["reprice_secs"].as_u64(),
        by_model,
    })
}

/// A window for each run: from `margin_mins` before the shortest wait seen to
/// `margin_mins` after the longest.
pub fn windows(groups: &[RunGroup], margin_mins: u32) -> Vec<GuardWindow> {
    groups
        .iter()
        .filter_map(|group| {
            let (shortest, longest) = (group.waits_secs.first()?, group.waits_secs.last()?);
            let opens = u32::try_from(shortest / 60)
                .ok()?
                .saturating_sub(margin_mins);
            let closes = u32::try_from(longest.div_ceil(60))
                .ok()?
                .saturating_add(margin_mins)
                .min(WINDOW_MOST_MINS);
            let window = GuardWindow {
                model: group.model.clone(),
                run_hour: group.run_hour,
                opens_after_mins: opens,
                closes_after_mins: closes,
            };
            window.problem().is_none().then_some(window)
        })
        .collect()
}

fn windows_json(windows: &[GuardWindow]) -> Value {
    Value::Array(
        windows
            .iter()
            .map(|w| {
                json!({"model": w.model, "run_hour": w.run_hour,
                       "opens_after_mins": w.opens_after_mins,
                       "closes_after_mins": w.closes_after_mins})
            })
            .collect(),
    )
}

/// A factor as the settings file holds it: whole where it is whole.
fn factor(value: f64) -> Value {
    if value.fract() == 0.0 {
        json!(value as u64)
    } else {
        json!(value)
    }
}

/// The settings file that turns the windows on: the width and the windows,
/// and nothing else, so every other setting keeps its default.
pub fn settings(widen: f64, windows: &[GuardWindow]) -> Map<String, Value> {
    let mut object = Map::new();
    object.insert("guard_widen".into(), factor(widen));
    object.insert("guard_windows".into(), windows_json(windows));
    object
}

/// The minute of the day at which each run is usually public: the middle of
/// the waits seen, after the hour the run starts at.
fn usual_minutes(groups: &[RunGroup]) -> Vec<u32> {
    let mut minutes: Vec<u32> = groups
        .iter()
        .map(|group| {
            let middle = group.waits_secs[group.waits_secs.len() / 2] / 60;
            ((u64::from(group.run_hour) * 60 + middle) % 1_440) as u32
        })
        .collect();
    minutes.sort_unstable();
    minutes.dedup();
    minutes
}

/// The minute of the day by which each run has always been public, and the
/// longest any run's arrival has moved from day to day, in seconds.
fn latest_minutes(groups: &[RunGroup]) -> (Vec<u32>, u64) {
    let mut minutes: Vec<u32> = groups
        .iter()
        .map(|group| {
            let latest = group.waits_secs.last().copied().unwrap_or(0).div_ceil(60);
            ((u64::from(group.run_hour) * 60 + latest) % 1_440) as u32
        })
        .collect();
    minutes.sort_unstable();
    minutes.dedup();
    let spread = groups
        .iter()
        .map(|g| g.waits_secs.last().unwrap_or(&0) - g.waits_secs.first().unwrap_or(&0))
        .max()
        .unwrap_or(0);
    (minutes, spread)
}

/// One form of the guard to simulate.
#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    pub name: String,
    /// The maker's settings file for it.
    pub maker: Map<String, Value>,
    /// How long after a run is public the feed says so: drawn from these.
    pub notice_secs: Vec<u64>,
    /// How long the house takes to reprice in this form, if not the plan's.
    pub reprice_secs: Option<u64>,
}

/// One kind of informed trader to set each form against.
#[derive(Debug, Clone, PartialEq)]
pub struct Trader {
    pub name: String,
    /// The share of markets and tenors traded at each run. Zero is no informed trader.
    pub share: f64,
    /// How long before a run is public the trader has it, in seconds.
    pub ahead_secs: u64,
    /// The most done in one tick, in thousandths of a lot.
    pub clip: i64,
}

/// What is simulated.
#[derive(Debug, Clone)]
pub struct Plan {
    pub base: Vec<u8>,
    pub start: u64,
    pub days: u64,
    pub tick_secs: u64,
    /// How long the house takes to make prices once the feed has said a run is in.
    pub reprice_secs: u64,
    /// The reprice the quicker forms are run with, to say what a quicker one is worth.
    pub quick_reprice_secs: u64,
    /// How far each model's run moves each tenor, where it has been measured.
    pub moves: BTreeMap<String, BTreeMap<String, f64>>,
    pub seeds: Vec<u64>,
    pub observed: Observed,
    pub margin_mins: u32,
    pub widen: f64,
    /// How often the feed would look in the forms that watch more closely, in seconds.
    pub watch_secs: u64,
    /// The traders held the same in every run: the uninformed, and how picky the informed are.
    pub sim: SimSettings,
}

impl Plan {
    pub fn windows(&self) -> Vec<GuardWindow> {
        windows(&self.observed.groups, self.margin_mins)
    }

    /// The forms compared, in the order of the table.
    pub fn forms(&self) -> Vec<Form> {
        let measured = self.observed.notice_secs.clone();
        // a feed that looks every `watch_secs` sees a run within that long of its arrival
        let close: Vec<u64> = (0..=4).map(|step| self.watch_secs * step / 4).collect();
        let widen = factor(self.widen);
        let windows = windows_json(&self.windows());
        let (latest, spread) = latest_minutes(&self.observed.groups);
        let form = |name: &str, maker: Value, notice_secs: &[u64]| Form {
            name: name.into(),
            maker: maker.as_object().cloned().unwrap_or_default(),
            notice_secs: notice_secs.to_vec(),
            reprice_secs: None,
        };
        let mut forms = vec![
            form("No guard: the host today", json!({}), &measured),
            form(
                "Wide from the feed's notice of a run until it is priced",
                json!({"guard_widen": widen}),
                &measured,
            ),
            form(
                &format!(
                    "The same, with the feed looking every {} s",
                    self.watch_secs
                ),
                json!({"guard_widen": widen}),
                &close,
            ),
            form(
                "A fixed schedule: 15 minutes before each run's usual time",
                json!({"guard_widen": widen, "guard_secs": 900,
                       "release_minutes_utc": usual_minutes(&self.observed.groups)}),
                &measured,
            ),
            form(
                "A fixed schedule wide enough for the earliest arrival seen",
                json!({"guard_widen": widen,
                       "guard_secs": spread + 2 * 60 * u64::from(self.margin_mins),
                       "release_minutes_utc": latest}),
                &measured,
            ),
            form(
                "A window for each run",
                json!({"guard_widen": widen, "guard_windows": windows}),
                &measured,
            ),
            form(
                "A window for each run, and no release schedule",
                json!({"guard_widen": widen, "guard_windows": windows,
                       "release_minutes_utc": []}),
                &measured,
            ),
            form(
                &format!(
                    "A window for each run, with the feed looking every {} s",
                    self.watch_secs
                ),
                json!({"guard_widen": widen, "guard_windows": windows}),
                &close,
            ),
        ];
        // what a quicker reprice is worth, with the guard and without
        if self.quick_reprice_secs < self.reprice_secs {
            let minutes = self.quick_reprice_secs.div_ceil(60);
            for (name, maker) in [
                (
                    format!("No guard, and prices made in {minutes} minutes"),
                    json!({}),
                ),
                (
                    format!("A window for each run, and prices made in {minutes} minutes"),
                    json!({"guard_widen": widen, "guard_windows": windows}),
                ),
            ] {
                forms.push(Form {
                    reprice_secs: Some(self.quick_reprice_secs),
                    ..form(&name, maker, &measured)
                });
            }
        }
        forms
    }

    /// The runs, each with the moves measured for its model, if any were.
    fn groups(&self) -> Vec<RunGroup> {
        self.observed
            .groups
            .iter()
            .map(|group| RunGroup {
                moves: self.moves.get(&group.model).cloned().unwrap_or_default(),
                ..group.clone()
            })
            .collect()
    }

    /// The traders each form is set against, in the order of the table.
    pub fn traders(&self) -> Vec<Trader> {
        let share = self.sim.informed_share;
        let trader = |name: &str, share: f64, ahead_secs: u64, clip: i64| Trader {
            name: name.into(),
            share,
            ahead_secs,
            clip,
        };
        vec![
            trader("No informed trader", 0.0, 0, 1_000),
            trader(
                "Reads each run when it is public, 1 lot a tick",
                share,
                0,
                1_000,
            ),
            trader("The same, 5 lots a tick", share, 0, 5_000),
            trader(
                "Has each run 5 minutes before it is public",
                share,
                300,
                1_000,
            ),
            trader(
                "Has each run 30 minutes before it is public",
                share,
                1_800,
                1_000,
            ),
        ]
    }
}

/// One form against one trader, averaged over the seeds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cell {
    pub house: f64,
    pub from_informed: f64,
    pub uninformed_fills: f64,
    pub informed_fills: f64,
    pub updates_landed: f64,
    /// Hours a day the guard's wider spread was the one on chain.
    pub wide_hours_a_day: f64,
    pub runs: f64,
}

type Finished = (usize, usize, Result<Cell, String>);

fn one(plan: &Plan, form: &Form, trader: &Trader, seed: u64) -> Result<Cell, String> {
    let capture = synthetic_arrivals(
        &plan.base,
        &Arrivals {
            start: plan.start,
            days: plan.days,
            tick_secs: plan.tick_secs,
            groups: plan.groups(),
            notice_secs: form.notice_secs.clone(),
            reprice_secs: form.reprice_secs.unwrap_or(plan.reprice_secs),
            seed,
        },
    )?;
    let report = simulate(
        &capture.events,
        capture.files,
        SimSettings {
            seed,
            informed_lead_secs: trader.ahead_secs,
            informed_share: trader.share,
            informed_clip: trader.clip,
            public_at: capture.public_at,
            maker: Settings::from_json(&Value::Object(form.maker.clone()))?,
            ..plan.sim.clone()
        },
    )?
    .report;
    Ok(Cell {
        house: report.house_profit(),
        from_informed: report.markets.iter().map(|m| m.from_informed).sum(),
        uninformed_fills: report.uninformed_fills as f64,
        informed_fills: report.informed_fills as f64,
        updates_landed: report.updates_landed as f64,
        wide_hours_a_day: report.guard_wide_secs as f64 / 3_600.0 / plan.days.max(1) as f64,
        runs: capture.runs as f64,
    })
}

fn mean(runs: &[Cell]) -> Cell {
    // in a fixed order, so the sum does not depend on which thread finished first
    let mut runs: Vec<&Cell> = runs.iter().collect();
    runs.sort_by(|a, b| a.house.total_cmp(&b.house));
    let n = runs.len().max(1) as f64;
    let average = |pick: fn(&Cell) -> f64| runs.iter().map(|cell| pick(cell)).sum::<f64>() / n;
    Cell {
        house: average(|c| c.house),
        from_informed: average(|c| c.from_informed),
        uninformed_fills: average(|c| c.uninformed_fills),
        informed_fills: average(|c| c.informed_fills),
        updates_landed: average(|c| c.updates_landed),
        wide_hours_a_day: average(|c| c.wide_hours_a_day),
        runs: average(|c| c.runs),
    }
}

/// Every form against every trader, on `jobs` threads: a row a form, a cell a trader.
pub fn run(plan: &Plan, jobs: usize) -> Result<Vec<Vec<Cell>>, String> {
    if plan.seeds.is_empty() {
        return Err("a comparison needs a seed".into());
    }
    let (forms, traders) = (plan.forms(), plan.traders());
    // every form's settings are checked before any is run
    for form in &forms {
        Settings::from_json(&Value::Object(form.maker.clone()))
            .map_err(|error| format!("{}: {error}", form.name))?;
    }
    let tasks: Vec<(usize, usize, u64)> = (0..forms.len())
        .flat_map(|form| {
            (0..traders.len())
                .flat_map(move |trader| plan.seeds.iter().map(move |seed| (form, trader, *seed)))
        })
        .collect();
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Finished>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..jobs.clamp(1, tasks.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some((form, trader, seed)) = tasks.get(index).copied() else {
                        break;
                    };
                    let result = one(plan, &forms[form], &traders[trader], seed);
                    done.lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push((form, trader, result));
                }
            });
        }
    });
    let mut cells: Vec<Vec<Vec<Cell>>> = vec![vec![Vec::new(); traders.len()]; forms.len()];
    for (form, trader, result) in done
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
    {
        cells[form][trader].push(result?);
    }
    Ok(cells
        .iter()
        .map(|by_trader| by_trader.iter().map(|runs| mean(runs)).collect())
        .collect())
}

fn clock(minutes: u64) -> String {
    format!("{:02}:{:02}", minutes / 60 % 24, minutes % 60)
}

fn length(minutes: u64) -> String {
    format!("{} h {:02} min", minutes / 60, minutes % 60)
}

/// The runs seen and the window each one gets, as a table.
pub fn windows_markdown(observed: &Observed, margin_mins: u32) -> String {
    let made = windows(&observed.groups, margin_mins);
    let mut text = String::from(
        "| Model | Run | Arrivals seen | Shortest wait | Longest wait | The guard opens | And stops \
         waiting | Open for |\n| --- | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    let mut open_minutes = 0u64;
    for group in &observed.groups {
        let Some(window) = made
            .iter()
            .find(|w| w.model == group.model && w.run_hour == group.run_hour)
        else {
            continue;
        };
        let start = u64::from(group.run_hour) * 60;
        let (opens, closes) = (
            u64::from(window.opens_after_mins),
            u64::from(window.closes_after_mins),
        );
        open_minutes += closes - opens;
        text.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} |\n",
            group.model,
            clock(start),
            group.waits_secs.len(),
            length(group.waits_secs.first().unwrap_or(&0) / 60),
            length(group.waits_secs.last().unwrap_or(&0).div_ceil(60)),
            clock(start + opens),
            clock(start + closes),
            length(closes - opens),
        ));
    }
    text.push_str(&format!(
        "\nTimes are UTC. Each window opens {margin_mins} minutes before the shortest wait seen and \
         stops waiting {margin_mins} minutes after the longest. Together they are open {} a day, \
         less whatever part of each is left when its run comes in.\n",
        length(open_minutes)
    ));
    if !observed.seldom.is_empty() {
        let named: Vec<String> = observed
            .seldom
            .iter()
            .map(|(model, hour, count)| {
                format!("{model} {} ({count})", clock(u64::from(*hour) * 60))
            })
            .collect();
        text.push_str(&format!(
            "\nSeen too seldom for a window, so nothing guards them: {}.\n",
            named.join(", ")
        ));
    }
    text
}

pub fn markdown(plan: &Plan, rows: &[Vec<Cell>]) -> String {
    let (forms, traders) = (plan.forms(), plan.traders());
    let runs = rows
        .first()
        .and_then(|row| row.first())
        .map_or(0.0, |c| c.runs);
    let mut text = format!(
        "# Where the guard should sit\n\nEvery number below is from the simulator. The times at \
         which forecast runs become public are measured: {} arrival(s) of {} run(s) a day, read \
         from the watcher's file. The flow is not measured: there is none yet.\n\n## The runs and \
         their windows\n\n{}\n## The forms of the guard, side by side\n\nA synthetic capture of {} \
         day(s) made from one real price file, averaged over {} seed(s), with about {:.0} runs \
         arriving in it. Each run becomes public after a wait drawn from the waits seen for that \
         run, the feed says so after a delay drawn from the delays seen, and the house's prices \
         for it land {} seconds later. {} An informed trader trades {:.0}% of markets and \
         tenors at each run and only at a price that beats the new fair value by {} half \
         spread(s). The guard widens the half spread {} times. Profit is the house's, in lots \
         times one daily move of fair value.\n\n",
        plan.observed
            .groups
            .iter()
            .map(|g| g.waits_secs.len())
            .sum::<usize>(),
        plan.observed.groups.len(),
        windows_markdown(&plan.observed, plan.margin_mins),
        plan.days,
        plan.seeds.len(),
        runs,
        plan.reprice_secs,
        if plan.moves.is_empty() {
            "Each run moves every fair value by a random step, sized so that a day's runs make \
             one daily move."
                .to_string()
        } else {
            format!(
                "Each run moves every fair value by a random step of the size that model's runs \
                 have been seen to move that tenor ({} model(s) measured).",
                plan.moves.len()
            )
        },
        plan.sim.informed_share * 100.0,
        plan.sim.informed_min_edge,
        plan.widen,
    );
    let mut head = vec![
        "The house".to_string(),
        "Uninformed fills".into(),
        "Hours a day wide".into(),
        "Updates a day".into(),
    ];
    head.extend(traders.iter().map(|t| t.name.clone()));
    text.push_str(&format!("| {} |\n", head.join(" | ")));
    text.push_str(&format!("|{}\n", " --- |".repeat(head.len())));
    for (form, cells) in forms.iter().zip(rows) {
        let quiet = &cells[0];
        let mut line = vec![
            form.name.clone(),
            format!("{:.0}", quiet.uninformed_fills),
            format!("{:.1}", quiet.wide_hours_a_day),
            format!("{:.0}", quiet.updates_landed / plan.days.max(1) as f64),
        ];
        line.extend(cells.iter().map(|cell| format!("{:+.0}", cell.house)));
        text.push_str(&format!("| {} |\n", line.join(" | ")));
    }
    text.push_str(
        "\nRead it as how the forms pull against each other, not as a forecast of profit. The \
         uninformed flow is the rate the quoting rule assumes.",
    );
    text.push_str(if plan.moves.is_empty() {
        " The even split of a day's news between runs is an assumption too: give `--moves` to \
         use the sizes measured from the house's own log.\n"
    } else {
        " The size of each run's move is measured, but every market is moved alone: in the \
         weather they move together.\n"
    });
    text
}

pub fn to_json(plan: &Plan, rows: &[Vec<Cell>]) -> Value {
    let round = |value: f64| (value * 1e6).round() / 1e6;
    let (forms, traders) = (plan.forms(), plan.traders());
    let rows: Vec<Value> = forms
        .iter()
        .zip(rows)
        .map(|(form, cells)| {
            let cells: Vec<Value> = traders
                .iter()
                .zip(cells)
                .map(|(trader, c)| {
                    json!({"trader": trader.name, "ahead_secs": trader.ahead_secs,
                           "share": trader.share, "clip": trader.clip as f64 / 1_000.0,
                           "house_profit": round(c.house), "from_informed": round(c.from_informed),
                           "uninformed_fills": round(c.uninformed_fills),
                           "informed_fills": round(c.informed_fills),
                           "updates_landed": round(c.updates_landed),
                           "wide_hours_a_day": round(c.wide_hours_a_day)})
                })
                .collect();
            json!({"form": form.name, "settings": form.maker, "notice_secs": form.notice_secs,
                   "reprice_secs": form.reprice_secs.unwrap_or(plan.reprice_secs),
                   "traders": cells})
        })
        .collect();
    json!({
        "simulated": true, "synthetic": true,
        "unit": "lots times one daily move of fair value",
        "days": plan.days, "tick_secs": plan.tick_secs, "reprice_secs": plan.reprice_secs,
        "quick_reprice_secs": plan.quick_reprice_secs, "moves": plan.moves,
        "seeds": plan.seeds, "margin_mins": plan.margin_mins, "guard_widen": plan.widen,
        "watch_secs": plan.watch_secs,
        "runs": plan.observed.groups.iter().map(|g| json!({"model": g.model,
            "run_hour": g.run_hour, "waits_secs": g.waits_secs})).collect::<Vec<Value>>(),
        "notice_secs": plan.observed.notice_secs,
        "traders": {"uninformed_per_day": plan.sim.uninformed_per_day,
                    "uninformed_decay": plan.sim.uninformed_decay,
                    "informed_share": plan.sim.informed_share,
                    "informed_min_edge": plan.sim.informed_min_edge},
        "guard_windows": windows_json(&plan.windows()),
        "rows": rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> Vec<u8> {
        let arrival = |run: &str, available: &str, seen: &str, first: bool| json!({"run": run, "available": available, "seen": seen, "first": first});
        maker_log::serde_json::to_vec(&json!({"models": {
            "dwd_icon": {"interval_seconds": 21_600, "arrivals": [
                arrival("2026-11-11T06:00:00Z", "2026-11-11T10:06:16Z", "2026-11-11T13:50:16Z", true),
                arrival("2026-11-12T06:00:00Z", "2026-11-12T09:23:05Z", "2026-11-12T09:25:15Z", false),
                arrival("2026-11-13T06:00:00Z", "2026-11-13T10:14:58Z", "2026-11-13T10:15:04Z", false),
                arrival("2026-11-13T18:00:00Z", "2026-11-13T21:19:00Z", "2026-11-13T21:18:00Z", false),
            ]},
            "cmc_gem_gdps": {"interval_seconds": 43_200, "arrivals": [
                arrival("2026-05-26T12:00:00Z", "2026-05-26T17:00:00Z", "2026-11-11T13:50:16Z", true),
            ]},
        }}))
        .unwrap()
    }

    #[test]
    fn the_watchers_file_is_read_by_run_and_a_window_made_for_each() {
        let observed = read(&file(), 3).unwrap();
        assert_eq!(
            observed.groups,
            vec![RunGroup {
                model: "dwd_icon".into(),
                run_hour: 6,
                waits_secs: vec![12_185, 14_776, 15_298],
                moves: BTreeMap::new(),
            }]
        );
        // the first arrival has no time to notice it, and a notice before the time
        // public (another server) counts as none
        assert_eq!(observed.notice_secs, vec![0, 6, 130]);
        assert_eq!(
            observed.seldom,
            vec![
                ("cmc_gem_gdps".to_string(), 12, 1),
                ("dwd_icon".to_string(), 18, 1)
            ]
        );
        // 3 h 23 min 05 s to 4 h 14 min 58 s: five minutes before the first whole
        // minute and five after the last
        let made = windows(&observed.groups, 5);
        assert_eq!(
            made,
            vec![GuardWindow {
                model: "dwd_icon".into(),
                run_hour: 6,
                opens_after_mins: 198,
                closes_after_mins: 260,
            }]
        );
        // the settings file is the width and the windows, and the maker reads it
        let object = settings(4.0, &made);
        assert_eq!(object["guard_widen"], json!(4));
        let read_back = Settings::from_json(&Value::Object(object)).unwrap();
        assert_eq!(read_back.schedule.guard_windows, made);
        assert_eq!(read_back.schedule.guard_widen_milli, 4_000);
        assert_eq!(
            read_back.schedule.release_minutes_utc,
            Settings::default().schedule.release_minutes_utc
        );
        let table = windows_markdown(&observed, 5);
        assert!(
            table.contains(
                "| dwd_icon | 06:00 | 3 | 3 h 23 min | 4 h 15 min | 09:18 | 10:20 | 1 h 02 min |"
            ),
            "{table}"
        );
        assert!(table.contains("cmc_gem_gdps 12:00 (1), dwd_icon 18:00 (1)"));

        // every run counts with a lower bar, and none with a higher one
        assert_eq!(read(&file(), 1).unwrap().groups.len(), 3);
        assert!(read(&file(), 4).is_err());
        for bad in [
            json!({}),
            json!({"models": {"m": {}}}),
            json!({"models": {"m": {"arrivals": [{"run": "2026-11-11T06:00:00Z"}]}}}),
            json!({"models": {"m": {"arrivals": [{"run": "2026-11-11T06:00:00Z",
                "available": "2026-11-11T05:00:00Z", "seen": "2026-11-11T06:00:00Z"}]}}}),
        ] {
            let bytes = maker_log::serde_json::to_vec(&bad).unwrap();
            assert!(read(&bytes, 1).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_fixed_schedule_is_made_from_the_same_arrivals() {
        let groups = vec![
            RunGroup {
                model: "a".into(),
                run_hour: 18,
                waits_secs: vec![21_600, 22_200, 23_400],
                moves: BTreeMap::new(),
            },
            RunGroup {
                model: "b".into(),
                run_hour: 0,
                waits_secs: vec![12_000, 12_600, 18_000],
                moves: BTreeMap::new(),
            },
        ];
        // 18:00 and 6 h 10 min is 00:10 the next day; 00:00 and 3 h 30 min is 03:30
        assert_eq!(usual_minutes(&groups), vec![10, 210]);
        // by 00:30 and by 05:00, and the second moves by 100 minutes from day to day
        assert_eq!(latest_minutes(&groups), (vec![30, 300], 6_000));
        assert_eq!(clock(1_450), "00:10");
        assert_eq!(length(62), "1 h 02 min");
    }

    #[test]
    fn the_reprices_report_gives_the_delay_and_each_models_moves() {
        let report = json!({"reprice_secs": 1_144, "moves": {
            "dwd_icon": {"reprices": 25, "by_tenor": {"1D": {"rms": 0.213, "over_half": 0.03},
                                                      "1W": {"rms": 0.529, "over_half": 0.13}}},
            "no run noticed": {"reprices": 15, "by_tenor": {}},
        }});
        let moves = read_moves(&maker_log::serde_json::to_vec(&report).unwrap()).unwrap();
        assert_eq!(moves.reprice_secs, Some(1_144));
        assert_eq!(moves.by_model["dwd_icon"]["1W"], 0.529);
        assert!(moves.by_model["no run noticed"].is_empty());
        for bad in [
            json!({}),
            json!({"moves": {"m": {}}}),
            json!({"moves": {"m": {"by_tenor": {"1D": {"rms": -1.0}}}}}),
            json!({"moves": {"m": {"by_tenor": {"1D": {}}}}}),
        ] {
            assert!(
                read_moves(&maker_log::serde_json::to_vec(&bad).unwrap()).is_err(),
                "{bad}"
            );
        }
        // a report with no delay in it leaves the delay to the command line
        let bare = read_moves(br#"{"moves": {}}"#).unwrap();
        assert_eq!(bare, Moves::default());
    }
}
