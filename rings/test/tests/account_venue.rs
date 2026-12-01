//! The ring service on account notes, end to end on a localnet with the perps program with
//! collateral, the ring program and Helius's pool, indexer and prover
//! (`docs/collateral_and_makers_spec.md`, section 15.10, step 1). Every key here is a throwaway
//! of the localnet's fixture, and nothing leaves this machine.
//!
//!  1. The perps program is set up as `program/services` would leave it: one market with terms
//!     and a taker fee, and a maker with a pool and a curve. Then the ring's own set-up, by the
//!     code `whether-ring-setup` runs: the pool takes the mint, the ring is registered, its till
//!     is made, the platform lets it trade for members, and the relayer is given test USDC. It
//!     refuses a maker that is not admitted and a platform that is not the program's, sends
//!     nothing that is declined, and sends nothing a second time.
//!  2. A member's wallet, with nothing but a seed: test USDC from the faucet, and an account
//!     opened from it. The service is handed a signed request and never the member's key.
//!  3. A quote with the market's terms, and a long of three lots opened on it. The fee reaches
//!     the insurance fund and the treasury, and the maker counts the member.
//!  4. Margin added and taken out again.
//!  5. The maker's price rises. A close on the quote from before the rise is refused as moved,
//!     and the position stays open. A close on a new quote lands at a profit.
//!  6. A short opened and closed at a loss, which the account pays through the till.
//!  7. The mark falls step by step under a long of three lots. The service's keeper liquidates
//!     at each step, part and then the rest. The member has no part in it: their wallet asks
//!     what became of the position, is told, and claims what was left.
//!  8. The maker takes out of its pool all but what it must hold, and the mark rises under a
//!     long. The pool is below its floor, and the keeper closes the winner against it. The
//!     wallet is told, and claims its margin and its profit.
//!  9. The service's records: a service started again knows what it answered, one that crashed
//!     after a send finds the request in the tree, and one that crashed before a send answers
//!     once the deadline is well past.
//! 10. The two programs, each as its own process. `whether-ring-setup` finds every step done,
//!     sends nothing and writes the same instance file, and its `status` reads the chain.
//!     `whether-ring-venue` is started on that file and on the same journal. It refuses to
//!     start on a listing whose numbers are not the registry's. Over HTTP the wallet opens a
//!     long, the mark falls, and the program's own keeper, on its timer, liquidates it. The
//!     wallet is told.
//!
//! Along the way the service refuses a second faucet grant inside the wait, a request changed
//! after signing, terms it did not quote, margin taken out below the initial margin, and a
//! question about a position from someone who does not hold its close key. The keeper leaves a
//! healthy position alone, and a winner whose maker's pool covers it.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, ensure, Result};
use serde_json::{json, Value};
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use solana_signature::Signature;
use solana_signer::Signer;
use spr_program_test::fixture;
use whether_perps_collateral::{instruction::MakerSettings, state::Published};
use whether_perps_ring_sdk::{self as sdk, collateral};
use whether_perps_ring_test::{
    ata, create_usdc, mint_usdc, pubkey, steps::asset_id, token_balance, Localnet, TOKEN_PROGRAM,
};
use whether_perps_ring_venue::{
    accounts::{
        http::route,
        journal::Journal,
        keeper,
        listing::Listing,
        service::{Shared, Worker, GRACE_SECS},
        setup::{self, Setup, Signers},
    },
    chain::{self, Chain, INDEXER_VARIABLE, PROVER_VARIABLE, RPC_VARIABLE},
    http::{Answer as Routed, Reply, Target},
    instance::{Addresses, LOCALNET},
    keys::VenueKeys,
    token::token_account,
};
use whether_perps_ring_wallet::{
    format_fixed, AccountWallet, Answer, Ask, Body, Instance, PositionState, Request, ShownAll, Told, USDC_PLACES,
};
use whether_program_core::{Entry, CURVE_ONE, LOT_ONE, PRICE_ONE, RATIO_ONE};

/// The perps program's id on the localnet. Any will do: the program takes its id from the
/// runtime.
const PERPS_PROGRAM: Pubkey = Pubkey::from_str_const("7kMKedjYdAfB4JtX8zfj1sdP39mW66RefnngX6oQX7of");
/// Market 7 at 30 days, listed as `dallas_tavg` at `1M`.
const MARKET: (u16, u16) = (7, 30);
const USDC: u64 = 1_000_000;
const FAIR: i64 = 100 * PRICE_ONE;
const MEMBER_SEED: [u8; 32] = [42u8; 32];
const VENUE_SEED: [u8; 32] = [77u8; 32];

fn here(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path)
}

fn listing() -> Result<Listing> {
    let listing: Listing = serde_json::from_value(json!({
        "network": LOCALNET,
        "tenors": {"1M": MARKET.1},
        "markets": [{"name": "dallas_tavg", "number": MARKET.0}],
        "allowance": "0.010000",
        "quote_seconds": 90,
        "max_order_lots": "8.000",
        "faucet": {"amount": "500.000000", "per_address_hours": 24},
        "relayer_float": "2000.000000",
    }))?;
    listing.check()?;
    Ok(listing)
}

fn err(error: impl core::fmt::Display) -> anyhow::Error {
    anyhow!("{error}")
}

/// The service, called in this process as the web server would call it, or over HTTP where
/// the program that serves it listens.
trait Calls {
    fn call(&self, method: &str, target: &str, body: &Value) -> Result<Reply>;
}

impl Calls for Worker<'_> {
    fn call(&self, method: &str, target: &str, body: &Value) -> Result<Reply> {
        let parsed = Target::parse(target, "").ok_or_else(|| anyhow!("{target} does not parse"))?;
        match route(self, None, method, &parsed, &serde_json::to_vec(body)?) {
            Routed::Json(reply) => Ok(reply),
            Routed::File(_) => bail!("{target} answered with a file"),
        }
    }
}

/// `whether-ring-venue`, running as its own process. Dropping it stops the process.
struct Served {
    child: Child,
    http: reqwest::blocking::Client,
    /// The address it listens on, with the prefix the web server would keep in front.
    base: String,
    log: PathBuf,
}

impl Calls for Served {
    fn call(&self, method: &str, target: &str, body: &Value) -> Result<Reply> {
        let url = format!("{}{target}", self.base);
        let request = match method {
            "GET" => self.http.get(url),
            _ => self.http.post(url).json(body),
        };
        let response = request.send()?;
        Ok(Reply {
            status: response.status().as_u16(),
            body: response.json()?,
        })
    }
}

