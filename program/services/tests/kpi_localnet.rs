//! The three programs beside `program/kpi`, as they are run on a host, against the program on
//! a local validator over Solana's RPC: `kpi-setup` initializes it and lists the indices and
//! the week's contract from the file, `kpi-attest` posts, makes final, counts and pays, and
//! `kpi-rfq` quotes over HTTP to a taker who signs for themselves. This is what they meet on
//! devnet, short of the network.
//!
//! It needs surfpool, a local validator, which the perps ring's tests already fetch and
//! check (`rings/run-tests.sh`). `./run-localnet.sh` finds it, builds the program and runs
//! this. It is ignored in a plain `cargo test`, which has no validator to hand.
//!
//! The validator runs offline on this machine, and the programs refuse any RPC whose genesis
//! hash is a public cluster's. Every key is made here, kept in a folder of the test's own,
//! and holds nothing outside it.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use common::*;
use serde_json::{json, Value};
use solana_address::Address;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_services::chain::Chain;
use whether_perps_services::kpi::{Held, Kpi};
use whether_perps_services::numbers::USDC;
use whether_perps_services::rpc::{Rpc, LOCALNET, RPC_VARIABLE};
use whether_perps_services::vaults::Vaults;
use whether_perps_services::Res;
use whether_program_core::kpi::step;

/// The file made on 28 November 2026 from the published indices of epoch 1098.
const FILE: &[u8] = include_bytes!("../../../tests/fixtures/zkpi/onchain.json");
/// The same file as it is once the owner has approved the two cards of options as well.
const OPTIONS: &[u8] = include_bytes!("../../../tests/fixtures/zkpi/onchain_options.json");
/// The challenge window, in slots of a tenth of a second.
const WINDOW: u64 = 10;

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn surfpool() -> PathBuf {
    if let Some(named) = std::env::var_os("SURFPOOL") {
        return PathBuf::from(named);
    }
    let home = std::env::var("HOME").expect("a home folder");
    PathBuf::from(home).join(
        ".local/share/whether-zolana/cli-v0.10.0/zolana-config/cache/cli-v0.10.0/surfpool/surfpool",
    )
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port()
}

