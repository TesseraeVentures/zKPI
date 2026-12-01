//! `whether-ring-venue`: what a member's wallet calls, for the ring on account notes beside the
//! perps program with collateral. It holds the relayer's key, which pays for members'
//! transactions and gives test USDC, and the venue's seed, which marks its quotes and reads the
//! notes sent to it. With `--keeper-seconds` it also keeps the ring's positions: it liquidates
//! one below its maintenance margin and closes a winner against a maker whose pool is short.

use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, ensure, Context, Result};
use solana_signer::Signer;
use whether_perps_ring_venue::{
    accounts::{
        http::route,
        journal::Journal,
        keeper::{self, LONGEST_WAIT_SECS, SHORTEST_WAIT_SECS},
        listing::Listing,
        recover,
        service::{Shared, Worker},
        setup,
    },
    args::Args,
    chain::{Chain, PROVER_VARIABLE},
    http::{failure, Answer, Target, MAX_BODY},
    instance::Addresses,
    keys::{self, VenueKeys},
};

const HELP: &str = "\
whether-ring-venue: quotes, test USDC, proofs, relaying and keeping for the weather perps ring
on account notes. Every token it touches is a test token.

  whether-ring-venue --listing FILE --instance FILE --relayer KEYFILE --venue-seed FILE
                     --data DIR --listen ADDRESS [--prefix PATH] [--wallet-dir DIR]
                     [--workers N] [--registry FILE] [--keeper-seconds N]
                     [--keeper-quiet-seconds N]
      --instance is the file `whether-ring-setup setup` wrote. KEYFILE is the relayer's key
      and --venue-seed the venue's seed: files only their owner can read. --data holds the
      service's journal, which is its record of every request and of the ring's open
      positions: keep it. Started with no journal, it reads the open positions back from the
      chain before it serves, and does not start if it cannot.
      --prefix is the path the web server keeps in front of the calls.
      --wallet-dir holds the wallet's script and module, served under wallet/. --registry is
      the platform's list of market numbers, as its publisher writes it: the listing is held
      to it before anything is served.
      --keeper-seconds N keeps the ring's positions, one pass every N seconds. The relayer's
      key pays for the keeper's transactions and takes the keeper's share of a penalty.
      Without it no position is liquidated, and the service says so when it starts.
      A pass first asks which transactions last named the ring's program and the perps
      program, and reads the chain and the pool's indexer only when one has since it last
      did. --keeper-quiet-seconds N (default: the same as --keeper-seconds) is the wait
      after a pass that left nothing to do, so it is also how long a change may go unseen.
      Once an hour the keeper says what the service asked of the RPC and of the indexer.
      The addresses of the RPC, the indexer and the pool's prover are read from
      WHETHER_RPC_URL, WHETHER_INDEXER_URL and WHETHER_PROVER_URL, and the folder of the
      ring's proving keys from WHETHER_RING_KEYS. The cluster is checked by its genesis hash
      before anything is sent: devnet or a localnet, never mainnet.
";

/// The keeper runs for as long as the service does.
static NEVER: AtomicBool = AtomicBool::new(false);

struct Settings {
    listen: String,
    prefix: String,
    wallet_dir: Option<PathBuf>,
    workers: usize,
    prover_url: String,
    keeper: Option<Duration>,
    keeper_quiet: Option<Duration>,
}

fn respond(request: tiny_http::Request, status: u16, content_type: &str, bytes: Vec<u8>) {
    let header = |name: &str, value: &str| {
        tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("a plain header")
    };
    let response = tiny_http::Response::from_data(bytes)
        .with_status_code(status)
        .with_header(header("Content-Type", content_type))
        .with_header(header("Cache-Control", "no-store"))
        .with_header(header("X-Content-Type-Options", "nosniff"));
    // A caller that has gone away is not an error of the service's.
    let _ = request.respond(response);
}

fn respond_json(request: tiny_http::Request, status: u16, body: &serde_json::Value) {
    let mut bytes = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    bytes.push(b'\n');
    respond(request, status, "application/json", bytes);
}

