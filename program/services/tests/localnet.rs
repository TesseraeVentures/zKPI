//! The same scenario on a local validator, over Solana's RPC, and then each of the four
//! programs run once against it. This is what the services meet on devnet, short of the
//! network.
//!
//! It needs surfpool, a local validator, which the perps ring's tests already fetch and
//! check (`rings/run-tests.sh`). `./run-localnet.sh` finds it, builds the program and runs
//! this. It is ignored in a plain `cargo test`, which has no validator to hand.
//!
//! The validator runs offline on this machine: it is started with no cluster to read from,
//! and the services refuse any RPC whose genesis hash is a public cluster's. Every key is
//! made here, kept in a folder of the test's own, and holds nothing outside it.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::*;
use serde_json::json;
use solana_address::Address;
use solana_keypair::Keypair;
use solana_signer::Signer;
use whether_perps_services::chain::{Account, Chain, Landed};
use whether_perps_services::numbers::USDC;
use whether_perps_services::rpc::{Rpc, LOCALNET, RPC_VARIABLE};
use whether_perps_services::Res;
use whether_program_core::{Side, LOT_ONE};

/// Surfpool, where the perps ring's tests keep the copy they fetched and checked.
fn surfpool() -> PathBuf {
    if let Some(named) = std::env::var_os("SURFPOOL") {
        return PathBuf::from(named);
    }
    let home = std::env::var("HOME").expect("a home folder");
    PathBuf::from(home).join(
        ".local/share/whether-zolana/cli-v0.10.0/zolana-config/cache/cli-v0.10.0/surfpool/surfpool",
    )
}

/// A local validator, stopped when the test is done with it.
struct Surf {
    rpc: Rpc,
    url: String,
    child: Child,
}

impl Surf {
    fn start(stage: &Stage) -> Self {
        let binary = surfpool();
        assert!(
            binary.is_file(),
            "{} is not there: set SURFPOOL to a surfpool binary, or run rings/run-tests.sh once to fetch it",
            binary.display()
        );
        let program = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../target/deploy/whether_perps_collateral.so");
        assert!(program.is_file(), "build the program first: ./build-sbf.sh");
        // Two ports no one has, for its RPC and its websocket: asked of the system together,
        // so that they differ, then given back for surfpool to take. Another validator
        // started at the same moment is given others.
        let free = || std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
        let (first, second) = (free(), free());
        let (port, ws_port) = (
            first.local_addr().expect("its address").port(),
            second.local_addr().expect("its address").port(),
        );
        drop((first, second));
        let child = Command::new(&binary)
            .current_dir(&stage.folder)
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
            .arg(stage.folder.join("no-such-keypair.json"))
            .arg("--upgradeable-program")
            .arg(stage.program.id.to_string())
            .arg(&program)
            .arg(stage.authority.pubkey().to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("surfpool starts");
        let url = format!("http://127.0.0.1:{port}");
        let asked = Instant::now();
        // it answers before it will take a transaction: wait until it says it is healthy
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
        Surf { rpc, url, child }
    }
}

impl Drop for Surf {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Chain for Surf {
    fn slot(&mut self) -> Res<u64> {
        self.rpc.slot()
    }
    fn account(&mut self, address: &Address) -> Res<Option<Account>> {
        self.rpc.account(address)
    }
    fn accounts(&mut self, addresses: &[Address]) -> Res<Vec<Option<Account>>> {
        self.rpc.accounts(addresses)
    }
    fn confirmed(&mut self, signatures: &[String]) -> Res<Vec<bool>> {
        self.rpc.confirmed(signatures)
    }
    fn program_accounts(
        &mut self,
        program: &Address,
        head: &[u8],
        len: usize,
    ) -> Res<Vec<(Address, Vec<u8>)>> {
        self.rpc.program_accounts(program, head, len)
    }
    fn owned(&mut self, program: &Address) -> Res<Vec<(Address, Vec<u8>)>> {
        self.rpc.owned(program)
    }
    fn newest(&mut self, address: &Address) -> Res<Option<String>> {
        self.rpc.newest(address)
    }
    fn token_accounts(&mut self, owner: &Address, mint: &Address) -> Res<Vec<Address>> {
        self.rpc.token_accounts(owner, mint)
    }
    fn blockhash(&mut self) -> Res<solana_hash::Hash> {
        self.rpc.blockhash()
    }
    fn send(
        &mut self,
        instructions: &[solana_instruction::Instruction],
        payer: &Keypair,
        signers: &[&Keypair],
    ) -> Res<Landed> {
        self.rpc.send(instructions, payer, signers)
    }
    fn send_each(
        &mut self,
        batches: &[Vec<solana_instruction::Instruction>],
        payer: &Keypair,
        signers: &[&Keypair],
    ) -> Vec<Res<Landed>> {
        self.rpc.send_each(batches, payer, signers)
    }
    fn post(&mut self, transaction: &solana_transaction::Transaction) -> Res<String> {
        self.rpc.post(transaction)
    }
    fn submit(&mut self, transaction: &solana_transaction::Transaction) -> Res<Landed> {
        self.rpc.submit(transaction)
    }
    fn mentions(&mut self, address: &Address, from: u64) -> Res<Vec<(String, u64)>> {
        self.rpc.mentions(address, from)
    }
    fn transaction(&mut self, signature: &str) -> Res<Option<Landed>> {
        self.rpc.transaction(signature)
    }
}

impl Bench for Surf {
    fn airdrop(&mut self, to: &Address, lamports: u64) -> Res<()> {
        self.rpc
            .call("requestAirdrop", json!([to.to_string(), lamports]))?;
        let asked = Instant::now();
        while self
            .rpc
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
fn key_file(stage: &Stage, name: &str, key: &Keypair) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = stage.folder.join(format!("{name}.json"));
    std::fs::write(&path, serde_json::to_vec(&key.to_bytes().to_vec()).unwrap()).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    path
}

/// One of the four programs, run against the validator, and what it printed.
fn run(surf: &Surf, stage: &Stage, binary: &str, key: &Path, more: &[&str]) -> (bool, String) {
    let mut words: Vec<&str> = Vec::new();
    // perps-setup takes its step first, and the options after it
    let (step, more) = match more.split_first() {
        Some((first, rest)) if !first.starts_with("--") => (Some(*first), rest),
        _ => (None, more),
    };
    words.extend(step);
    let program = stage.program.id.to_string();
    words.extend([
        "--network",
        LOCALNET,
        "--program",
        &program,
        "--keypair",
        key.to_str().unwrap(),
    ]);
    words.extend(more);
    let output = Command::new(binary)
        .args(&words)
        .env(RPC_VARIABLE, &surf.url)
        .output()
        .expect("the program runs");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), said)
}

#[test]
#[ignore = "needs a local validator: run ./run-localnet.sh"]
fn the_scenario_on_a_local_validator_and_each_program_run_once() {
    let mut stage = Stage::new("localnet");
    let mut surf = Surf::start(&stage);
    stage.set(&mut surf, 50_000 * USDC, 0).unwrap();
    scenario(&stage, &mut surf);

    // ── the four programs, each with its own key in a file, against what the scenario left
    let paths = stage.paths();
    let numbers = stage.folder.join("numbers.json");
    let text = |path: &PathBuf| path.to_str().unwrap().to_string();
    let platform = key_file(&stage, "platform", &stage.platform);
    let house = key_file(&stage, "house", &stage.house);
    let keeper = key_file(&stage, "keeper", &stage.keeper);

    let (ok, said) = run(
        &surf,
        &stage,
        env!("CARGO_BIN_EXE_perps-setup"),
        &keeper,
        &["show"],
    );
    assert!(ok, "{said}");
    assert!(
        said.contains(&format!("platform {}", stage.platform.pubkey())),
        "{said}"
    );
    assert!(
        said.contains("30 markets and tenors, 1 makers, 30 maker markets, 0 positions"),
        "{said}"
    );

    // the publisher, on the file already published: nothing to send
    let (ok, said) = run(
        &surf,
        &stage,
        env!("CARGO_BIN_EXE_perps-publisher"),
        &platform,
        &[
            "--prices",
            &text(&paths.prices),
            "--numbers",
            &text(&numbers),
            "--registry",
            &text(&paths.registry),
            "--once",
        ],
    );
    assert!(ok, "{said}");
    assert!(said.contains("published 0, already there 30"), "{said}");
    // and on the next day's: all thirty, with their funding
    std::fs::write(&paths.prices, prices("2026-11-23", 17.0)).unwrap();
    let (ok, said) = run(
        &surf,
        &stage,
        env!("CARGO_BIN_EXE_perps-publisher"),
        &platform,
        &[
            "--prices",
            &text(&paths.prices),
            "--numbers",
            &text(&numbers),
            "--registry",
            &text(&paths.registry),
            "--once",
        ],
    );
    assert!(ok, "{said}");
    assert!(
        said.contains("issue 2026-11-23: listed 0, published 30"),
        "{said}"
    );
    let week = registry(&paths)
        .id(&maker_state::Key::new("dallas_tavg", "1W"))
        .unwrap();
    let rolled = terms(&mut surf, &stage.program, week);
    assert_eq!(
        (rolled.funding_index, rolled.funding_day),
        (-500_000, 20_780)
    );
    // the publisher's own key is the platform's: the house's publishes nothing
    let (ok, said) = run(
        &surf,
        &stage,
        env!("CARGO_BIN_EXE_perps-publisher"),
        &house,
        &[
            "--prices",
            &text(&paths.prices),
            "--numbers",
            &text(&numbers),
            "--registry",
            &text(&paths.registry),
            "--once",
        ],
    );
    assert!(
        !ok && said.contains("not the program's platform key"),
        "{said}"
    );

    // the link, with an update waiting
    let third = std::fs::read(&paths.prices).unwrap();
    leave(
        &paths,
        &maker_run::link::Outgoing::Update {
            sequence: 3,
            entries: update(&third),
        },
    );
    let (ok, said) = run(
        &surf,
        &stage,
        env!("CARGO_BIN_EXE_perps-link"),
        &house,
        &[
            "--outbox",
            &text(&paths.outbox),
            "--log",
            &text(&paths.log),
            "--journal",
            &text(&paths.journal),
            "--registry",
            &text(&paths.registry),
            "--prices",
            &text(&paths.prices),
            "--once",
        ],
    );
    assert!(ok, "{said}");
    assert!(said.contains("answered 1"), "{said}");
    let events = link_log(&paths);
    assert_eq!(
        of_kind(&events, "chain.update_landed").last().unwrap().body["sequence"],
        3
    );

    // the keeper: the platform's reference moved a day ago and the house has just followed,
    // so the Dallas marks are behind
    let tokens = stage.tokens_of(&stage.keeper).to_string();
    let (ok, said) = run(
        &surf,
        &stage,
        env!("CARGO_BIN_EXE_perps-keeper"),
        &keeper,
        &["--tokens", &tokens, "--once"],
    );
    assert!(ok, "{said}");
    assert!(said.contains("marks moved 10, liquidations 0"), "{said}");
    assert_eq!(
        terms(&mut surf, &stage.program, week).mark,
        Some(17_000_000)
    );

    // a key file others can read is refused before anything is sent, and so is a cluster the
    // program was not set up for
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&keeper, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (ok, said) = run(
        &surf,
        &stage,
        env!("CARGO_BIN_EXE_perps-keeper"),
        &keeper,
        &["--tokens", &tokens, "--once"],
    );
    assert!(!ok && said.contains("chmod 600"), "{said}");
    std::fs::set_permissions(&keeper, std::fs::Permissions::from_mode(0o600)).unwrap();
    let devnet = Command::new(env!("CARGO_BIN_EXE_perps-keeper"))
        .args([
            "--network",
            "devnet",
            "--program",
            &stage.program.id.to_string(),
        ])
        .args([
            "--keypair",
            keeper.to_str().unwrap(),
            "--tokens",
            &tokens,
            "--once",
        ])
        .env(RPC_VARIABLE, &surf.url)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&devnet.stderr).into_owned();
    assert!(
        !devnet.status.success() && said.contains("Nothing was sent"),
        "{said}"
    );
    // the RPC's address is never in what a program prints
    assert!(!said.contains("127.0.0.1"), "{said}");

