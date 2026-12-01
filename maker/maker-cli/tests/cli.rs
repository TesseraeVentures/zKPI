//! The `maker` binary, run as a process.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use maker_log::serde_json::{self, Value};
use maker_log::{LogWriter, body, sha256_hex};
use maker_state::testing::{price_file, row};

fn maker(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_maker"))
        .args(args)
        .env_remove("WHETHER_TRADER_SALT")
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("maker-cli-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn prices() -> Vec<u8> {
    price_file(
        "2026-11-10",
        vec![
            row("dallas_tavg", "1M", 30, 13.587994, 0.2835, -0.25516),
            row("ercot_west_wind3", "1W", 7, 371.25, 21.5, 3.5),
        ],
    )
}

#[test]
fn help_and_mistakes() {
    let help = maker(&["help"]);
    assert!(help.status.success() && text(&help.stdout).contains("maker replay"));
    assert!(text(&maker(&[]).stdout).contains("maker run"));
    for (args, says) in [
        (vec!["fly"], "is not a command"),
        (vec!["replay"], "`--dir` is needed"),
        (vec!["replay", "--dir"], "needs a value"),
        (
            vec!["replay", "--speed", "9"],
            "is not an option of this command",
        ),
        (
            vec!["sim", "--seed", "seven", "--synthetic", "x"],
            "is not a number",
        ),
        (vec!["sim"], "`--synthetic`, are needed"),
        (
            vec!["sim", "--dir", "x", "--inbox", "y", "--quoting", "surge=4"],
            "change a synthetic capture only",
        ),
        (vec!["tune"], "`--synthetic` is needed"),
        (vec!["guard"], "`--runs` is needed"),
        (
            vec!["guard", "--runs", "/nonexistent/runs.json"],
            "/nonexistent/runs.json",
        ),
        (
            vec!["sim", "--synthetic", "/nonexistent/prices.json"],
            "/nonexistent/prices.json",
        ),
    ] {
        let out = maker(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(
            text(&out.stderr).contains(says),
            "{args:?}: {}",
            text(&out.stderr)
        );
    }
}

#[test]
fn a_simulation_is_repeatable_and_its_log_replays() {
    let dir = scratch("sim");
    let base = dir.join("fair_values.json");
    fs::write(&base, prices()).unwrap();
    let run = |out: &str| {
        maker(&[
            "sim",
            "--synthetic",
            base.to_str().unwrap(),
            "--days",
            "2",
            "--tick-secs",
            "30",
            "--seed",
            "5",
            "--uninformed-per-day",
            "30",
            "--share",
            "1",
            "--leads",
            "0,600",
            "--out",
            dir.join(out).to_str().unwrap(),
        ])
    };
    let first = run("a");
    assert!(first.status.success(), "{}", text(&first.stderr));
    let printed = text(&first.stdout);
    assert!(
        printed.contains("# Simulated flow against the house")
            && printed.contains("| dallas_tavg |")
    );
    assert!(printed.contains("| Lead (seconds) |") && printed.contains("| 600 |"));
    assert!(printed.contains("The capture is synthetic"));
    assert!(run("b").status.success());
    for name in ["report.json", "report.md", "log/simulated.jsonl"] {
        assert_eq!(
            fs::read(dir.join("a").join(name)).unwrap(),
            fs::read(dir.join("b").join(name)).unwrap(),
            "{name}"
        );
    }
    let report: Value =
        serde_json::from_slice(&fs::read(dir.join("a/report.json")).unwrap()).unwrap();
    assert_eq!(
        (
            report["synthetic"].as_bool(),
            report["settings"]["seed"].as_u64()
        ),
        (Some(true), Some(5))
    );
    assert_eq!(report["leads"].as_array().unwrap().len(), 2);
    assert_eq!(report["leads"][0]["informed_fills"], 0);
    assert!(report["leads"][1]["from_informed"].as_f64().unwrap() < 0.0);

    // the simulated session is a log like any other: it replays to what it holds
    let log = dir.join("a/log");
    let replayed = maker(&[
        "replay",
        "--dir",
        log.to_str().unwrap(),
        "--inbox",
        log.to_str().unwrap(),
    ]);
    assert!(replayed.status.success(), "{}", text(&replayed.stderr));
    let printed = text(&replayed.stdout);
    assert!(
        printed.contains("simulated.jsonl")
            && printed.contains(", match")
            && printed.contains("state ")
    );

    // with other settings the machines would have decided otherwise, and replay says so
    let other = dir.join("settings.json");
    fs::write(
        &other,
        "{\"publish_threshold\": 5000, \"publish_every_secs\": 999999}",
    )
    .unwrap();
    let differs = maker(&[
        "replay",
        "--dir",
        log.to_str().unwrap(),
        "--inbox",
        log.to_str().unwrap(),
        "--settings",
        other.to_str().unwrap(),
    ]);
    assert_eq!(differs.status.code(), Some(1));
    assert!(
        text(&differs.stdout).contains("DIFFER") && text(&differs.stdout).contains("not decided")
    );
    fs::write(&other, "{\"publish_treshold\": 1}").unwrap();
    let bad = maker(&[
        "replay",
        "--dir",
        log.to_str().unwrap(),
        "--inbox",
        log.to_str().unwrap(),
        "--settings",
        other.to_str().unwrap(),
    ]);
    assert!(bad.status.code() == Some(2) && text(&bad.stderr).contains("unknown setting"));
}

fn http(address: &str, raw: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

#[test]
fn the_live_loop_takes_a_price_file_and_a_trade_and_its_log_replays() {
    let dir = scratch("run");
    let (log_dir, inbox, public) = (dir.join("maker"), dir.join("events"), dir.join("public"));
    fs::create_dir_all(inbox.join("prices")).unwrap();
    let args = [
        "run",
        "--dir",
        log_dir.to_str().unwrap(),
        "--inbox",
        inbox.to_str().unwrap(),
        "--public",
        public.to_str().unwrap(),
        "--listen",
        "127.0.0.1:0",
    ];
    // it will not take trades without the salt that keeps trader ids opaque
    let refused = maker(&args);
    assert_eq!(refused.status.code(), Some(2));
    assert!(text(&refused.stderr).contains("WHETHER_TRADER_SALT"));

    let mut child = Command::new(env!("CARGO_BIN_EXE_maker"))
        .args(args)
        .env("WHETHER_TRADER_SALT", "a-secret-salt-for-the-test")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // the pricing step publishes a file, as python -m wat publish --log does
    let bytes = prices();
    let sha256 = sha256_hex(&bytes);
    fs::write(inbox.join(format!("prices/{sha256}.json")), &bytes).unwrap();
    let mut writer = LogWriter::open(&inbox.join("2026-11-10.jsonl"), true).unwrap();
    writer
        .append(
            1,
            "price.file",
            "pricing",
            body! {"issue": "2026-11-10", "rows": 2,
            "path": format!("prices/{sha256}.json"), "sha256": sha256},
        )
        .unwrap();

    // read the address it printed, then wait for the first update to land
    let mut stdout = child.stdout.take().unwrap();
    let mut printed = String::new();
    let mut byte = [0u8; 1];
    while !printed.contains("simulated trades on http://") || !printed.ends_with('\n') {
        assert_eq!(
            stdout.read(&mut byte).unwrap(),
            1,
            "the maker stopped: {printed}"
        );
        printed.push(byte[0] as char);
    }
    assert!(printed.contains("replayed 0 events") && !printed.contains("a-secret-salt"));
    let address = printed.rsplit("http://").next().unwrap().trim().to_string();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let health = http(&address, "GET /api/health HTTP/1.1\r\n\r\n");
        if health.contains("\"sequence\":1") {
            break;
        }
        assert!(Instant::now() < deadline, "no update landed: {health}");
        std::thread::sleep(Duration::from_millis(200));
    }
    let order = "{\"client\":\"cli-test-0123456789\",\"market\":\"dallas_tavg\",\"tenor\":\"1M\",\"side\":\"buy\",\"lots\":\"1.500\"}";
    let answer = http(
        &address,
        &format!(
            "POST /api/trade HTTP/1.1\r\nContent-Length: {}\r\n\r\n{order}",
            order.len()
        ),
    );
    assert!(
        answer.starts_with("HTTP/1.1 200") && answer.contains("\"filled\":\"1.500\""),
        "{answer}"
    );
    std::thread::sleep(Duration::from_millis(1_500));
    child.kill().unwrap();
    child.wait().unwrap();

    let venue: Value =
        serde_json::from_slice(&fs::read(public.join("venue.json")).unwrap()).unwrap();
    assert_eq!(
        venue["markets"]["dallas_tavg"]["tenors"]["1M"]["inventory"],
        "-1.500"
    );
    // killed without warning, and the log still replays to what it holds
    let replayed = maker(&[
        "replay",
        "--dir",
        log_dir.to_str().unwrap(),
        "--inbox",
        inbox.to_str().unwrap(),
    ]);
    assert!(
        replayed.status.success(),
        "{}{}",
        text(&replayed.stdout),
        text(&replayed.stderr)
    );
    assert!(text(&replayed.stdout).contains("1 fills"));
    let all = fs::read_to_string(
        fs::read_dir(&log_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "jsonl"))
            .unwrap(),
    )
    .unwrap();
    assert!(
        all.contains("\"paper.fill\"")
            && !all.contains("cli-test-0123456789")
            && !all.contains("a-secret-salt")
    );
}

#[test]
fn a_sweep_runs_every_point_and_is_the_same_on_one_thread_or_many() {
    let dir = scratch("tune");
    let base = dir.join("fair_values.json");
    fs::write(&base, prices()).unwrap();
    let run = |jobs: &str, out: &str| {
        maker(&[
            "tune",
            "--synthetic",
            base.to_str().unwrap(),
            "--grid",
            "min_half_spread_moves=0.25,1;guard_secs=0,900;guard_widen=4",
            "--leads",
            "0,300",
            "--seeds",
            "2",
            "--days",
            "2",
            "--uninformed-per-day",
            "30",
            "--share",
            "1",
            "--jobs",
            jobs,
            "--out",
            dir.join(out).to_str().unwrap(),
        ])
    };
    let one = run("1", "one");
    assert!(one.status.success(), "{}", text(&one.stderr));
    let printed = text(&one.stdout);
    assert!(printed.starts_with("# Settings sweep in the simulator"));
    assert!(printed.contains(
        "| min_half_spread_moves | guard_secs | guard_widen | Half spread at rest, daily moves |"
    ));
    assert!(printed.contains("House profit, lead 0 s") && printed.contains("lead 300 s"));
    assert!(printed.contains("Neither is measured"));
    assert_eq!(printed.matches("\n| 0.25 | ").count(), 2);
    assert_eq!(printed.matches("\n| 1 | ").count(), 2);

    let many = run("4", "many");
    assert_eq!(text(&many.stdout), printed);
    let read = |out: &str| -> Value {
        serde_json::from_slice(&fs::read(dir.join(out).join("tune.json")).unwrap()).unwrap()
    };
    let report = read("one");
    assert_eq!(report, read("many"));
    assert_eq!(
        fs::read_to_string(dir.join("one").join("tune.md")).unwrap(),
        printed
    );
    assert_eq!(report["simulated"], true);
    // the traders are pinned to the base file's own taste, whatever a point changes
    assert_eq!(report["traders"]["uninformed_per_day"], 30.0);
    assert_eq!(report["traders"]["uninformed_decay"], 6.0);
    let rows = report["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    let cell = |row: usize, lead: usize, field: &str| -> f64 {
        rows[row]["leads"][lead][field].as_f64().unwrap()
    };
    // a floor of one daily move on the half spread is four times the usual one
    assert_eq!(rows[0]["half_spread_moves"], 0.25);
    assert_eq!(rows[2]["half_spread_moves"], 1.0);
    assert!(cell(2, 0, "uninformed_fills") < cell(0, 0, "uninformed_fills"));
    // with no lead nobody is informed, and the guard is one more update before each release
    assert_eq!(cell(0, 0, "informed_fills"), 0.0);
    assert!(cell(1, 0, "updates_landed") > cell(0, 0, "updates_landed"));
    // five minutes early, the guard leaves the early traders less than they took without it
    assert!(cell(0, 1, "from_informed") < 0.0);
    assert!(cell(1, 1, "from_informed") > cell(0, 1, "from_informed"));

    for (grid, says) in [
        ("half_spread=1,2", "unknown setting: half_spread"),
        ("surge=1,two", "is not a number"),
        ("surge", "is not `name=value,value`"),
        ("surge=1;surge=2", "a setting is named once"),
        ("guard_widen=0.5", "guard_widen is a factor"),
        ("", "names no setting"),
    ] {
        let out = maker(&[
            "tune",
            "--synthetic",
            base.to_str().unwrap(),
            "--grid",
            grid,
        ]);
        assert_eq!(out.status.code(), Some(2), "{grid}");
        assert!(
            text(&out.stderr).contains(says),
            "{grid}: {}",
            text(&out.stderr)
        );
    }
}

#[test]
fn a_simulation_takes_other_quoting_settings_and_a_late_house() {
    let dir = scratch("sim-options");
    let base = dir.join("fair_values.json");
    fs::write(&base, prices()).unwrap();
    let fills = |extra: &[&str]| -> u64 {
        let out = dir.join(format!("out{}", extra.len()));
        let mut args = vec![
            "sim",
            "--synthetic",
            base.to_str().unwrap(),
            "--days",
            "2",
            "--uninformed-per-day",
            "30",
            "--uninformed-decay",
            "6",
            "--lead-secs",
            "0",
            "--out",
            out.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        let done = maker(&args);
        assert!(done.status.success(), "{}", text(&done.stderr));
        let report: Value =
            serde_json::from_slice(&fs::read(out.join("report.json")).unwrap()).unwrap();
        assert_eq!(report["settings"]["uninformed_decay"], 6.0);
        report["uninformed_fills"].as_u64().unwrap()
    };
    let usual = fills(&[]);
    let wide = fills(&["--quoting", "min_half_spread_moves=1.5,surge=4"]);
    assert!(wide < usual, "{wide} against {usual}");
    // a late house is the same traders against the same rule: the option is taken
    assert!(fills(&["--file-delay-secs", "1200", "--seed", "1"]) > 0);
    // with a feed that says a forecast is out, five minutes after it is
    assert!(
        fills(&[
            "--file-delay-secs",
            "1200",
            "--notice-secs",
            "300",
            "--seed",
            "1",
            "--days",
            "2"
        ]) > 0
    );
    let late_notice = maker(&[
        "sim",
        "--synthetic",
        base.to_str().unwrap(),
        "--file-delay-secs",
        "1200",
        "--notice-secs",
        "1300",
    ]);
    assert_eq!(late_notice.status.code(), Some(2));
    assert!(text(&late_notice.stderr).contains("cannot come after the house's prices"));
    let bad = maker(&[
        "sim",
        "--synthetic",
        base.to_str().unwrap(),
        "--quoting",
        "spread=1",
    ]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(text(&bad.stderr).contains("`spread` is not a quoting setting"));
}

#[test]
fn the_collateral_numbers_run_over_a_grid_and_are_the_same_on_one_thread_or_many() {
    let dir = scratch("margins");
    let base = dir.join("fair_values.json");
    fs::write(&base, prices()).unwrap();
    let run = |jobs: &str, out: &str| {
        maker(&[
            "margins",
            "--synthetic",
            base.to_str().unwrap(),
            "--collateral",
            "hold_days=1,fund_target=100",
            "--grid",
            "k_init=2,4;fee=0,0.02",
            "--seeds",
            "2",
            "--days",
            "3",
            "--uninformed-per-day",
            "60",
            "--jobs",
            jobs,
            "--out",
            dir.join(out).to_str().unwrap(),
        ])
    };
    let one = run("1", "one");
    assert!(one.status.success(), "{}", text(&one.stderr));
    let printed = text(&one.stdout);
    assert!(printed.starts_with("# The collateral numbers over a grid"));
    assert!(printed.contains("| k_init | fee | Opened | Liquidated |"));
    assert!(printed.contains("a trader posts 1 times the initial margin and holds 1 days"));
    assert!(printed.contains("Every unit of money is accounted for in every run."));
    assert_eq!(printed.matches("\n| 2 | ").count(), 2);
    assert_eq!(printed.matches("\n| 4 | ").count(), 2);
    let many = run("4", "many");
    assert_eq!(text(&many.stdout), printed);
    assert_eq!(
        fs::read(dir.join("one/margins.json")).unwrap(),
        fs::read(dir.join("many/margins.json")).unwrap()
    );
    assert_eq!(
        fs::read_to_string(dir.join("one/margins.md")).unwrap(),
        printed
    );

    let report: Value =
        serde_json::from_slice(&fs::read(dir.join("one/margins.json")).unwrap()).unwrap();
    let rows = report["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(report["seeds"], serde_json::json!([1, 2]));
    let row_of = |k_init: f64, fee: f64| {
        rows.iter()
            .find(|row| row["values"]["k_init"] == k_init && row["values"]["fee"] == fee)
            .unwrap()
    };
    for row in rows {
        assert_eq!(row["balanced"], true);
        assert_eq!(row["runs"].as_array().unwrap().len(), 2);
        assert!(row["opened"].as_f64().unwrap() > 20.0);
    }
    // less margin is liquidated more often, on the same week and the same traders
    let (thin, thick) = (row_of(2.0, 0.0), row_of(4.0, 0.0));
    assert_eq!(thin["runs"][0]["settings"]["k_maint"], 2.0);
    assert!(
        thin["liquidated_share"].as_f64().unwrap() > thick["liquidated_share"].as_f64().unwrap()
    );
    // a fee is paid only where one is charged
    assert_eq!(thick["fees"], 0.0);
    assert!(row_of(4.0, 0.02)["fees"].as_f64().unwrap() > 0.0);

    // a single run takes the same numbers, and says what the rules did
    let single = maker(&[
        "sim",
        "--synthetic",
        base.to_str().unwrap(),
        "--days",
        "2",
        "--lead-secs",
        "0",
        "--uninformed-per-day",
        "60",
        "--collateral",
        "k_init=6,k_maint=3",
        "--out",
        dir.join("single").to_str().unwrap(),
    ]);
    assert!(single.status.success(), "{}", text(&single.stderr));
    let printed = text(&single.stdout);
    assert!(printed.contains("## With collateral"));
    assert!(printed.contains("Initial margin 6 daily moves a lot, maintenance 3"));
    assert!(printed.contains("Every unit of money is accounted for."));
    let report: Value =
        serde_json::from_slice(&fs::read(dir.join("single/report.json")).unwrap()).unwrap();
    assert_eq!(report["collateral"]["balanced"], true);
    assert_eq!(report["collateral"]["settings"]["k_init"], 6.0);
    // and without the option nothing of it is there
    let plain = maker(&[
        "sim",
        "--synthetic",
        base.to_str().unwrap(),
        "--days",
        "1",
        "--out",
        dir.join("plain").to_str().unwrap(),
    ]);
    assert!(plain.status.success());
    assert!(!text(&plain.stdout).contains("collateral"));
    let report: Value =
        serde_json::from_slice(&fs::read(dir.join("plain/report.json")).unwrap()).unwrap();
    assert!(report.get("collateral").is_none());

    for (args, says) in [
        (vec!["--grid", "leverage=10"], "is not a collateral number"),
        (
            vec!["--grid", "k_init=1"],
            "k_init must be at least k_maint",
        ),
        (
            vec!["--collateral", "k_init=four"],
            "the value is not a number",
        ),
        (vec!["--seeds", "0"], "--seeds is from 1 to 64"),
    ] {
        let mut all = vec!["margins", "--synthetic", base.to_str().unwrap()];
        all.extend(args);
        let refused = maker(&all);
        assert!(!refused.status.success());
        assert!(
            text(&refused.stderr).contains(says),
            "{}",
            text(&refused.stderr)
        );
    }
    let nothing = maker(&["margins"]);
    assert!(text(&nothing.stderr).contains("`--synthetic`, are needed"));
    fs::remove_dir_all(dir).unwrap();
}

/// A watcher's file: two models, two runs each, five days of arrivals.
fn arrivals() -> Vec<u8> {
    let stamp = |day: u64, seconds: u64| {
        format!(
            "2026-11-{:02}T{:02}:{:02}:{:02}Z",
            11 + day + seconds / 86_400,
            seconds / 3_600 % 24,
            seconds / 60 % 60,
            seconds % 60
        )
    };
    let mut models = serde_json::Map::new();
    for (index, model) in ["dwd_icon", "ncep_gfs013"].iter().enumerate() {
        let mut seen = Vec::new();
        for day in 0..5u64 {
            for hour in [0u64, 12] {
                // public three or five hours after the run, and later by the day
                let wait = 10_800 + 7_200 * index as u64 + 420 * day;
                let (run, public) = (hour * 3_600, hour * 3_600 + wait);
                seen.push(serde_json::json!({
                    "run": stamp(day, run), "available": stamp(day, public),
                    "seen": stamp(day, public + 60 * (1 + day)), "first": day == 0 && hour == 0,
                }));
            }
        }
        models.insert(
            model.to_string(),
            serde_json::json!({"interval_seconds": 43_200, "arrivals": seen}),
        );
    }
    serde_json::to_vec(&serde_json::json!({"models": models})).unwrap()
}

#[test]
fn the_guards_windows_are_made_from_the_watchers_file_and_compared_in_the_simulator() {
    let dir = scratch("guard");
    let (runs, base) = (dir.join("forecast_runs.json"), dir.join("fair_values.json"));
    fs::write(&runs, arrivals()).unwrap();
    fs::write(&base, prices()).unwrap();

    // without a price file: the windows, and the settings file that turns them on
    let plain = maker(&[
        "guard",
        "--runs",
        runs.to_str().unwrap(),
        "--margin-mins",
        "10",
        "--out",
        dir.join("plain").to_str().unwrap(),
    ]);
    assert!(plain.status.success(), "{}", text(&plain.stderr));
    let printed = text(&plain.stdout);
    assert!(
        printed.contains(
            "| dwd_icon | 00:00 | 5 | 3 h 00 min | 3 h 28 min | 02:50 | 03:38 | 0 h 48 min |"
        ),
        "{printed}"
    );
    assert!(
        printed.contains("| ncep_gfs013 | 12:00 | 5 | 5 h 00 min | 5 h 28 min | 16:50 | 17:38 |")
    );
    assert!(printed.contains("The settings file that turns these windows on"));
    let settings: Value =
        serde_json::from_slice(&fs::read(dir.join("plain/settings.json")).unwrap()).unwrap();
    assert_eq!(settings["guard_widen"], 4);
    assert_eq!(settings["guard_windows"].as_array().unwrap().len(), 4);
    assert_eq!(
        settings["guard_windows"][0],
        serde_json::json!({"model": "dwd_icon", "run_hour": 0, "opens_after_mins": 170,
                           "closes_after_mins": 218})
    );
    assert!(!dir.join("plain/guard.md").exists());
    // the maker takes that file as its settings
    let taken = maker(&[
        "sim",
        "--synthetic",
        base.to_str().unwrap(),
        "--days",
        "1",
        "--settings",
        dir.join("plain/settings.json").to_str().unwrap(),
    ]);
    assert!(taken.status.success(), "{}", text(&taken.stderr));

    // with one: every form of the guard against every trader, the same on one thread or many
    let run = |jobs: &str, out: &str| {
        maker(&[
            "guard",
            "--runs",
            runs.to_str().unwrap(),
            "--synthetic",
            base.to_str().unwrap(),
            "--days",
            "2",
            "--seeds",
            "2",
            "--uninformed-per-day",
            "30",
            "--share",
            "1",
            "--jobs",
            jobs,
            "--out",
            dir.join(out).to_str().unwrap(),
        ])
    };
    let one = run("1", "one");
    assert!(one.status.success(), "{}", text(&one.stderr));
    let printed = text(&one.stdout);
    assert!(printed.starts_with("# Where the guard should sit"));
    assert!(printed.contains("20 arrival(s) of 4 run(s) a day"));
    assert!(printed.contains(
        "| The house | Uninformed fills | Hours a day wide | Updates a day | No informed trader |"
    ));
    for form in [
        "| No guard: the host today |",
        "| Wide from the feed's notice of a run until it is priced |",
        "| A fixed schedule: 15 minutes before each run's usual time |",
        "| A window for each run |",
        "| A window for each run, and no release schedule |",
    ] {
        assert_eq!(printed.matches(form).count(), 1, "{form}");
    }
    assert!(printed.contains("The flow is not measured"));
    assert!(printed.contains("## The settings file that turns the windows on"));
    let many = run("4", "many");
    assert_eq!(text(&many.stdout), printed);
    let report: Value =
        serde_json::from_slice(&fs::read(dir.join("one/guard.json")).unwrap()).unwrap();
    assert_eq!(report["simulated"], true);
    assert_eq!(report["rows"].as_array().unwrap().len(), 8);
    assert_eq!(report["rows"][0]["traders"].as_array().unwrap().len(), 5);
    // no guard is never wide, and the windows are
    assert_eq!(report["rows"][0]["traders"][0]["wide_hours_a_day"], 0.0);
    assert!(
        report["rows"][5]["traders"][0]["wide_hours_a_day"]
            .as_f64()
            .unwrap()
            > 0.5
    );
    assert_eq!(report["guard_windows"].as_array().unwrap().len(), 4);
    assert_eq!(
        fs::read(dir.join("one/guard.md")).unwrap(),
        printed.as_bytes()
    );

    // with the report of `python -m wat reprices`: the delay and the moves measured, and
    // two more rows for what a quicker reprice is worth
    let reprices = dir.join("reprices.json");
    fs::write(
        &reprices,
        serde_json::to_vec(&serde_json::json!({"reprice_secs": 1_140, "moves": {
            "dwd_icon": {"reprices": 9, "by_tenor": {"1M": {"rms": 0.3}, "1W": {"rms": 0.6}}},
            "ncep_gfs013": {"reprices": 9, "by_tenor": {"1M": {"rms": 0.25}, "1W": {"rms": 0.6}}},
        }}))
        .unwrap(),
    )
    .unwrap();
    let measured = maker(&[
        "guard",
        "--runs",
        runs.to_str().unwrap(),
        "--synthetic",
        base.to_str().unwrap(),
        "--moves",
        reprices.to_str().unwrap(),
        "--days",
        "2",
        "--seeds",
        "1",
        "--uninformed-per-day",
        "30",
        "--out",
        dir.join("measured").to_str().unwrap(),
    ]);
    assert!(measured.status.success(), "{}", text(&measured.stderr));
    let printed = text(&measured.stdout);
    assert!(printed.contains("land 1140 seconds later"));
    assert!(printed.contains("have been seen to move that tenor (2 model(s) measured)"));
    assert!(printed.contains("| No guard, and prices made in 4 minutes |"));
    assert!(printed.contains("| A window for each run, and prices made in 4 minutes |"));
    let report: Value =
        serde_json::from_slice(&fs::read(dir.join("measured/guard.json")).unwrap()).unwrap();
    assert_eq!(report["rows"].as_array().unwrap().len(), 10);
    assert_eq!(report["reprice_secs"], 1_140);
    assert_eq!(report["rows"][9]["reprice_secs"], 240);
    assert_eq!(report["moves"]["dwd_icon"]["1W"], 0.6);
    // a slower house is wide for longer inside the same windows
    assert!(
        report["rows"][5]["traders"][0]["wide_hours_a_day"]
            .as_f64()
            .unwrap()
            > report["rows"][9]["traders"][0]["wide_hours_a_day"]
                .as_f64()
                .unwrap()
    );

    for (args, says) in [
        (vec!["--widen", "0.5"], "from 1 to 1000"),
        (vec!["--least", "9"], "the watcher needs longer"),
        (
            vec!["--seeds", "0", "--synthetic", base.to_str().unwrap()],
            "--seeds is from 1 to 64",
        ),
    ] {
        let mut all = vec!["guard", "--runs", runs.to_str().unwrap()];
        all.extend(args);
        let out = maker(&all);
        assert_eq!(out.status.code(), Some(2), "{all:?}");
        assert!(text(&out.stderr).contains(says), "{}", text(&out.stderr));
    }
    let _ = fs::remove_dir_all(dir);
}

/// The price file of the zKPI markets (`python -m zkpi fair`, epoch 1098) is one the maker
/// runs on as it is: its three perps are quoted, updated and filled like any market.
#[test]
fn the_maker_runs_on_the_zkpi_price_file() {
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/zkpi/fair_values.json"
    );
    let ran = maker(&["sim", "--synthetic", file, "--days", "2", "--seed", "1"]);
    let printed = text(&ran.stdout);
    assert!(ran.status.success(), "{}", text(&ran.stderr));
    assert!(
        printed.contains("8 updates landed and 0 failed"),
        "{printed}"
    );
    for market in ["SOL-APY-PERP", "SOL-REV-PERP"] {
        assert!(printed.contains(&format!("| {market} |")), "{printed}");
    }
}