impl Served {
    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One call of the service.
fn call(service: &impl Calls, method: &str, target: &str, body: &Value) -> Result<Reply> {
    service.call(method, target, body)
}

fn quote(service: &impl Calls, side: &str, lots: &str, close: bool) -> Result<Value> {
    let closing = if close { "&close=1" } else { "" };
    let reply = call(
        service,
        "GET",
        &format!("/api/quote?market=dallas_tavg&tenor=1M&side={side}&lots={lots}{closing}"),
        &json!({}),
    )?;
    ensure!(reply.status == 200, "the quote was refused: {}", reply.body);
    Ok(reply.body)
}

fn answer_of(reply: &Reply) -> Result<Answer> {
    serde_json::from_value(reply.body["answer"].clone())
        .map_err(|error| anyhow!("no answer in {}: {error}", reply.body))
}

/// Hands a signed request to the service, and its answer, if it gives one, to the wallet.
fn send(service: &impl Calls, wallet: &mut AccountWallet, request: &Request) -> Result<Reply> {
    let reply = call(service, "POST", "/api/ring/request", &json!({"request": request}))?;
    if reply.body.get("answer").is_some() {
        wallet.settle(&answer_of(&reply)?).map_err(err)?;
    }
    Ok(reply)
}

/// Asks the service where the wallet's notes sit until the wallet knows the place of each.
fn locate(service: &impl Calls, wallet: &mut AccountWallet) -> Result<()> {
    for _ in 0..300 {
        let missing = wallet.missing();
        if missing.is_empty() {
            return Ok(());
        }
        let reply = call(service, "POST", "/api/ring/leaves", &json!({"hashes": missing}))?;
        ensure!(reply.status == 200, "{}", reply.body);
        let found: Vec<(String, u64)> = reply.body["leaves"]
            .as_object()
            .ok_or_else(|| anyhow!("no leaves in {}", reply.body))?
            .iter()
            .filter_map(|(hash, leaf)| Some((hash.clone(), leaf.as_u64()?)))
            .collect();
        wallet.located(&found);
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!(
        "the wallet's notes were not all found in the tree: {:?}",
        wallet.missing()
    )
}

/// Asks the service what became of the wallet's positions until it tells of a change. A note a
/// keeper has just written is not told of until the indexer has seen it.
fn tell(service: &impl Calls, wallet: &mut AccountWallet) -> Result<()> {
    for _ in 0..300 {
        let reply = call(
            service,
            "POST",
            "/api/ring/positions",
            &serde_json::to_value(wallet.watch().map_err(err)?)?,
        )?;
        ensure!(reply.status == 200, "{}", reply.body);
        let told: Told = serde_json::from_value(reply.body)?;
        if wallet.told(&told).map_err(err)? {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!("the service told the wallet of no change to its positions")
}

/// Asks the service once what became of the wallet's positions. It must know each of them, and
/// the answer is whether that changed anything the wallet holds.
fn tell_once(service: &impl Calls, wallet: &mut AccountWallet) -> Result<bool> {
    let reply = call(
        service,
        "POST",
        "/api/ring/positions",
        &serde_json::to_value(wallet.watch().map_err(err)?)?,
    )?;
    ensure!(reply.status == 200, "{}", reply.body);
    let told: Told = serde_json::from_value(reply.body)?;
    ensure!(
        !told.positions.is_empty() && told.positions.values().all(Option::is_some),
        "the service does not know a position the wallet asked after: {told:?}"
    );
    wallet.told(&told).map_err(err)
}

/// Writes a file only its owner can read, as the service asks of a key and of its seed.
fn private_file(path: &Path, contents: &str) -> Result<()> {
    std::fs::write(path, contents)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// One of the venue's programs, built by run-tests.sh before this test.
fn program(name: &str) -> Result<PathBuf> {
    let binary = here("../target/release").join(name);
    ensure!(
        binary.exists(),
        "{} is missing: `cargo build --release -p whether-perps-ring-venue --bin {name}` builds it, and \
         run-tests.sh does that first",
        binary.display()
    );
    Ok(binary)
}

/// Runs `whether-ring-setup` with `arguments` on the localnet and gives back what it printed.
fn ring_setup(net: &Localnet, arguments: &[&str]) -> Result<String> {
    let output = Command::new(program("whether-ring-setup")?)
        .args(arguments)
        .env(RPC_VARIABLE, &net.rpc_url)
        .env(INDEXER_VARIABLE, &net.indexer_url)
        .env(PROVER_VARIABLE, &net.prover_url)
        .env_remove("CREDENTIALS_DIRECTORY")
        .stdin(Stdio::null())
        .output()?;
    let printed = String::from_utf8_lossy(&output.stdout).into_owned();
    ensure!(
        output.status.success(),
        "whether-ring-setup {} ended with {}:\n{printed}{}",
        arguments[0],
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(printed)
}

/// Runs `whether-ring-audit` with `arguments` on the localnet, as an auditor would, with no key
/// and no file but those named. Gives back whether it ended well, what it printed, and what it
/// said went wrong.
fn ring_audit(net: &Localnet, arguments: &[&str]) -> Result<(bool, String, String)> {
    let output = Command::new(program("whether-ring-audit")?)
        .args(arguments)
        .env(RPC_VARIABLE, &net.rpc_url)
        .env(INDEXER_VARIABLE, &net.indexer_url)
        .env_remove(PROVER_VARIABLE)
        .env_remove("CREDENTIALS_DIRECTORY")
        .stdin(Stdio::null())
        .output()?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

/// How `whether-ring-venue` is started: the prefix a web server would keep in front of its
/// calls, how often its keeper passes, the folder of the wallet's files, if it serves them, and
/// the folder of its journal, if that is not the one the test's own workers kept.
struct Front<'a> {
    prefix: &'a str,
    keeper_seconds: u64,
    wallet_dir: Option<&'a Path>,
    data: Option<&'a Path>,
}

/// As the test starts it: under `/ring`, its keeper passing every second, no wallet's files,
/// and on the journal the test's workers kept.
const TESTED: Front<'static> = Front {
    prefix: "/ring",
    keeper_seconds: 1,
    wallet_dir: None,
    data: None,
};

/// Starts `whether-ring-venue` on `port` with the files in `root`. It is not waited for: the
/// caller asks for its health, or for how it ended.
fn start_venue(net: &Localnet, root: &Path, registry: &Path, port: u16, front: &Front) -> Result<Served> {
    let binary = program("whether-ring-venue")?;
    let log = root.join(format!("venue-{port}.log"));
    let out = std::fs::File::create(&log)?;
    let mut command = Command::new(binary);
    if let Some(folder) = front.wallet_dir {
        command.args(["--wallet-dir".as_ref(), folder.as_os_str()]);
    }
    let child = command
        .args(["--listing".as_ref(), root.join("listing.json").as_os_str()])
        .args(["--instance".as_ref(), root.join("instance.json").as_os_str()])
        .args(["--relayer".as_ref(), root.join("relayer.json").as_os_str()])
        .args(["--venue-seed".as_ref(), root.join("venue.seed").as_os_str()])
        .args(["--registry".as_ref(), registry.as_os_str()])
        .args(["--data".as_ref(), front.data.unwrap_or(root).as_os_str()])
        .args(["--listen", &format!("127.0.0.1:{port}")])
        .args(["--prefix", front.prefix, "--workers", "2"])
        .args(["--keeper-seconds", &front.keeper_seconds.to_string()])
        .env(RPC_VARIABLE, &net.rpc_url)
        .env(INDEXER_VARIABLE, &net.indexer_url)
        .env(PROVER_VARIABLE, &net.prover_url)
        .env("WHETHER_RING_KEYS", here("../build/gnark"))
        .env_remove("CREDENTIALS_DIRECTORY")
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .spawn()?;
    Ok(Served {
        child,
        http: reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?,
        base: format!("http://127.0.0.1:{port}{}", front.prefix),
        log,
    })
}

/// Waits for a `whether-ring-venue` that was just started to answer for its health.
fn health_of(served: &mut Served) -> Result<Value> {
    let waited = Instant::now();
    loop {
        if let Some(status) = served.child.try_wait()? {
            bail!("whether-ring-venue ended with {status}:\n{}", served.log());
        }
        match call(served, "GET", "/api/health", &json!({})) {
            Ok(reply) if reply.status == 200 => return Ok(reply.body),
            _ if waited.elapsed() < Duration::from_secs(60) => std::thread::sleep(Duration::from_millis(200)),
            _ => bail!("whether-ring-venue did not answer in a minute:\n{}", served.log()),
        }
    }
}

/// What `run-demo.sh` asks for: how long to leave the instance up for the screen, and the port
/// its service listens on. A plain run of the tests asks for neither.
fn demo() -> Result<Option<(Duration, u16)>> {
    let Ok(seconds) = std::env::var("RING_DEMO_SECS") else {
        return Ok(None);
    };
    let seconds: u64 = seconds
        .parse()
        .map_err(|_| anyhow!("RING_DEMO_SECS is a whole number of seconds"))?;
    let port = match std::env::var("RING_DEMO_PORT") {
        Ok(port) => port.parse().map_err(|_| anyhow!("RING_DEMO_PORT is a port"))?,
        Err(_) => 3192,
    };
    Ok(Some((Duration::from_secs(seconds), port)))
}

#[test]
fn a_member_trades_from_an_account_through_the_venue_on_a_localnet() -> Result<()> {
    let perps_so = here("../../program/target/deploy/whether_perps_collateral.so");
    let ring_so = here("../target/deploy/whether_perps_ring.so");
    let net = Localnet::start(
        "perps-ring-account-venue",
        5,
        &[(PERPS_PROGRAM, &perps_so), (sdk::program_id(), &ring_so)],
    )?;
    // The fixture's payer stands in for the platform and the one maker, and an actor for the
    // relayer. The member has no Solana key at all.
    let payer = fixture::payer();
    let house = payer.pubkey();
    let relayer = fixture::actor(3);
    let now = || -> Result<u64> { Ok(u64::try_from(net.now()?)?) };
    let started = std::time::Instant::now();
    let reached = |step: &str| eprintln!("[{:>4}s] {step}", started.elapsed().as_secs());

    // 1. USDC and the perps program with one market and one maker, as `program/services` would
    //    leave them. The relayer has no token account yet: the ring's set-up makes it.
    let usdc = create_usdc(&net, &payer)?;
    let house_usdc = mint_usdc(&net, &payer, &usdc, &house, 100_000 * USDC)?;
    let relayer_usdc = ata(&relayer.pubkey(), &usdc, &TOKEN_PROGRAM);
    let published = Published {
        initial_per_lot: 8 * USDC as i64,
        maintenance_per_lot: 4 * USDC as i64,
        penalty_per_lot: USDC as i64,
        min_close_share: 200,
        min_left: 100,
        mark_max_move: 6 * PRICE_ONE,
        roll_per_day: 0,
        skew_scale: 100 * LOT_ONE,
        skew_cap: 0,
        reference_fair: FAIR,
        fee_per_lot: USDC as i64 / 10,
        issue_day: 20_000,
    };
    let settings = MakerSettings {
        convex_inventory: 10 * LOT_ONE,
        slot_cap: 8 * LOT_ONE,
        surge: 3 * RATIO_ONE,
        max_inventory: 20 * LOT_ONE,
    };
    // no release and no staleness, so a quote holds from one slot to the next
    let entry = Entry {
        fair: FAIR,
        half_spread: CURVE_ONE / 4,
        slope: CURVE_ONE / 20,
        release_slot: 0,
        release_window_slots: 0,
        stale_after_slots: 0,
    };
    net.send(
        &[
            collateral::initialize(
                &PERPS_PROGRAM,
                &house,
                &house,
                &usdc,
                &TOKEN_PROGRAM,
                1_000 * USDC as i64,
                200,
            ),
            collateral::list_market(
                &PERPS_PROGRAM,
                &house,
                MARKET,
                USDC as i64,
                None,
                (1_000 * LOT_ONE, 500 * LOT_ONE),
            ),
            collateral::publish_terms(&PERPS_PROGRAM, &house, MARKET, &published, &[]),
        ],
        &payer,
        &[&payer],
    )?;
    net.send(
        &[
            collateral::admit_maker(&PERPS_PROGRAM, &house, &house, true, &usdc, &TOKEN_PROGRAM),
            collateral::fund_pool(
                &PERPS_PROGRAM,
                &house,
                &house,
                &house_usdc,
                &TOKEN_PROGRAM,
                10_000 * USDC as i64,
            ),
            collateral::open_market(&PERPS_PROGRAM, &house, MARKET, &settings),
            collateral::publish_update(&PERPS_PROGRAM, &house, 1, &[(MARKET, entry)])?,
        ],
        &payer,
        &[&payer],
    )?;

    // The ring's own set-up, by the code `whether-ring-setup setup` runs. The fixture's payer
    // is the ring program's upgrade authority and may mint the test USDC, so it is the deployer
    // too.
    let chain = Chain::connect(LOCALNET, &net.rpc_url, &net.indexer_url, &net.prover_url)?;
    let listed = listing()?;
    let setting_up = Setup {
        chain: &chain,
        listing: &listed,
        perps_program: PERPS_PROGRAM,
        deployer: house,
        platform: house,
        maker: house,
        relayer: relayer.pubkey(),
    };
    let signers = Signers {
        deployer: &payer,
        platform: &payer,
    };
    // refused: a maker the perps program has not admitted, and a platform that is not its own
    let not_admitted = Setup {
        maker: relayer.pubkey(),
        ..Setup { ..setting_up }
    }
    .steps()
    .expect_err("the set-up took a maker that is not admitted");
    ensure!(
        format!("{not_admitted:#}").contains("perps-setup admit"),
        "{not_admitted:#}"
    );
    let stranger = Setup {
        platform: relayer.pubkey(),
        ..Setup { ..setting_up }
    }
    .steps()
    .expect_err("the set-up took a platform that is not the program's");
    ensure!(format!("{stranger:#}").contains("platform"), "{stranger:#}");
    ensure!(
        setup::run(
            &setting_up,
            &Signers {
                deployer: &relayer,
                platform: &payer
            },
            &mut |_| Ok(true),
            &mut |_| {}
        )
        .is_err(),
        "the set-up signed with a key that is not the deployer's"
    );
    // declined: nothing is sent
    let declined = setup::run(&setting_up, &signers, &mut |_| Ok(false), &mut |_| {})?;
    ensure!(
        declined.is_none() && chain.account(&sdk::config_pda())?.is_none(),
        "a declined set-up sent something"
    );
    let mut sent = Vec::new();
    let addresses = setup::run(
        &setting_up,
        &signers,
        &mut |step| {
            sent.push(format!("{} by {}", step.title, step.role.name()));
            Ok(true)
        },
        &mut |_| {},
    )?
    .ok_or_else(|| anyhow!("the set-up stopped with every step approved"))?;
    ensure!(
        sent == [
            "The pool takes the test USDC by the deployer",
            "The ring is registered with the pool by the deployer",
            "The ring's till by the deployer",
            "The perps program takes the ring's trades by the platform",
            "Test USDC for the relayer by the deployer",
        ],
        "the set-up's steps: {sent:?}"
    );
    // a second run finds every step done and sends nothing
    let again = setup::run(
        &setting_up,
        &signers,
        &mut |step| bail!("the set-up asked to send `{}` a second time", step.title),
        &mut |_| {},
    )?;
    ensure!(
        again.as_ref() == Some(&addresses),
        "a second run names the same instance"
    );
    setup::ready(&chain, &addresses)?;
    ensure!(
        setup::ready(
            &chain,
            &Addresses {
                house: relayer.pubkey().to_string(),
                ..addresses.clone()
            }
        )
        .is_err(),
        "an instance whose maker is not admitted was called ready"
    );
    let till = ata(&sdk::authority_pda(), &usdc, &TOKEN_PROGRAM);
    ensure!(
        token_balance(&net, &till)? == 0 && token_balance(&net, &relayer_usdc)? == 2_000 * USDC,
        "the set-up made the till and gave the relayer its float"
    );
    // What `whether-ring-setup status` prints, with the listing held to the platform's registry.
    let registry = json!({"markets": {"dallas_tavg": MARKET.0, "london_hdd": 8}, "tenors": {"1W": 7, "1M": MARKET.1}});
    let status = setup::status(&chain, &listed, &addresses, Some(&registry))?.join("\n");
    for expected in [
        "the listing's numbers are the registry's",
        "may trade for members",
        "registered with the pool for this program and mint, and active",
        "dallas_tavg 1M: mark 100.000000",
        "margin 8.000000 then 4.000000 a lot, fee 0.100000 a lot",
        "the maker's fair 100.000000 at update 1",
        "is empty, as it is between instructions",
        "2000.000000 test USDC",
        "the pool's indexer answers",
    ] {
        ensure!(
            status.contains(expected),
            "the status does not say `{expected}`:\n{status}"
        );
    }
    ensure!(
        !status.contains("NOT"),
        "the status reports something missing:\n{status}"
    );
    let other_numbers = json!({"markets": {"dallas_tavg": 8}, "tenors": {"1M": MARKET.1}});
    ensure!(
        setup::status(&chain, &listed, &addresses, Some(&other_numbers)).is_err(),
        "the status took a listing whose numbers are not the registry's"
    );
    let perps = collateral::accounts(&PERPS_PROGRAM, &house, MARKET, till, TOKEN_PROGRAM);
    let (fund, treasury, pool) = (perps.insurance, perps.treasury, perps.pool);
    let mut update = 1u64;
    // The maker publishes a new price, and with `mark` the platform moves the mark to it.
    let mut reprice = |fair: i64, mark: bool| -> Result<()> {
        update += 1;
        let mut instructions = vec![collateral::publish_update(
            &PERPS_PROGRAM,
            &house,
            update,
            &[(MARKET, Entry { fair, ..entry })],
        )?];
        if mark {
            instructions.push(collateral::publish_terms(
                &PERPS_PROGRAM,
                &house,
                MARKET,
                &Published {
                    reference_fair: fair,
                    ..published
                },
                &[house],
            ));
        }
        net.send(&instructions, &payer, &[&payer])?;
        Ok(())
    };

    // The service, on the same localnet, on the instance the set-up named.
    ensure!(
        addresses
            == Addresses {
                network: LOCALNET.into(),
                genesis: chain.genesis.clone(),
                perps_program: PERPS_PROGRAM.to_string(),
                ring_program: sdk::program_id().to_string(),
                house: house.to_string(),
                relayer: relayer.pubkey().to_string(),
                usdc_mint: usdc.to_string(),
                usdc_asset_id: asset_id(&net, &usdc)?,
                tree: pubkey(&net.tree).to_string(),
                tree_id: net.tree_id,
            },
        "the set-up names the instance where it is: {addresses:?}"
    );
    ensure!(
        token_account(&relayer.pubkey(), &usdc) == relayer_usdc,
        "the service looks for the relayer's test USDC where it is"
    );
    let venue = VenueKeys::from_seed(VENUE_SEED)?;
    let root = std::env::temp_dir().join(format!("whether-account-venue-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    // The files the program that serves the ring is started on, in step 10. The keys are the
    // localnet fixture's and the test's own, and the folder is this test's.
    addresses.write(&root.join("instance.json"))?;
    std::fs::write(root.join("listing.json"), serde_json::to_vec_pretty(&listed)?)?;
    std::fs::write(root.join("registry.json"), serde_json::to_vec(&registry)?)?;
    std::fs::write(root.join("other-registry.json"), serde_json::to_vec(&other_numbers)?)?;
    private_file(
        &root.join("relayer.json"),
        &serde_json::to_string(&relayer.to_bytes().to_vec())?,
    )?;
    private_file(&root.join("venue.seed"), &hex::encode(VENUE_SEED))?;
    private_file(
        &root.join("payer.json"),
        &serde_json::to_string(&payer.to_bytes().to_vec())?,
    )?;
    let journal_path = root.join("journal.jsonl");
    let shared = Arc::new(Shared::new(
        listing()?,
        addresses.clone(),
        &venue,
        Journal::open(&journal_path)?,
    )?);
    let worker = Worker {
        chain: &chain,
        shared: shared.clone(),
        relayer: &relayer,
        venue: &venue,
        prover_url: net.prover_url.clone(),
    };
    ensure!(shared.till() == till, "the service names the ring's till");
    let health = call(&worker, "GET", "/api/health", &json!({}))?;
    ensure!(
        health.status == 200
            && health.body["faucet_usdc"] == "2000.000000"
            && health.body["till"] == "0.000000"
            && health.body["unanswered"] == 0,
        "{}",
        health.body
    );

    reached("the service is up");
    // 2. A member: a seed, and nothing else.
    let info = call(&worker, "GET", "/api/ring/info", &json!({}))?.body;
    ensure!(
        info["network"] == LOCALNET && info["test_tokens"] == true && info["maker"] == house.to_string(),
        "{info}"
    );
    ensure!(
        info["markets"]["dallas_tavg"]["tenors"]["1M"]["terms"] == perps.terms.to_string(),
        "the info names each market's accounts"
    );
    let instance = Instance::from_json(&info["wallet"]).map_err(err)?;
    ensure!(instance.till == till.to_string(), "the wallet is told the till");
    let mut wallet = AccountWallet::create(instance, MEMBER_SEED).map_err(err)?;

    let granted = call(
        &worker,
        "POST",
        "/api/ring/faucet",
        &json!({"address": wallet.address()}),
    )?;
    ensure!(
        granted.status == 200 && granted.body["amount"] == "500.000000",
        "{}",
        granted.body
    );
    let grant = answer_of(&granted)?;
    wallet.settle(&grant).map_err(err)?;
    locate(&worker, &mut wallet)?;
    ensure!(wallet.waiting() == 500 * USDC, "the grant waits to go into an account");
    // refused: a second grant inside the wait. The answer repeats the first, in case it was lost.
    let again = call(
        &worker,
        "POST",
        "/api/ring/faucet",
        &json!({"address": wallet.address()}),
    )?;
    ensure!(
        again.status == 429 && again.body["error"] == "faucet_wait" && answer_of(&again)? == grant,
        "{}",
        again.body
    );
    ensure!(
        token_balance(&net, &relayer_usdc)? == 1_500 * USDC,
        "the relayer paid for one grant"
    );

    // The account, opened from the grant.
    let open = wallet.deposit(now()? + 300).map_err(err)?;
    let opened = send(&worker, &mut wallet, &open)?;
    ensure!(
        opened.status == 200 && opened.body["kind"] == "open" && opened.body["account"] == "500.000000",
        "{}",
        opened.body
    );
    locate(&worker, &mut wallet)?;
    ensure!(
        wallet.balance() == 500 * USDC && wallet.waiting() == 0 && wallet.in_flight().is_none(),
        "the account holds the grant"
    );
    let Answer::Done { id: open_id, .. } = answer_of(&opened)? else {
        bail!("an account's opening is answered as done");
    };
    // The same request again is answered with what became of it, and nothing is sent.
    let repeated = call(&worker, "POST", "/api/ring/request", &json!({"request": open}))?;
    ensure!(
        repeated.status == 200 && answer_of(&repeated)? == answer_of(&opened)?,
        "{}",
        repeated.body
    );
    let asked = call(&worker, "GET", &format!("/api/ring/request?id={open_id}"), &json!({}))?;
    ensure!(
        asked.status == 200 && answer_of(&asked)? == answer_of(&opened)?,
        "{}",
        asked.body
    );
    let unknown = call(
        &worker,
        "GET",
        &format!("/api/ring/request?id={}", "00".repeat(32)),
        &json!({}),
    )?;
    ensure!(
        unknown.status == 404 && unknown.body["error"] == "unknown",
        "{}",
        unknown.body
    );

    reached("the account is open");
    // 3. Long three lots.
    let quoted = quote(&worker, "buy", "3.000", false)?;
    ensure!(
        quoted["ring"]["margin"] == "24.000000"
            && quoted["ring"]["fee"] == "0.300000"
            && quoted["ring"]["maker"] == house.to_string(),
        "three lots post 24 USDC and pay 0.3: {quoted}"
    );
    // refused: terms the venue did not quote. The limit is a hundredth better for the member.
    let mut forged = quoted.clone();
    forged["ring"]["limit"] = json!("100.000000");
    let request = wallet.trade(&forged, now()?).map_err(err)?;
    let refused = send(&worker, &mut wallet, &request)?;
    ensure!(
        refused.status == 400 && refused.body["error"] == "proof",
        "{}",
        refused.body
    );
    ensure!(
        wallet.in_flight().is_none() && wallet.positions().is_empty() && wallet.balance() == 500 * USDC,
        "the wallet took back what the refused trade had spoken for"
    );
    let request = wallet.trade(&quoted, now()?).map_err(err)?;
    // refused: the same request with the account's balance changed after it was signed
    let mut changed = serde_json::to_value(&request)?;
    changed["body"]["account"]["amount"] = json!(501 * USDC);
    let refused = call(&worker, "POST", "/api/ring/request", &json!({"request": changed}))?;
    ensure!(
        refused.status == 400 && refused.body.get("answer").is_none(),
        "{}",
        refused.body
    );
    let before = (
        token_balance(&net, &fund)?,
        token_balance(&net, &treasury)?,
        token_balance(&net, &pool)?,
    );
    let traded = send(&worker, &mut wallet, &request)?;
    ensure!(
        traded.status == 200
            && traded.body["kind"] == "trade"
            && traded.body["side"] == "buy"
            && traded.body["margin"] == "24.000000"
            && traded.body["fee"] == "0.300000"
            && traded.body["account"] == "475.700000",
        "{}",
        traded.body
    );
    locate(&worker, &mut wallet)?;
    let long = wallet.positions()[0].id.clone();
    ensure!(
        wallet.positions()[0].state == PositionState::Open && wallet.balance() == 475_700_000,
        "the wallet holds the position and the account what is left"
    );
    let after = (
        token_balance(&net, &fund)?,
        token_balance(&net, &treasury)?,
        token_balance(&net, &pool)?,
    );
    ensure!(
        after.0 + after.1 == before.0 + before.1 + 300_000 && after.2 == before.2,
        "the fee went to the fund and the treasury, and the maker's pool did not move"
    );
    ensure!(token_balance(&net, &till)? == 0, "the till is not empty");
    let maker_market = collateral::market_of(
        &chain
            .account(&perps.market)?
            .ok_or_else(|| anyhow!("no maker market"))?,
    )?;
    ensure!(
        maker_market.net_lots == 3 * LOT_ONE,
        "the maker counts the member's three lots"
    );

    reached("the long is open");
    // 4. Margin added, taken out again, and refused below the initial margin.
    for (margin_after, account_after) in [(29 * USDC, "470.700000"), (26 * USDC, "473.700000")] {
        let request = wallet.margin(&long, margin_after, now()? + 300).map_err(err)?;
        let moved = send(&worker, &mut wallet, &request)?;
        ensure!(
            moved.status == 200 && moved.body["kind"] == "margin" && moved.body["account"] == account_after,
            "{}",
            moved.body
        );
        locate(&worker, &mut wallet)?;
        ensure!(
            wallet.positions()[0].margin == margin_after,
            "the position holds its new margin"
        );
    }
    let request = wallet.margin(&long, 24 * USDC - 1, now()? + 300).map_err(err)?;
    let refused = send(&worker, &mut wallet, &request)?;
    ensure!(
        refused.status == 409 && refused.body["error"] == "margin",
        "{}",
        refused.body
    );
    ensure!(
        wallet.in_flight().is_none() && wallet.positions()[0].margin == 26 * USDC && wallet.balance() == 473_700_000,
        "the refused change of margin changed nothing"
    );

    reached("margin moved");
    // 5. The price rises by four. A close on the quote from before is refused as moved.
    let stale = quote(&worker, "sell", "3.000", true)?;
    reprice(FAIR + 4 * PRICE_ONE, false)?;
    let request = wallet.close(&long, &stale, now()?).map_err(err)?;
    let refused = send(&worker, &mut wallet, &request)?;
    ensure!(
        refused.status == 409 && refused.body["error"] == "moved",
        "{}",
        refused.body
    );
    ensure!(
        wallet.in_flight().is_none() && wallet.positions()[0].state == PositionState::Open,
        "the position is open again"
    );
    let fresh = quote(&worker, "sell", "3.000", true)?;
    let (into_account, result) = wallet.value(&long, &fresh).map_err(err)?;
    ensure!(result > 0, "the long closes at a profit after the rise: {result}");
    let before = (wallet.balance(), token_balance(&net, &pool)?);
    let request = wallet.close(&long, &fresh, now()?).map_err(err)?;
    let closed = send(&worker, &mut wallet, &request)?;
    ensure!(
        closed.status == 200 && closed.body["kind"] == "close" && closed.body["side"] == "sell",
        "{}",
        closed.body
    );
    locate(&worker, &mut wallet)?;
    ensure!(
        i128::from(wallet.balance()) == i128::from(before.0) + i128::from(into_account)
            && into_account == 26 * USDC as i64 + result,
        "the account took the margin back with the profit less the fee: {} then {}",
        before.0,
        wallet.balance()
    );
    ensure!(
        // the pool paid the profit: the result, and the fee the member paid out of it
        i128::from(token_balance(&net, &pool)?) == i128::from(before.1) - i128::from(result) - 300_000,
        "the maker's pool paid the profit"
    );
    ensure!(
        wallet.positions()[0].state == PositionState::Closed,
        "the position is closed"
    );
    ensure!(token_balance(&net, &till)? == 0, "the till is not empty");

    reached("the long is closed");
    // 6. A short of one lot, and the price rises by two more. It closes at a loss.
    let request = wallet
        .trade(&quote(&worker, "sell", "1.000", false)?, now()?)
        .map_err(err)?;
    let traded = send(&worker, &mut wallet, &request)?;
    ensure!(traded.status == 200 && traded.body["side"] == "sell", "{}", traded.body);
    locate(&worker, &mut wallet)?;
    let short = wallet.positions()[1].id.clone();
    reprice(FAIR + 6 * PRICE_ONE, false)?;
    let exit = quote(&worker, "buy", "1.000", true)?;
    let (into_account, result) = wallet.value(&short, &exit).map_err(err)?;
    ensure!(result < 0, "the short closes at a loss after the rise: {result}");
    let before = (wallet.balance(), token_balance(&net, &pool)?);
    let request = wallet.close(&short, &exit, now()?).map_err(err)?;
    let closed = send(&worker, &mut wallet, &request)?;
    ensure!(closed.status == 200 && closed.body["side"] == "buy", "{}", closed.body);
    locate(&worker, &mut wallet)?;
    ensure!(
        i128::from(wallet.balance()) == i128::from(before.0) + i128::from(into_account)
            && into_account == 8 * USDC as i64 + result,
        "the account took the margin back less the loss and the fee"
    );
    ensure!(
        // the pool took the loss: the result less the fee, which went to the fund and treasury
        i128::from(token_balance(&net, &pool)?) == i128::from(before.1) - i128::from(result) - 100_000,
        "the maker's pool took the loss"
    );
    ensure!(token_balance(&net, &till)? == 0, "the till is not empty");

    reached("the short is closed");
    // 7. The mark is brought to the maker's price and the member goes long three lots. The
    //    keeper finds nothing to do. Then the mark falls by five at a time, and the keeper
    //    liquidates at each step. The member has no part in that.
    let mut mark = FAIR + 6 * PRICE_ONE;
    reprice(mark, true)?;
    let request = wallet
        .trade(&quote(&worker, "buy", "3.000", false)?, now()?)
        .map_err(err)?;
    let traded = send(&worker, &mut wallet, &request)?;
    ensure!(traded.status == 200, "{}", traded.body);
    locate(&worker, &mut wallet)?;
    let lost = wallet.positions()[2].id.clone();
    ensure!(worker.keep()?.is_empty(), "the keeper touched a healthy position");
    // The keeper as the service runs it, which carries what it last read from pass to pass.
    // A trade named both programs a moment ago, so the first pass reads the chain, and for a
    // minute after it every pass does: the pool's indexer is given that long to have it.
    let mut watch = keeper::Watch::default();
    let started = Instant::now();
    let first = worker.pass(&mut watch, started)?;
    ensure!(
        first.read && first.kept.is_empty() && first.found.is_empty() && first.unread.is_none(),
        "the first pass read the chain and found the book right: {first:?}"
    );
    ensure!(
        !watch.rested(),
        "a keeper rests only once the indexer has had its minute"
    );
    let settled = started + keeper::INDEXER_SETTLES;
    let second = worker.pass(&mut watch, settled)?;
    ensure!(second.read && second.kept.is_empty() && watch.rested(), "{second:?}");
    // From then on, while no transaction names either program, a pass asks which transaction
    // last named each and nothing else: not the indexer, and no account.
    for wait in [10, 60, 3_000] {
        let before = chain::usage();
        let quiet = worker.pass(&mut watch, settled + Duration::from_secs(wait))?;
        let asked = chain::usage_line(&before, &chain::usage());
        ensure!(!quiet.read && quiet.kept.is_empty(), "{quiet:?}");
        ensure!(
            asked == "2 request(s), about 2 credit(s) (getSignaturesForAddress 2)",
            "a pass on an unchanged chain asked: {asked}"
        );
    }
    // and within the hour the chain is read whatever it says, the ring's record with it
    let before = chain::usage();
    let late = worker.pass(&mut watch, settled + keeper::READ_AT_LEAST)?;
    ensure!(late.read && late.kept.is_empty() && late.found.is_empty(), "{late:?}");
    let used = chain::usage();
    ensure!(
        used.get(chain::INDEXER) > before.get(chain::INDEXER),
        "the ring's record was read from the pool's indexer"
    );
    let health = call(&worker, "GET", "/api/health", &json!({}))?;
    ensure!(
        health.body["positions"] == 1 && health.body["unclaimed"] == 0,
        "the book holds the one open position: {}",
        health.body
    );
    // refused: a question about the position with a close key that does not open it
    let mut prying = serde_json::to_value(wallet.watch().map_err(err)?)?;
    prying["positions"][0]["close_key"] = json!("00".repeat(32));
    let refused = call(&worker, "POST", "/api/ring/positions", &prying)?;
    ensure!(refused.status == 400, "{}", refused.body);
    reached("the long to be liquidated is open");

    let penalties_before = token_balance(&net, &relayer_usdc)?;
    let mut steps = 0;
    let mut parts = 0;
    loop {
        ensure!(steps < 6, "the position is still open after six falls of the mark");
        steps += 1;
        mark -= 5 * PRICE_ONE;
        reprice(mark, true)?;
        let before = wallet.positions()[2].clone();
        let kept = worker.keep()?;
        ensure!(
            kept.len() == 1 && kept[0].landed && kept[0].position == lost,
            "the keeper liquidated the one position: {kept:?}"
        );
        ensure!(token_balance(&net, &till)? == 0, "the till is not empty");
        tell(&worker, &mut wallet)?;
        let after = wallet.positions()[2].clone();
        if after.state == PositionState::Ended {
            ensure!(kept[0].did == "liquidated", "{kept:?}");
            break;
        }
        parts += 1;
        ensure!(
            kept[0].did == "liquidated_part"
                && after.state == PositionState::Open
                && after.lots < before.lots
                && after.hash != before.hash,
            "the wallet holds the position as the keeper left it: {} lots then {}",
            before.lots,
            after.lots
        );
    }
    ensure!(parts > 0, "the position was liquidated in parts before it ended");
    ensure!(
        token_balance(&net, &relayer_usdc)? > penalties_before,
        "the keeper's half of the penalties reached the relayer"
    );
    let left = wallet.positions()[2]
        .settlement
        .as_ref()
        .ok_or_else(|| anyhow!("an ended position has a settlement note"))?
        .amount;
    let health = call(&worker, "GET", "/api/health", &json!({}))?;
    ensure!(
        health.body["positions"] == 0 && health.body["unclaimed"] == 1,
        "the book holds what the keeper left: {}",
        health.body
    );
    reached("the long is liquidated");
    // The member claims what was left. Their account takes it and lets go of the position.
    let before = wallet.balance();
    let request = wallet.claim(&lost, now()? + 300).map_err(err)?;
    let claimed = send(&worker, &mut wallet, &request)?;
    ensure!(
        claimed.status == 200 && claimed.body["kind"] == "claim",
        "{}",
        claimed.body
    );
    locate(&worker, &mut wallet)?;
    ensure!(
        wallet.balance() == before + left && wallet.positions()[2].state == PositionState::Claimed,
        "the account took what the keeper left and has let go of the position"
    );
    ensure!(token_balance(&net, &till)? == 0, "the till is not empty");

    // 8. A winner closed against a short pool. The member goes long three lots, and the maker
    //    takes out of its pool all but what it must hold.
    let request = wallet
        .trade(&quote(&worker, "buy", "3.000", false)?, now()?)
        .map_err(err)?;
    let traded = send(&worker, &mut wallet, &request)?;
    ensure!(traded.status == 200, "{}", traded.body);
    locate(&worker, &mut wallet)?;
    let won = wallet.positions()[3].clone();
    let required = collateral::maker_of(
        &chain
            .account(&perps.maker)?
            .ok_or_else(|| anyhow!("no maker account"))?,
    )?
    .required_total;
    let spare = i64::try_from(token_balance(&net, &pool)?)? - required;
    ensure!(spare > 0, "the pool holds more than it must");
    net.send(
        &[collateral::withdraw_pool(
            &PERPS_PROGRAM,
            &house,
            &house_usdc,
            &TOKEN_PROGRAM,
            spare,
        )],
        &payer,
        &[&payer],
    )?;
    ensure!(
        worker.keep()?.is_empty(),
        "the keeper closed a winner against a pool that covers it"
    );
    // the mark rises by five: the pool is below its floor, and still holds what the member won
    mark += 5 * PRICE_ONE;
    reprice(mark, true)?;
    let pool_before = token_balance(&net, &pool)?;
    let kept = worker.keep()?;
    ensure!(
        kept.len() == 1 && kept[0].landed && kept[0].did == "reduced" && kept[0].position == won.id,
        "the keeper closed the winner: {kept:?}"
    );
    ensure!(token_balance(&net, &till)? == 0, "the till is not empty");
    tell(&worker, &mut wallet)?;
    let settlement = wallet.positions()[3]
        .settlement
        .clone()
        .ok_or_else(|| anyhow!("a reduced position has a settlement note"))?;
    ensure!(
        wallet.positions()[3].state == PositionState::Ended && settlement.amount > won.margin,
        "the settlement note holds the member's margin and their profit: {}",
        settlement.amount
    );
    ensure!(
        token_balance(&net, &pool)? == pool_before - (settlement.amount - won.margin),
        "the maker's pool paid the profit and nothing else"
    );
    reached("the winner is closed against the short pool");
    let before = wallet.balance();
    let claim = wallet.claim(&won.id, now()? + 300).map_err(err)?;
    let claimed = send(&worker, &mut wallet, &claim)?;
    ensure!(
        claimed.status == 200 && claimed.body["kind"] == "claim",
        "{}",
        claimed.body
    );
    locate(&worker, &mut wallet)?;
    ensure!(
        wallet.balance() == before + settlement.amount && wallet.positions()[3].state == PositionState::Claimed,
        "the account took the margin and the profit"
    );
    ensure!(
        wallet
            .account()
            .is_some_and(|account| account.list.iter().all(|place| *place == hex::encode([0u8; 32]))),
        "the account's list is empty"
    );
    let before = wallet.balance();
    reached("everything is claimed");

    // 9. The service's records. Started again on the same journal, it knows what it answered.
    let Answer::Done { id: claim_id, .. } = answer_of(&claimed)? else {
        bail!("a claim is answered as done");
    };
    let restarted = Arc::new(Shared::new(
        listing()?,
        addresses.clone(),
        &venue,
        Journal::open(&journal_path)?,
    )?);
    let again = Worker {
        chain: &chain,
        shared: restarted.clone(),
        relayer: &relayer,
        venue: &venue,
        prover_url: net.prover_url.clone(),
    };
    let repeated = call(&again, "POST", "/api/ring/request", &json!({"request": claim}))?;
    ensure!(
        repeated.status == 200 && answer_of(&repeated)? == answer_of(&claimed)?,
        "{}",
        repeated.body
    );
    // A service that crashed after a send, before it recorded the answer, holds the request as
    // sent and nothing more. The tree says it landed.
    let crashed_path = root.join("crashed.jsonl");
    Journal::open(&crashed_path)?.intended(&claim_id, "claim", now()? + 300, None)?;
    let crashed = Arc::new(Shared::new(
        listing()?,
        addresses.clone(),
        &venue,
        Journal::open(&crashed_path)?,
    )?);
    let recovering = Worker {
        chain: &chain,
        shared: crashed.clone(),
        relayer: &relayer,
        venue: &venue,
        prover_url: net.prover_url.clone(),
    };
    let found = call(
        &recovering,
        "GET",
        &format!("/api/ring/request?id={claim_id}"),
        &json!({}),
    )?;
    ensure!(
        found.status == 200
            && answer_of(&found)?
                == Answer::Done {
                    id: claim_id.clone(),
                    landed: true,
                    signature: None
                },
        "{}",
        found.body
    );
    // A service that crashed after recording a request, before sending it. While the deadline
    // is not well past the request may still land for all the records say, so it is pending and
    // is not sent a second time. After that it is answered as not landed.
    let request = wallet
        .trade(&quote(&worker, "buy", "1.000", false)?, now()?)
        .map_err(err)?;
    let (id, deadline) = {
        let flying = wallet.in_flight().ok_or_else(|| anyhow!("the trade is in flight"))?;
        (flying.id.to_string(), flying.deadline)
    };
    shared
        .journal
        .lock()
        .map_err(|_| anyhow!("the journal is locked"))?
        .intended(&id, "trade", deadline, None)?;
    let pending = call(&worker, "GET", &format!("/api/ring/request?id={id}"), &json!({}))?;
    ensure!(
        pending.status == 409 && pending.body["error"] == "pending",
        "{}",
        pending.body
    );
    let held_back = send(&worker, &mut wallet, &request)?;
    ensure!(
        held_back.status == 409 && held_back.body["error"] == "busy" && held_back.body.get("answer").is_none(),
        "{}",
        held_back.body
    );
    ensure!(
        wallet.in_flight().is_some() && !wallet.forget(&id, now()?),
        "the wallet goes on waiting while the request may still land"
    );
    net.travel_to(i64::try_from(deadline + GRACE_SECS + 1)?)?;
    let over = call(&worker, "GET", &format!("/api/ring/request?id={id}"), &json!({}))?;
    ensure!(
        over.status == 200
            && answer_of(&over)?
                == Answer::Done {
                    id: id.clone(),
                    landed: false,
                    signature: None
                },
        "{}",
        over.body
    );
    wallet.settle(&answer_of(&over)?).map_err(err)?;
    ensure!(
        wallet.in_flight().is_none() && wallet.positions().len() == 4 && wallet.balance() == before,
        "the wallet took back what the trade had spoken for"
    );
    let health = call(&worker, "GET", "/api/health", &json!({}))?;
    ensure!(
        health.body["unanswered"] == 0
            && health.body["till"] == "0.000000"
            && health.body["positions"] == 0
            && health.body["unclaimed"] == 0,
        "{}",
        health.body
    );
    ensure!(
        health.body["keeper_seconds"].is_null() && health.body["keeper_late"] == false,
        "no keeper runs in this process on a timer: {}",
        health.body
    );
    reached("the records hold");

    //     The member takes test USDC out of their account and out of the pool, to an address
    //     that has no token account yet. The service makes the account and the relayer pays for
    //     it. The chain shows the amount and who is paid, and no key of the member's.
    let paid = Keypair::new().pubkey();
    let paid_usdc = token_account(&paid, &usdc);
    ensure!(
        chain.account(&paid_usdc)?.is_none(),
        "the address to pay starts with no token account"
    );
    let before = wallet.balance();
    ensure!(
        wallet.withdraw(before + 1, &paid.to_string(), now()? + 120).is_err(),
        "the wallet took out more than the account holds"
    );
    let request = wallet
        .withdraw(10 * USDC, &paid.to_string(), now()? + 120)
        .map_err(err)?;
    // refused: the same request, paid to another address than the member signed for
    let mut diverted = request.clone();
    if let Body::Withdraw { to, .. } = &mut diverted.body {
        *to = relayer.pubkey().to_string();
    }
    let refused = call(&worker, "POST", "/api/ring/request", &json!({"request": diverted}))?;
    ensure!(
        refused.status == 400 && refused.body.get("answer").is_none(),
        "the service took a withdrawal paid to an address the member did not sign for: {}",
        refused.body
    );
    let taken = send(&worker, &mut wallet, &request)?;
    ensure!(
        taken.status == 200
            && taken.body["kind"] == "withdraw"
            && taken.body["amount"] == "10.000000"
            && taken.body["to"] == paid.to_string(),
        "{}",
        taken.body
    );
    locate(&worker, &mut wallet)?;
    ensure!(
        wallet.balance() == before - 10 * USDC && wallet.in_flight().is_none(),
        "the account holds what was not taken"
    );
    ensure!(
        chain.token_balance(&paid_usdc)? == Some(10 * USDC),
        "the address was paid what the member took out"
    );
    let signature: Signature = taken.body["signature"]
        .as_str()
        .ok_or_else(|| anyhow!("no signature in {}", taken.body))?
        .parse()?;
    // the member's signing key is the wallet's seed, and its public half is nowhere in it
    let member_key = Keypair::new_from_array(MEMBER_SEED).pubkey().to_bytes();
    ensure!(
        net.names(&signature, &paid.to_bytes())? && !net.names(&signature, &member_key)?,
        "a withdrawal names who is paid and not the member"
    );
    ensure!(
        call(&worker, "GET", "/api/health", &json!({}))?.body["till"] == "0.000000",
        "a withdrawal leaves nothing in the till"
    );
    reached("the member took test USDC out");

    // 10. The two programs. The set-up tool, run on an instance that is set up, finds every
    //     step done, sends nothing and names the same instance. Its status reads the chain.
    let file = |name: &str| root.join(name).to_string_lossy().into_owned();
    let (listing_file, instance_file, payer_file) = (file("listing.json"), file("instance.json"), file("payer.json"));
    let printed = ring_setup(
        &net,
        &[
            "setup",
            "--listing",
            &listing_file,
            "--perps-program",
            &PERPS_PROGRAM.to_string(),
            "--maker",
            &house.to_string(),
            "--relayer",
            &relayer.pubkey().to_string(),
            "--deployer",
            &payer_file,
            "--platform",
            &payer_file,
            "--out",
            &file("instance-again.json"),
            "--yes",
        ],
    )?;
    ensure!(
        printed.contains("Every step is done") && !printed.contains("sent "),
        "the set-up tool found the instance set up:\n{printed}"
    );
    ensure!(
        Addresses::read(&root.join("instance-again.json"))? == addresses,
        "the set-up tool wrote the instance's addresses"
    );
    let printed = ring_setup(
        &net,
        &[
            "status",
            "--listing",
            &listing_file,
            "--instance",
            &instance_file,
            "--registry",
            &file("registry.json"),
        ],
    )?;
    ensure!(
        printed.contains("may trade for members") && printed.contains("the listing's numbers are the registry's"),
        "the set-up tool's status:\n{printed}"
    );
    // The listing the tool writes from the publisher's registry is the one this run was set up
    // on: the same market under the same number. It does not write over a file that is there.
    let made = file("listing-made.json");
    let write_listing = |registry: &str| {
        ring_setup(
            &net,
            &[
                "listing",
                "--registry",
                registry,
                "--markets",
                "dallas_tavg",
                "--tenors",
                "1M",
                "--network",
                LOCALNET,
                "--max-order-lots",
                "8.000",
                "--relayer-float",
                "2000.000000",
                "--out",
                &made,
            ],
        )
    };
    let printed = write_listing(&file("registry.json"))?;
    ensure!(
        printed.contains(&format!("dallas_tavg 1M: market {} at {} days", MARKET.0, MARKET.1)),
        "the tool says what it listed:\n{printed}"
    );
    ensure!(
        Listing::read(Path::new(&made))? == listed,
        "the listing written from the registry is the one the run used"
    );
    ensure!(
        write_listing(&file("registry.json")).is_err(),
        "the tool wrote over a listing that was there"
    );
    std::fs::remove_file(&made)?;
    // From another registry it carries that registry's number, which the chain's own would
    // not match: the service refuses to start on such a pair below.
    write_listing(&file("other-registry.json"))?;
    ensure!(
        Listing::read(Path::new(&made))?.number_of("dallas_tavg") == Some(8),
        "the listing carries the registry's number"
    );
    reached("the set-up tool ran");

    //     The program that serves the ring, on the instance file the set-up wrote and on the
    //     journal the workers above kept. They are not used again.
    let free_port = || -> Result<u16> { Ok(std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port()) };
    // refused: a listing whose numbers are not the registry's. It ends before it listens.
    let mut refused = start_venue(&net, &root, &root.join("other-registry.json"), free_port()?, &TESTED)?;
    let ended = (0..300).find_map(|_| {
        std::thread::sleep(Duration::from_millis(100));
        refused.child.try_wait().ok().flatten()
    });
    ensure!(
        ended.is_some_and(|status| !status.success()) && refused.log().contains("registry"),
        "the program started on a listing that is not the registry's: {}",
        refused.log()
    );
    drop(refused);

    let mut served = start_venue(&net, &root, &root.join("registry.json"), free_port()?, &TESTED)?;
    let health = health_of(&mut served)?;
    ensure!(
        health["keeper_seconds"] == 1 && health["positions"] == 0 && health["unanswered"] == 0,
        "the program runs its keeper and holds the book the journal left: {health}"
    );
    let info = call(&served, "GET", "/api/ring/info", &json!({}))?.body;
    ensure!(
        info["maker"] == house.to_string() && info["wallet"]["till"] == till.to_string(),
        "the program serves the instance the set-up wrote: {info}"
    );
    ensure!(
        reqwest::blocking::get(served.base.replace("/ring", "/api/health"))?.status() == 404,
        "the program answered outside its prefix"
    );
    // The maker's pool is filled again, and the member goes long one lot through the program.
    net.send(
        &[collateral::fund_pool(
            &PERPS_PROGRAM,
            &house,
            &house,
            &house_usdc,
            &TOKEN_PROGRAM,
            10_000 * USDC as i64,
        )],
        &payer,
        &[&payer],
    )?;
    let request = wallet
        .trade(&quote(&served, "buy", "1.000", false)?, now()?)
        .map_err(err)?;
    let traded = send(&served, &mut wallet, &request)?;
    ensure!(
        traded.status == 200 && traded.body["kind"] == "trade",
        "{}",
        traded.body
    );
    locate(&served, &mut wallet)?;
    let last = wallet.positions().len() - 1;
    let before = wallet.positions()[last].clone();
    ensure!(before.state == PositionState::Open, "the long is open");
    reached("the program took a trade over HTTP");

    //     A second long of one lot, which the program is never told of: it is proved and sent
    //     from this process, on a journal of its own that the program does not have. So it is
    //     in no book the program keeps, as a trade a member sent with software of their own
    //     would be.
    let aside = Arc::new(Shared::new(
        listing()?,
        addresses.clone(),
        &venue,
        Journal::open(&root.join("aside.jsonl"))?,
    )?);
    let past = Worker {
        chain: &chain,
        shared: aside.clone(),
        relayer: &relayer,
        venue: &venue,
        prover_url: net.prover_url.clone(),
    };
    let request = wallet
        .trade(&quote(&past, "buy", "1.000", false)?, now()?)
        .map_err(err)?;
    let unseen = send(&past, &mut wallet, &request)?;
    ensure!(
        unseen.status == 200 && unseen.body["kind"] == "trade",
        "{}",
        unseen.body
    );
    locate(&past, &mut wallet)?;
    let hidden = wallet.positions().len() - 1;
    ensure!(hidden == last + 1, "the wallet holds a second long");
    let before_hidden = wallet.positions()[hidden].clone();
    ensure!(before_hidden.state == PositionState::Open, "the second long is open");

    //     The program holds one position in its book, the one it took. Before each pass its
    //     keeper reads the chain for what others did, and there it finds the second.
    let mut kept = Value::Null;
    for _ in 0..300 {
        kept = call(&served, "GET", "/api/health", &json!({}))?.body;
        if kept["positions"] == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    ensure!(
        kept["positions"] == 2 && kept["unclaimed"] == 0,
        "the running program found the position it was never told of: {kept}\n{}",
        served.log()
    );
    ensure!(
        served
            .log()
            .contains("the chain shows 1 change(s) to the book that no request of this service made"),
        "the program says what it found on the chain:\n{}",
        served.log()
    );
    // The wallet asks the program after both positions, and it knows both as they are.
    ensure!(
        !tell_once(&served, &mut wallet)?,
        "the program that followed the chain changed what the wallet holds"
    );
    reached("the running program found a position on the chain that it was never told of");

    //     An auditor. The member shows them the second long: its close key, their address and
    //     their signature over a value the auditor chose. The auditor's own program, with no
    //     key and no word of the service's, finds the position on the chain and reads the trade
    //     and where it stands.
    let (ok, value, _) = ring_audit(&net, &["challenge"])?;
    let challenge = value.trim().to_string();
    ensure!(
        ok && challenge.len() == 64 && challenge.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "an auditor's value is 32 bytes in hex: {challenge}"
    );
    let shown = wallet.show_position(&before_hidden.id, &challenge).map_err(err)?;
    let statement = root.join("statement.json");
    std::fs::write(&statement, serde_json::to_vec(&shown)?)?;
    let instance_file = root.join("instance.json");
    let audited = |statement: &Path, challenge: &str| {
        ring_audit(
            &net,
            &[
                "position",
                "--instance",
                instance_file.to_str().expect("a path of this test's"),
                "--statement",
                statement.to_str().expect("a path of this test's"),
                "--challenge",
                challenge,
            ],
        )
    };
    let (ok, printed, said) = audited(&statement, &challenge)?;
    ensure!(ok, "the auditor's program refused a true statement: {said}");
    let told: Value = serde_json::from_str(&printed)?;
    ensure!(
        told["member"] == wallet.address()
            && told["commitment"] == before_hidden.id
            && told["network"] == LOCALNET
            && told["test_tokens"] == true,
        "the auditor is told whose position it is, and that the ring is a test: {told}"
    );
    ensure!(
        told["trade"]["signature"] == unseen.body["signature"]
            && told["trade"]["maker"] == house.to_string()
            && told["trade"]["market"] == MARKET.0
            && told["trade"]["days"] == MARKET.1
            && told["trade"]["side"] == "long"
            && told["trade"]["lots"] == "1.000"
            && told["trade"]["entry"] == unseen.body["limit"]
            && told["trade"]["margin"] == unseen.body["margin"],
        "the auditor reads the member's own trade from the chain: {told}\n{}",
        unseen.body
    );
    ensure!(
        told["now"]["state"] == "open"
            && told["now"]["lots"] == "1.000"
            && told["now"]["margin"] == unseen.body["margin"],
        "the position stands as the trade made it: {told}"
    );
    // refused: the same statement checked against another value, which is how it would look if
    // the member had made it for someone else
    let (ok, _, said) = audited(&statement, &"5a".repeat(32))?;
    ensure!(
        !ok && said.contains("was not made for this auditor's value"),
        "a statement made for another auditor held: {said}"
    );
    // refused: someone who knows the position's close key, as the ring service does, shows it
    // as theirs. Their signature holds for their own address, and the chain holds no position
    // for that address and this close key.
    let stranger = spr_keypair::ShieldedKeypair::from_keypair(spr_keypair::SigningKey::from_ed25519_bytes(&[44u8; 32]))
        .map_err(|error| anyhow!("{error:?}"))?;
    let theirs = sdk::audit::ShownPosition::make(
        &stranger,
        hex::decode(&shown.close_key)?
            .try_into()
            .map_err(|_| anyhow!("a close key is 32 bytes"))?,
        hex::decode(&challenge)?
            .try_into()
            .map_err(|_| anyhow!("a value is 32 bytes"))?,
    )?;
    let borrowed = root.join("borrowed.json");
    std::fs::write(
        &borrowed,
        serde_json::to_vec(&whether_perps_ring_wallet::Shown::of(&theirs))?,
    )?;
    let (ok, _, said) = audited(&borrowed, &challenge)?;
    ensure!(
        !ok && said.contains("the chain holds no position"),
        "a close key shown under another member's address held: {said}"
    );
    // refused: the member's statement with another address written over theirs
    let mut claimed = shown.clone();
    claimed.address = stranger
        .shielded_address()
        .map_err(|error| anyhow!("{error:?}"))?
        .to_string();
    std::fs::write(&borrowed, serde_json::to_vec(&claimed)?)?;
    let (ok, _, said) = audited(&borrowed, &challenge)?;
    ensure!(
        !ok && said.contains("the signature is not the member's"),
        "a statement held under an address that did not sign it: {said}"
    );
    reached("an auditor read a member's position from the chain");

    //     The auditor asks for all of the member's positions. The wallet signs for showing its
    //     account note to this auditor, and asks the program for the proof, over HTTP: a wallet
    //     carries no prover. The statement is the wallet's own but for the proof and its two
    //     roots. The auditor's program checks the signature and the proof, reads the two roots
    //     in the pool's tree account, finds no nullifier account for the note, and reads each
    //     position on the list from the chain.
    let asked = wallet.ask_account(&challenge).map_err(err)?;
    let proved = call(&served, "POST", "/api/ring/audit", &json!({"ask": asked}))?;
    ensure!(
        proved.status == 200,
        "the program did not prove the member's account: {}\n{}",
        proved.body,
        served.log()
    );
    let all = wallet
        .shown_account(&asked, &serde_json::from_value(proved.body.clone())?)
        .map_err(err)?;
    let account_file = root.join("account.json");
    std::fs::write(&account_file, serde_json::to_vec(&all)?)?;
    let audited_account = |statement: &Path, challenge: &str| {
        ring_audit(
            &net,
            &[
                "account",
                "--instance",
                instance_file.to_str().expect("a path of this test's"),
                "--statement",
                statement.to_str().expect("a path of this test's"),
                "--challenge",
                challenge,
            ],
        )
    };
    let on_list = |told: &Value, id: &str| -> Result<Value> {
        told["positions"]
            .as_array()
            .and_then(|positions| positions.iter().find(|position| position["commitment"] == id))
            .cloned()
            .ok_or_else(|| anyhow!("the auditor was not told of the position {id}: {told}"))
    };
    let (ok, printed, said) = audited_account(&account_file, &challenge)?;
    ensure!(
        ok,
        "the auditor's program refused a true statement of the account: {said}"
    );
    let listed: Value = serde_json::from_str(&printed)?;
    ensure!(
        listed["member"] == wallet.address()
            && listed["network"] == LOCALNET
            && listed["test_tokens"] == true
            && listed["places"] == 16
            && listed["account_nullifier"] == all.nullifier,
        "the auditor is told whose account it is, and that the ring is a test: {listed}"
    );
    // Everything the member opened and closed or claimed before is off the list. The two longs
    // are on it, the one the program took and the one it was never told of.
    ensure!(
        listed["positions"]
            .as_array()
            .is_some_and(|positions| positions.len() == 2),
        "the account's list holds the two open longs and nothing else: {listed}"
    );
    let (first, second) = (on_list(&listed, &before.id)?, on_list(&listed, &before_hidden.id)?);
    ensure!(
        first["trade"]["signature"] == traded.body["signature"]
            && first["now"]["state"] == "open"
            && first["now"]["lots"] == "1.000"
            && second["trade"] == told["trade"]
            && second["now"] == told["now"],
        "the auditor reads both of the member's trades from the chain, each as it stands: {listed}"
    );
    // The account's balance is nowhere in what the member handed over or in what is printed.
    let balance = format_fixed(i128::from(wallet.balance()), USDC_PLACES);
    let handed = serde_json::to_string(&all)?;
    ensure!(
        !printed.contains(&balance)
            && !handed.contains(&balance)
            && !handed.contains(&wallet.balance().to_string())
            && !handed.contains(&asked.account.blinding)
            && !handed.contains(&asked.member.nullifier_secret),
        "an auditor is shown the list and not the balance, nor what the program was sent to prove with"
    );
    // refused: the statement checked against another value
    let (ok, _, said) = audited_account(&account_file, &"5a".repeat(32))?;
    ensure!(
        !ok && said.contains("was not made for this auditor's value"),
        "a statement of the account made for another auditor held: {said}"
    );
    // refused: the statement with one position left out. The member signed for the whole list.
    let left_out = all
        .list
        .iter()
        .position(|place| place == &before_hidden.id)
        .ok_or_else(|| anyhow!("the second long is on the list the wallet showed"))?;
    let mut short = all.clone();
    short.list[left_out] = "00".repeat(32);
    let altered = root.join("altered.json");
    std::fs::write(&altered, serde_json::to_vec(&short)?)?;
    let (ok, _, said) = audited_account(&altered, &challenge)?;
    ensure!(
        !ok && said.contains("the signature is not the member's"),
        "a list with a position left out held: {said}"
    );
    // refused: the same, signed again by the member for the shorter list. The proof is of the
    // account note, and that note's list is the whole one.
    let member_keys =
        spr_keypair::ShieldedKeypair::from_keypair(spr_keypair::SigningKey::from_ed25519_bytes(&MEMBER_SEED))
            .map_err(|error| anyhow!("{error:?}"))?;
    ensure!(
        member_keys
            .shielded_address()
            .map_err(|error| anyhow!("{error:?}"))?
            .to_string()
            == wallet.address(),
        "the member's key is the wallet's seed"
    );
    let opened = short.open().map_err(err)?;
    short.signature = hex::encode(sdk::audit::ShownAccount::sign(
        &member_keys,
        &opened.challenge,
        &opened.nullifier,
        &opened.list,
    )?);
    std::fs::write(&altered, serde_json::to_vec(&short)?)?;
    let (ok, _, said) = audited_account(&altered, &challenge)?;
    ensure!(
        !ok && said.contains("the proof does not hold"),
        "a member showed a list with one of their positions left out: {said}"
    );
    // refused: the member's statement under the stranger's address
    let mut claimed = all.clone();
    claimed.address = stranger
        .shielded_address()
        .map_err(|error| anyhow!("{error:?}"))?
        .to_string();
    std::fs::write(&altered, serde_json::to_vec(&claimed)?)?;
    let (ok, _, said) = audited_account(&altered, &challenge)?;
    ensure!(
        !ok && said.contains("the signature is not the member's"),
        "a statement of the account held under an address that did not sign it: {said}"
    );
    // refused by the program: a member who asks it to prove an account note with a position
    // left off its list. The pool's tree holds no such note, so there is nothing to prove.
    let mut shorter = asked.account.clone();
    shorter.list[left_out] = "00".repeat(32);
    let lying = Ask::make(&member_keys, wallet.instance(), shorter, &challenge).map_err(err)?;
    let refused = call(&served, "POST", "/api/ring/audit", &json!({"ask": lying}))?;
    ensure!(
        refused.status == 409 && refused.body["error"] == "account",
        "the program proved an account note the tree does not hold: {}",
        refused.body
    );
    // refused by the program: the member's ask with a signature that is not theirs. Whoever
    // holds what a proof needs, as the program itself does, still cannot have the account shown.
    let whole = all.open().map_err(err)?;
    let mut unsigned = asked.clone();
    unsigned.signature = hex::encode(sdk::audit::ShownAccount::sign(
        &stranger,
        &whole.challenge,
        &whole.nullifier,
        &whole.list,
    )?);
    let refused = call(&served, "POST", "/api/ring/audit", &json!({"ask": unsigned}))?;
    ensure!(
        refused.status == 400,
        "the program proved an account for someone who is not its member: {}",
        refused.body
    );
    reached("an auditor read all of a member's positions from the chain");

    //     The journal is lost. The program is stopped and started again on an empty folder. It
    //     reads its book back from the chain, with no key: what the ring program's own
    //     instructions state. It finds both longs, and nothing that was closed or claimed
    //     before.
    drop(served);
    let lost = root.join("lost");
    std::fs::create_dir_all(&lost)?;
    let again = Front {
        data: Some(&lost),
        ..TESTED
    };
    let mut served = start_venue(&net, &root, &root.join("registry.json"), free_port()?, &again)?;
    let found = health_of(&mut served)?;
    ensure!(
        found["positions"] == 2 && found["unclaimed"] == 0 && found["unanswered"] == 0,
        "the program read both open positions back from the chain: {found}\n{}",
        served.log()
    );
    ensure!(
        served
            .log()
            .contains("the journal was empty. Read back from the ring's instructions on chain: 2 open positions and 0"),
        "the program says what it read back:\n{}",
        served.log()
    );
    // The wallet asks after its position, and the program knows it as it was.
    ensure!(
        !tell_once(&served, &mut wallet)?,
        "the program that read its book back changed what the wallet holds"
    );
    reached("the program read its book back from the chain");
    // The mark falls by five. No one calls the keeper: the program's own, on its timer,
    // liquidates the positions it knows only from the chain, and the wallet is told. One of
    // them it was never told of by anyone.
    mark -= 5 * PRICE_ONE;
    reprice(mark, true)?;
    let was = [(last, before.clone()), (hidden, before_hidden.clone())];
    let liquidated = |wallet: &AccountWallet| {
        was.iter().all(|(place, before)| {
            let after = &wallet.positions()[*place];
            after.state == PositionState::Ended || (after.lots < before.lots && after.hash != before.hash)
        })
    };
    for _ in 0..2 {
        if liquidated(&wallet) {
            break;
        }
        tell(&served, &mut wallet)?;
    }
    ensure!(
        liquidated(&wallet),
        "the program's keeper liquidated the position it took itself and the one it was never told of: {:?} and {:?}",
        wallet.positions()[last],
        wallet.positions()[hidden]
    );
    let health = call(&served, "GET", "/api/health", &json!({}))?.body;
    ensure!(
        health["keeper_last_pass"].as_u64().is_some() && health["keeper_late"] == false && health["till"] == "0.000000",
        "{health}"
    );
    // The keeper writes its line when its pass is over, which is after the wallet can be told.
    let logged = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        served.log().contains("ring keeper: liquidated")
    });
    ensure!(logged, "the program's log names what its keeper did:\n{}", served.log());
    reached("the program's keeper liquidated on its timer");
    // The auditor checks the same statement again, and reads what the keeper did from the
    // chain: the trade is the trade it was, and the position is smaller or ended.
    let (ok, printed, said) = audited(&statement, &challenge)?;
    ensure!(
        ok,
        "the auditor's program refused a true statement after a liquidation: {said}"
    );
    let after: Value = serde_json::from_str(&printed)?;
    ensure!(
        after["trade"] == told["trade"],
        "the trade the auditor reads does not change: {after}"
    );
    let lots_now = after["now"]["lots"].as_str().and_then(|lots| lots.parse::<f64>().ok());
    ensure!(
        after["now"]["state"] == "ended"
            || (after["now"]["state"] == "open" && lots_now.is_some_and(|lots| lots < 1.0)),
        "the auditor reads what the keeper left of the position: {after}"
    );
    reached("the auditor read the liquidation from the chain");

    //     The statement of the account still holds. A keeper's liquidation spends nothing of
    //     the member's, so the account note stands and its list runs behind: both longs are
    //     still on it, and the auditor reads from the chain what the keeper left of each.
    let (ok, printed, said) = audited_account(&account_file, &challenge)?;
    ensure!(
        ok,
        "the auditor's program refused a true statement of the account after a liquidation: {said}"
    );
    let later: Value = serde_json::from_str(&printed)?;
    ensure!(
        later["positions"]
            .as_array()
            .is_some_and(|positions| positions.len() == 2),
        "a keeper takes nothing off the member's list: {later}"
    );
    for (id, was) in [(&before.id, &first), (&before_hidden.id, &second)] {
        let now = on_list(&later, id)?;
        let lots = now["now"]["lots"].as_str().and_then(|lots| lots.parse::<f64>().ok());
        ensure!(
            now["trade"] == was["trade"]
                && (now["now"]["state"] == "ended"
                    || (now["now"]["state"] == "open" && lots.is_some_and(|lots| lots < 1.0))),
            "the auditor reads what the keeper left of each position on the list: {later}"
        );
    }
    eprintln!(
        "what the keeper left of the two longs, as the auditor reads the account: {} and {}",
        on_list(&later, &before.id)?["now"],
        on_list(&later, &before_hidden.id)?["now"]
    );
    //     The mark falls further, five at a time, until the program's keeper has ended both
    //     longs. Each ending leaves a settlement note for its member. The statement of the
    //     account still holds, and through it the auditor reads both as ended, with what each
    //     left to claim.
    let mut falls = 0;
    while !was
        .iter()
        .all(|(place, _)| wallet.positions()[*place].state == PositionState::Ended)
    {
        ensure!(falls < 6, "the longs are still open after six more falls of the mark");
        falls += 1;
        mark -= 5 * PRICE_ONE;
        reprice(mark, true)?;
        tell(&served, &mut wallet)?;
    }
    let (ok, printed, said) = audited_account(&account_file, &challenge)?;
    ensure!(
        ok,
        "the auditor's program refused a true statement of the account after the keeper ended its positions: {said}"
    );
    let ended: Value = serde_json::from_str(&printed)?;
    for (place, long) in &was {
        let left = wallet.positions()[*place]
            .settlement
            .as_ref()
            .ok_or_else(|| anyhow!("an ended position has a settlement note"))?
            .amount;
        ensure!(
            on_list(&ended, &long.id)?["now"]
                == json!({"state": "ended", "left_to_claim": format_fixed(i128::from(left), USDC_PLACES)}),
            "the auditor reads each ended position on the list, with what it left: {ended}"
        );
    }
    //     The member claims what the first long left. That spends the account note the
    //     statement shows, and takes the position off the list. The auditor's program finds the
    //     note's nullifier account on chain and refuses the statement, although the proof in it
    //     still verifies: its roots are from before. The program refuses to prove the old note
    //     again.
    let request = wallet.claim(&before.id, now()? + 300).map_err(err)?;
    let claimed = send(&served, &mut wallet, &request)?;
    ensure!(
        claimed.status == 200 && claimed.body["kind"] == "claim",
        "{}",
        claimed.body
    );
    locate(&served, &mut wallet)?;
    let (ok, _, said) = audited_account(&account_file, &challenge)?;
    ensure!(
        !ok && said.contains("has been spent"),
        "a statement of the account from before the member's last transaction held: {said}"
    );
    let refused = call(&served, "POST", "/api/ring/audit", &json!({"ask": asked}))?;
    ensure!(
        refused.status == 409 && refused.body["error"] == "account",
        "the program proved an account note that was spent: {}",
        refused.body
    );
    //     A new statement, for a new value of the auditor's, holds. Its list is one position
    //     shorter: the long that was claimed is off it, and the other, which a keeper ended and
    //     the member has not claimed, is still on it.
    let (ok, value, _) = ring_audit(&net, &["challenge"])?;
    let fresh = value.trim().to_string();
    ensure!(ok && fresh != challenge, "each value of an auditor's is new");
    let asked_again = wallet.ask_account(&fresh).map_err(err)?;
    let proved = call(&served, "POST", "/api/ring/audit", &json!({"ask": asked_again}))?;
    ensure!(
        proved.status == 200,
        "the program did not prove the account as it stands now: {}",
        proved.body
    );
    let again: ShownAll = wallet
        .shown_account(&asked_again, &serde_json::from_value(proved.body.clone())?)
        .map_err(err)?;
    ensure!(
        again.nullifier != all.nullifier
            && !again.list.contains(&before.id)
            && again.list.contains(&before_hidden.id)
            && again.list.iter().filter(|place| **place != "00".repeat(32)).count() == 1,
        "the account note is another, and its list has let go of the position that was claimed"
    );
    std::fs::write(&account_file, serde_json::to_vec(&again)?)?;
    let (ok, printed, said) = audited_account(&account_file, &fresh)?;
    ensure!(
        ok,
        "the auditor's program refused the new statement of the account: {said}"
    );
    let renewed: Value = serde_json::from_str(&printed)?;
    ensure!(
        renewed["account_nullifier"] == again.nullifier
            && renewed["positions"]
                .as_array()
                .is_some_and(|positions| positions.len() == 1)
            && on_list(&renewed, &before_hidden.id)?["trade"] == second["trade"]
            && on_list(&renewed, &before_hidden.id)?["now"] == on_list(&ended, &before_hidden.id)?["now"],
        "the new statement shows the one position the account still holds: {renewed}"
    );
    // the old value is no answer to the new statement
    let (ok, _, _) = audited_account(&account_file, &challenge)?;
    ensure!(!ok, "a statement held for a value it was not made for");
    reached("the auditor refused a statement from before the member's last transaction, and took a new one");
    drop(served);

    // For `run-demo.sh` only: the instance is left up for the screen in a browser, with the
    // wallet's files served as a host serves them. Whole numbers written into the file `move`
    // move the maker's price and the mark by that many points, so a liquidation can be shown.
    if let Some((long, port)) = demo()? {
        let wallet_dir = here("../wallet/build/browser");
        ensure!(
            wallet_dir.join("ring_wallet_bg.wasm").exists(),
            "{} has no wallet for a browser: wallet/build-browser.sh builds it",
            wallet_dir.display()
        );
        mint_usdc(&net, &payer, &usdc, &relayer.pubkey(), 5_000 * USDC)?;
        let shown = Front {
            prefix: "/devnet",
            keeper_seconds: 5,
            wallet_dir: Some(&wallet_dir),
            // the journal of the program that ran last, which holds the book as it stands
            data: Some(&lost),
        };
        let mut served = start_venue(&net, &root, &root.join("registry.json"), port, &shown)?;
        health_of(&mut served)?;
        let moves = root.join("move");
        eprintln!(
            "the ring service is up at {}/api/health for {} seconds. Write a whole number of points into {} to \
             move the price and the mark.",
            served.base,
            long.as_secs(),
            moves.display()
        );
        let until = Instant::now() + long;
        while Instant::now() < until {
            if let Some(status) = served.child.try_wait()? {
                bail!("whether-ring-venue ended with {status}:\n{}", served.log());
            }
            if let Ok(text) = std::fs::read_to_string(&moves) {
                std::fs::remove_file(&moves)?;
                match text.trim().parse::<i64>() {
                    Ok(points) => {
                        mark += points * PRICE_ONE;
                        reprice(mark, true)?;
                        eprintln!("the price and the mark are at {} points", mark / PRICE_ONE);
                    }
                    Err(_) => eprintln!("`{}` is not a whole number of points", text.trim()),
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    // The folder held the fixture's keys as files. It goes with the test.
    std::fs::remove_dir_all(&root)?;
    Ok(())
}