/// A local validator with each of `programs` at its address, from its build in
/// `target/deploy`, upgradeable by `authority`.
fn validator(
    folder: &Path,
    programs: &[(Address, &str)],
    authority: &Address,
) -> (Running, Rpc, String) {
    let binary = surfpool();
    assert!(
        binary.is_file(),
        "{} is not there: set SURFPOOL, or run rings/run-tests.sh once to fetch it",
        binary.display()
    );
    let (port, ws_port) = (free_port(), free_port());
    let mut command = Command::new(&binary);
    command
        .current_dir(folder)
        .args(["start", "--offline", "--ci", "--no-deploy", "--no-studio"])
        .args([
            "--port",
            &port.to_string(),
            "--ws-port",
            &ws_port.to_string(),
        ])
        .args(["--slot-time", "100", "--db", ":memory:"])
        // no startup airdrop, and no keypair of anyone's read for one
        .args(["--airdrop-amount", "0", "--airdrop-keypair-path"])
        .arg(folder.join("no-such-keypair.json"));
    for (address, build) in programs {
        let program = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/deploy")
            .join(build);
        assert!(
            program.is_file(),
            "build the programs first: ./build-sbf.sh"
        );
        command
            .arg("--upgradeable-program")
            .arg(address.to_string())
            .arg(&program)
            .arg(authority.to_string());
    }
    let child = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("surfpool starts");
    let url = format!("http://127.0.0.1:{port}");
    let asked = Instant::now();
    let rpc = loop {
        let ready = Rpc::connect(&url, LOCALNET).and_then(|rpc| {
            match rpc.call("getHealth", json!([]))?.as_str() {
                Some("ok") => Ok(rpc),
                other => Err(format!("its health is {other:?}")),
            }
        });
        match ready {
            Ok(rpc) => break rpc,
            Err(error) if asked.elapsed() > Duration::from_secs(60) => {
                panic!("the validator did not come up: {error}")
            }
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    };
    (Running(child), rpc, url)
}

fn airdrop(rpc: &mut Rpc, to: &Address, lamports: u64) {
    Bench::airdrop(rpc, to, lamports).unwrap();
}

/// The validator as the stage of the perps services' tests is set on: it gives lamports.
impl Bench for Rpc {
    fn airdrop(&mut self, to: &Address, lamports: u64) -> Res<()> {
        self.call("requestAirdrop", json!([to.to_string(), lamports]))?;
        let asked = Instant::now();
        while self
            .account(to)?
            .is_none_or(|account| account.lamports < lamports)
        {
            if asked.elapsed() > Duration::from_secs(20) {
                return Err(format!("{to} was not given its lamports"));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }
    fn chain(&mut self) -> &mut dyn Chain {
        self
    }
}

/// A key of the test's, written as a keypair file its owner alone can read.
fn key_file(folder: &Path, name: &str, key: &Keypair) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = folder.join(format!("{name}.json"));
    std::fs::write(&path, serde_json::to_vec(&key.to_bytes().to_vec()).unwrap()).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    path
}

fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// The file with its moments moved to now: written now, entries open for `open_secs` more,
/// and the contract paying back after as long again. With `more`, the burn is observed for
/// five more epochs at that value.
fn file_now(more: Option<i64>, open_secs: u64) -> Vec<u8> {
    let mut raw: Value = serde_json::from_slice(FILE).unwrap();
    let now = seconds();
    raw["written_at"] = json!(now);
    raw["binaries"][0]["closes_at"] = json!(now + open_secs);
    raw["binaries"][0]["times_out_at"] = json!(now + 2 * open_secs);
    if let Some(value) = more {
        let rows = raw["indices"]["SOL-REV-PERP"]["observations"]
            .as_array_mut()
            .unwrap();
        let last = rows.last().unwrap().clone();
        let (mut epoch, mut average) = (
            last["epoch"].as_u64().unwrap(),
            last["average"].as_i64().unwrap(),
        );
        for _ in 0..5 {
            epoch += 1;
            average = step(Some(average), value, 7).unwrap();
            rows.push(json!({"epoch": epoch, "value": value, "average": average,
                             "index": average.clamp(0, 2_400_000_000i64),
                             "inputs_sha256": format!("{:064x}", epoch)}));
        }
        raw["epoch"] = json!(epoch);
        // the burn's contract is priced from the burn's newest epoch, as the file's own is
        raw["binaries"][0]["as_of"] = json!(epoch);
    }
    serde_json::to_vec(&raw).unwrap()
}

/// `file` with the chains of options as they are once their cards are approved, which they
/// are not: for `ZKPI_DEMO_OPTIONS=1 ./run-zkpi-demo.sh`, to try the options page on this
/// machine. Everything else of `file` is as it was.
fn with_options(file: &[u8]) -> Vec<u8> {
    let mut raw: Value = serde_json::from_slice(file).unwrap();
    let approved: Value = serde_json::from_slice(OPTIONS).unwrap();
    for list in ["options", "option_chains"] {
        raw[list] = approved[list].clone();
    }
    serde_json::to_vec(&raw).unwrap()
}

struct Site {
    folder: PathBuf,
    url: String,
    kpi: Kpi,
}

impl Site {
    /// One of the three programs, run against the validator, and what it printed.
    fn run(&self, binary: &str, key: &Path, words: &[&str]) -> (bool, String) {
        self.run_on(&self.kpi.id, binary, Some(key), words)
    }

    /// A program run against the validator for the program at `program`, with a key or, for
    /// a step that only reads, with none, and what it printed.
    fn run_on(
        &self,
        program: &Address,
        binary: &str,
        key: Option<&Path>,
        words: &[&str],
    ) -> (bool, String) {
        let (step, rest) = match words.split_first() {
            Some((first, rest)) if !first.starts_with("--") => (Some(*first), rest),
            _ => (None, words),
        };
        let program = program.to_string();
        let mut all: Vec<&str> = step.into_iter().collect();
        all.extend(["--network", LOCALNET, "--program", &program]);
        if let Some(key) = key {
            all.extend(["--keypair", key.to_str().unwrap()]);
        }
        all.extend(rest);
        let output = Command::new(binary)
            .args(&all)
            .env(RPC_VARIABLE, &self.url)
            .output()
            .expect("the program runs");
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.success(), said)
    }

    fn done(&self, binary: &str, key: &Path, words: &[&str]) -> String {
        let (ok, said) = self.run(binary, key, words);
        assert!(ok, "{binary} {words:?}: {said}");
        said
    }
}

fn http(method: &str, url: &str, body: Option<&Value>) -> (u16, Value) {
    let request = ureq::request(method, url).timeout(Duration::from_secs(20));
    let answered = match body {
        Some(body) => request.send_json(body.clone()),
        None => request.call(),
    };
    let (status, text) = match answered {
        Ok(response) => (
            response.status(),
            response.into_string().unwrap_or_default(),
        ),
        Err(ureq::Error::Status(status, response)) => {
            (status, response.into_string().unwrap_or_default())
        }
        Err(error) => panic!("{method} {url}: {error}"),
    };
    (
        status,
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}")),
    )
}