    // ── the insurance fund. The platform sets it by hand with the set-up tool, and `show`
    // says what it holds. No other key can.
    let set_fund = [
        "set-fund",
        "--fund-target",
        "250",
        "--fund-share",
        "0.1",
        "--fund-share-above",
        "0.02",
    ];
    let setup = env!("CARGO_BIN_EXE_perps-setup");
    let (ok, said) = run(&surf, &stage, setup, &house, &set_fund);
    assert!(!ok, "the house set the platform's fund: {said}");
    let (ok, said) = run(&surf, &stage, setup, &platform, &set_fund);
    assert!(ok && said.contains("set-fund landed"), "{said}");
    let (ok, said) = run(&surf, &stage, setup, &keeper, &["show"]);
    assert!(ok, "{said}");
    assert!(
        said.contains(
            "the insurance fund: target 250.000000, its share of the fee 0.1 below the target \
             and 0.02 from it up"
        ),
        "{said}"
    );
    // a share above all of it is refused before anything is sent
    let (ok, said) = run(
        &surf,
        &stage,
        setup,
        &platform,
        &["set-fund", "--fund-target", "250", "--fund-share", "1.5"],
    );
    assert!(!ok && said.contains("from 0 to 1"), "{said}");
    // the publisher, on numbers that name the fund: nothing to publish, and it sets the fund's
    // target from what is open on the chain, and its shares as the numbers have them
    let mut with_fund = numbers_json();
    with_fund["fund"] = serde_json::json!({"share": 0.1, "share_above": 0, "target": 1});
    let numbers_fund = stage.folder.join("numbers-fund.json");
    std::fs::write(&numbers_fund, with_fund.to_string()).unwrap();
    let open = whether_perps_services::client::Snapshot::markets(&mut surf, &stage.program)
        .unwrap()
        .open_maintenance()
        .unwrap();
    let (ok, said) = run(
        &surf,
        &stage,
        env!("CARGO_BIN_EXE_perps-publisher"),
        &platform,
        &[
            "--prices",
            &text(&paths.prices),
            "--numbers",
            &text(&numbers_fund),
            "--registry",
            &text(&paths.registry),
            "--once",
        ],
    );
    assert!(ok, "{said}");
    assert!(
        said.contains("published 0, already there 30") && said.contains("the fund's target set to"),
        "{said}"
    );
    let config = whether_perps_services::client::Snapshot::config_of(&mut surf, &stage.program)
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            config.fund_target,
            config.fund_share,
            config.fund_share_above
        ),
        (open, 100, 0)
    );
    // again: the chain's numbers are these, and nothing is sent
    let (ok, said) = run(
        &surf,
        &stage,
        env!("CARGO_BIN_EXE_perps-publisher"),
        &platform,
        &[
            "--prices",
            &text(&paths.prices),
            "--numbers",
            &text(&numbers_fund),
            "--registry",
            &text(&paths.registry),
            "--once",
        ],
    );
    assert!(ok && !said.contains("the fund's target set"), "{said}");

    drop(surf);
    clear(&stage.folder);
}

// ─── a visitor, through the relayer's own program ────────────────────────────

/// The relayer's program, stopped when the test is done with it.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// One request of the relayer over HTTP, and its answer whatever its status.
fn http(method: &str, url: &str, body: Option<&serde_json::Value>) -> (u16, String) {
    http_as(None, method, url, body)
}

/// The same with an API key, as a partner's system sends one.
fn http_as(
    key: Option<&str>,
    method: &str,
    url: &str,
    body: Option<&serde_json::Value>,
) -> (u16, String) {
    let mut request = ureq::request(method, url).timeout(Duration::from_secs(20));
    if let Some(key) = key {
        request = request.set("Authorization", &format!("Bearer {key}"));
    }
    let answered = match body {
        Some(body) => request.send_json(body.clone()),
        None => request.call(),
    };
    match answered {
        Ok(response) => (
            response.status(),
            response.into_string().unwrap_or_default(),
        ),
        Err(ureq::Error::Status(status, response)) => {
            (status, response.into_string().unwrap_or_default())
        }
        Err(error) => panic!("{method} {url}: {error}"),
    }
}

fn json_of(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_else(|_| panic!("not JSON: {text}"))
}

