//! The maker's command line.
//!
//! ```text
//! maker run     the live loop: log, decide, act, with the chain stubbed or linked
//! maker replay  run the machines over a log and compare with what it holds
//! maker sim     rerun the maker over a capture with simulated traders
//! maker tune    the simulator over a grid of settings, one row a point
//! maker margins the simulator with the collateral rules over a grid of their numbers
//! maker guard   the guard's windows from the arrivals the watcher logged
//! ```
//!
//! Nothing here sends anything on any chain, and there is no key here. With a
//! link, `maker run` leaves its updates in a folder for the process that holds
//! the house's key. The one secret, the salt mixed into trader ids, is read
//! from the environment and never printed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use maker_log::serde_json::{self, Value, json};
use maker_log::{Event, LogWriter, log_files, read_log};
use maker_reconcile::{Maker, Settings, check_replay};
use maker_run::files::{DiskFiles, write_public};
use maker_run::{Config, Link, Runner};
use maker_sim::collateral::CollateralSettings;
use maker_sim::{SimSettings, Synthetic, simulate, synthetic, with_quoting};

mod guard;
mod margins;
mod tune;

const USAGE: &str = "\
maker: the weather perps house maker. It sends nothing on any chain and holds no key.

  maker run --dir DIR --inbox DIR [--public DIR] [--site DIR] [--listen ADDR]
            [--settings FILE] [--lenient]
            [--chain-outbox DIR --chain-inbox DIR --network NAME]
      The live loop. DIR holds the maker's log, one file a day. The inbox is the pricing
      step's log folder (python -m wat publish --log). With --listen it takes simulated
      trades over HTTP and needs WHETHER_TRADER_SALT in the environment. --public is where
      venue.json and maker.json go for the page. --site serves the page itself. --lenient
      starts even if the log holds an action a replay of it does not decide.
      The three chain options put a real chain in place of the stub. The maker leaves each
      update and pause as a file in the outbox, and reads the chain's slots, answers and
      fills from the log in the chain inbox. A separate process that holds the house's key
      does the sending (the chain link in rings/venue, or `perps-link` in program/services).
      Simulated trades are then closed.

  maker replay --dir DIR --inbox DIR [--settings FILE]
      Replay every log file in DIR and compare what the machines decide with the actions
      the log holds. Exits 0 when they match.

  maker sim (--dir DIR --inbox DIR | --synthetic PRICE_FILE [--days N] [--tick-secs N]
            [--every-secs N] [--file-delay-secs N] [--notice-secs N]
            [--quoting NAME=VALUE,NAME=VALUE])
            [--seed N] [--lead-secs N] [--share X] [--clip LOTS] [--min-edge X]
            [--uninformed-per-day X] [--uninformed-decay X] [--land-secs N]
            [--failure-rate X] [--leads A,B,C] [--settings FILE] [--out DIR]
            [--collateral on|NAME=VALUE,NAME=VALUE]
      Rerun the maker over a capture with seeded uninformed and informed traders and report
      the house's profit by market. With --collateral every position posts margin and is held
      to the collateral rules (docs/collateral_and_makers_spec.md): `on` takes the numbers
      that document proposes, and NAME=VALUE changes one (`maker margins` lists the names). --synthetic makes a capture from one price file,
      --file-delay-secs makes the house's files that late, --notice-secs has the feed say
      a forecast is out that long after it is, and --quoting replaces quoting settings in
      it. --min-edge is how far past the new fair value, in half spreads, a
      price must be before an informed trader takes it. --leads repeats the run for each
      lead, in seconds, and adds a table. --out writes report.json, report.md, the
      simulated log and its price files.

  maker tune --synthetic PRICE_FILE --grid 'NAME=A,B;NAME=C,D' [--leads A,B,C] [--seeds N]
            [--seed N] [--days N] [--tick-secs N] [--every-secs N] [--file-delay-secs N]
            [--notice-secs N] [--share X] [--clip LOTS] [--min-edge X] [--uninformed-per-day X]
            [--uninformed-decay X] [--land-secs N] [--settings FILE] [--jobs N] [--out DIR]
      The simulator at every point of a grid of settings, with the traders held the same.
      A NAME is a quoting setting of the price file (min_half_spread_moves, risk_aversion,
      fill_decay, convex_inventory, max_inventory, slot_cap, surge, arrival) or one of the
      maker's settings (guard_secs, guard_widen, release_window_secs and the rest). Prints
      one row a point and, with --out, writes tune.json and tune.md.

  maker margins (--dir DIR --inbox DIR | --synthetic PRICE_FILE [--days N] [--tick-secs N]
            [--every-secs N]) [--collateral NAME=VALUE,NAME=VALUE] [--grid 'NAME=A,B;NAME=C,D']
            [--seeds N] [--seed N] [--lead-secs N] [--share X] [--clip LOTS] [--min-edge X]
            [--uninformed-per-day X] [--uninformed-decay X] [--land-secs N] [--settings FILE]
            [--jobs N] [--out DIR]
      The simulator with the collateral rules of docs/collateral_and_makers_spec.md at every
      point of a grid of their numbers, over a captured log or a synthetic capture. A NAME is
      k_init, k_maint, penalty, mark_max_move or fee (each in daily moves a lot),
      min_close_share, fund_share or fund_share_above (a share between 0 and 1), min_left
      (lots), fund_target,
      fund_start, pool_start or move_value (money), mark_every_secs, hold_days, cushion (the
      margin a trader posts, as a multiple of the initial margin), funding_with_roll (1, the
      rule, or 0 for funding at midnight UTC as it was), mark_with_roll (1, the rule: at a roll
      the mark moves by the roll before its limit, or 0 as it was) or exit_at_mark (0 or 1: a what-if,
      not the approved rule). --collateral sets the numbers a point does not change. Informed traders are off
      unless --lead-secs is given. Prints one row a point: how often a position is liquidated,
      how often its margin runs out, what that costs, what the fee brings in. With --out,
      writes margins.json and margins.md.

  maker guard --runs FORECAST_RUNS_JSON [--margin-mins N] [--widen X] [--least N]
            [--synthetic PRICE_FILE [--moves REPRICES_JSON] [--days N] [--tick-secs N]
             [--reprice-secs N] [--quick-reprice-secs N] [--watch-secs N] [--seeds N]
             [--seed N] [--share X] [--min-edge X]
             [--uninformed-per-day X] [--uninformed-decay X] [--land-secs N] [--jobs N]]
            [--out DIR]
      A guard window for each forecast run, from the arrivals the watcher has logged
      (python -m wat runs keeps forecast_runs.json): from --margin-mins before the shortest
      wait seen to that long after the longest, for every run seen --least times. Prints the
      windows and the settings file that turns them on. With --synthetic it also reruns the
      simulator with runs arriving at the times seen and sets the forms of the guard side by
      side. --moves is the report of python -m wat reprices: the simulator then takes from it
      how long the house's reprice takes and how far each model's run moves each tenor.
      --out writes settings.json and, with --synthetic, guard.json and guard.md.