fn serve(server: &tiny_http::Server, worker: &Worker, settings: &Settings) {
    loop {
        let mut request = match server.recv() {
            Ok(request) => request,
            Err(error) => {
                eprintln!("ring venue: a request could not be taken: {error}");
                continue;
            }
        };
        let method = request.method().to_string();
        let Some(target) = Target::parse(request.url(), &settings.prefix) else {
            respond_json(request, 404, &failure("There is nothing at this address."));
            continue;
        };
        let mut body = Vec::new();
        let read = request.as_reader().take(MAX_BODY as u64 + 1).read_to_end(&mut body);
        if read.is_err() || body.len() > MAX_BODY {
            respond_json(request, 413, &failure("The request is too large."));
            continue;
        }
        match route(worker, settings.wallet_dir.as_deref(), &method, &target, &body) {
            Answer::Json(reply) => respond_json(request, reply.status, &reply.body),
            Answer::File(file) => respond(request, 200, file.content_type, file.bytes),
        }
    }
}

fn whole(text: Option<&str>, name: &str, least: u64, most: u64) -> Result<Option<u64>> {
    text.map(|text| {
        text.parse::<u64>()
            .ok()
            .filter(|value| (least..=most).contains(value))
            .ok_or_else(|| anyhow!("--{name} is from {least} to {most}"))
    })
    .transpose()
}