/// Ask until a transaction has landed, as the page does.
fn landed(api: &str, signature: &str) -> serde_json::Value {
    let asked = Instant::now();
    loop {
        let (status, text) = http("GET", &format!("{api}/landed?signature={signature}"), None);
        assert_eq!(status, 200, "{text}");
        let answer = json_of(&text);
        if answer["landed"] == true {
            return answer;
        }
        assert!(
            asked.elapsed() < Duration::from_secs(30),
            "{signature} did not land"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// `perps-relayer` on a local validator, serving the screen from this repository, and a
/// visitor who does over HTTP what the screen does: reads the markets, asks the faucet,
/// takes a quote, signs the transaction prepared for them and sees it land.
///
/// With `PERPS_DEMO_SECS` set it then stays up that long, at `PERPS_DEMO_PORT` if that is
/// set, for a person to open the screen (`./run-demo.sh`).
#[test]
#[ignore = "needs a local validator: run ./run-localnet.sh"]
fn a_visitor_trades_through_the_relayer_on_a_local_validator() {
    use base64::Engine;
    let mut stage = Stage::new("relayed");
    let mut surf = Surf::start(&stage);
    stage.set(&mut surf, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut surf);
    let relayer = Keypair::new();
    stock(&stage, &mut surf, &relayer.pubkey(), 100_000 * USDC);

    let port = std::env::var("PERPS_DEMO_PORT")
        .ok()
        .and_then(|port| port.parse::<u16>().ok())
        .unwrap_or_else(|| {
            std::net::TcpListener::bind("127.0.0.1:0")
                .and_then(|listener| listener.local_addr())
                .expect("a free port")
                .port()
        });
    let site = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../site");
    let paths = stage.paths();
    let _running = Running(
        Command::new(env!("CARGO_BIN_EXE_perps-relayer"))
            .args(["--network", LOCALNET])
            .args(["--program", &stage.program.id.to_string()])
            .arg("--keypair")
            .arg(key_file(&stage, "relayer", &relayer))
            .args(["--maker", &stage.house.pubkey().to_string()])
            .arg("--registry")
            .arg(&paths.registry)
            .arg("--prices")
            .arg(&paths.prices)
            .arg("--site")
            .arg(&site)
            .args(["--listen", &format!("127.0.0.1:{port}")])
            .args(["--fresh-secs", "1"])
            .env(RPC_VARIABLE, &surf.url)
            .stdout(Stdio::null())
            .spawn()
            .expect("the relayer starts"),
    );
    let base = format!("http://127.0.0.1:{port}/perps");
    let api = format!("{base}/api");
    let asked = Instant::now();
    // a minute: on a machine busy with other validators the relayer can take a while to start
    while ureq::get(&format!("{api}/health")).call().is_err() {
        assert!(
            asked.elapsed() < Duration::from_secs(60),
            "the relayer did not answer"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    // the screen's own files, as a browser asks for them
    let (status, page) = http("GET", &format!("{base}/"), None);
    assert!(status == 200 && page.contains("devnet test"), "{status}");
    for file in ["app.js", "wallet.js", "model.js", "perps.css"] {
        assert_eq!(
            http("GET", &format!("{base}/{file}"), None).0,
            200,
            "{file}"
        );
    }
    assert_eq!(
        http(
            "GET",
            &format!("http://127.0.0.1:{port}/assets/style.css"),
            None
        )
        .0,
        200
    );

    // a visitor: a key of their own, and nothing else
    let visitor = Keypair::new();
    let who = visitor.pubkey().to_string();
    let info = json_of(&http("GET", &format!("{api}/info"), None).1);
    assert_eq!(info["network"], LOCALNET);
    assert_eq!(info["relayer"], relayer.pubkey().to_string());
    let markets = json_of(&http("GET", &format!("{api}/markets"), None).1);
    assert_eq!(markets["rows"].as_array().unwrap().len(), 30);

    let (status, text) = http(
        "POST",
        &format!("{api}/faucet"),
        Some(&json!({"trader": who})),
    );
    assert_eq!(status, 200, "{text}");
    let gift = json_of(&text);
    assert_eq!(
        landed(&api, gift["signature"].as_str().unwrap())["ok"],
        true
    );

    let query = format!("trader={who}&market=dallas_tavg&tenor=1W&side=buy&lots=2000");
    let (status, text) = http("GET", &format!("{api}/quote?{query}"), None);
    assert_eq!(status, 200, "{text}");
    let quote = json_of(&text);
    let request = json!({"trader": who, "kind": "trade", "market": "dallas_tavg", "tenor": "1W",
                         "side": "buy", "lots": 2_000, "limit": quote["price"]});
    let (status, text) = http("POST", &format!("{api}/prepare"), Some(&request));
    assert_eq!(status, 200, "{text}");
    let prepared = json_of(&text);
    let message = base64::engine::general_purpose::STANDARD
        .decode(prepared["message"].as_str().unwrap())
        .unwrap();
    let signature =
        base64::engine::general_purpose::STANDARD.encode(visitor.sign_message(&message).as_ref());
    let (status, text) = http(
        "POST",
        &format!("{api}/submit"),
        Some(&json!({"id": prepared["id"], "signature": signature})),
    );
    assert_eq!(status, 200, "{text}");
    let done = landed(&api, json_of(&text)["signature"].as_str().unwrap());
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["fill"]["lots"], 2_000);
    assert_eq!(done["fill"]["price"], quote["price"]);

    // on the chain, as the quote said: and the visitor never held a lamport
    let week = registry(&paths)
        .id(&maker_state::Key::new("dallas_tavg", "1W"))
        .unwrap();
    let held = position(
        &mut surf,
        &stage.program,
        &visitor.pubkey(),
        &stage.house.pubkey(),
        week,
    )
    .expect("a position");
    assert_eq!(held.lots, 2_000);
    assert_eq!(serde_json::json!(held.entry), quote["price"]);
    assert_eq!(serde_json::json!(held.margin), quote["after"]["margin"]);
    assert!(surf.account(&visitor.pubkey()).unwrap().is_none());
    std::thread::sleep(Duration::from_millis(1_200));
    let account = json_of(&http("GET", &format!("{api}/account?trader={who}"), None).1);
    assert_eq!(account["positions"].as_array().unwrap().len(), 1);
    assert_eq!(
        account["positions"][0]["liquidation"],
        quote["after"]["liquidation"]
    );

    if let Some(seconds) = std::env::var("PERPS_DEMO_SECS")
        .ok()
        .and_then(|seconds| seconds.parse::<u64>().ok())
    {
        println!("the screen is at {base}/ for {seconds} seconds");
        std::thread::sleep(Duration::from_secs(seconds));
    }
    drop(surf);
    clear(&stage.folder);
}

// ─── the ledger ──────────────────────────────────────────────────────────────

/// A folder a relayer can serve as the site, with the ledger's public files where the page
/// asks for them (`/perps/ledger/data/`), as nginx gives them on the host. It is made of
/// links, so a change to a page's file shows without starting again.
fn site_with_the_ledger(stage: &Stage, public: &Path) -> PathBuf {
    use std::os::unix::fs::symlink;
    let site = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../site");
    let site = site.canonicalize().expect("the site's folder");
    let web = stage.folder.join("web");
    std::fs::create_dir_all(web.join("perps/ledger")).unwrap();
    for name in ["assets", "favicon.svg"] {
        symlink(site.join(name), web.join(name)).unwrap();
    }
    for (from, to) in [("perps", "perps"), ("perps/ledger", "perps/ledger")] {
        for entry in std::fs::read_dir(site.join(from)).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                symlink(entry.path(), web.join(to).join(entry.file_name())).unwrap();
            }
        }
    }
    symlink(public, web.join("perps/ledger/data")).unwrap();
    web
}

/// `perps-ledger` on a local validator: a direct trader and one a partner routed trade, the
/// window rolls with its funding, a keeper liquidates both in part and one closes. After each
/// step the ledger's files are held to what the chain holds, and what each pass asked of the
/// RPC is printed, as the documents quote it. Then the ledger's own program is run once from
/// nothing and must write the same books, and the page and its files are asked for over HTTP
/// as a browser asks.
///
/// With `PERPS_DEMO_SECS` set it then stays up that long, at `PERPS_DEMO_PORT` if that is
/// set, with the ledger running, for a person to open the page (`./run-ledger-demo.sh`).
#[test]
#[ignore = "needs a local validator: run ./run-localnet.sh"]
fn the_ledger_keeps_the_books_on_a_local_validator() {
    use common::books::Story;
    use whether_perps_services::ledger::{Files, Ledger};
    let seconds = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    };
    let whole = |value: &serde_json::Value| value.as_i64().unwrap_or_else(|| panic!("{value}"));
    let read = |path: PathBuf| json_of(&std::fs::read_to_string(&path).unwrap());

    let mut stage = Stage::new("ledger-local");
    let mut surf = Surf::start(&stage);
    stage.set(&mut surf, 50_000 * USDC, 0).unwrap();
    let story = Story::open(&stage, &mut surf);
    let partners = stage.folder.join("partners.json");
    std::fs::write(&partners, story.partners().to_string()).unwrap();
    let paths = stage.paths();
    let schedule =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../deploy/perps/fee-schedule.json");
    let files = |name: &str| Files {
        state: stage.folder.join(name).join("state"),
        out: stage.folder.join(name).join("out"),
        schedule: schedule.clone(),
        partners: Some(partners.clone()),
        registry: Some(paths.registry.clone()),
        prices: Some(paths.prices.clone()),
    };
    let p = stage.program;
    let mut ledger = Ledger::open(p, LOCALNET, files("live")).unwrap();
    let out = ledger.files.out.clone();
    // The ledger reads through a client of its own, as its program does: it sends nothing,
    // so the newest slot it has seen is the newest it has read of.
    let mut reader = Rpc::connect(&surf.url, LOCALNET).unwrap();
    // one pass, and what it asked of the RPC
    let mut pass = |ledger: &mut Ledger, what: &str| {
        let before = reader.usage();
        let did = ledger.pass(&mut reader, seconds()).unwrap();
        let asked = reader.usage().since(&before);
        println!("{what}: {}. The RPC was asked {}", did.line(), asked.line());
        (did, asked)
    };

    let (did, asked) = pass(&mut ledger, "before any trade");
    assert_eq!(
        (did.transactions, did.records),
        (1, 0),
        "the program's own setting up"
    );
    assert_eq!(asked.requests(), 4);
    let (did, asked) = pass(&mut ledger, "with nothing new");
    assert!(!did.read);
    assert_eq!(
        (asked.requests(), asked.credits()),
        (1, 1),
        "one small request"
    );

    story.trades(&stage, &mut surf);
    let (did, asked) = pass(&mut ledger, "after two trades");
    assert_eq!((did.transactions, did.records), (2, 2));
    assert_eq!((asked.requests(), asked.credits()), (9, 18));
    let summary = read(out.join("public/summary.json"));
    let all = &summary["periods"]["to_date"];
    assert_eq!(all["volume"]["notional"], 3_000 * USDC);
    assert_eq!(all["collected"]["taker_fees"], 600_000);
    // the validator gives each transaction's token balances, so the split is the chain's own
    assert_eq!(all["collected"]["split_not_known"], 0);
    assert_eq!(
        whole(&all["collected"]["to_treasury"]),
        balance(&mut surf, &p.treasury())
    );
    assert_eq!(all["computed"]["gross_fees"], 2_100_000);
    assert_eq!(all["computed"]["partner_share"], 175_000);
    assert_eq!(summary["history"]["positions_agree_with_chain"], true);

    assert_eq!(story.roll_and_liquidate(&stage, &mut surf), 2);
    let (did, _) = pass(&mut ledger, "after a roll and two liquidations");
    assert_eq!((did.records, did.funding), (3, 1));
    let left = story.close(&stage, &mut surf);
    let (did, _) = pass(&mut ledger, "after a close");
    assert_eq!(did.records, 1);
    let (_, asked) = pass(&mut ledger, "with nothing new again");
    assert_eq!(asked.requests(), 1);

    let summary = read(out.join("public/summary.json"));
    let all = &summary["periods"]["to_date"];
    assert_eq!(whole(&all["volume"]["lots"]), 3_000 + left);
    assert_eq!(all["measured"]["funding_accrued"], 15 * USDC);
    assert_eq!(all["computed"]["funding_cut"], 0);
    assert_eq!(all["computed"]["daily_fee"], 150_000);
    assert_eq!(all["collected"]["daily_fee"], 0);
    assert_eq!(all["volume"]["liquidations"], 2);
    let treasury = balance(&mut surf, &p.treasury());
    let fund = balance(&mut surf, &p.insurance());
    assert_eq!(whole(&all["collected"]["to_treasury"]), treasury);
    assert_eq!(
        whole(&all["collected"]["to_insurance_fund"])
            + whole(&all["collected"]["penalties_to_insurance_fund"])
            - whole(&all["measured"]["insurance_fund_paid_out"]),
        fund
    );
    assert_eq!(
        whole(&all["collected"]["penalties_to_keepers"]),
        balance(&mut surf, &stage.tokens_of(&stage.keeper))
    );
    assert_eq!(summary["history"]["positions_agree_with_chain"], true);
    assert!(all["rates"]["turnover_daily"].as_f64().unwrap() > 0.0);
    let statement = read(out.join("partners/example-broker.json"));
    assert_eq!(statement["volume"], 1_000 * USDC);
    assert_eq!(statement["revenue_share"], 175_000);
    // the chain's own clock stamped each record
    let first = summary["history"]["first"].as_str().unwrap();
    assert!(first.starts_with("20"), "{first}");

    // ── the ledger's own program, from nothing: the same books, and no key asked for
    let alone = files("alone");
    let run_ledger = |more: &[&str]| -> (bool, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_perps-ledger"))
            .args(["--network", LOCALNET])
            .args(["--program", &p.id.to_string()])
            .arg("--out")
            .arg(&alone.out)
            .arg("--state")
            .arg(&alone.state)
            .arg("--schedule")
            .arg(&schedule)
            .arg("--partners")
            .arg(&partners)
            .arg("--registry")
            .arg(&paths.registry)
            .arg("--prices")
            .arg(&paths.prices)
            .args(more)
            .env(RPC_VARIABLE, &surf.url)
            .output()
            .expect("the ledger runs");
        (
            output.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
        )
    };
    let (ok, said) = run_ledger(&["--once"]);
    assert!(ok, "{said}");
    assert!(
        said.contains("kept 6 record(s), 1 of them funding"),
        "{said}"
    );
    assert!(
        !said.contains(&surf.url),
        "the RPC's address is never printed"
    );
    let rebuilt = read(alone.out.join("public/summary.json"));
    assert_eq!(rebuilt["periods"]["to_date"]["computed"], all["computed"]);
    assert_eq!(rebuilt["periods"]["to_date"]["collected"], all["collected"]);
    assert_eq!(rebuilt["periods"]["to_date"]["measured"], all["measured"]);
    assert_eq!(rebuilt["open_interest"], summary["open_interest"]);
    // it takes no key, and it reads no cluster but the one it was set up for
    let (ok, said) = run_ledger(&["--once", "--keypair", "/dev/null"]);
    assert!(
        !ok && said.contains("is not an option of this program"),
        "{said}"
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: PathBuf| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(alone.out.join("public/summary.json")), 0o644);

    // ── the page and its files, as a browser asks for them
    let relayer = Keypair::new();
    stock(&stage, &mut surf, &relayer.pubkey(), 100_000 * USDC);
    let port = std::env::var("PERPS_DEMO_PORT")
        .ok()
        .and_then(|port| port.parse::<u16>().ok())
        .unwrap_or_else(|| {
            std::net::TcpListener::bind("127.0.0.1:0")
                .and_then(|listener| listener.local_addr())
                .expect("a free port")
                .port()
        });
    let web = site_with_the_ledger(&stage, &out.join("public"));
    let _relayer = Running(
        Command::new(env!("CARGO_BIN_EXE_perps-relayer"))
            .args(["--network", LOCALNET])
            .args(["--program", &p.id.to_string()])
            .arg("--keypair")
            .arg(key_file(&stage, "relayer", &relayer))
            .args(["--maker", &stage.house.pubkey().to_string()])
            .arg("--registry")
            .arg(&paths.registry)
            .arg("--prices")
            .arg(&paths.prices)
            .arg("--site")
            .arg(&web)
            .args(["--listen", &format!("127.0.0.1:{port}")])
            .args(["--fresh-secs", "1"])
            .env(RPC_VARIABLE, &surf.url)
            .stdout(Stdio::null())
            .spawn()
            .expect("the relayer starts"),
    );
    let base = format!("http://127.0.0.1:{port}/perps");
    let asked = Instant::now();
    while ureq::get(&format!("{base}/api/health")).call().is_err() {
        assert!(
            asked.elapsed() < Duration::from_secs(20),
            "the relayer did not answer"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let (status, page) = http("GET", &format!("{base}/ledger/"), None);
    assert!(
        status == 200 && page.contains("Fees and reporting"),
        "{status}"
    );
    assert!(page.contains("worth nothing"));
    for file in ["ledger.js", "ledger-model.js", "ledger.css"] {
        assert_eq!(
            http("GET", &format!("{base}/ledger/{file}"), None).0,
            200,
            "{file}"
        );
    }
    let (status, text) = http("GET", &format!("{base}/ledger/data/summary.json"), None);
    assert_eq!(status, 200);
    assert_eq!(
        json_of(&text)["periods"]["to_date"]["computed"],
        all["computed"]
    );
    let (status, text) = http("GET", &format!("{base}/ledger/data/markets.json"), None);
    assert_eq!(status, 200);
    assert_eq!(json_of(&text)["rows"][0]["market"], "dallas_tavg");
    // a partner's statement is not among what the page's folder serves
    assert_eq!(
        http(
            "GET",
            &format!("{base}/ledger/data/../partners/example-broker.json"),
            None
        )
        .0,
        404
    );

    if let Some(demo) = std::env::var("PERPS_DEMO_SECS")
        .ok()
        .and_then(|demo| demo.parse::<u64>().ok())
    {
        // the ledger as a service, writing where the page reads, so a trade made on the
        // screen shows in the books within a few seconds
        let live = files("live");
        drop(ledger);
        let _ledger = Running(
            Command::new(env!("CARGO_BIN_EXE_perps-ledger"))
                .args(["--network", LOCALNET])
                .args(["--program", &p.id.to_string()])
                .arg("--out")
                .arg(&live.out)
                .arg("--state")
                .arg(&live.state)
                .arg("--schedule")
                .arg(&schedule)
                .arg("--partners")
                .arg(&partners)
                .arg("--registry")
                .arg(&paths.registry)
                .arg("--prices")
                .arg(&paths.prices)
                .args(["--every-secs", "5"])
                .env(RPC_VARIABLE, &surf.url)
                .spawn()
                .expect("the ledger starts"),
        );
        println!("the books are at {base}/ledger/ and the screen at {base}/ for {demo} seconds");
        std::thread::sleep(Duration::from_secs(demo));
    }
    drop(surf);
    clear(&stage.folder);
}

// ─── a partner, through the relayer's own program ────────────────────────────

/// A WebSocket to the relayer's stream, as a partner's system or a browser opens one.
struct Socket {
    stream: std::net::TcpStream,
    reader: whether_perps_services::ws::Reader,
}

impl Socket {
    fn open(port: u16, path: &str) -> Self {
        use std::io::{Read, Write};
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("the relayer");
        stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let asked = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(asked.as_bytes()).unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        let since = Instant::now();
        while !head.ends_with(b"\r\n\r\n") {
            assert!(
                since.elapsed() < Duration::from_secs(10),
                "no handshake from the relayer"
            );
            if let Ok(1) = stream.read(&mut byte) {
                head.push(byte[0]);
            }
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        assert!(head.starts_with("HTTP/1.1 101 "), "{head}");
        assert!(
            head.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="),
            "{head}"
        );
        Socket {
            stream,
            reader: whether_perps_services::ws::Reader::new(false, 1 << 22),
        }
    }

    fn say(&mut self, value: serde_json::Value) {
        use std::io::Write;
        let frame = whether_perps_services::ws::frame(
            whether_perps_services::ws::TEXT,
            value.to_string().as_bytes(),
            Some([3, 1, 4, 1]),
        );
        self.stream.write_all(&frame).unwrap();
    }

    /// Read until `enough` says of everything heard that it is, or half a minute has passed.
    fn hear_until(
        &mut self,
        enough: impl Fn(&[serde_json::Value]) -> bool,
    ) -> Vec<serde_json::Value> {
        use std::io::Read;
        let mut heard = Vec::new();
        let mut chunk = [0u8; 4096];
        let since = Instant::now();
        while !enough(&heard) {
            assert!(
                since.elapsed() < Duration::from_secs(30),
                "the stream did not say enough: {heard:?}"
            );
            if let Ok(count) = self.stream.read(&mut chunk) {
                assert!(count > 0, "the relayer closed the stream: {heard:?}");
                self.reader.push(&chunk[..count]);
            }
            while let Some(message) = self.reader.message().expect("frames") {
                if let whether_perps_services::ws::Message::Text(text) = message {
                    heard.push(json_of(&text));
                }
            }
        }
        heard
    }
}

fn count_of(heard: &[serde_json::Value], kind: &str, status: Option<&str>) -> usize {
    heard
        .iter()
        .filter(|line| line["type"] == kind && status.is_none_or(|status| line["status"] == status))
        .count()
}

/// `perps-relayer` on a local validator with a partner taken on by `perps-partner`: three
/// sub-accounts whose keys this test holds as their owners would. Over HTTP, with the
/// partner's key, one request prepares the same hedge for all three, each signs its own, one
/// request sends them, and all three land. The stream, a WebSocket to the same program,
/// tells of each fill. The statement is the ledger's, served to the partner and no one else.
///
/// With `PERPS_DEMO_SECS` set it then stays up that long, at `PERPS_DEMO_PORT` if that is
/// set, for a person to open the screen and the partner's page (`./run-demo.sh`).
#[test]
#[ignore = "needs a local validator: run ./run-localnet.sh"]
fn a_partner_hedges_three_clients_through_the_relayer_on_a_local_validator() {
    use base64::Engine;
    let mut stage = Stage::new("partnered");
    let mut surf = Surf::start(&stage);
    stage.set(&mut surf, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut surf);
    let relayer = Keypair::new();
    stock(&stage, &mut surf, &relayer.pubkey(), 100_000 * USDC);

    // ── the operator's one command: the partner, its three sub-accounts, and its key
    let clients: Vec<Keypair> = (0..3).map(|_| Keypair::new()).collect();
    let partners = stage.folder.join("partners");
    std::fs::create_dir_all(&partners).unwrap();
    let named: Vec<String> = clients.iter().map(|c| c.pubkey().to_string()).collect();
    let added = Command::new(env!("CARGO_BIN_EXE_perps-partner"))
        .args(["add", "--id", "example-mga", "--kind", "mga"])
        .arg("--dir")
        .arg(&partners)
        .args(["--accounts", &named.join(",")])
        .output()
        .expect("perps-partner runs");
    let said = String::from_utf8_lossy(&added.stdout).into_owned();
    assert!(added.status.success(), "{said}");
    assert!(
        said.contains("added the partner example-mga: mga, share 0.3, 3 account(s)"),
        "{said}"
    );
    let api_key = said.lines().last().unwrap().trim().to_string();
    assert!(api_key.starts_with("wk_"));
    let kept = std::fs::read_to_string(partners.join("api-keys.json")).unwrap();
    assert!(!kept.contains(&api_key), "only the key's hash is written");
    // the ledger's folder: the statement the ledger would have written for this partner
    let ledger = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ledger");

    let port = std::env::var("PERPS_DEMO_PORT")
        .ok()
        .and_then(|port| port.parse::<u16>().ok())
        .unwrap_or_else(|| {
            std::net::TcpListener::bind("127.0.0.1:0")
                .and_then(|listener| listener.local_addr())
                .expect("a free port")
                .port()
        });
    let site = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../site");
    let paths = stage.paths();
    let journal = stage.folder.join("relayer.log");
    let mut running = Running(
        Command::new(env!("CARGO_BIN_EXE_perps-relayer"))
            .args(["--network", LOCALNET])
            .args(["--program", &stage.program.id.to_string()])
            .arg("--keypair")
            .arg(key_file(&stage, "relayer", &relayer))
            .args(["--maker", &stage.house.pubkey().to_string()])
            .arg("--registry")
            .arg(&paths.registry)
            .arg("--prices")
            .arg(&paths.prices)
            .arg("--site")
            .arg(&site)
            .arg("--partners")
            .arg(&partners)
            .arg("--ledger")
            .arg(&ledger)
            .args(["--listen", &format!("127.0.0.1:{port}")])
            // as on the host: a reading is used for ten seconds, and a transaction a second
            .args(["--fresh-secs", "10", "--send-gap-ms", "1000"])
            .args(["--meter-secs", "60"])
            .env(RPC_VARIABLE, &surf.url)
            .stdout(std::fs::File::create(&journal).unwrap())
            .spawn()
            .expect("the relayer starts"),
    );
    let base = format!("http://127.0.0.1:{port}/perps");
    let api = format!("{base}/api");
    let asked = Instant::now();
    // a minute: on a machine busy with other validators the relayer can take a while to start
    while ureq::get(&format!("{api}/health")).call().is_err() {
        assert!(
            asked.elapsed() < Duration::from_secs(60),
            "the relayer did not answer"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // a relayer that could not have its port has stopped, and what answered was another's
    assert!(
        running.0.try_wait().expect("the relayer's state").is_none(),
        "the relayer stopped: is port {port} taken?"
    );
    let key = Some(api_key.as_str());

    // the partner's page and what it loads, as a browser asks for them
    let (status, page) = http("GET", &format!("{base}/partner.html"), None);
    assert!(
        status == 200 && page.contains("A test on Solana devnet"),
        "{status}"
    );
    for file in [
        "partner.js",
        "partner-model.js",
        "partner.css",
        "client.js",
        "wallet.js",
    ] {
        assert_eq!(
            http("GET", &format!("{base}/{file}"), None).0,
            200,
            "{file}"
        );
    }

    // each end client is given test tokens, as any visitor is
    for client in &named {
        let (status, text) = http(
            "POST",
            &format!("{api}/faucet"),
            Some(&json!({"trader": client})),
        );
        assert_eq!(status, 200, "{text}");
        assert_eq!(
            landed(&api, json_of(&text)["signature"].as_str().unwrap())["ok"],
            true
        );
    }

    // ── who the key is, and that nothing of a partner's is there without it
    let (status, me) = http_as(key, "GET", &format!("{api}/partner/me"), None);
    assert_eq!(status, 200, "{me}");
    let me = json_of(&me);
    assert_eq!(
        (me["id"].clone(), me["kind"].clone()),
        (json!("example-mga"), json!("mga"))
    );
    assert_eq!(me["accounts"].as_array().unwrap().len(), 3);
    for path in ["partner/me", "partner/accounts", "partner/statement"] {
        assert_eq!(http("GET", &format!("{api}/{path}"), None).0, 401, "{path}");
        assert_eq!(
            http_as(Some("wk_not_a_key"), "GET", &format!("{api}/{path}"), None).0,
            401,
            "{path}"
        );
    }

    // ── the stream: a WebSocket to the same program, with the partner's key
    let mut stream = Socket::open(port, "/perps/api/stream");
    stream.say(json!({"op": "auth", "key": api_key}));
    stream.say(json!({"op": "subscribe", "markets": [{"market": "dallas_tavg", "tenor": "1W"}]}));
    let heard = stream.hear_until(|heard| {
        count_of(heard, "authenticated", None) == 1 && count_of(heard, "mark", None) >= 1
    });
    assert_eq!(heard[0]["type"], "hello");
    assert_eq!(heard[0]["network"], LOCALNET);

    // ── one hedge for all three, in one request
    let order = json!({"kind": "trade", "market": "dallas_tavg", "tenor": "1W", "side": "buy",
                       "lots": 2_000, "limit": null});
    let (status, text) = http_as(
        key,
        "POST",
        &format!("{api}/partner/bulk/prepare"),
        Some(&json!({"order": order, "accounts": "all"})),
    );
    assert_eq!(status, 200, "{text}");
    let prepared = json_of(&text);
    let batch = prepared["batch"].as_str().unwrap().to_string();
    let items = prepared["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 3);
    // each sub-account signs its own message, with its own key
    let signatures: Vec<serde_json::Value> = items
        .iter()
        .zip(&clients)
        .map(|(item, client)| {
            assert_eq!(item["ok"], true, "{item}");
            assert_eq!(item["account"], client.pubkey().to_string());
            let message = base64::engine::general_purpose::STANDARD
                .decode(item["message"].as_str().unwrap())
                .unwrap();
            let signature = base64::engine::general_purpose::STANDARD
                .encode(client.sign_message(&message).as_ref());
            json!({"id": item["id"], "signature": signature})
        })
        .collect();
    let (status, text) = http_as(
        key,
        "POST",
        &format!("{api}/partner/bulk/submit"),
        Some(&json!({"batch": batch, "signatures": signatures})),
    );
    assert_eq!(status, 200, "{text}");
    assert_eq!(json_of(&text)["refused"], json!([]));
    // another's key, and no key, see nothing of the batch
    assert_eq!(
        http("GET", &format!("{api}/partner/bulk?batch={batch}"), None).0,
        401
    );

    // ── what landed, by sub-account
    let asked = Instant::now();
    let done = loop {
        let (status, text) = http_as(
            key,
            "GET",
            &format!("{api}/partner/bulk?batch={batch}"),
            None,
        );
        assert_eq!(status, 200, "{text}");
        let state = json_of(&text);
        if state["done"] == true {
            break state;
        }
        assert!(asked.elapsed() < Duration::from_secs(60), "{state}");
        std::thread::sleep(Duration::from_millis(500));
    };
    let week = registry(&paths)
        .id(&maker_state::Key::new("dallas_tavg", "1W"))
        .unwrap();
    for ((item, client), prepared) in done["items"]
        .as_array()
        .unwrap()
        .iter()
        .zip(&clients)
        .zip(&items)
    {
        assert_eq!(item["status"], "landed", "{item}");
        assert_eq!(item["fill"]["lots"], 2_000);
        assert_eq!(item["fill"]["price"], prepared["preview"]["price"]);
        let held = position(
            &mut surf,
            &stage.program,
            &client.pubkey(),
            &stage.house.pubkey(),
            week,
        )
        .expect("a position");
        assert_eq!(held.lots, 2_000);
        // the client paid in test tokens only: it never held a lamport
        assert!(surf.account(&client.pubkey()).unwrap().is_none());
    }

    // ── the stream told of all three: sent, landed, the fill, and then the position
    let heard = stream.hear_until(|heard| {
        count_of(heard, "fill", None) == 3
            && count_of(heard, "order", Some("landed")) == 3
            && count_of(heard, "position", None) == 3
    });
    assert_eq!(count_of(&heard, "order", Some("sent")), 3, "{heard:?}");
    let filled: std::collections::BTreeSet<&str> = heard
        .iter()
        .filter(|line| line["type"] == "fill")
        .map(|line| line["account"].as_str().unwrap())
        .collect();
    assert_eq!(filled.len(), 3, "one fill for each sub-account");
    assert!(heard
        .iter()
        .filter(|line| line["type"] == "fill")
        .all(|line| line["lots"] == 2_000 && line["side"] == "buy" && line["tenor"] == "1W"));

    // ── the partner's accounts, and its statement: the ledger's own, and for it alone
    let (status, text) = http_as(key, "GET", &format!("{api}/partner/accounts"), None);
    assert_eq!(status, 200, "{text}");
    let accounts = json_of(&text);
    assert_eq!(accounts["totals"]["positions"], 3);
    assert_eq!(accounts["markets"][0]["net"], 6_000);
    let (status, text) = http_as(key, "GET", &format!("{api}/partner/statement"), None);
    assert_eq!(status, 200, "{text}");
    let statement = json_of(&text);
    let fixture =
        json_of(&std::fs::read_to_string(ledger.join("partners/example-mga.json")).unwrap());
    assert_eq!(statement["statement"], fixture);
    assert_eq!(statement["statement"]["revenue_share"], 11_040_000);

    if let Some(seconds) = std::env::var("PERPS_DEMO_SECS")
        .ok()
        .and_then(|seconds| seconds.parse::<u64>().ok())
    {
        println!("the screen is at {base}/ for {seconds} seconds");
        println!("the partner's page is at {base}/partner.html");
        println!("its API key, made for this run alone and good for nothing else: {api_key}");
        println!(
            "the relayer says what it asks of the RPC every minute in {}",
            journal.display()
        );
        std::thread::sleep(Duration::from_secs(seconds));
    }
    drop(surf);
    clear(&stage.folder);
}

// ─── the house's vault, through the set-up tool and the relayer's own programs ──────────

/// One request to the relayer that must be answered, and its answer.
fn asked(method: &str, url: &str, body: Option<&serde_json::Value>) -> serde_json::Value {
    let (status, text) = http(method, url, body);
    assert_eq!(status, 200, "{method} {url}: {text}");
    json_of(&text)
}

/// What the visitor's browser does with a prepared request: sign it, and have it sent.
fn signed_and_sent(
    api: &str,
    visitor: &Keypair,
    prepared: &serde_json::Value,
) -> serde_json::Value {
    use base64::Engine;
    let message = base64::engine::general_purpose::STANDARD
        .decode(prepared["message"].as_str().unwrap())
        .unwrap();
    let signature =
        base64::engine::general_purpose::STANDARD.encode(visitor.sign_message(&message).as_ref());
    let sent = asked(
        "POST",
        &format!("{api}/submit"),
        Some(&json!({"id": prepared["id"], "signature": signature})),
    );
    landed(api, sent["signature"].as_str().unwrap())
}

/// `perps-relayer` on a local validator with the house's vault opened by `perps-setup`, and a
/// depositor who does over HTTP what the vault's page does: pays in and takes shares, sees
/// other people's trades move them, is refused a withdrawal before the lockup and one that
/// would take the pool under what it must keep, and after the lockup is paid out with the gain
/// split by the tier.
///
/// The vault's wait is 20 seconds and its lockup a minute, so that this can run: the example's
/// are an hour and six months. With `PERPS_DEMO_SECS` set it then stays up that long, at
/// `PERPS_DEMO_PORT` if that is set, for a person to open the vault's page (`PERPS_DEMO=vault ./run-demo.sh`).
#[test]
#[ignore = "needs a local validator: run ./run-localnet.sh"]
fn a_depositor_uses_the_house_vault_on_a_local_validator() {
    const WAIT: u64 = 20;
    const LOCKUP: u64 = 60;
    let mut stage = Stage::new("vaulted");
    let mut surf = Surf::start(&stage);
    stage.set(&mut surf, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut surf);
    let relayer = Keypair::new();
    stock(&stage, &mut surf, &relayer.pubkey(), 100_000 * USDC);
    let p = stage.program;
    let house = stage.house.pubkey();
    let setup = env!("CARGO_BIN_EXE_perps-setup");
    let (platform_key, house_key) = (
        key_file(&stage, "platform", &stage.platform),
        key_file(&stage, "house", &stage.house),
    );

    // the vault, as Ben's runbook sets it up, with the demo's short wait and lockup
    let settings = stage.folder.join("vault.json");
    std::fs::write(
        &settings,
        json!({
            "bounds": {"min_wait_secs": WAIT, "max_share": 1.0, "max_lockup_days": 1,
                       "list_required": false},
            "vault": {"wait_secs": WAIT, "listed": false,
                      "tiers": [{"cap": 25_000_000, "share": 0.85,
                                 "lockup_days": LOCKUP as f64 / 86_400.0}]},
        })
        .to_string(),
    )
    .unwrap();
    let file = settings.to_str().unwrap();
    for (key, step) in [
        (&platform_key, vec!["vault-bounds", "--vault", file]),
        (&house_key, vec!["open-vault"]),
        (&house_key, vec!["count-markets"]),
        (&house_key, vec!["set-tiers", "--vault", file]),
    ] {
        let (ok, said) = run(&surf, &stage, setup, key, &step);
        assert!(ok, "{step:?}: {said}");
        if step[0] == "count-markets" {
            assert!(
                said.contains("30 of the maker's 30 markets are counted"),
                "{said}"
            );
        }
    }
    let (ok, said) = run(&surf, &stage, setup, &platform_key, &["show"]);
    assert!(ok && said.contains("deposits open"), "{said}");

    let port = std::env::var("PERPS_DEMO_PORT")
        .ok()
        .and_then(|port| port.parse::<u16>().ok())
        .unwrap_or_else(|| {
            std::net::TcpListener::bind("127.0.0.1:0")
                .and_then(|listener| listener.local_addr())
                .expect("a free port")
                .port()
        });
    let site = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../site");
    let paths = stage.paths();
    let _running = Running(
        Command::new(env!("CARGO_BIN_EXE_perps-relayer"))
            .args(["--network", LOCALNET])
            .args(["--program", &p.id.to_string()])
            .arg("--keypair")
            .arg(key_file(&stage, "relayer", &relayer))
            .args(["--maker", &house.to_string()])
            .arg("--registry")
            .arg(&paths.registry)
            .arg("--prices")
            .arg(&paths.prices)
            .arg("--site")
            .arg(&site)
            .arg("--vault-record")
            .arg(stage.folder.join("vault-record.jsonl"))
            .args(["--listen", &format!("127.0.0.1:{port}")])
            .args(["--fresh-secs", "1"])
            .env(RPC_VARIABLE, &surf.url)
            .stdout(Stdio::null())
            .spawn()
            .expect("the relayer starts"),
    );
    let base = format!("http://127.0.0.1:{port}/perps");
    let api = format!("{base}/api");
    let started = Instant::now();
    while ureq::get(&format!("{api}/health")).call().is_err() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the relayer did not answer"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    // the vault's page and its files, as a browser asks for them
    let (status, page) = http("GET", &format!("{base}/vault/"), None);
    assert!(
        status == 200 && page.contains("The house's vault"),
        "{status}"
    );
    for file in ["app.js", "model.js", "vault.css"] {
        assert_eq!(
            http("GET", &format!("{base}/vault/{file}"), None).0,
            200,
            "{file}"
        );
    }
    let vault = asked("GET", &format!("{api}/vault"), None);
    assert_eq!(vault["open"], true);
    assert_eq!(vault["per_share"], 1_000_000);

    // a depositor with a key of their own pays in, and takes shares after the wait
    let visitor = Keypair::new();
    let who = visitor.pubkey().to_string();
    let gift = asked(
        "POST",
        &format!("{api}/faucet"),
        Some(&json!({"trader": who})),
    );
    assert_eq!(
        landed(&api, gift["signature"].as_str().unwrap())["ok"],
        true
    );
    let deposit = json!({"depositor": who, "kind": "deposit", "tier": 0, "amount": 1_000 * USDC});
    let prepared = asked("POST", &format!("{api}/vault/prepare"), Some(&deposit));
    assert_eq!(signed_and_sent(&api, &visitor, &prepared)["ok"], true);
    let claim = json!({"depositor": who, "tier": 0});
    let (status, text) = http("POST", &format!("{api}/vault/claim"), Some(&claim));
    assert!(
        status == 409 && text.contains("not_ready"),
        "{status} {text}"
    );
    std::thread::sleep(Duration::from_secs(WAIT + 2));
    let sent = asked("POST", &format!("{api}/vault/claim"), Some(&claim));
    assert_eq!(
        landed(&api, sent["signature"].as_str().unwrap())["ok"],
        true
    );
    let receipts = asked(
        "GET",
        &format!("{api}/vault/receipts?depositor={who}"),
        None,
    );
    let shares = receipts["receipts"][0]["shares"].as_i64().unwrap();
    assert_eq!(
        shares,
        1_000 * USDC,
        "at a share of one, a deposit of 1,000 buys 1,000 shares"
    );
    assert_eq!(receipts["receipts"][0]["locked"], true);

    // before the lockup: refused by the relayer, and by the program itself
    let withdraw = json!({"depositor": who, "kind": "withdraw", "tier": 0, "shares": shares});
    let (status, text) = http("POST", &format!("{api}/vault/prepare"), Some(&withdraw));
    assert!(status == 409 && text.contains("locked"), "{status} {text}");
    let early = p.withdraw(&visitor.pubkey(), &house, 0, shares);
    let fees = Keypair::new();
    surf.airdrop(&fees.pubkey(), SOL).unwrap();
    let refused = surf.send(&[early], &fees, &[&visitor]).unwrap();
    assert!(
        refused.error.as_deref().is_some_and(|e| e.contains("563")),
        "{refused:?}"
    );

    // the house sells all of its own shares back: the pool is the depositor's, nearly all
    let house_text = house.to_string();
    let (ok, said) = run(
        &surf,
        &stage,
        setup,
        &house_key,
        &[
            "withdraw-shares",
            "--maker",
            &house_text,
            "--tier",
            "own",
            "--shares",
            "all",
        ],
    );
    assert!(ok, "{said}");
    std::thread::sleep(Duration::from_secs(WAIT + 2));
    let (ok, said) = run(
        &surf,
        &stage,
        setup,
        &platform_key,
        &[
            "claim",
            "--maker",
            &house_text,
            "--depositor",
            &house_text,
            "--tier",
            "own",
        ],
    );
    assert!(ok, "{said}");

    // other people's trades move the share: a trader buys two lots against the pool
    let week = registry(&paths)
        .id(&maker_state::Key::new("dallas_tavg", "1W"))
        .unwrap();
    let trader = stage.trader.insecure_clone();
    let token_program = whether_perps_collateral::token::TOKEN_PROGRAM_ID;
    let tokens = stage.tokens_of(&trader);
    let before = asked("GET", &format!("{api}/vault"), None)["per_share"]
        .as_i64()
        .unwrap();
    let buy = p.trade(
        &trader.pubkey(),
        &tokens,
        &house,
        week,
        &token_program,
        Side::Buy,
        2 * LOT_ONE,
        None,
        None,
    );
    surf.send(&[buy], &trader, &[]).unwrap().ok().unwrap();
    std::thread::sleep(Duration::from_millis(1_200));
    let after = asked("GET", &format!("{api}/vault"), None);
    assert_ne!(
        after["per_share"].as_i64().unwrap(),
        before,
        "a trade moved the share"
    );
    assert!(after["required"].as_i64().unwrap() > 0);

    // after the lockup, a withdrawal of every share would take the pool under what it must
    // keep for the trader's position: the claim is refused and the request waits
    std::thread::sleep(Duration::from_secs(LOCKUP));
    let prepared = asked("POST", &format!("{api}/vault/prepare"), Some(&withdraw));
    assert_eq!(signed_and_sent(&api, &visitor, &prepared)["ok"], true);
    std::thread::sleep(Duration::from_secs(WAIT + 2));
    let (status, text) = http("POST", &format!("{api}/vault/claim"), Some(&claim));
    assert!(
        status == 409 && text.contains("pool_short"),
        "{status} {text}"
    );
    // and the program refuses it too, sent by anyone
    let tokens_of_visitor = token_account_of(&mut surf, &visitor.pubkey(), &stage.mint);
    let direct = p.claim(
        &house,
        &visitor.pubkey(),
        0,
        &tokens_of_visitor,
        &token_program,
    );
    let refused = surf.send(&[direct], &fees, &[]);
    let said = match refused {
        Ok(landed) => format!("{:?}", landed.error),
        Err(error) => error,
    };
    assert!(said.contains("514"), "{said}");

    // the trader closes: the pool must keep nothing, and the withdrawal is paid, the gain split
    let sell = p.trade(
        &trader.pubkey(),
        &tokens,
        &house,
        week,
        &token_program,
        Side::Sell,
        2 * LOT_ONE,
        None,
        None,
    );
    surf.send(&[sell], &trader, &[]).unwrap().ok().unwrap();
    let mine = token_account_of(&mut surf, &visitor.pubkey(), &stage.mint);
    let (held_before, treasury_before) =
        (balance(&mut surf, &mine), balance(&mut surf, &p.treasury()));
    std::thread::sleep(Duration::from_millis(1_200));
    let sent = asked("POST", &format!("{api}/vault/claim"), Some(&claim));
    assert_eq!(
        landed(&api, sent["signature"].as_str().unwrap())["ok"],
        true
    );
    let received = balance(&mut surf, &mine) - held_before;
    let to_treasury = balance(&mut surf, &p.treasury()) - treasury_before;
    let gain = received + to_treasury - 1_000 * USDC;
    assert!(
        gain > 0,
        "the trader's round trip paid the house's spread: {gain}"
    );
    assert_eq!(
        to_treasury,
        (gain * 150 + 999) / 1_000,
        "the protocol takes 15% of the gain"
    );
    println!(
        "the depositor paid in 1,000, was paid back {:.6} and the protocol took {:.6} of a gain of {:.6}",
        received as f64 / 1e6,
        to_treasury as f64 / 1e6,
        gain as f64 / 1e6
    );
    let record = asked("GET", &format!("{api}/vault"), None)["record"]
        .as_array()
        .unwrap()
        .len();
    assert!(record >= 1);

    // the fee ledger's books of it: the protocol's share of the gain is collected revenue, and
    // the vault's deposit and withdrawal are neither volume nor open interest
    {
        use whether_perps_services::client::Snapshot;
        use whether_perps_services::ledger::{Files, Ledger};
        let paths = stage.paths();
        let mut ledger = Ledger::open(
            p,
            LOCALNET,
            Files {
                state: stage.folder.join("ledger/state"),
                out: stage.folder.join("ledger/out"),
                schedule: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../deploy/perps/fee-schedule.json"),
                partners: None,
                registry: Some(paths.registry.clone()),
                prices: Some(paths.prices.clone()),
            },
        )
        .unwrap();
        let mut reader = Rpc::connect(&surf.url, LOCALNET).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let did = ledger.pass(&mut reader, now).unwrap();
        println!("the ledger read the vault's story: {}", did.line());
        let summary = json_of(
            &std::fs::read_to_string(stage.folder.join("ledger/out/public/summary.json")).unwrap(),
        );
        let all = &summary["periods"]["to_date"];
        assert_eq!(all["collected"]["risk_vault_share"], to_treasury);
        assert_eq!(
            summary["net_protocol_revenue"]["collected_to_date"],
            balance(&mut surf, &p.treasury()),
            "every token the treasury holds is in the books"
        );
        let vault = &summary["risk_vault"];
        assert_eq!(
            (vault["deposits"].as_i64(), vault["deposited"].as_i64()),
            (Some(1), Some(1_000 * USDC))
        );
        // the house took its own shares out too, in its own tier, which keeps all of a gain:
        // that withdrawal paid the treasury nothing, and the protocol's share is the visitor's
        assert_eq!(vault["withdrawals"], 2);
        assert_eq!(vault["protocol_share_of_gains"], to_treasury);
        assert!(vault["withdrawn"].as_i64().unwrap() > received + to_treasury);
        let held = *Snapshot::whole(&mut surf, &p)
            .unwrap()
            .vault_of(&house)
            .unwrap();
        assert_eq!(vault["vaults"][0]["total_shares"], held.total_shares);
        // the only volume is the trader's: no deposit or withdrawal is in it
        let trades = all["volume"]["trades"].as_i64().unwrap();
        let fills = Snapshot::whole(&mut surf, &p).unwrap();
        assert!(trades > 0 && fills.positions.iter().all(|position| position.lots == 0));
        assert_eq!(summary["open_interest"]["lots"], 0);
        assert_eq!(summary["history"]["positions_agree_with_chain"], true);
    }

    if let Some(seconds) = std::env::var("PERPS_DEMO_SECS")
        .ok()
        .and_then(|seconds| seconds.parse::<u64>().ok())
    {
        println!(
            "the vault's page is at {base}/vault/ and the screen at {base}/ for {seconds} seconds"
        );
        std::thread::sleep(Duration::from_secs(seconds));
    }
    drop(surf);
    clear(&stage.folder);
}

/// A holder's token account of a mint.
fn token_account_of(chain: &mut dyn Chain, owner: &Address, mint: &Address) -> Address {
    chain
        .token_accounts(owner, mint)
        .unwrap()
        .into_iter()
        .next()
        .expect("a token account")
}

/// A desk on the local validator: admitted, its pool funded, and its first curves published
/// by its own key from a price file of its own, by the house's spread rule. Then it names a
/// quoting key, which publishes from then on, as a desk's TEE would.
fn desk_on(stage: &Stage, surf: &mut Surf, name: &str, dallas: f64) -> (Keypair, Keypair) {
    use whether_perps_collateral::token::TOKEN_PROGRAM_ID;
    use whether_perps_services::desk;
    use whether_perps_services::relayer::token_account;
    let p = stage.program;
    let (maker, quoter) = (Keypair::new(), Keypair::new());
    let who = maker.pubkey();
    stock(stage, surf, &who, 30_000 * USDC);
    surf.airdrop(&quoter.pubkey(), 2 * common::SOL).unwrap();
    surf.send(
        &[p.admit_maker(
            &stage.platform.pubkey(),
            &who,
            true,
            &stage.mint,
            &TOKEN_PROGRAM_ID,
        )],
        &stage.platform,
        &[],
    )
    .unwrap()
    .ok()
    .unwrap();
    let from = token_account(&who, &stage.mint, &TOKEN_PROGRAM_ID);
    surf.send(
        &[p.fund_pool(&who, &who, &from, &TOKEN_PROGRAM_ID, 20_000 * USDC)],
        &maker,
        &[],
    )
    .unwrap()
    .ok()
    .unwrap();
    let registry = registry(&stage.paths());
    let bytes = prices("2026-11-21", dallas);
    let curves = desk::curves_from_price_file(&bytes, name, desk::HOUSE_STALE_AFTER_SLOTS).unwrap();
    assert!(matches!(
        desk::publish(surf, &p, &maker, None, &registry, &curves).unwrap(),
        whether_perps_services::link::Outcome::Landed { .. }
    ));
    desk::set_quoter(surf, &p, &maker, Some(&quoter.pubkey())).unwrap();
    assert!(matches!(
        desk::publish(surf, &p, &quoter, Some(&who), &registry, &curves).unwrap(),
        whether_perps_services::link::Outcome::Landed { .. }
    ));
    (maker, quoter)
}

/// Makers that compete, and agents that hedge (docs/maker_contest.md), on a local validator:
/// the house and two desks quote the same markets from different prices, each desk through
/// its quoting key; the relayer serves them; and the hedging agents and noise traders of
/// `scripts/perps-agents/run.mjs` trade through the relayer as a partner's agents would. The
/// load they put on it is reported. It runs a minute, or `PERPS_AGENTS_MINUTES`. A load test
/// adds `PERPS_AGENTS_EXTRA_NOISE` noise traders, against a relayer that relays
/// `PERPS_RELAYS_PER_MINUTE` transactions a minute (the host's 60 unless set).
#[test]
#[ignore = "needs a local validator: run ./run-localnet.sh"]
fn competing_makers_meet_hedging_agents_on_a_local_validator() {
    let mut stage = Stage::new("contest");
    let mut surf = Surf::start(&stage);
    stage.set(&mut surf, 50_000 * USDC, 0).unwrap();
    open_for_trading(&stage, &mut surf);
    let relayer = Keypair::new();
    stock(&stage, &mut surf, &relayer.pubkey(), 200_000 * USDC);
    // the house prices Dallas at 20. One desk prices it lower and one higher, so that buyers
    // meet the first and sellers the second
    let (low, _) = desk_on(&stage, &mut surf, "low.json", 19.7);
    let (high, _) = desk_on(&stage, &mut surf, "high.json", 20.3);

    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port();
    let paths = stage.paths();
    let journal = stage.folder.join("relayer.log");
    let site = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../site");
    let _running = Running(
        Command::new(env!("CARGO_BIN_EXE_perps-relayer"))
            .args(["--network", LOCALNET])
            .args(["--program", &stage.program.id.to_string()])
            .arg("--keypair")
            .arg(key_file(&stage, "relayer", &relayer))
            .args(["--maker", &stage.house.pubkey().to_string()])
            .arg("--registry")
            .arg(&paths.registry)
            .arg("--prices")
            .arg(&paths.prices)
            .arg("--site")
            .arg(&site)
            .args(["--listen", &format!("127.0.0.1:{port}")])
            .args(["--fresh-secs", "2", "--send-gap-ms", "200"])
            // every load trader is given test tokens once
            .args(["--faucet-hourly", "10000"])
            .args([
                "--relays-per-minute",
                &std::env::var("PERPS_RELAYS_PER_MINUTE").unwrap_or_else(|_| "60".into()),
            ])
            .env(RPC_VARIABLE, &surf.url)
            .stdout(std::fs::File::create(&journal).unwrap())
            .spawn()
            .expect("the relayer starts"),
    );
    let base = format!("http://127.0.0.1:{port}/perps/");
    let asked = Instant::now();
    while ureq::get(&format!("{base}api/health")).call().is_err() {
        assert!(
            asked.elapsed() < Duration::from_secs(60),
            "the relayer did not answer"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // three makers quote Dallas, and the best price each way is a desk's
    let (_, markets) = http("GET", &format!("{base}api/markets"), None);
    let markets: serde_json::Value = serde_json::from_str(&markets).unwrap();
    let dallas = markets["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["market"] == "dallas_tavg" && row["tenor"] == "1M")
        .unwrap()
        .clone();
    assert_eq!(dallas["makers"].as_array().unwrap().len(), 3);

    // the agents: three hedgers and two noise traders, each with a key made here
    let keyed = |name: &str| {
        let key = Keypair::new();
        key_file(&stage, name, &key).display().to_string()
    };
    let config = json!({
        "scale": 1.0,
        "agents": [
            {"name": "Data centre", "key_file": keyed("agent-dc"),
             "exposures": [{"market": "dallas_tavg", "tenor": "1M", "cost_per_unit": 40.0}],
             "rebalance_ms": 0, "max_order_lots": 2, "min_lots": 1},
            {"name": "Wind farm", "key_file": keyed("agent-wind"),
             "exposures": [{"market": "ercot_west_wind3", "tenor": "1M", "cost_per_unit": -2.0}],
             "rebalance_ms": 0, "max_order_lots": 2, "min_lots": 1},
            {"name": "Retailer", "key_file": keyed("agent-retail"),
             "exposures": [{"market": "phoenix_tavg", "tenor": "1W", "cost_per_unit": 30.0}],
             "rebalance_ms": 0, "max_order_lots": 2, "min_lots": 1}
        ],
        "noise": [
            {"name": "Noise one", "key_file": keyed("agent-noise-1"), "every_secs": 1,
             "max_lots": 2, "hold_ms": 10000, "max_positions": 2, "markets": ["dallas_tavg"]},
            {"name": "Noise two", "key_file": keyed("agent-noise-2"), "every_secs": 1,
             "max_lots": 2, "hold_ms": 10000, "max_positions": 2, "markets": ["dallas_tavg"]}
        ]
    });
    let config_path = stage.folder.join("agents.json");
    std::fs::write(&config_path, config.to_string()).unwrap();
    let report_path = stage.folder.join("load.json");
    let minutes = std::env::var("PERPS_AGENTS_MINUTES").unwrap_or_else(|_| "1".into());
    let runner =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/perps-agents/run.mjs");
    let done = Command::new("node")
        .arg(&runner)
        .arg("--config")
        .arg(&config_path)
        .args([
            "--base",
            &base,
            "--minutes",
            &minutes,
            "--tick-secs",
            "3",
            "--seed",
            "7",
            "--extra-noise",
            &std::env::var("PERPS_AGENTS_EXTRA_NOISE").unwrap_or_else(|_| "0".into()),
        ])
        .arg("--report")
        .arg(&report_path)
        .output()
        .expect("node runs the agents");
    assert!(
        done.status.success(),
        "{}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&report_path).unwrap()).unwrap();
    println!("the agents' load: {report:#}");
    assert!(report["sent"].as_u64().unwrap() > 0, "{report}");
    assert!(report["landed"].as_u64().unwrap() > 0, "{report}");
    // the orders met more than one maker, and the desks' better prices took flow
    let by_maker = report["landed_by_maker"].as_object().unwrap();
    assert!(by_maker.len() >= 2, "{report}");
    assert!(
        by_maker.contains_key(&low.pubkey().to_string())
            || by_maker.contains_key(&high.pubkey().to_string()),
        "{report}"
    );

    // the makers' page: the house first, then the desks, each quoting with its quoting key
    let (status, makers) = http("GET", &format!("{base}api/makers"), None);
    assert_eq!(status, 200, "{makers}");
    let makers: serde_json::Value = serde_json::from_str(&makers).unwrap();
    let rows = makers["makers"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{makers}");
    assert_eq!(rows[0]["maker"], stage.house.pubkey().to_string());
    assert_eq!(rows[0]["name"], "The house");
    for row in &rows[1..] {
        assert!(row["quoter"].is_string(), "{row}");
        assert_eq!(row["markets"], 30);
        assert_eq!(
            row["worth"].as_i64().unwrap(),
            row["pool"].as_i64().unwrap() - row["traders_up"].as_i64().unwrap()
        );
        assert_eq!(row["record"].as_array().unwrap().len(), 1, "{row}");
    }
    let (status, page) = http("GET", &format!("{base}makers/"), None);
    assert!(status == 200 && page.contains("The makers"), "{status}");
    clear(&stage.folder);
}