";

/// One simulated session, and the price files a synthetic capture made for it.
type SimRun = (maker_sim::Outcome, Vec<(String, Vec<u8>)>);

/// Midnight UTC on 1 January 2026, in nanoseconds: when every synthetic capture begins.
const SYNTHETIC_START: u64 = 1_767_225_600_000_000_000;

struct Args {
    flags: BTreeMap<String, String>,
    switches: Vec<String>,
}

const SWITCHES: [&str; 1] = ["lenient"];

impl Args {
    fn parse(raw: &[String], known: &[&str]) -> Result<Self, String> {
        let mut args = Args {
            flags: BTreeMap::new(),
            switches: Vec::new(),
        };
        let mut iter = raw.iter();
        while let Some(arg) = iter.next() {
            let name = arg
                .strip_prefix("--")
                .ok_or(format!("`{arg}` is not an option"))?;
            if !known.contains(&name) {
                return Err(format!("`--{name}` is not an option of this command"));
            }
            if SWITCHES.contains(&name) {
                args.switches.push(name.to_string());
            } else {
                let value = iter.next().ok_or(format!("`--{name}` needs a value"))?;
                args.flags.insert(name.to_string(), value.clone());
            }
        }
        Ok(args)
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.flags.get(name).map(String::as_str)
    }