fn run() -> Result<()> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.is_empty() || matches!(raw[0].as_str(), "help" | "--help" | "-h") {
        print!("{HELP}");
        return Ok(());
    }
    let args = Args::parse(
        &raw,
        &[
            "listing",
            "instance",
            "relayer",
            "venue-seed",
            "data",
            "listen",
            "prefix",
            "wallet-dir",
            "workers",
            "registry",
            "keeper-seconds",
            "keeper-quiet-seconds",
        ],
        &[],
    )?;
    let listing = Listing::read(&args.path("listing")?)?;
    if let Some(registry) = args.get("registry") {
        listing
            .check_registry_file(&PathBuf::from(registry))
            .context("the listing does not agree with the platform's registry")?;
    }
    let addresses = Addresses::read(&args.path("instance")?)?;
    let relayer = keys::signing_key(&args.path("relayer")?)?;
    ensure!(
        relayer.pubkey() == addresses.relayer(),
        "the key in --relayer is not the instance's relayer"
    );
    let venue = VenueKeys::from_seed(keys::seed(&args.path("venue-seed")?)?)?;
    let prefix = args.get("prefix").unwrap_or("").trim_end_matches('/').to_string();
    ensure!(prefix.is_empty() || prefix.starts_with('/'), "--prefix starts with a /");
    let settings = Settings {
        listen: args.need("listen")?.to_string(),
        prefix,
        wallet_dir: args.get("wallet-dir").map(PathBuf::from),
        workers: whole(args.get("workers"), "workers", 1, 32)?.map_or(4, |workers| workers as usize),
        prover_url: std::env::var(PROVER_VARIABLE)
            .ok()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| anyhow!("{PROVER_VARIABLE} is not set: the pool's prover makes each member's proof"))?,
        keeper: whole(
            args.get("keeper-seconds"),
            "keeper-seconds",
            SHORTEST_WAIT_SECS,
            LONGEST_WAIT_SECS,
        )?
        .map(Duration::from_secs),
        keeper_quiet: whole(
            args.get("keeper-quiet-seconds"),
            "keeper-quiet-seconds",
            SHORTEST_WAIT_SECS,
            LONGEST_WAIT_SECS,
        )?
        .map(Duration::from_secs),
    };
    let data = args.path("data")?;
    std::fs::create_dir_all(&data).with_context(|| format!("{}", data.display()))?;
    let journal = Journal::open(&data.join("journal.jsonl"))?;
    let lost = journal.is_new();
    let shared = Arc::new(Shared::new(listing.clone(), addresses.clone(), &venue, journal)?);

    // One connection first, for what is done once at the start.
    let chain = Chain::from_environment(&listing.network)?;
    setup::ready(&chain, &addresses).context("the instance is not as the set-up leaves it. Nothing was sent.")?;
    if lost {
        // A new instance, or one whose journal was lost. Either way the book is what the
        // ring program's instructions on chain say it is, and nothing is served until all of
        // them are read.
        let found = recover::read_back(&chain, &addresses).context(
            "the journal is empty and the ring's record could not be read from the chain. Nothing is served, \
             because positions that are open would not be kept.",
        )?;
        let mut journal = shared.journal.lock().map_err(|_| anyhow!("the journal is locked"))?;
        for effect in found {
            journal.found(effect)?;
        }
        println!(
            "ring venue: the journal was empty. Read back from the ring's instructions on chain: {} open positions \
             and {} to claim.",
            journal.positions().len(),
            journal.unclaimed()
        );
    }
    let first = Worker {
        chain: &chain,
        shared: shared.clone(),
        relayer: &relayer,
        venue: &venue,
        prover_url: settings.prover_url.clone(),
    };
    first.settle().context("answering for requests that were in flight")?;
    let health = first.health().map_err(|refusal| anyhow!("{}", refusal.message))?;
    println!(
        "ring venue: on {} as the relayer {}; {} open positions and {} to claim in the book; {} test USDC for the faucet",
        listing.network,
        addresses.relayer,
        health["positions"],
        health["unclaimed"],
        health["faucet_usdc"].as_str().unwrap_or("an unknown amount of")
    );
    if health["relayer_low"] == true {
        eprintln!("ring venue: the relayer is low on SOL and pays for every transaction: send it more");
    }
    if health["faucet_low"] == true {
        eprintln!("ring venue: the relayer holds less test USDC than one faucet grant");
    }
    match settings.keeper {
        Some(every) => println!(
            "ring venue: the keeper passes over the book every {} seconds, and every {} while there is nothing to do",
            every.as_secs(),
            settings.keeper_quiet.unwrap_or(every).max(every).as_secs()
        ),
        None => eprintln!(
            "ring venue: NO KEEPER RUNS. No position is liquidated and no winner is closed against a short \
             pool until this is started with --keeper-seconds."
        ),
    }

    let server = tiny_http::Server::http(&settings.listen).map_err(|error| anyhow!("{}: {error}", settings.listen))?;
    println!("ring venue: listening on http://{}{}", settings.listen, settings.prefix);
    std::thread::scope(|scope| {
        if let Some(every) = settings.keeper {
            let (shared, relayer, venue, settings) = (shared.clone(), &relayer, &venue, &settings);
            let network = listing.network.clone();
            scope.spawn(move || {
                // The keeper has its own connection to the chain, and waits for one.
                let chain = loop {
                    match Chain::from_environment(&network) {
                        Ok(chain) => break chain,
                        Err(error) => {
                            eprintln!(
                                "ring keeper: the chain could not be reached, and no position is kept: {error:#}"
                            );
                            std::thread::sleep(every);
                        }
                    }
                };
                let worker = Worker {
                    chain: &chain,
                    shared,
                    relayer,
                    venue,
                    prover_url: settings.prover_url.clone(),
                };
                let quiet = settings.keeper_quiet.unwrap_or(every).max(every);
                keeper::run(&worker, every, quiet, &NEVER, &mut |line| println!("{line}"));
            });
        }
        for _ in 0..settings.workers {
            let (server, shared, relayer, venue, settings) = (&server, shared.clone(), &relayer, &venue, &settings);
            let network = listing.network.clone();
            scope.spawn(move || {
                // Each worker has its own connection to the chain.
                let chain = match Chain::from_environment(&network) {
                    Ok(chain) => chain,
                    Err(error) => {
                        eprintln!("ring venue: a worker could not reach the chain: {error:#}");
                        return;
                    }
                };
                let worker = Worker {
                    chain: &chain,
                    shared,
                    relayer,
                    venue,
                    prover_url: settings.prover_url.clone(),
                };
                serve(server, &worker, settings);
            });
        }
    });
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("whether-ring-venue: {error:#}");
            ExitCode::FAILURE
        }
    }
}