#[test]
#[ignore = "needs a local validator: run ./run-localnet.sh"]
fn the_weeks_contract_from_its_listing_to_its_payment_on_a_local_validator() {
    let folder = std::env::temp_dir().join(format!("kpi-localnet-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let keys: Vec<Keypair> = (0..7).map(|_| Keypair::new()).collect();
    let Ok([authority, platform, attestor, house, quoter, relayer, taker]) =
        <[Keypair; 7]>::try_from(keys)
    else {
        panic!("seven keys");
    };
    let kpi = Kpi {
        id: Keypair::new().pubkey(),
    };
    let (_validator, mut rpc, url) =
        validator(&folder, &[(kpi.id, "whether_kpi.so")], &authority.pubkey());
    for key in [&authority, &platform, &attestor, &house, &relayer, &taker] {
        airdrop(&mut rpc, &key.pubkey(), 20 * SOL);
    }
    let files: Vec<PathBuf> = [
        ("authority", &authority),
        ("platform", &platform),
        ("attestor", &attestor),
        ("house", &house),
        ("quoter", &quoter),
        ("relayer", &relayer),
    ]
    .iter()
    .map(|(name, key)| key_file(&folder, name, key))
    .collect();
    let [authority_key, platform_key, attestor_key, house_key, quoter_key, relayer_key] =
        files.as_slice()
    else {
        panic!("six files");
    };
    let (setup, attest, rfq) = (
        env!("CARGO_BIN_EXE_kpi-setup"),
        env!("CARGO_BIN_EXE_kpi-attest"),
        env!("CARGO_BIN_EXE_kpi-rfq"),
    );
    let site = Site {
        folder: folder.clone(),
        url,
        kpi,
    };

    // a mint of test tokens, and some for the taker and the house
    let mint = Keypair::new();
    let who = platform.pubkey();
    rpc.send(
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
        rpc.send(&made, &platform, &[&account])
            .unwrap()
            .ok()
            .unwrap();
        tokens.push(account.pubkey());
    }
    let (taker_tokens, house_tokens) = (tokens[0], tokens[1]);

    // the upgrade authority initializes, and no one else can
    let attestors = attestor.pubkey().to_string();
    let (window, mint_text) = (WINDOW.to_string(), mint.pubkey().to_string());
    let platform_text = platform.pubkey().to_string();
    let init = [
        "initialize",
        "--platform",
        &platform_text,
        "--attestors",
        &attestors,
        "--needed",
        "1",
        "--window",
        &window,
        "--fee-bps",
        "15",
        "--mint",
        &mint_text,
    ];
    let (ok, said) = site.run(setup, platform_key, &init);
    assert!(!ok && said.contains("refused"), "{said}");
    site.done(setup, authority_key, &init);

    // the platform lists the three indices from the eve of the contract's window
    let path = site.folder.join("onchain.json");
    std::fs::write(&path, file_now(None, 600)).unwrap();
    let file = path.to_str().unwrap();
    let said = site.done(
        setup,
        platform_key,
        &["list-indices", "--file", file, "--from-epoch", "1096"],
    );
    assert_eq!(said.matches("listed as index").count(), 3, "{said}");

    // the attestor posts 1097 and 1098 for each, each made final after its window
    let caught_up = |rpc: &mut Rpc, epoch: u64| {
        let held = Held::read(rpc, &kpi).unwrap();
        held.indices.len() == 3
            && held
                .indices
                .iter()
                .all(|index| index.state.epoch == epoch && index.state.agreed.is_none())
    };
    let asked = Instant::now();
    while !caught_up(&mut rpc, 1098) {
        assert!(
            asked.elapsed() < Duration::from_secs(120),
            "the attestor is slow"
        );
        let (ok, said) = site.run(attest, attestor_key, &["--file", file, "--once"]);
        assert!(ok && !said.contains("failed 1"), "{said}");
        std::thread::sleep(Duration::from_millis(1_100));
    }
    let held = Held::read(&mut rpc, &kpi).unwrap();
    // the chain's average is the Python one, on the real observations
    assert_eq!(held.index(1).unwrap().state.average, Some(427_336_257));
    assert_eq!(held.index(3).unwrap().state.average, Some(5_044_975));
    let shown = site.done(setup, platform_key, &["show"]);
    assert!(
        shown.contains("index 1: 427336257 at epoch 1098"),
        "{shown}"
    );

    // the week's contract, at a slot of a tenth of a second
    let said = site.done(
        setup,
        platform_key,
        &["list-contracts", "--file", file, "--slot-ms", "100"],
    );
    assert!(
        said.contains("listed at") && said.contains("level 3011907401"),
        "{said}"
    );
    let contract = kpi.contract(1, 1103, 1);

    // the house is admitted, funds its pool and names its quoting key
    let (house_text, quoter_text) = (house.pubkey().to_string(), quoter.pubkey().to_string());
    site.done(setup, platform_key, &["admit", "--maker", &house_text]);
    let from = house_tokens.to_string();
    site.done(
        setup,
        house_key,
        &[
            "fund-pool",
            "--maker",
            &house_text,
            "--from",
            &from,
            "--amount",
            "10000",
        ],
    );
    site.done(setup, house_key, &["set-quoter", "--quoter", &quoter_text]);

    // the quote service, and a taker who asks it for a hundred units of YES
    let port = free_port();
    let listen = format!("127.0.0.1:{port}");
    let program = kpi.id.to_string();
    let _serving = Running(
        Command::new(rfq)
            .args(["--network", LOCALNET, "--program", &program, "--keypair"])
            .arg(relayer_key)
            .args(["--maker", &house_text, "--quoter"])
            .arg(quoter_key)
            .args(["--file", file, "--listen", &listen, "--prefix", "/zkpi"])
            .env(RPC_VARIABLE, &site.url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("kpi-rfq starts"),
    );
    let api = format!("http://{listen}/zkpi/api");
    let asked = Instant::now();
    let seen = loop {
        match ureq::get(&format!("{api}/contracts"))
            .timeout(Duration::from_secs(5))
            .call()
        {
            Ok(response) => break response.into_json::<Value>().unwrap(),
            Err(_) if asked.elapsed() < Duration::from_secs(30) => {
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(error) => panic!("kpi-rfq did not come up: {error}"),
        }
    };
    let row = &seen["contracts"][0];
    assert_eq!(row["contract"], contract.to_string());
    assert_eq!(
        (&row["state"], &row["asks"]["yes"]),
        (&json!("open"), &json!("0.104186"))
    );
    assert_eq!(
        (&seen["network"], &seen["test_tokens"]),
        (&json!("localnet"), &json!(true))
    );

    let wanted = json!({"taker": taker.pubkey().to_string(), "contract": contract.to_string(),
                        "side": "yes", "units": 100});
    let (status, quote) = http("POST", &format!("{api}/quote"), Some(&wanted));
    assert_eq!(status, 200, "{quote}");
    assert_eq!(
        (&quote["price"], &quote["pays"]),
        (&json!("0.104186"), &json!("10.418600"))
    );
    // the taker signs the message with a key the service never sees
    let message = base64::engine::general_purpose::STANDARD
        .decode(quote["message"].as_str().unwrap())
        .unwrap();
    let signature =
        base64::engine::general_purpose::STANDARD.encode(taker.sign_message(&message).as_ref());
    let before = rpc.account(&taker.pubkey()).unwrap().unwrap().lamports;
    let (status, entered) = http(
        "POST",
        &format!("{api}/enter"),
        Some(&json!({"id": quote["id"], "signature": signature})),
    );
    assert_eq!(status, 200, "{entered}");
    // Solana's own Ed25519 program checked the quote, and the service paid the fee and rent
    assert_eq!(
        balance(&mut rpc, &taker_tokens),
        1_000 * USDC - 10_418_600 - 150_000
    );
    assert_eq!(balance(&mut rpc, &kpi.escrow(&contract)), 100 * USDC);
    assert_eq!(
        rpc.account(&taker.pubkey()).unwrap().unwrap().lamports,
        before
    );
    let (_, mine) = http(
        "GET",
        &format!("{api}/stakes?taker={}", taker.pubkey()),
        None,
    );
    assert_eq!(mine["stakes"][0]["units"], 100);

    // The burn runs at 600 SOL an epoch for the five epochs left, so YES is paid. The
    // attestor posts each, counts it into the contract, and pays the taker their hundred.
    std::fs::write(&path, file_now(Some(600_000_000), 600)).unwrap();
    let asked = Instant::now();
    loop {
        let held = Held::read(&mut rpc, &kpi).unwrap();
        let state = held.contract(&contract).unwrap().state;
        if state.settled && held.stakes.is_empty() {
            assert_eq!((state.outcome, state.open_units), (1, 0));
            break;
        }
        assert!(
            asked.elapsed() < Duration::from_secs(180),
            "the contract did not settle"
        );
        let (ok, said) = site.run(attest, attestor_key, &["--file", file, "--once"]);
        assert!(ok && !said.contains("failed 1"), "{said}");
        std::thread::sleep(Duration::from_millis(1_100));
    }
    assert_eq!(
        balance(&mut rpc, &taker_tokens),
        1_000 * USDC - 10_418_600 - 150_000 + 100 * USDC
    );
    assert_eq!(balance(&mut rpc, &kpi.escrow(&contract)), 0);
    // and the service no longer quotes a contract that has settled
    let (status, refused) = http("POST", &format!("{api}/quote"), Some(&wanted));
    assert_eq!(
        (status, &refused["error"]),
        (409, &json!("closed")),
        "{refused}"
    );
    clear(&folder);
}

/// The zKPI price file of epoch 1098, which the three perps are listed and quoted from.
const PRICES: &[u8] = include_bytes!("../../../tests/fixtures/zkpi/fair_values.json");

/// The house's first update for the three perps: each at its index, with a half spread of a
/// quarter of its margin move and a slope of a hundredth of it a lot. They are the test's own
/// and not the house's settings.
fn house_update() -> std::collections::BTreeMap<maker_state::Key, maker_state::Entry> {
    whether_perps_services::numbers::Prices::parse(PRICES)
        .unwrap()
        .rows
        .iter()
        .map(|row| {
            (
                row.key.clone(),
                maker_state::Entry {
                    fair: maker_log::decimal::Price(row.fair),
                    // a margin move is in millionths, and these two are in billionths
                    half_spread: row.margin_move * 250,
                    slope: row.margin_move * 10,
                    release_slot: 0,
                    release_window_slots: 0,
                    stale_after_slots: 0,
                },
            )
        })
        .collect()
}

fn port_named(variable: &str) -> u16 {
    std::env::var(variable)
        .ok()
        .and_then(|port| port.parse().ok())
        .unwrap_or_else(free_port)
}

/// The whole zKPI instance as a host runs it, on this machine: the perps program with
/// collateral and `program/kpi` on one validator with one mint of test tokens, the three
/// perps listed with their collars from the price file of epoch 1098 and quoted by the
/// house, the three indices posted by the attestor, the week's contract listed, and the two
/// services a browser talks to: the perps relayer and the quote service. A visitor is given
/// test tokens by the first and enters the contract through the second.
///
/// Then the vault program beside the two: initialized and its two vaults made by
/// `vaults-setup`, with `vaults-keeper` and `vaults-api` up as a host runs them. The visitor
/// deposits into each vault through the API, and the crank settles, pays and trades each to
/// its rule's target.
///
/// With ZKPI_DEMO_SECS it then stays up that long, for `./run-zkpi-demo.sh`, whose front puts
/// the pages and the three services on one address. ZKPI_DEMO_RELAYER_PORT,
/// ZKPI_DEMO_RFQ_PORT and ZKPI_DEMO_VAULTS_PORT name the three ports. With ZKPI_DEMO_OPTIONS
/// the chains of options are listed and quoted too, as they would be once their cards are
/// approved.
#[test]
#[ignore = "needs a local validator: run ./run-localnet.sh"]
fn the_zkpi_instance_on_a_local_validator() {
    use maker_run::link::Outgoing;
    let mut stage = Stage::new("zkpi-instance");
    let folder = stage.folder.clone();
    let kpi = Kpi {
        id: Keypair::new().pubkey(),
    };
    let keys: Vec<Keypair> = (0..5).map(|_| Keypair::new()).collect();
    let Ok([attestor, quoter, quotes, relayer, visitor]) = <[Keypair; 5]>::try_from(keys) else {
        panic!("five keys");
    };
    let vaults = Vaults {
        id: Keypair::new().pubkey(),
    };
    let (_validator, mut rpc, url) = validator(
        &folder,
        &[
            (kpi.id, "whether_kpi.so"),
            (stage.program.id, "whether_perps_collateral.so"),
            (vaults.id, "whether_vaults.so"),
        ],
        &stage.authority.pubkey(),
    );
    // the perps program: its mint, its people's tokens, and the house's pool of 50,000
    stage.set(&mut rpc, 50_000 * USDC, 0).unwrap();
    for key in [&attestor, &quotes] {
        airdrop(&mut rpc, &key.pubkey(), 20 * SOL);
    }

    // the three perps, listed by the platform with their collars and quoted by the house
    let paths = stage.paths();
    leave(
        &paths,
        &Outgoing::Update {
            sequence: 1,
            entries: house_update(),
        },
    );
    let numbers = json!({
        "move_value": 10,
        "margins": {"default": [20, 5]},
        "penalty": 0.5, "min_close_share": 0.2, "min_left": 0.1,
        "mark_max_move": 20, "fee_of_notional": 0.0008,
        "skew_scale": 100, "skew_cap": 0,
        "bound_max_inventory": 1000, "bound_slot_cap": 500,
    });
    let report = publish_with(&stage, &mut rpc, PRICES, &numbers);
    assert_eq!(
        (report.listed, report.published, report.failed.len()),
        (3, 3, 0),
        "{:?}",
        report.failed
    );
    assert_eq!(stage.link().step(&mut rpc, T0, true).unwrap().0, 1);
    stock(&stage, &mut rpc, &relayer.pubkey(), 100_000 * USDC);

    // the index and contract program, on the same mint and under the same platform
    let files: Vec<PathBuf> = [
        ("authority", &stage.authority),
        ("platform", &stage.platform),
        ("attestor", &attestor),
        ("house", &stage.house),
        ("quoter", &quoter),
        ("quotes", &quotes),
        ("relayer", &relayer),
    ]
    .iter()
    .map(|(name, key)| key_file(&folder, name, key))
    .collect();
    let [authority_key, platform_key, attestor_key, house_key, quoter_key, quotes_key, relayer_key] =
        files.as_slice()
    else {
        panic!("seven files");
    };
    let (setup, attest, rfq) = (
        env!("CARGO_BIN_EXE_kpi-setup"),
        env!("CARGO_BIN_EXE_kpi-attest"),
        env!("CARGO_BIN_EXE_kpi-rfq"),
    );
    let site = Site {
        folder: folder.clone(),
        url,
        kpi,
    };
    let (platform_text, attestors) = (
        stage.platform.pubkey().to_string(),
        attestor.pubkey().to_string(),
    );
    let (window, mint_text) = (WINDOW.to_string(), stage.mint.to_string());
    site.done(
        setup,
        authority_key,
        &[
            "initialize",
            "--platform",
            &platform_text,
            "--attestors",
            &attestors,
            "--needed",
            "1",
            "--window",
            &window,
            "--fee-bps",
            "15",
            "--mint",
            &mint_text,
        ],
    );
    let stay: u64 = std::env::var("ZKPI_DEMO_SECS")
        .ok()
        .and_then(|secs| secs.parse().ok())
        .unwrap_or(0);
    let path = folder.join("onchain.json");
    let mut made = file_now(None, stay + 600);
    if std::env::var_os("ZKPI_DEMO_OPTIONS").is_some() {
        // the chains of options listed and quoted too, as an approval of their cards would
        made = with_options(&made);
    }
    std::fs::write(&path, made).unwrap();
    let file = path.to_str().unwrap();
    site.done(
        setup,
        platform_key,
        &["list-indices", "--file", file, "--from-epoch", "1096"],
    );
    // the attestor, as a host runs it: a pass every second
    let _attesting = Running(
        Command::new(attest)
            .args(["--network", LOCALNET, "--program", &kpi.id.to_string()])
            .arg("--keypair")
            .arg(attestor_key)
            .args(["--file", file, "--every-secs", "1"])
            .env(RPC_VARIABLE, &site.url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("kpi-attest starts"),
    );
    let until = |rpc: &mut Rpc, what: &str, done: &dyn Fn(&Held) -> bool| {
        let asked = Instant::now();
        while !done(&Held::read(rpc, &kpi).unwrap()) {
            assert!(asked.elapsed() < Duration::from_secs(120), "{what}");
            std::thread::sleep(Duration::from_millis(500));
        }
    };
    until(&mut rpc, "the attestor is slow", &|held| {
        held.indices.len() == 3
            && held
                .indices
                .iter()
                .all(|index| index.state.epoch == 1098 && index.state.agreed.is_none())
    });
    // the chain's index of each is the one the perps were listed at
    let held = Held::read(&mut rpc, &kpi).unwrap();
    let listed = registry(&paths);
    let terms =
        whether_perps_services::client::Snapshot::markets(&mut rpc, &stage.program).unwrap();
    for (id, market) in [
        (1, "SOL-REV-PERP"),
        (2, "JITO-MEV-PERP"),
        (3, "SOL-APY-PERP"),
    ] {
        let perp = listed.id(&maker_state::Key::new(market, "7E")).unwrap();
        assert_eq!(
            Some(held.index(id).unwrap().state.index),
            terms.terms_of(perp).unwrap().mark,
            "{market}"
        );
    }

    site.done(
        setup,
        platform_key,
        &["list-contracts", "--file", file, "--slot-ms", "100"],
    );
    let contract = kpi.contract(1, 1103, 1);
    until(&mut rpc, "the contract's epochs are not counted", &|held| {
        held.contract(&contract)
            .is_some_and(|contract| contract.state.counted == 2)
    });
    let house_text = stage.house.pubkey().to_string();
    site.done(setup, platform_key, &["admit", "--maker", &house_text]);
    let from = stage.tokens[&stage.house.pubkey().to_bytes()].to_string();
    site.done(
        setup,
        house_key,
        &[
            "fund-pool",
            "--maker",
            &house_text,
            "--from",
            &from,
            "--amount",
            "10000",
        ],
    );
    let quoter_text = quoter.pubkey().to_string();
    site.done(setup, house_key, &["set-quoter", "--quoter", &quoter_text]);

    // the two services a browser talks to
    let (relayer_port, rfq_port) = (
        port_named("ZKPI_DEMO_RELAYER_PORT"),
        port_named("ZKPI_DEMO_RFQ_PORT"),
    );
    let _relaying = Running(
        Command::new(env!("CARGO_BIN_EXE_perps-relayer"))
            .args(["--network", LOCALNET])
            .args(["--program", &stage.program.id.to_string()])
            .arg("--keypair")
            .arg(relayer_key)
            .args(["--maker", &house_text])
            .arg("--registry")
            .arg(&paths.registry)
            .arg("--prices")
            .arg(&paths.prices)
            .args(["--listen", &format!("127.0.0.1:{relayer_port}")])
            .args(["--fresh-secs", "1"])
            .env(RPC_VARIABLE, &site.url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("perps-relayer starts"),
    );
    let _quoting = Running(
        Command::new(rfq)
            .args(["--network", LOCALNET, "--program", &kpi.id.to_string()])
            .arg("--keypair")
            .arg(quotes_key)
            .args(["--maker", &house_text, "--quoter"])
            .arg(quoter_key)
            .args(["--file", file, "--listen", &format!("127.0.0.1:{rfq_port}")])
            .args(["--hold-secs", "2", "--slot-ms", "100"])
            .env(RPC_VARIABLE, &site.url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("kpi-rfq starts"),
    );
    let perps = format!("http://127.0.0.1:{relayer_port}/perps/api");
    let api = format!("http://127.0.0.1:{rfq_port}/api");
    let answering = |address: &str| {
        let asked = Instant::now();
        loop {
            match ureq::get(address).timeout(Duration::from_secs(5)).call() {
                Ok(response) => break response.into_json::<Value>().unwrap(),
                Err(_) if asked.elapsed() < Duration::from_secs(60) => {
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(error) => panic!("{address} did not answer: {error}"),
            }
        }
    };
    // the perps relayer has the three perps, each marked at its index and quoted both ways
    let markets = answering(&format!("{perps}/markets"));
    let rows = markets["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for row in rows {
        assert_eq!(row["tenor"], "7E");
        let (sell, mark, buy) = (
            row["sell"].as_i64().unwrap(),
            row["mark"].as_i64().unwrap(),
            row["buy"].as_i64().unwrap(),
        );
        assert!(sell < mark && mark < buy, "{row}");
    }
    let burn = rows
        .iter()
        .find(|row| row["market"] == "SOL-REV-PERP")
        .unwrap();
    assert_eq!(
        (&burn["mark"], &burn["unit"]),
        (&json!(427_336_257), &json!("SOL an epoch"))
    );
    // and the quote service the week's contract, with two of its epochs counted
    let seen = answering(&format!("{api}/contracts"));
    let row = &seen["contracts"][0];
    assert_eq!(row["contract"], contract.to_string());
    assert_eq!(
        (&row["state"], &row["counted"], &row["asks"]["yes"]),
        (&json!("open"), &json!(2), &json!("0.104186"))
    );

    // A visitor with a key and nothing else: the relayer's faucet gives them test tokens of
    // the one mint, and with those they enter the contract through the quote service.
    let who = visitor.pubkey().to_string();
    let (status, gift) = http(
        "POST",
        &format!("{perps}/faucet"),
        Some(&json!({"trader": who})),
    );
    assert_eq!(status, 200, "{gift}");
    let asked = Instant::now();
    while rpc
        .token_accounts(&visitor.pubkey(), &stage.mint)
        .unwrap()
        .is_empty()
    {
        assert!(asked.elapsed() < Duration::from_secs(30), "no test tokens");
        std::thread::sleep(Duration::from_millis(200));
    }
    let wanted =
        json!({"taker": who, "contract": contract.to_string(), "side": "yes", "units": 10});
    let (status, quote) = http("POST", &format!("{api}/quote"), Some(&wanted));
    assert_eq!(status, 200, "{quote}");
    let message = base64::engine::general_purpose::STANDARD
        .decode(quote["message"].as_str().unwrap())
        .unwrap();
    let signature =
        base64::engine::general_purpose::STANDARD.encode(visitor.sign_message(&message).as_ref());
    let (status, entered) = http(
        "POST",
        &format!("{api}/enter"),
        Some(&json!({"id": quote["id"], "signature": signature})),
    );
    assert_eq!(status, 200, "{entered}");
    let (_, mine) = http("GET", &format!("{api}/stakes?taker={who}"), None);
    assert_eq!(
        (&mine["stakes"][0]["units"], &mine["stakes"][0]["state"]),
        (&json!(10), &json!("open"))
    );
    // the visitor's key paid nothing: it holds no lamports at all
    assert!(rpc.account(&visitor.pubkey()).unwrap().is_none());

    // ── the vaults: the program set up as `vaults-setup` sets it up, on the same perps program
    let vaults_setup = env!("CARGO_BIN_EXE_vaults-setup");
    let perps_text = stage.program.id.to_string();
    let registry_text = paths.registry.to_str().unwrap().to_string();
    let (made, said) = site.run_on(
        &vaults.id,
        vaults_setup,
        Some(authority_key),
        &[
            "initialize",
            "--platform",
            &platform_text,
            "--perps",
            &perps_text,
        ],
    );
    assert!(made, "{said}");
    let create = |number: &str, rule: &str, markets: &str, cap: &str| {
        site.run_on(
            &vaults.id,
            vaults_setup,
            Some(platform_key),
            &[
                "create",
                "--number",
                number,
                "--rule",
                rule,
                "--markets",
                markets,
                "--registry",
                &registry_text,
                "--cap",
                cap,
                "--min-deposit",
                "10",
                "--maker",
                &house_text,
            ],
        )
    };
    // a cap whose short would be past the 20 lots the house takes in a market is not made
    let (made, said) = create("1", "yield-lock", "SOL-APY-PERP:7E", "21000");
    assert!(!made && said.contains("the cap is too large"), "{said}");
    // the two of the runbook: 10,000 buys just under ten lots of the staking return at 1x
    let (made, said) = create("1", "yield-lock", "SOL-APY-PERP:7E", "10000");
    assert!(made, "{said}");
    assert!(
        said.contains("the index is 5.044975") && said.contains("buys 9.999 lots at 1x"),
        "{said}"
    );
    let (made, said) = create(
        "2",
        "basket",
        "SOL-REV-PERP:7E,JITO-MEV-PERP:7E,SOL-APY-PERP:7E",
        "3000",
    );
    assert!(made, "{said}");
    for bought in ["buys 2.579 lots", "buys 3.848 lots", "buys 0.999 lots"] {
        assert!(said.contains(bought), "{said}");
    }
    let (read, said) = site.run_on(&vaults.id, vaults_setup, None, &["show"]);
    assert!(read, "{said}");
    assert!(
        said.contains("yield-lock, a cap of 10000.00")
            && said.contains("basket, a cap of 3000.00")
            && said.ends_with("2 vault(s), 0 holding(s)\n"),
        "{said}"
    );

    // the crank and the depositors' service, as a host runs them: the keeper's key pays for
    // the first and the quote service's own for the second
    let keeper_key = key_file(&folder, "keeper", &stage.keeper);
    let vaults_port = port_named("ZKPI_DEMO_VAULTS_PORT");
    let vaults_text = vaults.id.to_string();
    let _cranking = Running(
        Command::new(env!("CARGO_BIN_EXE_vaults-keeper"))
            .args(["--network", LOCALNET, "--program", &vaults_text])
            .arg("--keypair")
            .arg(&keeper_key)
            // the demo's vaults trade at once, where a host's wait up to two hours
            .args([
                "--every-secs",
                "1",
                "--quiet-secs",
                "1",
                "--window-secs",
                "0",
            ])
            .env(RPC_VARIABLE, &site.url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("vaults-keeper starts"),
    );
    let _serving = Running(
        Command::new(env!("CARGO_BIN_EXE_vaults-api"))
            .args(["--network", LOCALNET, "--program", &vaults_text])
            .arg("--keypair")
            .arg(quotes_key)
            .arg("--registry")
            .arg(&paths.registry)
            .args(["--listen", &format!("127.0.0.1:{vaults_port}")])
            .args(["--hold-secs", "1"])
            .env(RPC_VARIABLE, &site.url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("vaults-api starts"),
    );
    let strategies = format!("http://127.0.0.1:{vaults_port}/vaults/api");
    let seen = answering(&format!("{strategies}/vaults"));
    assert_eq!(seen["relayer"], quotes.pubkey().to_string());
    assert_eq!(
        (&seen["vaults"][0]["rule"], &seen["vaults"][1]["rule"]),
        (&json!("yield-lock"), &json!("basket"))
    );
    assert_eq!(
        seen["vaults"][1]["markets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|market| market["market"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["SOL-REV-PERP", "JITO-MEV-PERP", "SOL-APY-PERP"]
    );
    // the visitor comes in to both, with the test tokens the faucet gave and no SOL
    for (number, amount) in [(1, 500 * USDC), (2, 300 * USDC)] {
        let wanted = json!({"owner": who, "vault": number, "kind": "deposit", "amount": amount});
        let (status, prepared) = http("POST", &format!("{strategies}/prepare"), Some(&wanted));
        assert_eq!(status, 200, "{prepared}");
        let message = base64::engine::general_purpose::STANDARD
            .decode(prepared["message"].as_str().unwrap())
            .unwrap();
        let signature = base64::engine::general_purpose::STANDARD
            .encode(visitor.sign_message(&message).as_ref());
        let (status, sent) = http(
            "POST",
            &format!("{strategies}/submit"),
            Some(&json!({"id": prepared["id"], "signature": signature})),
        );
        assert_eq!(status, 200, "{sent}");
    }
    assert!(rpc.account(&visitor.pubkey()).unwrap().is_none());
    // The crank settles each vault, which may settle once in the epoch it was made in, pays
    // the visitor their shares, and trades: the yield lock short the staking return, and the
    // basket long each of its three as far as the house's curve fills within a hundredth.
    let asked = Instant::now();
    let seen = loop {
        let (_, seen) = http("GET", &format!("{strategies}/vaults"), None);
        let lots = |vault: usize, place: usize| {
            seen["vaults"][vault]["markets"][place]["lots"]
                .as_i64()
                .unwrap_or(0)
        };
        let shares = |vault: usize| seen["vaults"][vault]["shares"].as_i64().unwrap_or(0);
        if shares(0) > 0 && shares(1) > 0 && lots(0, 0) < 0 && lots(1, 2) > 0 {
            break seen;
        }
        assert!(
            asked.elapsed() < Duration::from_secs(120),
            "the crank is slow: {seen}"
        );
        std::thread::sleep(Duration::from_millis(500));
    };
    let (lock, basket) = (&seen["vaults"][0], &seen["vaults"][1]);
    assert_eq!(
        (&lock["shares"], &basket["shares"]),
        (&json!(500 * USDC), &json!(300 * USDC)),
        "a share a raw unit at a vault's first settlement"
    );
    // 500 buys half a lot of the staking return, less the thousandth the rounding leaves
    assert_eq!(lock["markets"][0]["lots"], json!(-499), "{lock}");
    let (_, mine) = http("GET", &format!("{strategies}/holdings?owner={who}"), None);
    assert_eq!(mine["holdings"].as_array().unwrap().len(), 2, "{mine}");
    assert_eq!(mine["holdings"][0]["shares"], json!(500 * USDC));
    // the short costs the house's half spread and the fee, and no more: the vault is worth
    // a little under what came in
    let worth = mine["holdings"][0]["worth"].as_i64().unwrap();
    assert!(worth < 500 * USDC && worth > 495 * USDC, "{worth}");

    if stay > 0 {
        println!(
            "the zKPI services are up for {stay} seconds: the perps relayer on 127.0.0.1:{relayer_port}, the quote service on 127.0.0.1:{rfq_port} and the vaults' service on 127.0.0.1:{vaults_port}"
        );
        std::thread::sleep(Duration::from_secs(stay));
    }
    clear(&folder);
}