    fn path(&self, name: &str) -> Result<PathBuf, String> {
        self.get(name)
            .map(PathBuf::from)
            .ok_or(format!("`--{name}` is needed"))
    }

    fn number<T: std::str::FromStr>(&self, name: &str, default: T) -> Result<T, String> {
        match self.get(name) {
            Some(text) => text
                .parse()
                .map_err(|_| format!("`--{name} {text}` is not a number")),
            None => Ok(default),
        }
    }
}

/// The settings a session runs with: `--settings`, else `settings.json` in the
/// maker's folder, else the defaults. Replay must use the ones the run used.
fn settings(args: &Args, dir: Option<&Path>) -> Result<Settings, String> {
    let path = match (args.get("settings"), dir) {
        (Some(path), _) => PathBuf::from(path),
        (None, Some(dir)) if dir.join("settings.json").is_file() => dir.join("settings.json"),
        _ => return Ok(Settings::default()),
    };
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
    Settings::from_json(&value).map_err(|error| format!("{}: {error}", path.display()))
}

fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64)
}

fn run(raw: &[String]) -> Result<ExitCode, String> {
    let args = Args::parse(
        raw,
        &[
            "dir",
            "inbox",
            "public",
            "site",
            "listen",
            "settings",
            "lenient",
            "chain-outbox",
            "chain-inbox",
            "network",
        ],
    )?;
    let dir = args.path("dir")?;
    let mut config = Config::new(dir.clone(), args.path("inbox")?);
    config.link = match (
        args.get("chain-outbox"),
        args.get("chain-inbox"),
        args.get("network"),
    ) {
        (None, None, None) => None,
        (Some(outbox), Some(inbox), Some(network)) => Some(Link {
            outbox: PathBuf::from(outbox),
            inbox: PathBuf::from(inbox),
            network: network.to_string(),
        }),
        _ => {
            return Err(
                "a real chain needs all three of --chain-outbox, --chain-inbox and --network"
                    .into(),
            );
        }
    };
    config.settings = settings(&args, Some(&dir))?;
    config.public = args.get("public").map(PathBuf::from);
    config.site = args.get("site").map(PathBuf::from);
    config.strict = !args.switches.iter().any(|s| s == "lenient");
    if let Some(address) = args.get("listen") {
        config.listen = Some(
            address
                .parse()
                .map_err(|_| format!("`--listen {address}` is not an address"))?,
        );
        config.salt = std::env::var("WHETHER_TRADER_SALT").unwrap_or_default();
        if config.link.is_none() && config.salt.len() < 16 {
            return Err(
                "WHETHER_TRADER_SALT must be set to at least 16 characters to take \
                        trades: it keeps trader ids opaque"
                    .into(),
            );
        }
    }
    let mut runner = Runner::open(config, now_ns())?;
    let replay = &runner.replay;
    println!(
        "maker: replayed {} events in {} log files ({} actions, {} never logged, {} unexpected); \
         update {} in force; state {}",
        replay.events,
        replay.files,
        replay.actions,
        replay.unlogged,
        replay.unexpected,
        runner.maker.state.sequence,
        &replay.state_digest[..16]
    );
    match (runner.address(), &runner.config.link) {
        (Some(address), None) => println!("maker: simulated trades on http://{address}"),
        (Some(address), Some(link)) => println!(
            "maker: the venue's files on http://{address}; updates go to {} through {}",
            link.network,
            link.outbox.display()
        ),
        (None, Some(link)) => println!(
            "maker: updates go to {} through {}",
            link.network,
            link.outbox.display()
        ),
        (None, None) => {}
    }
    loop {
        runner.step(now_ns())?;
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn replay(raw: &[String]) -> Result<ExitCode, String> {
    let args = Args::parse(raw, &["dir", "inbox", "settings"])?;
    let dir = args.path("dir")?;
    let files = DiskFiles {
        root: args.path("inbox")?,
    };
    let mut maker = Maker::new(settings(&args, Some(&dir))?, files);
    let mut matched = true;
    let paths = log_files(&dir).map_err(|e| e.to_string())?;
    if paths.is_empty() {
        return Err(format!("{}: no log files", dir.display()));
    }
    for path in paths {
        let events = read_log(&path).map_err(|e| e.to_string())?;
        let verdict = check_replay(&events, &mut maker).map_err(|e| e.to_string())?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        println!(
            "{name}: {} events, decided {} logged {}{}",
            verdict.events,
            &verdict.decided[..16],
            &verdict.logged[..16],
            if verdict.matches() {
                ", match"
            } else {
                ", DIFFER"
            }
        );
        for (seq, action) in &verdict.unlogged {
            println!(
                "  decided after event {seq} and not in the log: {}",
                action.kind
            );
        }
        for (seq, action) in &verdict.unexpected {
            println!(
                "  in the log after event {seq} and not decided: {}",
                action.kind
            );
        }
        matched &= verdict.matches();
    }
    let state = &maker.state;
    println!(
        "state {}: update {} in force, {} markets and tenors published, {} fills, {} paused",
        state.digest(),
        state.sequence,
        state.published.len(),
        state.books.values().map(|book| book.fills).sum::<u64>(),
        state.paused.len()
    );
    Ok(if matched {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

/// The simulated traders a command line asks for, over the defaults.
fn traders(args: &Args, sim: &mut SimSettings) -> Result<(), String> {
    sim.informed_share = args.number("share", sim.informed_share)?;
    if !(0.0..=1.0).contains(&sim.informed_share) {
        return Err("--share is between 0 and 1".into());
    }
    if let Some(text) = args.get("clip") {
        sim.informed_clip = maker_log::decimal::Lots::parse(text)
            .map_err(|e| e.to_string())?
            .0;
    }
    sim.informed_min_edge = args.number("min-edge", sim.informed_min_edge)?;
    if !(sim.informed_min_edge.is_finite() && sim.informed_min_edge >= 0.0) {
        return Err("`--min-edge` is zero or more".into());
    }
    for (name, into) in [
        ("uninformed-per-day", &mut sim.uninformed_per_day),
        ("uninformed-decay", &mut sim.uninformed_decay),
    ] {
        if args.get(name).is_some() {
            let value: f64 = args.number(name, 0.0)?;
            if !(value.is_finite() && value >= 0.0) {
                return Err(format!("`--{name}` is zero or more"));
            }
            *into = Some(value);
        }
    }
    Ok(())
}

/// `--notice-secs N`, if given: how long after a forecast is public the feed says so.
fn notice(args: &Args) -> Result<Option<u64>, String> {
    match args.get("notice-secs") {
        Some(_) => Ok(Some(args.number("notice-secs", 0)?)),
        None => Ok(None),
    }
}

/// `--leads A,B,C` in seconds, if given.
fn leads(args: &Args) -> Result<Option<Vec<u64>>, String> {
    args.get("leads")
        .map(|text| {
            text.split(',')
                .map(|lead| {
                    lead.trim()
                        .parse()
                        .map_err(|_| format!("`--leads {text}` is not a list of seconds"))
                })
                .collect::<Result<Vec<u64>, String>>()
        })
        .transpose()
}

fn tune(raw: &[String]) -> Result<ExitCode, String> {
    let args = Args::parse(
        raw,
        &[
            "synthetic",
            "grid",
            "leads",
            "seeds",
            "seed",
            "days",
            "tick-secs",
            "every-secs",
            "file-delay-secs",
            "notice-secs",
            "share",
            "clip",
            "uninformed-per-day",
            "uninformed-decay",
            "min-edge",
            "land-secs",
            "settings",
            "jobs",
            "out",
        ],
    )?;
    let base_path = args.path("synthetic")?;
    let base =
        std::fs::read(&base_path).map_err(|error| format!("{}: {error}", base_path.display()))?;
    let mut sim = SimSettings {
        land_after_secs: args.number("land-secs", 1)?,
        ..SimSettings::default()
    };
    traders(&args, &mut sim)?;
    tune::pin_traders(&base, &mut sim).map_err(|e| format!("{}: {e}", base_path.display()))?;
    let maker = match args.get("settings") {
        Some(path) => {
            let bytes = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
            match serde_json::from_slice(&bytes).map_err(|error| format!("{path}: {error}"))? {
                Value::Object(object) => object,
                _ => return Err(format!("{path}: the settings must be a JSON object")),
            }
        }
        None => serde_json::Map::new(),
    };
    let (first, count): (u64, u64) = (args.number("seed", 1)?, args.number("seeds", 1)?);
    if !(1..=64).contains(&count) {
        return Err("--seeds is from 1 to 64".into());
    }
    let plan = tune::Plan {
        base,
        start: SYNTHETIC_START,
        days: args.number("days", 7)?,
        tick_secs: args.number("tick-secs", 30)?,
        every_secs: args.number("every-secs", 6 * 3_600)?,
        delay_secs: args.number("file-delay-secs", 0)?,
        notice_secs: notice(&args)?,
        leads: leads(&args)?.unwrap_or_else(|| vec![0, 300]),
        seeds: (first..first + count).collect(),
        sim,
        maker,
        axes: tune::parse_grid(args.get("grid").ok_or("`--grid` is needed")?)?,
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let rows = tune::run(&plan, args.number("jobs", threads)?)?;
    let text = tune::markdown(&plan, &rows);
    print!("{text}");
    if let Some(out) = args.get("out").map(PathBuf::from) {
        let mut bytes =
            serde_json::to_vec_pretty(&tune::to_json(&plan, &rows)).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        write_public(&out.join("tune.json"), &bytes)?;
        write_public(&out.join("tune.md"), text.as_bytes())?;
    }
    Ok(ExitCode::SUCCESS)
}

fn margins(raw: &[String]) -> Result<ExitCode, String> {
    let args = Args::parse(
        raw,
        &[
            "dir",
            "inbox",
            "synthetic",
            "days",
            "tick-secs",
            "every-secs",
            "collateral",
            "grid",
            "seeds",
            "seed",
            "lead-secs",
            "share",
            "clip",
            "min-edge",
            "uninformed-per-day",
            "uninformed-decay",
            "land-secs",
            "settings",
            "jobs",
            "out",
        ],
    )?;
    let dir = args.get("dir").map(PathBuf::from);
    let mut sim = SimSettings {
        informed_lead_secs: args.number("lead-secs", 0)?,
        land_after_secs: args.number("land-secs", 1)?,
        maker: settings(&args, dir.as_deref())?,
        ..SimSettings::default()
    };
    traders(&args, &mut sim)?;
    let capture = if let Some(base) = args.get("synthetic") {
        margins::Capture::Made {
            base: std::fs::read(base).map_err(|error| format!("{base}: {error}"))?,
            plan: Synthetic {
                start: SYNTHETIC_START,
                days: args.number("days", 7)?,
                tick_secs: args.number("tick-secs", 30)?,
                every_secs: args.number("every-secs", 6 * 3_600)?,
                delay_secs: 0,
                notice_secs: None,
                seed: 0,
            },
        }
    } else {
        let dir = dir.ok_or("`--dir` and `--inbox`, or `--synthetic`, are needed")?;
        let mut events: Vec<Event> = Vec::new();
        for path in log_files(&dir).map_err(|e| e.to_string())? {
            events.extend(read_log(&path).map_err(|e| e.to_string())?);
        }
        margins::Capture::Logged {
            events,
            inbox: args.path("inbox")?,
        }
    };
    let axes = match args.get("grid") {
        Some(text) => tune::parse_grid(text)?,
        None => Vec::new(),
    };
    if let Some((name, _)) = axes
        .iter()
        .find(|(name, _)| !CollateralSettings::NAMES.contains(&name.as_str()))
    {
        return Err(format!(
            "`{name}` is not a collateral number: they are {}",
            CollateralSettings::NAMES.join(", ")
        ));
    }
    let (first, count): (u64, u64) = (args.number("seed", 1)?, args.number("seeds", 1)?);
    if !(1..=64).contains(&count) {
        return Err("--seeds is from 1 to 64".into());
    }
    let plan = margins::Plan {
        capture,
        base: CollateralSettings::default().with(args.get("collateral").unwrap_or("on"))?,
        axes,
        seeds: (first..first + count).collect(),
        sim,
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let rows = margins::run(&plan, args.number("jobs", threads)?)?;
    let text = margins::markdown(&plan, &rows);
    print!("{text}");
    if let Some(out) = args.get("out").map(PathBuf::from) {
        let mut bytes = serde_json::to_vec_pretty(&margins::to_json(&plan, &rows))
            .map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        write_public(&out.join("margins.json"), &bytes)?;
        write_public(&out.join("margins.md"), text.as_bytes())?;
    }
    Ok(ExitCode::SUCCESS)
}

fn guard(raw: &[String]) -> Result<ExitCode, String> {
    let args = Args::parse(
        raw,
        &[
            "runs",
            "margin-mins",
            "widen",
            "least",
            "synthetic",
            "moves",
            "days",
            "tick-secs",
            "reprice-secs",
            "quick-reprice-secs",
            "watch-secs",
            "seeds",
            "seed",
            "share",
            "min-edge",
            "uninformed-per-day",
            "uninformed-decay",
            "land-secs",
            "jobs",
            "out",
        ],
    )?;
    let runs_path = args.path("runs")?;
    let bytes =
        std::fs::read(&runs_path).map_err(|error| format!("{}: {error}", runs_path.display()))?;
    let observed = guard::read(&bytes, args.number("least", 5)?)
        .map_err(|error| format!("{}: {error}", runs_path.display()))?;
    let margin_mins: u32 = args.number("margin-mins", 5)?;
    let widen: f64 = args.number("widen", 4.0)?;
    if !(1.0..=1_000.0).contains(&widen) {
        return Err("--widen is a factor on the half spread, from 1 to 1000".into());
    }
    let windows = guard::windows(&observed.groups, margin_mins);
    let mut settings = serde_json::to_vec_pretty(&Value::Object(guard::settings(widen, &windows)))
        .map_err(|e| e.to_string())?;
    settings.push(b'\n');
    let out = args.get("out").map(PathBuf::from);
    if let Some(out) = &out {
        write_public(&out.join("settings.json"), &settings)?;
    }
    let Some(base_path) = args.get("synthetic").map(PathBuf::from) else {
        print!(
            "{}\nThe settings file that turns these windows on:\n\n{}",
            guard::windows_markdown(&observed, margin_mins),
            String::from_utf8_lossy(&settings)
        );
        return Ok(ExitCode::SUCCESS);
    };
    let base =
        std::fs::read(&base_path).map_err(|error| format!("{}: {error}", base_path.display()))?;
    // the trader the tuning notes settle on: one who deals only when the round trip pays
    let mut sim = SimSettings {
        land_after_secs: args.number("land-secs", 1)?,
        informed_min_edge: 1.0,
        ..SimSettings::default()
    };
    traders(&args, &mut sim)?;
    tune::pin_traders(&base, &mut sim).map_err(|e| format!("{}: {e}", base_path.display()))?;
    let (first, count): (u64, u64) = (args.number("seed", 1)?, args.number("seeds", 3)?);
    if !(1..=64).contains(&count) {
        return Err("--seeds is from 1 to 64".into());
    }
    let moves = match args.get("moves") {
        Some(path) => {
            let bytes = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
            guard::read_moves(&bytes).map_err(|error| format!("{path}: {error}"))?
        }
        None => guard::Moves::default(),
    };
    let plan = guard::Plan {
        base,
        start: SYNTHETIC_START,
        days: args.number("days", 7)?,
        tick_secs: args.number("tick-secs", 30)?,
        // the delay measured from the house's own log, unless one is given
        reprice_secs: args.number("reprice-secs", moves.reprice_secs.unwrap_or(240))?,
        quick_reprice_secs: args.number("quick-reprice-secs", 240)?,
        moves: moves.by_model,
        seeds: (first..first + count).collect(),
        observed,
        margin_mins,
        widen,
        watch_secs: args.number("watch-secs", 30)?,
        sim,
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let rows = guard::run(&plan, args.number("jobs", threads)?)?;
    let text = format!(
        "{}\n## The settings file that turns the windows on\n\n```json\n{}```\n",
        guard::markdown(&plan, &rows),
        String::from_utf8_lossy(&settings)
    );
    print!("{text}");
    if let Some(out) = out {
        let mut bytes =
            serde_json::to_vec_pretty(&guard::to_json(&plan, &rows)).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        write_public(&out.join("guard.json"), &bytes)?;
        write_public(&out.join("guard.md"), text.as_bytes())?;
    }
    Ok(ExitCode::SUCCESS)
}

fn sim(raw: &[String]) -> Result<ExitCode, String> {
    let args = Args::parse(
        raw,
        &[
            "dir",
            "inbox",
            "synthetic",
            "days",
            "tick-secs",
            "every-secs",
            "file-delay-secs",
            "notice-secs",
            "quoting",
            "seed",
            "lead-secs",
            "share",
            "clip",
            "uninformed-per-day",
            "uninformed-decay",
            "min-edge",
            "land-secs",
            "failure-rate",
            "leads",
            "settings",
            "out",
            "collateral",
        ],
    )?;
    let dir = args.get("dir").map(PathBuf::from);
    let mut sim_settings = SimSettings {
        collateral: args
            .get("collateral")
            .map(|text| CollateralSettings::default().with(text))
            .transpose()?,
        seed: args.number("seed", 1)?,
        informed_lead_secs: args.number("lead-secs", 300)?,
        land_after_secs: args.number("land-secs", 1)?,
        update_failure_rate: args.number("failure-rate", 0.0)?,
        maker: settings(&args, dir.as_deref())?,
        ..SimSettings::default()
    };
    traders(&args, &mut sim_settings)?;
    if !(0.0..=1.0).contains(&sim_settings.update_failure_rate) {
        return Err("--failure-rate is between 0 and 1".into());
    }
    let leads = leads(&args)?.unwrap_or_default();
    let quoting: Vec<(String, f64)> = match args.get("quoting") {
        Some(text) => tune::parse_grid(&text.replace(',', ";"))?
            .into_iter()
            .map(|(name, values)| (name, values[0]))
            .collect(),
        None => Vec::new(),
    };
    if args.get("synthetic").is_none()
        && ["quoting", "file-delay-secs", "notice-secs"]
            .iter()
            .any(|name| args.get(name).is_some())
    {
        return Err(
            "--quoting, --file-delay-secs and --notice-secs change a synthetic capture only".into(),
        );
    }

    // the capture, the price files it names, and a way to run it once
    let run_all = |settings: SimSettings| -> Result<SimRun, String> {
        if let Some(base) = args.get("synthetic") {
            let bytes = std::fs::read(base).map_err(|error| format!("{base}: {error}"))?;
            let bytes = with_quoting(&bytes, &quoting).map_err(|e| format!("{base}: {e}"))?;
            // a fixed start, so the same price file and seed give the same report on any day
            let start = SYNTHETIC_START;
            let (capture, files) = synthetic(
                &bytes,
                &Synthetic {
                    start,
                    days: args.number("days", 7)?,
                    tick_secs: args.number("tick-secs", 30)?,
                    every_secs: args.number("every-secs", 6 * 3_600)?,
                    delay_secs: args.number("file-delay-secs", 0)?,
                    notice_secs: notice(&args)?,
                    seed: settings.seed,
                },
            )?;
            let kept = files.all();
            Ok((simulate(&capture, files, settings)?, kept))
        } else {
            let dir = dir
                .clone()
                .ok_or("`--dir` and `--inbox`, or `--synthetic`, are needed")?;
            let mut capture: Vec<Event> = Vec::new();
            for path in log_files(&dir).map_err(|e| e.to_string())? {
                capture.extend(read_log(&path).map_err(|e| e.to_string())?);
            }
            let files = DiskFiles {
                root: args.path("inbox")?,
            };
            Ok((simulate(&capture, files, settings)?, Vec::new()))
        }
    };

    let (outcome, price_files) = run_all(sim_settings.clone())?;
    let mut text = outcome.report.markdown();
    let mut sweep = Vec::new();
    if !leads.is_empty() {
        text.push_str(
            "\n## What an early look at the forecast costs the house\n\nThe same capture and \
             seed, with the informed traders' lead changed. Profit in lots times one daily move.\n\n\
             | Lead (seconds) | Informed fills | House profit | From uninformed | From informed |\n\
             | --- | --- | --- | --- | --- |\n",
        );
        for lead in leads {
            let (run, _) = run_all(SimSettings {
                informed_lead_secs: lead,
                ..sim_settings.clone()
            })?;
            let sum = |pick: fn(&maker_sim::MarketResult) -> f64| -> f64 {
                run.report.markets.iter().map(pick).sum()
            };
            let (house, uninformed, informed) = (
                run.report.house_profit(),
                sum(|m| m.from_uninformed),
                sum(|m| m.from_informed),
            );
            text.push_str(&format!(
                "| {lead} | {} | {house:+.2} | {uninformed:+.2} | {informed:+.2} |\n",
                run.report.informed_fills
            ));
            sweep.push(
                json!({"lead_secs": lead, "informed_fills": run.report.informed_fills,
                              "house_profit": house, "from_uninformed": uninformed,
                              "from_informed": informed}),
            );
        }
    }
    if args.get("synthetic").is_some() {
        text.push_str(
            "\nThe capture is synthetic: one real price file, then a random step every few hours \
             sized by each market's own daily move. It says how the quoting rule behaves, not how \
             the weather will.\n",
        );
    }
    print!("{text}");
    if let Some(out) = args.get("out").map(PathBuf::from) {
        let mut report = outcome.report.to_json();
        report["synthetic"] = json!(args.get("synthetic").is_some());
        report["leads"] = json!(sweep);
        let mut bytes = serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        write_public(&out.join("report.json"), &bytes)?;
        write_public(&out.join("report.md"), text.as_bytes())?;
        let log = out.join("log").join("simulated.jsonl");
        if log.exists() {
            std::fs::remove_file(&log).map_err(|error| format!("{}: {error}", log.display()))?;
        }
        let mut writer = LogWriter::open(&log, false).map_err(|e| e.to_string())?;
        for event in &outcome.log {
            writer
                .append(event.ts, &event.kind, &event.source, event.body.clone())
                .map_err(|e| e.to_string())?;
        }
        for (path, bytes) in price_files {
            write_public(&out.join("log").join(path), &bytes)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let result = match raw.first().map(String::as_str) {
        Some("run") => run(&raw[1..]),
        Some("replay") => replay(&raw[1..]),
        Some("sim") => sim(&raw[1..]),
        Some("tune") => tune(&raw[1..]),
        Some("margins") => margins(&raw[1..]),
        Some("guard") => guard(&raw[1..]),
        Some("help" | "--help" | "-h") | None => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(other) => Err(format!("`{other}` is not a command")),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("maker: {error}");
            ExitCode::from(2)
        }
    }
}
